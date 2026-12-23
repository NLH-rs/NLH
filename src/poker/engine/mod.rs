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
    /// The forced big blind, or the same amount posted by a player who entered
    /// a game in progress.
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
        Self::with_rake_at(stacks, button, small_blind, big_blind, rake, &[], 0)
    }

    /// [`Hand::with_rake`] stamping the blind posts of the action log with
    /// `now` (Unix ms), as the tables do. The seats in `entering` post a live
    /// big blind out of turn, unless they pay a blind in this hand anyway.
    pub fn with_rake_at(
        stacks: &[u64],
        button: usize,
        small_blind: u64,
        big_blind: u64,
        rake: Rake,
        entering: &[usize],
        now: u64,
    ) -> Result<Self, RuleError> {
        Self::deal_raked(
            stacks,
            button,
            small_blind,
            big_blind,
            rake,
            rng::shuffled_deck(),
            entering,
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
        Self::deal_raked(
            stacks,
            button,
            small_blind,
            big_blind,
            Rake::NONE,
            deck,
            &[],
            0,
        )
    }

    /// Deals from an explicit deck.
    #[expect(clippy::too_many_arguments)]
    fn deal_raked(
        stacks: &[u64],
        button: usize,
        small_blind: u64,
        big_blind: u64,
        rake: Rake,
        deck: [u8; 52],
        entering: &[usize],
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
        let blinds = [
            (small_blind_seat, small_blind, LoggedKind::SmallBlind),
            (big_blind_seat, big_blind, LoggedKind::BigBlind),
        ];
        let entries = occupied
            .iter()
            .filter(|&seat| {
                entering.contains(seat) && ![small_blind_seat, big_blind_seat].contains(seat)
            })
            .map(|&seat| (seat, big_blind, LoggedKind::BigBlind));
        for (seat, blind, kind) in blinds.into_iter().chain(entries) {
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

    /// Seat posting the small blind.
    pub fn small_blind_seat(&self) -> usize {
        self.small_blind_seat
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
mod tests;
