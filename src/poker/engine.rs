//! One hand of no-limit hold'em: dealing, betting rules, side pots, showdown.
//!
//! [`Hand`] knows nothing about tables, seats beyond its stack array, blind
//! levels or time. It is a plain state machine: build it with [`Hand::new`],
//! feed it [`Action`]s from the seat named by [`Hand::actor`], and read the
//! public state with [`Hand::view`]. The whole struct (including the deck) is
//! serializable so owners can snapshot it; the deck and unrevealed hole cards
//! never leave through [`Hand::view`].

use serde::{Deserialize, Serialize};

use super::{
    error::RuleError,
    evaluator::{best_five, category, rank},
    rng,
};

pub use super::evaluator::HandCategory;

/// A player decision. Wire format: `{"type":"fold"|"check"|"call"|"all_in"}`
/// or `{"type":"raise","to":N}`; there is no separate `bet` action because an
/// opening bet is a raise from zero.
///
/// Deserialization is strict: unknown fields are rejected for every variant
/// (serde's `deny_unknown_fields` is silently ignored on unit variants of an
/// internally tagged enum, so decoding goes through the private `ActionWire`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "ActionWire")]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Give up the hand.
    Fold,
    /// Pass without wagering; only legal when nothing is owed.
    Check,
    /// Match the current wager (a short stack calls for less and is all-in).
    Call,
    /// Total wager on this street, including chips already put in.
    Raise {
        /// Target street wager.
        to: u64,
    },
    /// Wager the whole remaining stack, when that is a legal call or raise.
    AllIn,
}

/// Flat wire form of [`Action`] used to decode it strictly.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionWire {
    #[serde(rename = "type")]
    kind: ActionKind,
    #[serde(default)]
    to: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ActionKind {
    Fold,
    Check,
    Call,
    Raise,
    AllIn,
}

impl TryFrom<ActionWire> for Action {
    type Error = &'static str;

    fn try_from(wire: ActionWire) -> Result<Self, Self::Error> {
        match (wire.kind, wire.to) {
            (ActionKind::Raise, Some(to)) => Ok(Self::Raise { to }),
            (ActionKind::Raise, None) => Err("a raise needs a `to` amount"),
            (_, Some(_)) => Err("only a raise takes a `to` amount"),
            (ActionKind::Fold, None) => Ok(Self::Fold),
            (ActionKind::Check, None) => Ok(Self::Check),
            (ActionKind::Call, None) => Ok(Self::Call),
            (ActionKind::AllIn, None) => Ok(Self::AllIn),
        }
    }
}

/// Betting round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Street {
    Preflop,
    Flop,
    Turn,
    River,
}

/// House rake policy applied when a hand is settled.
///
/// The rake is `floor(pot * bps / 10000)`, limited to `cap` chips when `cap`
/// is not zero, and it is taken from the total pot of the hand (uncalled
/// bets were already returned). With `no_flop_no_drop` a hand that ends
/// before the flop is dealt is not raked at all.
///
/// The rake is deducted from the pots in order, starting with the main pot
/// and moving on to the side pots only when a pot is used up, and before any
/// pot is awarded: winners receive the post-rake amount, and odd chips are
/// split from that amount by the usual rule. (Taking it from the main pot,
/// where every live player has an interest, is the common house convention.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rake {
    /// Share of the pot in basis points (`0..=10000`); zero disables the rake.
    pub bps: u16,
    /// Most chips taken from one hand; zero means no cap.
    pub cap: u64,
    /// Skip the rake when the hand ends before the flop.
    pub no_flop_no_drop: bool,
}

/// Basis points in 100 percent.
pub const BASIS_POINTS: u64 = 10_000;

impl Rake {
    /// No rake at all (tournaments, scripted tests).
    pub const NONE: Self = Self {
        bps: 0,
        cap: 0,
        no_flop_no_drop: false,
    };

    /// Checks the policy; the error text names the offending key.
    pub fn validate(&self) -> Result<(), RuleError> {
        if u64::from(self.bps) > BASIS_POINTS {
            return Err(RuleError::InvalidConfig("rake bps must be at most 10000"));
        }
        if i64::try_from(self.cap).is_err() {
            return Err(RuleError::InvalidConfig("rake cap must fit i64"));
        }
        Ok(())
    }

    /// Rake for a hand with `pot` chips; `flop_dealt` tells whether the hand
    /// reached the flop.
    pub fn compute(&self, pot: u64, flop_dealt: bool) -> u64 {
        if self.bps == 0 || (self.no_flop_no_drop && !flop_dealt) {
            return 0;
        }
        // Widened so that `pot * bps` cannot overflow; the quotient never
        // exceeds `pot` because `bps <= 10000` (checked by `validate`).
        let share = u128::from(pot) * u128::from(self.bps) / u128::from(BASIS_POINTS);
        let share = u64::try_from(share).unwrap_or(pot).min(pot);
        if self.cap == 0 {
            share
        } else {
            share.min(self.cap)
        }
    }
}

/// Public hand state exposing only the viewer's own cards, plus live hands at
/// showdown. Cards are `0..52`, suit-major (`card / 13` is the suit), deuce
/// first within a suit (`card % 13`, 12 = ace).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct HandView {
    /// Seat holding the dealer button.
    pub button: usize,
    pub small_blind_seat: usize,
    pub big_blind_seat: usize,
    pub small_blind: u64,
    pub big_blind: u64,
    pub street: Street,
    /// Seat that must act now; `None` once the hand is finished.
    pub actor: Option<usize>,
    /// Community cards dealt so far.
    pub board: Vec<u8>,
    /// One entry per seat, in seat order.
    pub players: Vec<PlayerView>,
    /// Chips still in play; zero once all pots have been awarded.
    pub pot: u64,
    pub current_bet: u64,
    pub legal: Option<LegalActions>,
    pub finished: bool,
    pub showdown: bool,
    /// Seat-indexed winnings, excluding uncalled returns.
    pub payouts: Vec<u64>,
    /// The awarded pots, main pot first, with who won what and with which
    /// hand (see [`PotResult`]). Empty until the hand is finished.
    pub pots: Vec<PotResult>,
    pub returns: Vec<UncalledReturn>,
    /// Chips the house took from this hand at settlement (zero until then).
    pub rake: u64,
    /// Every blind and action so far, oldest first (public information).
    #[serde(default)]
    pub actions: Vec<LoggedAction>,
}

/// Public state of one seat in a hand.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PlayerView {
    pub seat: usize,
    /// Whether the seat was dealt into this hand.
    pub occupied: bool,
    /// Chips behind, not counting what is already in the pot.
    pub stack: u64,
    pub folded: bool,
    pub all_in: bool,
    /// Chips wagered on the current street.
    pub street_bet: u64,
    /// Chips wagered in the whole hand.
    pub committed: u64,
    /// Present only for the viewer's own seat, or at showdown for live hands.
    pub hole_cards: Option<[u8; 2]>,
    /// The category of this seat's best hand; present exactly for the seats
    /// that showed at showdown (those whose `hole_cards` everyone sees).
    pub hand: Option<HandCategory>,
    /// The five cards of that hand (see [`MadeHand`]); present with `hand`.
    pub best: Option<[u8; 5]>,
}

/// The best hand a seat made out of its hole cards and the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct MadeHand {
    /// What kind of hand it is.
    pub category: HandCategory,
    /// Its five cards, most significant first (see the evaluator).
    pub best: [u8; 5],
}

/// What the acting seat may do right now.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct LegalActions {
    pub can_fold: bool,
    pub can_check: bool,
    pub can_call: bool,
    /// Chips that would be taken from the stack by Call (capped at the stack).
    pub to_call: u64,
    /// Bounds on ordinary full raises, expressed as total street wagers.
    pub min_raise_to: Option<u64>,
    pub max_raise_to: Option<u64>,
    /// Includes a legal short call or short raise, not just a full raise.
    pub all_in_to: Option<u64>,
}

/// One (main or side) pot and who won it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PotAward {
    /// Chips awarded to the winners, after the rake.
    pub amount: u64,
    /// Rake taken out of this pot before it was awarded.
    pub rake: u64,
    pub eligible: Vec<usize>,
    /// Winners in odd-chip priority order, starting left of the button.
    pub winners: Vec<usize>,
}

/// One awarded pot as everybody sees it once the hand is over.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PotResult {
    /// Chips awarded to the winners, after the rake.
    pub amount: u64,
    /// Rake taken out of this pot before it was awarded.
    pub rake: u64,
    /// Seats that could win it.
    pub eligible: Vec<usize>,
    /// Winners in odd-chip priority order, starting left of the button.
    pub winners: Vec<PotWinner>,
}

/// Part of a wager nobody matched, handed back to its owner.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct UncalledReturn {
    pub street: Street,
    pub seat: usize,
    pub amount: u64,
}

/// What a [`LoggedAction`] was. Blind posts are logged like voluntary actions
/// so the log alone replays the betting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoggedKind {
    /// The forced small blind.
    SmallBlind,
    /// The forced big blind.
    BigBlind,
    /// A forced ante. The engine plays without antes today, so it never logs
    /// one; the kind exists so stored hands and the API need not change when
    /// antes arrive.
    Ante,
    /// [`Action::Fold`].
    Fold,
    /// [`Action::Check`].
    Check,
    /// [`Action::Call`].
    Call,
    /// A raise on a street nobody has wagered on yet.
    Bet,
    /// A raise over an existing wager.
    Raise,
    /// [`Action::AllIn`].
    AllIn,
}

/// One entry of a hand's action log: a blind post or a player action.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct LoggedAction {
    /// Street the action was taken on.
    pub street: Street,
    /// Acting seat.
    pub seat: usize,
    /// What was done.
    pub kind: LoggedKind,
    /// Chips this action moved from the stack into the pot.
    pub amount: u64,
    /// The seat's total wager on the street after the action.
    pub to: u64,
    /// Chips in the pot after the action (uncalled bets are returned only
    /// when the street ends, so this is the plain sum of all wagers).
    pub pot: u64,
    /// When the action happened (Unix ms; 0 for hands played without a clock).
    pub at: u64,
    /// The server checked or folded on an expired turn clock.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
}

/// A dealt-in seat of a finished hand.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RecordedSeat {
    /// Seat index.
    pub seat: usize,
    /// Chips behind when the hand was dealt (blinds not yet posted).
    pub stack: u64,
    /// The two hole cards.
    pub cards: [u8; 2],
    /// The cards were tabled at showdown. Everybody still live at a showdown
    /// shows; players who folded, or won because everybody else folded, did not.
    pub shown: bool,
    /// The seat's best hand; only for a seat that showed.
    #[serde(default)]
    pub made: Option<MadeHand>,
}

/// One winner of a pot.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PotWinner {
    /// Winning seat.
    pub seat: usize,
    /// Chips won from this pot.
    pub amount: u64,
    /// Category of the winning hand; only for a hand that was shown.
    pub hand: Option<HandCategory>,
    /// The five cards of the winning hand; only for a hand that was shown.
    /// Hands stored before this field existed have none.
    #[serde(default)]
    pub best: Option<[u8; 5]>,
}

/// One awarded pot of a finished hand.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RecordedPot {
    /// Chips awarded, after the rake.
    pub amount: u64,
    /// The winners, in odd-chip order.
    pub winners: Vec<PotWinner>,
}

/// Everything worth keeping of a finished hand: what the hand history stores.
///
/// It holds the hole cards of every dealt-in seat, because the history's
/// reveal policy decides per viewer what to show. It never holds the undealt
/// deck or any other randomness state.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct HandRecord {
    /// Seat holding the dealer button.
    pub button: usize,
    /// Small blind.
    pub small_blind: u64,
    /// Big blind.
    pub big_blind: u64,
    /// Ante per player; always zero until the engine supports antes.
    pub ante: u64,
    /// Dealt-in seats in seat order.
    pub seats: Vec<RecordedSeat>,
    /// Blind posts and actions in the order they happened.
    pub actions: Vec<LoggedAction>,
    /// The community cards dealt (3, 4 or 5; empty if the hand ended preflop).
    pub board: Vec<u8>,
    /// Awarded pots, main pot first.
    pub pots: Vec<RecordedPot>,
    /// Uncalled wagers handed back.
    pub returns: Vec<UncalledReturn>,
    /// Chips the house took from the hand.
    pub rake: u64,
    /// The hand went to a showdown.
    pub showdown: bool,
}

/// Chips of one winner out of a pot of `amount` shared by `winners` players:
/// an even split, the odd chips going to the first winners in order.
fn share(amount: u64, winners: usize, index: usize) -> u64 {
    let count = winners as u64;
    amount / count + u64::from((index as u64) < amount % count)
}

#[derive(Clone, Deserialize, Serialize)]
struct Player {
    stack: u64,
    folded: bool,
    hole: Option<[u8; 2]>,
    bet: u64,
    committed: u64,
    // The wager faced (or made) at the player's most recent voluntary action.
    // Keeping this per player lets several short increases together reopen action.
    acted_at: Option<u64>,
}

impl Player {
    fn live(&self) -> bool {
        self.hole.is_some() && !self.folded
    }

    fn can_bet(&self) -> bool {
        self.live() && self.stack > 0
    }

    fn commit(&mut self, chips: u64) {
        self.stack -= chips;
        self.bet += chips;
        self.committed += chips;
    }
}

/// One hand of no-limit hold'em, independent of table movement or blind levels.
///
/// `Debug` is implemented by hand and deliberately omits cards.
#[derive(Clone, Deserialize, Serialize)]
pub struct Hand {
    players: Vec<Player>,
    button: usize,
    small_blind_seat: usize,
    big_blind_seat: usize,
    small_blind: u64,
    big_blind: u64,
    street: Street,
    board: Vec<u8>,
    // Fixed-size in memory; serde only supports arrays up to 32 elements.
    #[serde(with = "snapshot_deck")]
    deck: [u8; 52],
    next_card: usize,
    actor: Option<usize>,
    current_bet: u64,
    full_raise: u64,
    finished: bool,
    showdown: bool,
    payouts: Vec<u64>,
    pots: Vec<PotAward>,
    returns: Vec<UncalledReturn>,
    rake_policy: Rake,
    rake: u64,
    // Chips behind per seat when the hand was dealt. Empty in hands saved
    // before the action log existed; such a hand cannot be recorded.
    #[serde(default)]
    initial: Vec<u64>,
    #[serde(default)]
    log: Vec<LoggedAction>,
    // The best hand of every seat, by seat, once the hand is settled (`None`
    // for a seat that did not show); empty before that, and in hands saved
    // before it existed.
    #[serde(default)]
    made: Vec<Option<MadeHand>>,
}

impl std::fmt::Debug for Hand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hand")
            .field("street", &self.street)
            .field("actor", &self.actor)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl Hand {
    /// Deals a hand with a freshly shuffled deck.
    ///
    /// Seat order is clockwise; a zero stack denotes an empty seat. The caller
    /// chooses the occupied button for each hand, including the heads-up
    /// transition. Two to nine seats are required, at least two of them funded.
    pub fn new(
        stacks: &[u64],
        button: usize,
        small_blind: u64,
        big_blind: u64,
    ) -> Result<Self, RuleError> {
        Self::with_rake(stacks, button, small_blind, big_blind, Rake::NONE)
    }

    /// [`Hand::new`] with a house rake taken at settlement.
    pub fn with_rake(
        stacks: &[u64],
        button: usize,
        small_blind: u64,
        big_blind: u64,
        rake: Rake,
    ) -> Result<Self, RuleError> {
        Self::with_rake_at(stacks, button, small_blind, big_blind, rake, 0)
    }

    /// [`Hand::with_rake`] stamping the blind posts of the action log with
    /// `now` (Unix ms), as the tables do.
    pub fn with_rake_at(
        stacks: &[u64],
        button: usize,
        small_blind: u64,
        big_blind: u64,
        rake: Rake,
        now: u64,
    ) -> Result<Self, RuleError> {
        Self::deal_raked(
            stacks,
            button,
            small_blind,
            big_blind,
            rake,
            rng::shuffled_deck(),
            now,
        )
    }

    /// Deals from an explicit deck without rake; tests use this to script hands.
    #[cfg(test)]
    fn deal(
        stacks: &[u64],
        button: usize,
        small_blind: u64,
        big_blind: u64,
        deck: [u8; 52],
    ) -> Result<Self, RuleError> {
        Self::deal_raked(stacks, button, small_blind, big_blind, Rake::NONE, deck, 0)
    }

    /// Deals from an explicit deck.
    fn deal_raked(
        stacks: &[u64],
        button: usize,
        small_blind: u64,
        big_blind: u64,
        rake: Rake,
        deck: [u8; 52],
        now: u64,
    ) -> Result<Self, RuleError> {
        rake.validate()?;
        if !(2..=9).contains(&stacks.len()) || stacks.iter().filter(|&&stack| stack > 0).count() < 2
        {
            return Err(RuleError::InvalidHand("two to nine seats, two funded"));
        }
        if !matches!(stacks.get(button), Some(1..)) {
            return Err(RuleError::InvalidHand("button must be an occupied seat"));
        }
        if small_blind == 0 || big_blind < small_blind {
            return Err(RuleError::InvalidHand("invalid blinds"));
        }
        // Ensure that the total chip supply fits in a u64.
        stacks
            .iter()
            .try_fold(0_u64, |total, &stack| total.checked_add(stack))
            .ok_or(RuleError::InvalidHand("total stacks overflow"))?;

        let occupied: Vec<_> = clockwise(stacks.len(), button)
            .filter(|&seat| stacks[seat] > 0)
            .collect();
        let (small_blind_seat, big_blind_seat) = if occupied.len() == 2 {
            (button, occupied[0])
        } else {
            (occupied[0], occupied[1])
        };
        let mut hand = Self {
            players: stacks
                .iter()
                .map(|&stack| Player {
                    stack,
                    folded: false,
                    hole: None,
                    bet: 0,
                    committed: 0,
                    acted_at: None,
                })
                .collect(),
            button,
            small_blind_seat,
            big_blind_seat,
            small_blind,
            big_blind,
            street: Street::Preflop,
            board: Vec::with_capacity(5),
            deck,
            next_card: 0,
            actor: None,
            current_bet: big_blind,
            full_raise: big_blind,
            finished: false,
            showdown: false,
            payouts: vec![0; stacks.len()],
            pots: Vec::new(),
            returns: Vec::new(),
            rake_policy: rake,
            rake: 0,
            initial: stacks.to_vec(),
            log: Vec::new(),
            made: Vec::new(),
        };
        // The deal starts left of the button (the big blind heads-up).
        let count = occupied.len();
        for (i, &seat) in occupied.iter().enumerate() {
            hand.players[seat].hole = Some([hand.deck[i], hand.deck[i + count]]);
        }
        hand.next_card = count * 2;
        for (seat, blind, kind) in [
            (small_blind_seat, small_blind, LoggedKind::SmallBlind),
            (big_blind_seat, big_blind, LoggedKind::BigBlind),
        ] {
            let player = &mut hand.players[seat];
            player.commit(player.stack.min(blind));
            hand.log_action(seat, kind, 0, now, false);
        }
        hand.advance(big_blind_seat);
        Ok(hand)
    }

    /// Applies `action` for `seat`, which must be [`Hand::actor`]. A rejected
    /// action leaves the hand untouched.
    pub fn act(&mut self, seat: usize, action: Action) -> Result<(), RuleError> {
        self.act_at(seat, action, 0)
    }

    /// [`Hand::act`] stamping the action log with `now` (Unix ms).
    pub fn act_at(&mut self, seat: usize, action: Action, now: u64) -> Result<(), RuleError> {
        self.apply_action(seat, action, now, false)
    }

    fn apply_action(
        &mut self,
        seat: usize,
        action: Action,
        now: u64,
        timed_out: bool,
    ) -> Result<(), RuleError> {
        if self.finished {
            return Err(RuleError::HandFinished);
        }
        if self.actor != Some(seat) {
            return Err(RuleError::NotYourTurn);
        }

        let price = self.price();
        let player = &self.players[seat];
        let all_in_to = player.bet + player.stack;
        let owed = price.saturating_sub(player.bet);
        let bet_before = player.bet;
        let (target, kind) = match action {
            Action::Fold => {
                self.players[seat].folded = true;
                self.log_action(seat, LoggedKind::Fold, bet_before, now, timed_out);
                self.advance(seat);
                return Ok(());
            }
            Action::Check if owed == 0 => (player.bet, LoggedKind::Check),
            Action::Check => return Err(RuleError::CannotCheck),
            Action::Call if owed > 0 => (price.min(all_in_to), LoggedKind::Call),
            Action::Call => return Err(RuleError::NothingToCall),
            Action::Raise { to } if to <= price => return Err(RuleError::RaiseNotAboveBet),
            Action::Raise { to } if price == 0 => (to, LoggedKind::Bet),
            Action::Raise { to } => (to, LoggedKind::Raise),
            Action::AllIn => (all_in_to, LoggedKind::AllIn),
        };
        if target > all_in_to {
            return Err(RuleError::BetExceedsStack);
        }
        if target > price {
            if !self.may_raise(seat, price) {
                return Err(RuleError::BettingClosed);
            }
            let increment = target - price;
            if increment < self.full_raise && target != all_in_to {
                return Err(RuleError::RaiseBelowMinimum);
            }
            self.full_raise = self.full_raise.max(increment);
            self.current_bet = target;
        }
        let player = &mut self.players[seat];
        player.commit(target - player.bet);
        player.acted_at = Some(price.max(target));
        self.log_action(seat, kind, bet_before, now, timed_out);
        self.advance(seat);
        Ok(())
    }

    /// Appends the action just applied to `seat` to the log. `bet_before` is
    /// the seat's street wager before it (zero for a blind post).
    fn log_action(
        &mut self,
        seat: usize,
        kind: LoggedKind,
        bet_before: u64,
        at: u64,
        timed_out: bool,
    ) {
        let player = &self.players[seat];
        self.log.push(LoggedAction {
            street: self.street,
            seat,
            kind,
            amount: player.bet - bet_before,
            to: player.bet,
            pot: self.players.iter().map(|p| p.committed).sum(),
            at,
            timed_out,
        });
    }

    /// The timeout action: check when that is legal, otherwise fold, stamping
    /// the action log with `now` (Unix ms). Returns the acting seat and what
    /// was done, or `None` when nobody is to act.
    pub fn act_on_timeout_at(&mut self, now: u64) -> Option<(usize, Action)> {
        let seat = self.actor?;
        if self.apply_action(seat, Action::Check, now, true).is_ok() {
            return Some((seat, Action::Check));
        }
        self.apply_action(seat, Action::Fold, now, true)
            .expect("the actor may always fold");
        Some((seat, Action::Fold))
    }

    #[cfg(test)]
    fn record_for_test(&self) -> &[LoggedAction] {
        &self.log
    }

    /// The record of a finished hand for the hand history; `None` while the
    /// hand is live and for a hand saved before the action log existed.
    pub fn record(&self) -> Option<HandRecord> {
        if !self.finished || self.initial.len() != self.players.len() {
            return None;
        }
        let shown = |seat: usize| self.showdown && self.players[seat].live();
        Some(HandRecord {
            button: self.button,
            small_blind: self.small_blind,
            big_blind: self.big_blind,
            ante: 0,
            seats: self
                .players
                .iter()
                .enumerate()
                .filter_map(|(seat, player)| {
                    Some(RecordedSeat {
                        seat,
                        stack: self.initial[seat],
                        cards: player.hole?,
                        shown: shown(seat),
                        made: self.made_by(seat),
                    })
                })
                .collect(),
            actions: self.log.clone(),
            board: self.board.clone(),
            pots: self
                .pots
                .iter()
                .map(|pot| RecordedPot {
                    amount: pot.amount,
                    winners: pot
                        .winners
                        .iter()
                        .enumerate()
                        .map(|(i, &seat)| self.winner(pot, i, seat))
                        .collect(),
                })
                .collect(),
            returns: self.returns.clone(),
            rake: self.rake,
            showdown: self.showdown,
        })
    }

    /// How the hand ended, for pacing: `(went to a showdown, pots awarded)`.
    /// `(false, 0)` while it is live.
    pub fn outcome(&self) -> (bool, usize) {
        (self.showdown, self.pots.len())
    }

    /// Whether all pots have been awarded.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Current stack of `seat` (chips behind; after the hand, final chips).
    pub fn stack(&self, seat: usize) -> u64 {
        self.players.get(seat).map_or(0, |p| p.stack)
    }

    /// Every chip the hand was dealt with: stacks, the pot and the rake taken
    /// at settlement. Constant for the lifetime of the hand, which is the
    /// engine's conservation invariant.
    pub fn total_chips(&self) -> u64 {
        self.chips_held() + self.rake
    }

    /// Chips still owned by the table: stacks plus the pot. Equals
    /// [`Hand::total_chips`] until the house takes its rake.
    pub fn chips_held(&self) -> u64 {
        self.stack_iter().sum::<u64>() + self.pot()
    }

    /// Chips the house took at settlement; zero while the hand is live.
    pub fn rake(&self) -> u64 {
        self.rake
    }

    #[cfg(test)]
    pub fn stacks(&self) -> Vec<u64> {
        self.stack_iter().collect()
    }

    /// Stacks in seat order.
    pub fn stack_iter(&self) -> impl Iterator<Item = u64> + '_ {
        self.players.iter().map(|player| player.stack)
    }

    /// Seat that must act next.
    pub fn actor(&self) -> Option<usize> {
        self.actor
    }

    /// Chips wagered so far; zero once the pot has been awarded.
    pub fn pot(&self) -> u64 {
        if self.finished {
            0
        } else {
            self.players.iter().map(|player| player.committed).sum()
        }
    }

    /// Seat posting the big blind.
    pub fn big_blind_seat(&self) -> usize {
        self.big_blind_seat
    }

    /// Public state as seen from `viewer`'s seat (`None` for a spectator).
    pub fn view(&self, viewer: Option<usize>) -> HandView {
        HandView {
            button: self.button,
            small_blind_seat: self.small_blind_seat,
            big_blind_seat: self.big_blind_seat,
            small_blind: self.small_blind,
            big_blind: self.big_blind,
            street: self.street,
            actor: self.actor,
            board: self.board.clone(),
            players: self
                .players
                .iter()
                .enumerate()
                .map(|(seat, player)| PlayerView {
                    seat,
                    stack: player.stack,
                    occupied: player.hole.is_some(),
                    folded: player.folded,
                    all_in: !self.finished && player.live() && player.stack == 0,
                    street_bet: player.bet,
                    committed: player.committed,
                    hole_cards: if viewer == Some(seat) || (self.showdown && player.live()) {
                        player.hole
                    } else {
                        None
                    },
                    hand: self.made_by(seat).map(|m| m.category),
                    best: self.made_by(seat).map(|m| m.best),
                })
                .collect(),
            pot: self.pot(),
            current_bet: self.price(),
            legal: self.actor.map(|seat| self.legal(seat)),
            finished: self.finished,
            showdown: self.showdown,
            payouts: self.payouts.clone(),
            pots: self
                .pots
                .iter()
                .map(|pot| PotResult {
                    amount: pot.amount,
                    rake: pot.rake,
                    eligible: pot.eligible.clone(),
                    winners: pot
                        .winners
                        .iter()
                        .enumerate()
                        .map(|(i, &seat)| self.winner(pot, i, seat))
                        .collect(),
                })
                .collect(),
            returns: self.returns.clone(),
            rake: self.rake,
            actions: self.log.clone(),
        }
    }

    /// The best hand of `seat`, if it showed at the showdown.
    fn made_by(&self, seat: usize) -> Option<MadeHand> {
        self.made.get(seat).copied().flatten()
    }

    /// Winner number `index` of `pot`, `seat`, with what it won and showed.
    fn winner(&self, pot: &PotAward, index: usize, seat: usize) -> PotWinner {
        let made = self.made_by(seat);
        PotWinner {
            seat,
            amount: share(pot.amount, pot.winners.len(), index),
            hand: made.map(|m| m.category),
            best: made.map(|m| m.best),
        }
    }

    fn price(&self) -> u64 {
        if self.finished {
            0
        } else if self.bettors() >= 2 {
            self.current_bet
        } else {
            // A lone remaining stack only needs to cover actual live bets,
            // not a nominal bring-in left by a short all-in big blind.
            self.players
                .iter()
                .filter(|player| player.live())
                .map(|player| player.bet)
                .max()
                .unwrap_or(0)
        }
    }

    fn bettors(&self) -> usize {
        self.players
            .iter()
            .filter(|player| player.can_bet())
            .count()
    }

    fn may_raise(&self, seat: usize, price: u64) -> bool {
        self.bettors() >= 2
            && match self.players[seat].acted_at {
                None => true,
                Some(previous) => price.saturating_sub(previous) >= self.full_raise,
            }
    }

    fn legal(&self, seat: usize) -> LegalActions {
        let price = self.price();
        let player = &self.players[seat];
        let all_in_to = player.bet + player.stack;
        let can_raise = self.may_raise(seat, price);
        let min_raise_to = if can_raise {
            price
                .checked_add(self.full_raise)
                .filter(|&min| min <= all_in_to)
        } else {
            None
        };
        let to_call = price.saturating_sub(player.bet).min(player.stack);
        LegalActions {
            can_fold: true,
            can_check: to_call == 0,
            can_call: to_call > 0,
            to_call,
            min_raise_to,
            max_raise_to: min_raise_to.map(|_| all_in_to),
            all_in_to: (all_in_to <= price || can_raise).then_some(all_in_to),
        }
    }

    fn advance(&mut self, after: usize) {
        self.actor = None;
        if self.players.iter().filter(|player| player.live()).count() == 1 {
            self.return_uncalled();
            self.settle(false);
            return;
        }

        let can_bet = self.bettors() >= 2;
        let price = self.price();
        self.actor = clockwise(self.players.len(), after).find(|&seat| {
            let player = &self.players[seat];
            player.can_bet() && (player.bet < price || (can_bet && player.acted_at.is_none()))
        });
        if self.actor.is_some() {
            return;
        }

        self.return_uncalled();
        if self.bettors() < 2 || self.street == Street::River {
            while self.street != Street::River {
                self.deal_next_street();
            }
            self.settle(true);
        } else {
            self.deal_next_street();
            self.current_bet = 0;
            for player in &mut self.players {
                player.bet = 0;
                player.acted_at = None;
            }
            self.full_raise = self.big_blind;
            self.actor = clockwise(self.players.len(), self.button)
                .find(|&seat| self.players[seat].can_bet());
        }
    }

    fn return_uncalled(&mut self) {
        let mut highest = 0;
        let mut second = 0;
        let mut leader = 0;
        for (seat, player) in self.players.iter().enumerate() {
            if player.bet > highest {
                second = highest;
                highest = player.bet;
                leader = seat;
            } else {
                second = second.max(player.bet);
            }
        }
        let amount = highest - second;
        if amount > 0 {
            let player = &mut self.players[leader];
            player.bet -= amount;
            player.committed -= amount;
            player.stack += amount;
            self.returns.push(UncalledReturn {
                street: self.street,
                seat: leader,
                amount,
            });
        }
    }

    fn deal_next_street(&mut self) {
        let cards = match self.street {
            Street::Preflop => {
                self.street = Street::Flop;
                3
            }
            Street::Flop => {
                self.street = Street::Turn;
                1
            }
            Street::Turn => {
                self.street = Street::River;
                1
            }
            Street::River => unreachable!("river is the final street"),
        };
        self.next_card += 1; // burn a card
        self.board
            .extend_from_slice(&self.deck[self.next_card..self.next_card + cards]);
        self.next_card += cards;
    }

    fn settle(&mut self, showdown: bool) {
        let mut ranks = vec![None; self.players.len()];
        self.made = vec![None; self.players.len()];
        for (seat, player) in self.players.iter().enumerate().filter(|(_, p)| p.live()) {
            ranks[seat] = Some(if showdown {
                let [a, b] = player.hole.expect("live player has a hand");
                let cards = [
                    a,
                    b,
                    self.board[0],
                    self.board[1],
                    self.board[2],
                    self.board[3],
                    self.board[4],
                ];
                let score = rank(cards);
                self.made[seat] = Some(MadeHand {
                    category: category(score),
                    best: best_five(cards),
                });
                score
            } else {
                0
            });
        }

        // Every layer includes the chips of folded players, but only live
        // hands that paid into that layer can win it.
        let mut levels: Vec<_> = self
            .players
            .iter()
            .map(|player| player.committed)
            .filter(|&amount| amount > 0)
            .collect();
        levels.sort_unstable();
        levels.dedup();
        let mut previous = 0;
        for level in levels {
            let amount = (level - previous)
                * self.players.iter().filter(|p| p.committed >= level).count() as u64;
            previous = level;
            let eligible: Vec<_> = clockwise(self.players.len(), self.button)
                .filter(|&seat| ranks[seat].is_some() && self.players[seat].committed >= level)
                .collect();
            // Only a change in eligibility creates a new pot. Merge adjacent
            // layers with the same eligibility before splitting odd chips.
            if let Some(pot) = self.pots.last_mut().filter(|pot| pot.eligible == eligible) {
                pot.amount += amount;
            } else {
                self.pots.push(PotAward {
                    amount,
                    rake: 0,
                    eligible,
                    winners: Vec::new(),
                });
            }
        }
        // The rake comes out of the pots in order, starting with the main pot,
        // before anything is awarded, so winners (and the odd-chip split) only
        // ever see the post-rake amounts.
        let total: u64 = self.pots.iter().map(|pot| pot.amount).sum();
        self.rake = self.rake_policy.compute(total, !self.board.is_empty());
        let mut owed = self.rake;
        for pot in &mut self.pots {
            let take = owed.min(pot.amount);
            pot.amount -= take;
            pot.rake = take;
            owed -= take;
        }
        for pot in &mut self.pots {
            let best = pot
                .eligible
                .iter()
                .filter_map(|&seat| ranks[seat])
                .max()
                .expect("funded pot has a live contender");
            pot.winners.extend(
                pot.eligible
                    .iter()
                    .copied()
                    .filter(|&seat| ranks[seat] == Some(best)),
            );
            for (i, &seat) in pot.winners.iter().enumerate() {
                self.payouts[seat] += share(pot.amount, pot.winners.len(), i);
            }
        }
        for (player, &payout) in self.players.iter_mut().zip(&self.payouts) {
            player.stack += payout;
            player.bet = 0;
        }
        self.finished = true;
        self.showdown = showdown;
    }
}

// The full deck belongs exclusively to snapshots, never to the hand view.
mod snapshot_deck {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    pub fn serialize<S: Serializer>(deck: &[u8; 52], serializer: S) -> Result<S::Ok, S::Error> {
        deck.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 52], D::Error> {
        Vec::<u8>::deserialize(deserializer)?
            .try_into()
            .map_err(|_| D::Error::custom("snapshot deck must contain 52 cards"))
    }
}

fn clockwise(seats: usize, after: usize) -> impl Iterator<Item = usize> {
    (1..=seats).map(move |offset| (after + offset) % seats)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_wire_format_is_strict() {
        let ok = |json: &str| serde_json::from_str::<Action>(json).ok();
        assert_eq!(ok(r#"{"type":"fold"}"#), Some(Action::Fold));
        assert_eq!(ok(r#"{"type":"check"}"#), Some(Action::Check));
        assert_eq!(ok(r#"{"type":"call"}"#), Some(Action::Call));
        assert_eq!(ok(r#"{"type":"all_in"}"#), Some(Action::AllIn));
        assert_eq!(
            ok(r#"{"to":40,"type":"raise"}"#),
            Some(Action::Raise { to: 40 })
        );
        for bad in [
            r#"{"type":"fold","x":1}"#,
            r#"{"type":"all_in","extra":null}"#,
            r#"{"type":"call","to":5}"#,
            r#"{"type":"raise"}"#,
            r#"{"type":"raise","to":-1}"#,
            r#"{"type":"raise","to":"5"}"#,
            r#"{"type":"raise","to":5,"x":1}"#,
            r#"{"type":"bet","to":5}"#,
            r#"{"to":5}"#,
            r#""fold""#,
        ] {
            assert!(ok(bad).is_none(), "{bad} must be rejected");
        }
        // The serialized form round-trips.
        for action in [Action::Fold, Action::AllIn, Action::Raise { to: 7 }] {
            let json = serde_json::to_string(&action).unwrap();
            assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), action);
        }
    }

    fn hand(stacks: &[u64], button: usize) -> Hand {
        with_deck_prefix(stacks, button, &[])
    }

    fn with_deck_prefix(stacks: &[u64], button: usize, prefix: &[u8]) -> Hand {
        let deck: Vec<_> = prefix
            .iter()
            .copied()
            .chain((0..52).filter(|card| !prefix.contains(card)))
            .collect();
        Hand::deal(stacks, button, 5, 10, deck.try_into().unwrap()).unwrap()
    }

    fn play(hand: &mut Hand, actions: &[(usize, Action)]) {
        for (seat, action) in actions {
            assert_eq!(hand.actor(), Some(*seat));
            hand.act(*seat, action.clone()).unwrap();
        }
    }

    #[test]
    fn heads_up_positions_and_deal_skip_empty_seats() {
        let mut h = hand(&[100, 0, 100, 0], 2);
        let view = h.view(Some(2));
        assert_eq!((view.small_blind_seat, view.big_blind_seat), (2, 0));
        assert_eq!(view.players[2].hole_cards, Some([1, 3]));
        assert_eq!(h.view(Some(0)).players[0].hole_cards, Some([0, 2]));
        assert_eq!(view.players[0].hole_cards, None);
        assert!(!view.players[1].occupied);
        assert!(h.act(0, Action::Check).is_err());
        play(&mut h, &[(2, Action::Call)]);
        assert_eq!(h.view(None).street, Street::Preflop);
        assert_eq!(h.view(None).legal.unwrap().min_raise_to, Some(20));
        play(&mut h, &[(0, Action::Check)]);
        assert_eq!(h.actor(), Some(0));
        assert_eq!(h.view(None).board, [5, 6, 7]);
        for _ in 0..3 {
            play(&mut h, &[(0, Action::Check), (2, Action::Check)]);
        }
        let view = h.view(None);
        assert!(view.finished && view.showdown);
        assert_eq!(view.board, [5, 6, 7, 9, 11]);
    }

    #[test]
    fn short_big_blind_uses_nominal_price_only_with_multiple_bettors() {
        let mut h = hand(&[100, 100, 7], 0);
        let view = h.view(None);
        assert_eq!(view.pot, 12);
        assert_eq!(view.current_bet, 10);
        assert_eq!(view.legal.unwrap().min_raise_to, Some(20));
        play(&mut h, &[(0, Action::Call), (1, Action::Call)]);
        assert_eq!(h.view(None).pot, 27);
        assert_eq!(h.actor(), Some(1));
        assert_eq!(h.view(None).street, Street::Flop);

        let mut h = hand(&[100, 7], 0);
        let legal = h.view(None).legal.unwrap();
        assert_eq!(legal.to_call, 2);
        assert_eq!(legal.all_in_to, None);
        assert!(h.act(0, Action::AllIn).is_err());
        play(&mut h, &[(0, Action::Call)]);
        assert!(h.is_finished());
        assert_eq!(h.view(None).payouts.iter().sum::<u64>(), 14);

        let h = hand(&[100, 5], 0);
        assert!(h.is_finished());
        assert_eq!(h.actor(), None);
        assert_eq!(h.view(None).board.len(), 5);
    }

    #[test]
    fn both_short_blinds_remain_live_when_the_bring_in_drops_after_a_fold() {
        let mut h = with_deck_prefix(
            &[100, 3, 7, 100],
            0,
            // The short small blind has aces, the short big blind kings,
            // and the button tens. The board does not improve those pairs.
            &[12, 11, 6, 8, 25, 24, 19, 21, 0, 1, 17, 33, 2, 44, 3, 48],
        );
        let view = h.view(None);
        assert_eq!(view.current_bet, 10);
        assert_eq!(view.pot, 10);
        assert!(view.players[1].all_in && view.players[2].all_in);
        play(&mut h, &[(3, Action::Fold)]);
        let view = h.view(None);
        assert_eq!(view.current_bet, 7);
        let legal = view.legal.unwrap();
        assert_eq!(legal.to_call, 7);
        assert!(legal.min_raise_to.is_none() && legal.all_in_to.is_none());

        let mut folded = h.clone();
        play(&mut folded, &[(0, Action::Fold)]);
        let view = folded.view(None);
        assert!(view.finished && view.showdown);
        assert_eq!(view.payouts, [0, 6, 0, 0]);
        assert_eq!(view.returns.len(), 1);
        let returned = &view.returns[0];
        assert_eq!(
            (returned.street, returned.seat, returned.amount),
            (Street::Preflop, 2, 4)
        );
        assert_eq!(folded.stacks(), [100, 6, 4, 100]);

        play(&mut h, &[(0, Action::Call)]);
        let view = h.view(None);
        assert!(view.finished && view.showdown);
        assert!(view.returns.is_empty());
        assert_eq!(view.pots.len(), 2);
        assert_eq!(
            (view.pots[0].amount, view.pots[0].eligible.as_slice()),
            (9, &[1, 2, 0][..])
        );
        assert_eq!(
            (view.pots[1].amount, view.pots[1].eligible.as_slice()),
            (8, &[2, 0][..])
        );
        assert_eq!(view.payouts, [0, 9, 8, 0]);
        assert_eq!(h.stacks(), [93, 9, 8, 100]);
    }

    #[test]
    fn cumulative_short_raises_reopen_only_for_players_facing_a_full_increment() {
        let mut h = hand(&[190, 1000, 1000, 1000, 145, 1000], 0);
        play(
            &mut h,
            &[
                (3, Action::Raise { to: 100 }),
                (4, Action::AllIn),
                (5, Action::Call),
                (0, Action::AllIn),
                (1, Action::Fold),
                (2, Action::Fold),
            ],
        );
        assert_eq!(h.actor(), Some(3));
        assert_eq!(h.view(None).legal.unwrap().min_raise_to, Some(280));
        assert!(h.act(3, Action::Raise { to: 279 }).is_err());
        let mut raised = h.clone();
        play(&mut raised, &[(3, Action::Raise { to: 280 })]);
        assert_eq!(raised.view(None).legal.unwrap().min_raise_to, Some(370));

        play(&mut h, &[(3, Action::Call)]);
        assert_eq!(h.actor(), Some(5));
        let legal = h.view(None).legal.unwrap();
        assert_eq!(legal.to_call, 45);
        assert_eq!(legal.min_raise_to, None);
        assert_eq!(legal.all_in_to, None);
        assert!(h.act(5, Action::AllIn).is_err());
        play(&mut h, &[(5, Action::Call)]);
        assert_eq!(h.view(None).street, Street::Flop);
    }

    #[test]
    fn short_opening_all_in_preserves_full_bet_size_and_does_not_reopen_check() {
        let mut h = hand(&[100, 100, 13, 100], 0);
        play(
            &mut h,
            &[
                (3, Action::Call),
                (0, Action::Call),
                (1, Action::Call),
                (2, Action::Check),
                (1, Action::Check),
                (2, Action::Raise { to: 3 }),
            ],
        );
        assert_eq!(h.view(None).legal.unwrap().min_raise_to, Some(13));
        play(&mut h, &[(3, Action::Call), (0, Action::Call)]);
        assert_eq!(h.actor(), Some(1));
        assert_eq!(h.view(None).legal.unwrap().min_raise_to, None);
        assert!(h.act(1, Action::Raise { to: 13 }).is_err());
        play(&mut h, &[(1, Action::Call)]);
        assert_eq!(h.view(None).street, Street::Turn);
    }

    #[test]
    fn folds_return_uncalled_blind_and_do_not_reveal_the_winner() {
        let mut h = hand(&[100; 3], 0);
        play(&mut h, &[(0, Action::Fold), (1, Action::Fold)]);
        let view = h.view(None);
        assert!(view.finished && !view.showdown);
        assert!(view.board.is_empty());
        assert_eq!(view.payouts, [0, 0, 10]);
        assert_eq!(view.returns.len(), 1);
        assert_eq!((view.returns[0].seat, view.returns[0].amount), (2, 5));
        assert_eq!(h.stacks(), [100, 95, 105]);
        assert!(view.players.iter().all(|p| p.hole_cards.is_none()));
        assert!(h.view(Some(2)).players[2].hole_cards.is_some());
        assert!(h.act(2, Action::Check).is_err());
    }

    #[test]
    fn all_ins_return_the_excess_and_run_out_main_and_side_pots() {
        let mut h = hand(&[300, 100, 50], 0);
        play(
            &mut h,
            &[(0, Action::AllIn), (1, Action::AllIn), (2, Action::Call)],
        );
        let view = h.view(None);
        assert!(view.finished && view.showdown);
        assert_eq!(view.board.len(), 5);
        assert_eq!(view.returns.len(), 1);
        assert_eq!((view.returns[0].seat, view.returns[0].amount), (0, 200));
        assert_eq!(view.pots.len(), 2);
        assert_eq!(view.pots[0].amount, 150);
        assert_eq!(view.pots[1].amount, 100);
        assert_eq!(view.pots[1].eligible, [1, 0]);
        assert_eq!(view.payouts.iter().sum::<u64>(), 250);
        assert_eq!(h.stacks().iter().sum::<u64>(), 450);
    }

    #[test]
    fn folded_chips_fund_side_pot_and_odd_chip_goes_left_of_button() {
        let mut h = with_deck_prefix(
            &[50, 200, 200, 200],
            1,
            // AA for the short stack, KQ for two seats, and a dry board.
            &[24, 28, 51, 37, 23, 29, 25, 36, 1, 0, 44, 33, 2, 9, 3, 14],
        );
        play(
            &mut h,
            &[
                (0, Action::Call),
                (1, Action::Call),
                (2, Action::Call),
                (3, Action::Check),
                (2, Action::Raise { to: 91 }),
                (3, Action::Call),
                (0, Action::Call),
                (1, Action::Call),
                (2, Action::Check),
                (3, Action::Fold),
                (1, Action::Check),
                (2, Action::Check),
                (1, Action::Check),
            ],
        );
        let view = h.view(None);
        assert!(view.finished && view.showdown);
        assert_eq!(view.pots.len(), 2);
        assert_eq!(winner_seats(&view.pots[1]), [2, 1]);
        assert_eq!(view.payouts, [200, 76, 77, 0]);
        assert_eq!(h.stacks(), [200, 175, 176, 99]);
        assert!(view.players[..3].iter().all(|p| p.hole_cards.is_some()));
        assert_eq!(view.players[3].hole_cards, None);
        assert!(h.view(Some(3)).players[3].hole_cards.is_some());

        // Every seat that showed carries its category and its five cards, which
        // are cards of its hole and the board; the folded seat carries none.
        for seat in 0..3 {
            let player = &view.players[seat];
            let (made, best) = (player.hand.expect("shown"), player.best.expect("shown"));
            let [a, b] = player.hole_cards.expect("tabled");
            let pool: Vec<u8> = [a, b].into_iter().chain(view.board.clone()).collect();
            assert!(best.iter().all(|c| pool.contains(c)), "seat {seat}");
            assert_eq!(
                h.made_by(seat).map(|m| (m.category, m.best)),
                Some((made, best))
            );
        }
        assert_eq!((view.players[3].hand, view.players[3].best), (None, None));
        // Winners name what they won with, and the pots add up to the payouts.
        for pot in &view.pots {
            assert_eq!(
                pot.winners.iter().map(|w| w.amount).sum::<u64>(),
                pot.amount
            );
            for w in &pot.winners {
                let player = &view.players[w.seat];
                assert_eq!((w.hand, w.best), (player.hand, player.best));
            }
        }
    }

    #[test]
    fn a_hand_won_without_showdown_shows_no_hands() {
        let mut h = hand(&[100, 100, 100], 0);
        play(&mut h, &[(0, Action::Fold), (1, Action::Fold)]);
        let view = h.view(None);
        assert!(view.finished && !view.showdown);
        assert!(
            view.players
                .iter()
                .all(|p| p.hand.is_none() && p.best.is_none())
        );
        assert!(
            view.pots
                .iter()
                .flat_map(|p| &p.winners)
                .all(|w| w.hand.is_none() && w.best.is_none())
        );
        assert_eq!(h.outcome(), (false, view.pots.len()));
    }

    #[test]
    fn folded_only_contribution_thresholds_do_not_create_extra_odd_chips() {
        let mut h = hand(&[100; 5], 0);
        h.board = vec![8, 9, 10, 11, 12]; // A royal flush plays for both contenders.
        for (seat, amount) in [100, 100, 3, 6, 9].into_iter().enumerate() {
            let player = &mut h.players[seat];
            player.hole = Some([13 + seat as u8, 26 + seat as u8]);
            player.stack = 100 - amount;
            player.committed = amount;
            player.folded = seat >= 2;
        }
        h.settle(true);
        let view = h.view(None);
        assert_eq!(view.pots.len(), 1);
        assert_eq!(view.payouts, [109, 109, 0, 0, 0]);
    }

    #[test]
    fn seeded_hands_conserve_chips_and_settle_each_pot() {
        let mut seed = 0x41d6_7ae3_u32;
        let mut sample = |bound: u64| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            u64::from(seed >> 8) % bound
        };
        for case in 0..1_000 {
            let seats = 2 + sample(8) as usize;
            let mut stacks: Vec<_> = (0..seats)
                .map(|_| if sample(5) == 0 { 0 } else { 1 + sample(99) })
                .collect();
            let button = sample(seats as u64) as usize;
            stacks[button] = 1 + sample(99);
            if stacks.iter().filter(|&&stack| stack > 0).count() == 1 {
                stacks[(button + 1) % seats] = 1 + sample(99);
            }
            // Alternate deep tables with ones where even the blinds may be all-in.
            let bb = 1 + sample(if case % 2 == 0 { 12 } else { 200 });
            let sb = 1 + sample(bb);
            let context = format!("case={case} stacks={stacks:?} button={button} blinds={sb}/{bb}");
            let total = stacks.iter().sum::<u64>();
            let mut deck = std::array::from_fn(|card| card as u8);
            for i in (1..deck.len()).rev() {
                deck.swap(i, sample(i as u64 + 1) as usize);
            }
            let mut h = Hand::deal(&stacks, button, sb, bb, deck).unwrap();

            for step in 0..256 {
                let view = h.view(None);
                assert_eq!(h.stack_iter().sum::<u64>() + view.pot, total, "{context}");
                for p in &view.players {
                    assert!(p.street_bet <= p.committed, "{context}");
                    assert_eq!(
                        p.stack + p.committed,
                        stacks[p.seat] + view.payouts[p.seat],
                        "{context}"
                    );
                }
                if view.finished {
                    assert!(view.actor.is_none() && view.legal.is_none(), "{context}");
                    assert_settlement(&view, &context);
                    break;
                }
                assert!(step < 255, "hand did not terminate: {context}");
                let seat = view.actor.unwrap_or_else(|| panic!("no actor: {context}"));
                let player = &view.players[seat];
                assert!(
                    player.occupied && !player.folded && player.stack > 0,
                    "{context}"
                );
                let legal = view.legal.unwrap();
                let action = match (sample(10), legal.min_raise_to, legal.max_raise_to) {
                    (0, _, _) if legal.can_fold => Action::Fold,
                    (1, _, _) if legal.all_in_to.is_some() => Action::AllIn,
                    (2, Some(to), _) | (3, _, Some(to)) => Action::Raise { to },
                    _ if legal.can_check => Action::Check,
                    _ => {
                        assert!(legal.can_call, "{context}");
                        Action::Call
                    }
                };
                h.act(seat, action.clone()).unwrap_or_else(|err| {
                    panic!("legal {action:?} for seat {seat} rejected: {err}; {context}")
                });
            }
        }
    }

    fn winner_seats(pot: &PotResult) -> Vec<usize> {
        pot.winners.iter().map(|w| w.seat).collect()
    }

    fn assert_settlement(view: &HandView, context: &str) {
        // Count each chip depth independently, including dead money, then
        // combine depths whose contenders are identical.
        let max = view.players.iter().map(|p| p.committed).max().unwrap();
        let mut expected: Vec<(u64, Vec<usize>)> = Vec::new();
        let seats = view.players.len();
        for depth in 1..=max {
            let paid: Vec<_> = view
                .players
                .iter()
                .filter(|p| p.committed >= depth)
                .collect();
            let mut contenders: Vec<_> =
                paid.iter().filter(|p| !p.folded).map(|p| p.seat).collect();
            assert!(
                !contenders.is_empty(),
                "orphaned chips at depth {depth}: {context}"
            );
            contenders.sort_unstable_by_key(|&seat| (seat + seats - view.button - 1) % seats);
            if let Some((amount, _)) = expected
                .last_mut()
                .filter(|(_, seats)| *seats == contenders)
            {
                *amount += paid.len() as u64;
            } else {
                expected.push((paid.len() as u64, contenders));
            }
        }
        assert_eq!(view.pots.len(), expected.len(), "{context}");
        let mut payouts = vec![0; seats];
        for (pot, (amount, contenders)) in view.pots.iter().zip(expected) {
            assert_eq!(pot.amount, amount, "{context}");
            assert_eq!(pot.eligible, contenders, "{context}");
            assert!(!pot.winners.is_empty(), "{context}");
            let seats_won = winner_seats(pot);
            let mut winners = seats_won.iter();
            let mut next = winners.next();
            for seat in &contenders {
                if next == Some(seat) {
                    next = winners.next();
                }
            }
            assert!(
                next.is_none(),
                "winners not in eligible-seat order: {context}"
            );
            for (i, winner) in pot.winners.iter().enumerate() {
                assert_eq!(
                    winner.amount,
                    amount / pot.winners.len() as u64
                        + u64::from((i as u64) < amount % pot.winners.len() as u64),
                    "{context}"
                );
                payouts[winner.seat] += winner.amount;
            }
        }
        assert_eq!(view.payouts, payouts, "{context}");
    }

    #[test]
    fn validates_table_and_handles_large_blinds_without_overflow() {
        assert!(Hand::new(&[10], 0, 1, 2).is_err());
        assert!(Hand::new(&[10; 10], 0, 1, 2).is_err());
        assert!(Hand::new(&[0, 10, 10], 0, 1, 2).is_err());
        assert!(Hand::new(&[10, 10], 0, 2, 1).is_err());
        assert!(Hand::new(&[u64::MAX, 1], 0, 1, 2).is_err());
        let mut h = Hand::deal(
            &[1, 2, 10],
            0,
            1,
            u64::MAX,
            std::array::from_fn(|i| i as u8),
        )
        .unwrap();
        let view = h.view(None);
        assert_eq!(view.current_bet, u64::MAX);
        assert_eq!(view.legal.unwrap().min_raise_to, None);
        play(&mut h, &[(0, Action::Call), (1, Action::Call)]);
        assert_eq!(h.stacks().iter().sum::<u64>(), 13);
    }

    // ---- rake -----------------------------------------------------------

    fn rake(bps: u16, cap: u64, no_flop_no_drop: bool) -> Rake {
        Rake {
            bps,
            cap,
            no_flop_no_drop,
        }
    }

    /// A hand dealt with `rake` and the given deck prefix.
    fn raked(stacks: &[u64], button: usize, rake: Rake, prefix: &[u8]) -> Hand {
        let deck: Vec<_> = prefix
            .iter()
            .copied()
            .chain((0..52).filter(|card| !prefix.contains(card)))
            .collect();
        Hand::deal_raked(stacks, button, 5, 10, rake, deck.try_into().unwrap(), 0).unwrap()
    }

    #[test]
    fn rake_math_floors_caps_and_skips_the_preflop() {
        let policy = rake(500, 0, true);
        assert_eq!(policy.compute(200, true), 10);
        assert_eq!(policy.compute(39, true), 1, "floor(39 * 5%)");
        assert_eq!(policy.compute(19, true), 0, "floor(19 * 5%)");
        assert_eq!(policy.compute(0, true), 0);
        assert_eq!(policy.compute(200, false), 0, "no flop, no drop");
        assert_eq!(rake(500, 0, false).compute(200, false), 10);
        // The cap limits the rake; zero means uncapped.
        assert_eq!(rake(500, 6, true).compute(200, true), 6);
        assert_eq!(rake(500, 10, true).compute(200, true), 10);
        assert_eq!(rake(500, 11, true).compute(200, true), 10);
        // No overflow with the largest pot, and 100% takes everything.
        assert_eq!(rake(10_000, 0, false).compute(u64::MAX, true), u64::MAX);
        assert_eq!(
            rake(9_999, 0, false).compute(u64::MAX, true),
            (u128::from(u64::MAX) * 9_999 / 10_000) as u64
        );
        assert_eq!(Rake::NONE.compute(1_000, true), 0);
        assert!(rake(10_001, 0, false).validate().is_err());
        assert!(rake(10_000, u64::MAX, false).validate().is_err());
        assert!(rake(0, 0, false).validate().is_ok());
        assert!(Hand::with_rake(&[100, 100], 0, 5, 10, rake(10_001, 0, true)).is_err());
    }

    #[test]
    fn nothing_is_raked_when_the_hand_ends_before_the_flop() {
        let mut h = raked(&[100, 100], 0, rake(500, 0, true), &[]);
        play(&mut h, &[(0, Action::Fold)]);
        let view = h.view(None);
        assert!(view.finished && !view.showdown);
        assert_eq!((view.rake, h.rake()), (0, 0));
        assert_eq!(h.stacks(), [95, 105]);
        assert_eq!(h.total_chips(), 200);

        // The same fold is raked when the policy has no_flop_no_drop off.
        let mut h = raked(&[100, 100], 0, rake(500, 0, false), &[]);
        play(&mut h, &[(0, Action::Fold)]);
        assert_eq!(h.rake(), 0, "floor(15 * 5%) = 0 on a 15 chip pot");
        let mut h = raked(&[1000, 1000], 0, rake(500, 0, false), &[]);
        play(&mut h, &[(0, Action::Raise { to: 300 }), (1, Action::Fold)]);
        assert_eq!(h.rake(), 1, "floor(20 * 5%): the uncalled 290 is not raked");
        assert_eq!(h.stacks().iter().sum::<u64>() + h.rake(), 2000);
    }

    #[test]
    fn a_hand_that_reaches_the_flop_is_raked_even_if_it_ends_there() {
        let mut h = raked(&[1000, 1000], 0, rake(500, 0, true), &[]);
        play(&mut h, &[(0, Action::Raise { to: 100 }), (1, Action::Call)]);
        assert_eq!(h.view(None).street, Street::Flop);
        play(&mut h, &[(1, Action::Raise { to: 100 }), (0, Action::Fold)]);
        let view = h.view(None);
        assert!(view.finished && !view.showdown && view.board.len() == 3);
        // 100 + 100 went in preflop; the flop bet was never called.
        assert_eq!(view.rake, 10);
        assert_eq!(view.pots[0].rake, 10);
        assert_eq!(view.pots[0].amount, 190);
        assert_eq!(view.payouts, [0, 190]);
        assert_eq!(h.total_chips(), 2000);
        assert_eq!(h.stacks().iter().sum::<u64>() + h.rake(), 2000);
    }

    #[test]
    fn all_in_before_the_flop_is_raked_after_the_runout() {
        let mut h = raked(&[100, 100], 0, rake(500, 0, true), &[]);
        play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
        let view = h.view(None);
        assert!(view.showdown && view.board.len() == 5);
        assert_eq!(view.rake, 10);
        assert_eq!(view.pots.iter().map(|p| p.amount).sum::<u64>(), 190);
        assert_eq!(h.stacks().iter().sum::<u64>(), 190);
        assert_eq!(h.total_chips(), 200);
    }

    #[test]
    fn the_cap_limits_the_rake() {
        let mut h = raked(&[100, 100], 0, rake(1000, 7, true), &[]);
        play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
        assert_eq!(h.rake(), 7, "10% of 200 is 20, capped at 7");
        assert_eq!(h.stacks().iter().sum::<u64>(), 193);
    }

    #[test]
    fn rake_comes_out_of_the_main_pot_first() {
        // Three all-ins: main pot 3 x 50 = 150, side pot 2 x 50 = 100.
        let play_out = |policy: Rake| {
            let mut h = raked(&[50, 100, 100], 0, policy, &[]);
            let actor = h.actor().unwrap();
            h.act(actor, Action::AllIn).unwrap();
            while let Some(seat) = h.actor() {
                h.act(seat, Action::AllIn).unwrap_or_else(|_| {
                    h.act(seat, Action::Call).unwrap();
                });
            }
            h.view(None)
        };
        let view = play_out(Rake::NONE);
        assert_eq!(
            view.pots.iter().map(|p| p.amount).collect::<Vec<_>>(),
            [150, 100]
        );
        let view = play_out(rake(500, 0, true));
        assert_eq!(view.rake, 12, "floor(250 * 5%)");
        assert_eq!(
            view.pots
                .iter()
                .map(|p| (p.amount, p.rake))
                .collect::<Vec<_>>(),
            [(138, 12), (100, 0)],
            "the main pot pays the rake while it can"
        );
        // A rake larger than the main pot spills into the next pot.
        let view = play_out(rake(10_000, 0, true));
        assert_eq!(view.rake, 250);
        assert_eq!(
            view.pots
                .iter()
                .map(|p| (p.amount, p.rake))
                .collect::<Vec<_>>(),
            [(0, 150), (0, 100)]
        );
        assert!(view.payouts.iter().all(|&p| p == 0));
        let view = play_out(rake(8_000, 0, true));
        assert_eq!(view.rake, 200);
        assert_eq!(
            view.pots
                .iter()
                .map(|p| (p.amount, p.rake))
                .collect::<Vec<_>>(),
            [(0, 150), (50, 50)]
        );
        assert_eq!(view.payouts.iter().sum::<u64>(), 50);
    }

    #[test]
    fn the_odd_chip_follows_the_post_rake_amount() {
        // Both players play the board (a spade royal flush), so every pot is split.
        let prefix = [13, 14, 26, 27, 0, 8, 9, 10, 1, 11, 2, 12];
        let tie = |policy: Rake| {
            let mut h = raked(&[100, 100], 0, policy, &prefix);
            play(&mut h, &[(0, Action::Call), (1, Action::Check)]);
            for _ in 0..3 {
                play(&mut h, &[(1, Action::Check), (0, Action::Check)]);
            }
            h.view(None)
        };
        let view = tie(Rake::NONE);
        assert_eq!(view.payouts, [10, 10], "20 chips split evenly");
        // 5% of 20 is 1: 19 chips remain and the extra chip goes to the first
        // winner left of the button (seat 1; the button is seat 0).
        let view = tie(rake(500, 0, true));
        assert_eq!((view.rake, view.pots[0].amount), (1, 19));
        assert_eq!(winner_seats(&view.pots[0]), [1, 0]);
        assert_eq!(view.payouts, [9, 10]);
    }

    #[test]
    fn rake_is_part_of_the_snapshot() {
        let mut h = raked(&[100, 100], 0, rake(500, 0, true), &[]);
        play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
        let json = serde_json::to_string(&h).unwrap();
        let back: Hand = serde_json::from_str(&json).unwrap();
        assert_eq!(back.rake(), 10);
        assert_eq!(back.total_chips(), 200);
    }

    #[test]
    fn random_raked_hands_conserve_chips() {
        let mut seed = 0x9e37_79b9_u32;
        let mut sample = |bound: u64| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            u64::from(seed >> 8) % bound
        };
        let mut raked_hands = 0;
        for case in 0..2_000 {
            let seats = 2 + sample(8) as usize;
            let mut stacks: Vec<_> = (0..seats)
                .map(|_| if sample(5) == 0 { 0 } else { 1 + sample(199) })
                .collect();
            let button = sample(seats as u64) as usize;
            stacks[button] = 1 + sample(199);
            if stacks.iter().filter(|&&stack| stack > 0).count() == 1 {
                stacks[(button + 1) % seats] = 1 + sample(199);
            }
            let bb = 1 + sample(10);
            let sb = 1 + sample(bb);
            let policy = Rake {
                bps: [0, 1, 250, 500, 1_000, 5_000, 10_000][sample(7) as usize],
                cap: [0, 1, 3, 20][sample(4) as usize],
                no_flop_no_drop: sample(2) == 0,
            };
            let context = format!("case={case} stacks={stacks:?} blinds={sb}/{bb} {policy:?}");
            let total = stacks.iter().sum::<u64>();
            let mut deck = std::array::from_fn(|card| card as u8);
            for i in (1..deck.len()).rev() {
                deck.swap(i, sample(i as u64 + 1) as usize);
            }
            let mut h = Hand::deal_raked(&stacks, button, sb, bb, policy, deck, 0).unwrap();
            for _ in 0..256 {
                // Stacks + pots + rake taken always equal the chips dealt in.
                assert_eq!(h.total_chips(), total, "{context}");
                assert_eq!(h.chips_held() + h.rake(), total, "{context}");
                let Some(seat) = h.actor() else { break };
                let legal = h.view(None).legal.unwrap();
                let action = match (sample(10), legal.min_raise_to, legal.max_raise_to) {
                    (0, _, _) if legal.can_fold => Action::Fold,
                    (1, _, _) if legal.all_in_to.is_some() => Action::AllIn,
                    (2, Some(to), _) | (3, _, Some(to)) => Action::Raise { to },
                    _ if legal.can_check => Action::Check,
                    _ => Action::Call,
                };
                h.act(seat, action).unwrap();
            }
            let view = h.view(None);
            assert!(view.finished, "{context}");
            assert_eq!(h.stack_iter().sum::<u64>() + h.rake(), total, "{context}");

            // The rake follows the policy applied to the settled pot.
            let settled: u64 = view.pots.iter().map(|p| p.amount + p.rake).sum();
            assert_eq!(
                view.rake,
                policy.compute(settled, !view.board.is_empty()),
                "{context}"
            );
            assert_eq!(
                view.rake,
                view.pots.iter().map(|p| p.rake).sum::<u64>(),
                "{context}"
            );
            raked_hands += u32::from(view.rake > 0);
            // Winners are paid exactly what is left after the rake.
            assert_eq!(
                view.payouts.iter().sum::<u64>(),
                settled - view.rake,
                "{context}"
            );
            // Main pot first: a pot only pays rake when every earlier pot is empty.
            let mut drained = true;
            for pot in &view.pots {
                assert!(drained || pot.rake == 0, "{context}");
                drained &= pot.amount == 0;
            }
            if policy.no_flop_no_drop && view.board.is_empty() {
                assert_eq!(view.rake, 0, "{context}");
            }
            if policy.cap > 0 {
                assert!(view.rake <= policy.cap, "{context}");
            }
        }
        assert!(raked_hands > 200, "the generator must exercise the rake");
    }

    #[test]
    fn the_action_log_replays_the_betting() {
        let mut h = hand(&[100, 100], 0);
        assert!(h.record().is_none(), "a live hand has no record");
        play(
            &mut h,
            &[
                (0, Action::Call),
                (1, Action::Check),
                (1, Action::Raise { to: 20 }),
                (0, Action::Fold),
            ],
        );
        let record = h.record().expect("finished hands are recorded");
        let log: Vec<_> = record
            .actions
            .iter()
            .map(|a| (a.street, a.seat, a.kind, a.amount, a.to, a.pot))
            .collect();
        use LoggedKind::*;
        use Street::*;
        assert_eq!(
            log,
            [
                (Preflop, 0, SmallBlind, 5, 5, 5),
                (Preflop, 1, BigBlind, 10, 10, 15),
                (Preflop, 0, Call, 5, 10, 20),
                (Preflop, 1, Check, 0, 10, 20),
                (Flop, 1, Bet, 20, 20, 40),
                (Flop, 0, Fold, 0, 0, 40),
            ]
        );
        assert_eq!(record.board.len(), 3);
        assert_eq!(
            (record.button, record.small_blind, record.big_blind),
            (0, 5, 10)
        );
        assert_eq!(record.returns.len(), 1, "the unmatched 20 went back");
        assert!(!record.showdown && record.seats.iter().all(|s| !s.shown));
        assert_eq!(
            record.seats.iter().map(|s| s.stack).collect::<Vec<_>>(),
            [100, 100]
        );
        // The winner of an uncontested pot shows no hand category.
        assert_eq!(
            record.pots,
            [RecordedPot {
                amount: 20,
                winners: vec![PotWinner {
                    seat: 1,
                    amount: 20,
                    hand: None,
                    best: None,
                }]
            }]
        );
    }

    #[test]
    fn timed_actions_are_stamped_and_raises_are_told_from_bets() {
        let deck: Vec<u8> = (0..52).collect();
        let mut h = Hand::deal_raked(
            &[100, 100, 100],
            0,
            5,
            10,
            Rake::NONE,
            deck.try_into().unwrap(),
            7,
        )
        .unwrap();
        assert_eq!(h.actor(), Some(0));
        h.act_at(0, Action::Raise { to: 30 }, 11).unwrap();
        h.act_at(1, Action::AllIn, 12).unwrap();
        assert_eq!(h.act_on_timeout_at(13), Some((2, Action::Fold)));
        let kinds: Vec<_> = h.record_for_test().iter().map(|a| (a.kind, a.at)).collect();
        use LoggedKind::*;
        assert_eq!(
            kinds,
            [
                (SmallBlind, 7),
                (BigBlind, 7),
                (Raise, 11),
                (AllIn, 12),
                (Fold, 13)
            ]
        );
        let log = h.record_for_test();
        assert!(log[..4].iter().all(|a| !a.timed_out));
        let manual = serde_json::to_value(&log[2]).unwrap();
        assert!(manual.get("timed_out").is_none());
        assert!(
            !serde_json::from_value::<LoggedAction>(manual)
                .unwrap()
                .timed_out
        );
        assert_eq!(serde_json::to_value(&log[4]).unwrap()["timed_out"], true);
    }

    #[test]
    fn a_free_timeout_is_logged_as_an_automatic_check() {
        let mut h = with_deck_prefix(&[100, 100], 0, &[]);
        h.act(0, Action::Call).unwrap();
        assert_eq!(h.act_on_timeout_at(20), Some((1, Action::Check)));
        let action = h.record_for_test().last().unwrap();
        assert_eq!(
            (action.kind, action.street),
            (LoggedKind::Check, Street::Preflop)
        );
        assert!(action.timed_out);
    }

    #[test]
    fn a_showdown_record_shows_cards_and_names_the_winning_hand() {
        // Seat 1 is dealt the royal flush in spades, seat 0 rags.
        let prefix = [51, 0, 50, 14, 20, 49, 48, 47, 21, 1, 22, 5];
        let mut h = with_deck_prefix(&[100, 100], 0, &prefix);
        play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
        let record = h.record().expect("recorded");
        assert!(record.showdown);
        assert_eq!(record.board, [49, 48, 47, 1, 5]);
        let seats: Vec<_> = record
            .seats
            .iter()
            .map(|s| (s.seat, s.cards, s.shown))
            .collect();
        assert_eq!(seats, [(0, [0, 14], true), (1, [51, 50], true)]);
        assert_eq!(record.pots.len(), 1);
        let winner = &record.pots[0].winners[0];
        assert_eq!((winner.seat, winner.amount), (1, 200));
        assert_eq!(winner.hand, Some(HandCategory::StraightFlush));
        // What is kept never contains the undealt cards.
        let json = serde_json::to_string(&record).unwrap();
        assert!(!json.contains("deck") && !json.contains("next_card"));
        assert_eq!(serde_json::from_str::<HandRecord>(&json).unwrap(), record);
    }

    #[test]
    fn a_hand_saved_before_the_log_existed_cannot_be_recorded() {
        let mut h = hand(&[100, 100], 0);
        play(&mut h, &[(0, Action::Fold)]);
        let mut json = serde_json::to_value(&h).unwrap();
        let fields = json.as_object_mut().unwrap();
        fields.remove("initial");
        fields.remove("log");
        let old: Hand = serde_json::from_value(json).unwrap();
        assert!(old.is_finished() && old.record().is_none());
    }

    #[test]
    fn odd_chips_go_to_the_first_winners() {
        assert_eq!(
            (0..3).map(|i| share(10, 3, i)).collect::<Vec<_>>(),
            [4, 3, 3]
        );
        assert_eq!((0..2).map(|i| share(9, 2, i)).sum::<u64>(), 9);
    }
}
