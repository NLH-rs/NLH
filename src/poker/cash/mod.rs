//! A cash-game table: seats, buy-ins, rebuys, timeouts and automatic dealing.
//!
//! [`CashTable`] is a pure state machine. The runtime calls the mutating
//! methods under its lock, persists the serialized table plus ledger movements
//! in one transaction, and then publishes [`CashTable::view`]s.
//!
//! # Chips
//! Chips enter through [`CashTable::join`] and [`CashTable::rebuy`] (the caller
//! debits its ledger first) and leave only as [`CashOut`]s returned by the
//! operation that removed a seat. Between those events
//! [`CashTable::chips_in_play`] always equals buy-ins minus cash-outs minus the
//! rake taken ([`CashTable::rake_taken`]), which is the escrow invariant.
//!
//! # Lifecycle of a seat
//! * Joining or rebuying is allowed at any time; a player who joins during a
//!   hand is simply not dealt in until the next one.
//! * A player entering a game in progress owes one big blind. Unless the first
//!   hand puts them in the big blind they post it out of turn (it is live), so
//!   leaving before the blinds and sitting down again never plays for free.
//!   Players who start a game together owe nothing extra, and neither does
//!   anyone heads-up, where every hand costs both players a blind.
//! * Leaving outside a live hand removes the seat at once. Leaving while dealt
//!   into a live hand marks the seat `leaving`: it is folded the moment it is
//!   its turn (no waiting for a timeout) and removed, with its stack, when the
//!   hand ends. A request to finish the hand instead preserves normal play
//!   and cashes out before the next hand.
//! * A timeout checks when legal, otherwise folds, and counts as a missed turn.
//!   Any voluntary action resets the counter; reaching
//!   [`TableTiming::max_missed_turns`] marks the seat `leaving`.
//! * A seat that ends a hand with no chips is removed (reason
//!   [`DepartureReason::Busted`]); the player may simply join again.
//!
//! # Chip bookkeeping inside a hand
//! While a hand is live, the chips of dealt-in seats live inside the [`Hand`];
//! `Seat::stack` then only holds chips outside it: rebuys made during the hand
//! and the buy-ins of players who joined after the deal. Dealt-in chips are
//! merged back when the hand ends.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    CompletedHand, MAX_SEATS, TableTiming,
    engine::{Action, Hand, HandView, Rake},
    error::RuleError,
    rng,
};

/// Static table parameters. Chip amounts are `u64` and, together with the seat
/// count, must fit an `i64` ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CashConfig {
    /// Number of seats, `2..=9`.
    pub seats: usize,
    pub small_blind: u64,
    pub big_blind: u64,
    /// Smallest allowed buy-in, and smallest stack after a top-up.
    pub min_buy_in: u64,
    /// Largest allowed stack. `max_buy_in * seats` must not exceed `i64::MAX`
    /// so that the table's total chips always fit a signed 64-bit ledger.
    pub max_buy_in: u64,
    /// House rake taken from every hand (see [`Rake`]).
    pub rake: Rake,
}

impl CashConfig {
    /// Checks every field; the error text names the offending key.
    pub fn validate(&self) -> Result<(), RuleError> {
        if !(2..=MAX_SEATS).contains(&self.seats) {
            return Err(RuleError::InvalidConfig("seats must be between 2 and 9"));
        }
        if self.small_blind == 0 || self.small_blind >= self.big_blind {
            return Err(RuleError::InvalidConfig(
                "small_blind must be positive and below big_blind",
            ));
        }
        if self.min_buy_in < self.big_blind {
            return Err(RuleError::InvalidConfig(
                "min_buy_in must be at least big_blind",
            ));
        }
        if self.max_buy_in < self.min_buy_in {
            return Err(RuleError::InvalidConfig(
                "max_buy_in must be at least min_buy_in",
            ));
        }
        let fits = self
            .max_buy_in
            .checked_mul(self.seats as u64)
            .is_some_and(|total| i64::try_from(total).is_ok());
        if !fits {
            return Err(RuleError::InvalidConfig(
                "max_buy_in times seats must not exceed i64::MAX",
            ));
        }
        self.rake.validate()
    }
}

/// Why a seat was removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DepartureReason {
    /// The player asked to leave.
    Requested,
    /// The player timed out [`TableTiming::max_missed_turns`] times in a row.
    Inactive,
    /// The player lost their whole stack.
    Busted,
}

/// Chips released from a removed seat; the runtime credits them to the
/// player's balance in the same transaction that persists the table.
/// `chips` may be zero (a busted seat).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CashOut {
    pub player: Uuid,
    pub chips: u64,
    pub reason: DepartureReason,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Seat {
    player: Uuid,
    /// Chips not inside the live hand (everything, outside a hand).
    stack: u64,
    missed_turns: u32,
    leaving: Option<DepartureReason>,
    /// A requested departure that preserves normal play until settlement.
    #[serde(default)]
    finish_hand: bool,
    /// Has not paid a big blind since sitting down at a running game.
    #[serde(default)]
    owes_blind: bool,
}

impl Seat {
    fn folds_on_leave(&self) -> bool {
        self.leaving.is_some() && !self.finish_hand
    }
}

/// What [`CashTable::tick`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickOutcome {
    /// Whether the table state changed (so a new snapshot/view is due).
    pub changed: bool,
    /// A new hand was dealt.
    pub dealt: bool,
    /// Players whose turn timed out (check or fold was played for them).
    pub timed_out: Vec<Uuid>,
    /// Seats removed by this tick; credit these chips.
    pub cash_outs: Vec<CashOut>,
    /// Rake the house took from hands that ended during this tick.
    pub rake: u64,
}

/// One seat as shown to clients.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SeatView {
    pub player: Uuid,
    /// Chips behind (not counting chips already wagered in the live hand).
    pub stack: u64,
    pub missed_turns: u32,
    /// Will be removed when the hand ends.
    pub leaving: bool,
    /// Dealt into the live hand.
    pub in_hand: bool,
    /// The seat's latest accepted action came from an AI agent's key. The
    /// engine does not know; the games layer fills it in.
    #[serde(default)]
    pub agent: bool,
    /// The latest key's public benchmark alias, only with profile consent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_alias: Option<String>,
}

/// Everything a client may see of a table. Contains no revision (the runtime
/// owns that) and no deck; hole cards appear only for the viewer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CashView {
    pub config: CashConfig,
    /// One entry per seat.
    pub seats: Vec<Option<SeatView>>,
    /// Original seat owners during the result display. Current seats can
    /// already have been vacated and filled by someone else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dealt: Option<Vec<Option<Uuid>>>,
    /// The viewer's own seat, if seated.
    pub you: Option<usize>,
    /// Seat of the dealer button in the latest hand.
    pub button: Option<usize>,
    /// Hands dealt so far (the latest hand's number).
    pub hand_number: u64,
    /// Whether the latest hand is still being played.
    pub hand_live: bool,
    /// When the current actor's clock started (Unix ms); `None` between hands.
    pub turn_started_at: Option<u64>,
    /// When the previous hand ended (Unix ms).
    pub hand_ended_at: Option<u64>,
    /// The latest hand: live, or finished and still within its display window
    /// (the pause after it ended, see [`TableTiming::pause_after`], or until
    /// the next deal if that comes first). Seat numbers match `seats`; a
    /// viewer sees hole cards only if dealt into it.
    pub hand: Option<HandView>,
}

/// Lobby line for a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CashSummary {
    pub config: CashConfig,
    pub occupied: usize,
    pub free: usize,
    pub hand_live: bool,
}

/// A cash table. See the [module documentation](self).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CashTable {
    config: CashConfig,
    seats: Vec<Option<Seat>>,
    button: Option<usize>,
    last_big_blind: Option<Uuid>,
    /// Latest hand. It stays after it finishes so clients can see the result,
    /// but only for the pause after it (`hand_delay_ms` or
    /// `showdown_delay_ms`): [`CashTable::tick`] drops it then if no next hand
    /// was dealt, so an idle table never shows an old board.
    hand: Option<Hand>,
    /// `hand` is in progress (its chips are not yet back in the seats).
    hand_live: bool,
    /// Who sat where when the latest hand was dealt. Seats can change owner
    /// afterwards, so privacy decisions must use this, not `seats`.
    dealt: Vec<Option<Uuid>>,
    hand_number: u64,
    turn_started_at: u64,
    hand_ended_at: Option<u64>,
    /// Rake taken from every finished hand since the table opened. The
    /// runtime books the growth of this counter as house revenue in the
    /// transaction that persists the table.
    rake_taken: u64,
    /// Id of the latest dealt hand.
    #[serde(default)]
    hand_id: Option<Uuid>,
    /// When the latest hand was dealt (Unix ms).
    #[serde(default)]
    hand_started_at: u64,
    /// Id of the latest finished hand that was queued for the history.
    #[serde(default)]
    last_hand: Option<Uuid>,
    /// Finished hands the runtime has not collected yet; always empty in a
    /// snapshot because the runtime drains it before persisting.
    #[serde(skip)]
    completed: Vec<CompletedHand>,
}

impl CashTable {
    /// Creates an empty table after validating `config`.
    pub fn new(config: CashConfig) -> Result<Self, RuleError> {
        config.validate()?;
        Ok(Self {
            config,
            seats: vec![None; config.seats],
            button: None,
            last_big_blind: None,
            hand: None,
            hand_live: false,
            dealt: vec![None; config.seats],
            hand_number: 0,
            turn_started_at: 0,
            hand_ended_at: None,
            rake_taken: 0,
            hand_id: None,
            hand_started_at: 0,
            last_hand: None,
            completed: Vec::new(),
        })
    }

    /// The table's static parameters.
    pub fn config(&self) -> &CashConfig {
        &self.config
    }

    /// Seat index of `player`.
    pub fn seat_of(&self, player: Uuid) -> Option<usize> {
        self.seats
            .iter()
            .position(|seat| seat.as_ref().is_some_and(|s| s.player == player))
    }

    /// Whether `player` is seated.
    pub fn contains(&self, player: Uuid) -> bool {
        self.seat_of(player).is_some()
    }

    /// Players currently seated, in seat order.
    pub fn players(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.seats.iter().flatten().map(|seat| seat.player)
    }

    /// No one is seated.
    pub fn is_empty(&self) -> bool {
        self.seats.iter().all(Option::is_none)
    }

    /// Number of occupied seats.
    pub fn occupied(&self) -> usize {
        self.seats.iter().flatten().count()
    }

    /// Number of free seats.
    pub fn free_seats(&self) -> usize {
        self.config.seats - self.occupied()
    }

    /// Whether a hand is being played right now.
    pub fn hand_live(&self) -> bool {
        self.hand_live
    }

    pub(crate) fn live_players(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.dealt
            .iter()
            .flatten()
            .copied()
            .filter(|_| self.hand_live)
    }

    /// The player whose turn it is.
    pub fn actor(&self) -> Option<Uuid> {
        if !self.hand_live {
            return None;
        }
        let seat = self.hand.as_ref()?.actor()?;
        self.seats[seat].as_ref().map(|s| s.player)
    }

    /// The player to act with the mark of their turn, while a hand is live.
    pub fn turn_mark(&self) -> Option<(Uuid, super::TurnMark)> {
        let player = self.actor()?;
        Some((
            player,
            super::TurnMark {
                table: 0,
                hand: self.hand_number,
                since: self.turn_started_at,
            },
        ))
    }

    /// Total chips of `player` at the table, including chips in the live hand.
    pub fn stack_of(&self, player: Uuid) -> Option<u64> {
        self.seat_of(player).map(|idx| self.seat_total(idx))
    }

    /// Whether `player` is marked to leave after the current hand.
    pub fn is_leaving(&self, player: Uuid) -> bool {
        self.seat_of(player)
            .and_then(|idx| self.seats[idx].as_ref())
            .is_some_and(|seat| seat.leaving.is_some())
    }

    /// Every chip the table holds: seat stacks plus the live hand (stacks and
    /// pot). Equals chips bought in minus chips cashed out minus
    /// [`CashTable::rake_taken`]; the runtime keeps its escrow equal to this
    /// value.
    pub fn chips_in_play(&self) -> u64 {
        let seats: u64 = self.seats.iter().flatten().map(|seat| seat.stack).sum();
        let hand = match &self.hand {
            Some(hand) if self.hand_live => hand.chips_held(),
            _ => 0,
        };
        seats + hand
    }

    // A winner can grow past the normal maximum, then a departing player
    // can be replaced. The configuration's bound on initial buy-ins no
    // longer suffices. Include the pot and all chips behind in the live hand.
    fn check_inflow(&self, chips: u64) -> Result<(), RuleError> {
        if self
            .chips_in_play()
            .checked_add(chips)
            .is_none_or(|n| n > i64::MAX as u64)
        {
            return Err(RuleError::ChipOverflow);
        }
        Ok(())
    }

    /// Total rake the house took from finished hands since the table opened.
    pub fn rake_taken(&self) -> u64 {
        self.rake_taken
    }

    /// Id of the latest finished hand that went to the history.
    pub fn last_hand(&self) -> Option<Uuid> {
        self.last_hand
    }

    /// Removes and returns the hands that finished since the last call, oldest
    /// first. The runtime stores them with the table.
    pub fn take_completed(&mut self) -> Vec<CompletedHand> {
        std::mem::take(&mut self.completed)
    }

    /// Whether the table still shows a hand (live, or finished and waiting
    /// out its display window).
    pub fn shows_hand(&self) -> bool {
        self.hand.is_some()
    }

    /// Forgets a finished hand. Used when a table is restored from a snapshot:
    /// a table nobody has played at since the restart shows no hand.
    pub fn clear_finished_hand(&mut self) {
        if !self.hand_live {
            self.hand = None;
        }
    }

    /// Lobby summary.
    pub fn summary(&self) -> CashSummary {
        CashSummary {
            config: self.config,
            occupied: self.occupied(),
            free: self.free_seats(),
            hand_live: self.hand_live,
        }
    }

    /// Seats `player` with `buy_in` chips (debited by the caller) and returns
    /// the seat. Without `seat`, a uniformly random free seat is used. The
    /// buy-in must lie within the table's limits.
    pub fn join(
        &mut self,
        player: Uuid,
        buy_in: u64,
        seat: Option<usize>,
    ) -> Result<usize, RuleError> {
        self.join_within(
            player,
            buy_in,
            seat,
            self.config.min_buy_in..=self.config.max_buy_in,
        )
    }

    /// Like [`CashTable::join`], but the buy-in must lie within `allowed`
    /// instead of the table's limits. The caller owns the policy that widens
    /// or narrows the range for one player (the anti-ratholing rule); the
    /// table still refuses an empty buy-in.
    pub fn join_within(
        &mut self,
        player: Uuid,
        buy_in: u64,
        seat: Option<usize>,
        allowed: RangeInclusive<u64>,
    ) -> Result<usize, RuleError> {
        if self.contains(player) {
            return Err(RuleError::AlreadySeated);
        }
        if buy_in == 0 || !allowed.contains(&buy_in) {
            return Err(RuleError::BuyInOutOfRange);
        }
        let index = match seat {
            Some(index) if self.seats.get(index).is_some_and(Option::is_none) => index,
            Some(_) => return Err(RuleError::SeatUnavailable),
            None => {
                let free: Vec<_> = (0..self.seats.len())
                    .filter(|&i| self.seats[i].is_none())
                    .collect();
                if free.is_empty() {
                    return Err(RuleError::TableFull);
                }
                free[rng::below(free.len())]
            }
        };
        self.check_inflow(buy_in)?;
        self.seats[index] = Some(Seat {
            player,
            stack: buy_in,
            missed_turns: 0,
            leaving: None,
            finish_hand: false,
            owes_blind: true,
        });
        Ok(index)
    }

    /// Adds `amount` chips (debited by the caller) to `player`'s stack. The
    /// resulting total must lie within the buy-in limits. Allowed mid-hand;
    /// the chips become playable from the next hand.
    pub fn rebuy(&mut self, player: Uuid, amount: u64) -> Result<(), RuleError> {
        let index = self.seat_of(player).ok_or(RuleError::NotSeated)?;
        if self.seats[index]
            .as_ref()
            .is_some_and(|s| s.leaving.is_some())
        {
            return Err(RuleError::PlayerLeaving);
        }
        self.seat_total(index)
            .checked_add(amount)
            .filter(|total| (self.config.min_buy_in..=self.config.max_buy_in).contains(total))
            .filter(|_| amount > 0)
            .ok_or(RuleError::RebuyOutOfRange)?;
        self.check_inflow(amount)?;
        self.seats[index].as_mut().expect("seat exists").stack += amount;
        Ok(())
    }

    /// Leaves the table. Outside a live hand the seat is removed immediately.
    /// If dealt into the live hand the seat is marked leaving instead (and
    /// folded as soon as it is its turn, which may end the hand right now).
    ///
    /// Returns every seat released by this call; a deferred leave returns an
    /// empty list (or only other players' seats).
    pub fn leave(&mut self, player: Uuid, now: u64) -> Result<Vec<CashOut>, RuleError> {
        self.request_leave(player, now, false)
    }

    /// Cashes out after the current hand, without folding or skipping turns.
    /// A seat not dealt into a live hand cashes out immediately.
    pub fn leave_after_hand(&mut self, player: Uuid, now: u64) -> Result<Vec<CashOut>, RuleError> {
        self.request_leave(player, now, true)
    }

    fn request_leave(
        &mut self,
        player: Uuid,
        now: u64,
        finish_hand: bool,
    ) -> Result<Vec<CashOut>, RuleError> {
        let index = self.seat_of(player).ok_or(RuleError::NotSeated)?;
        let mut outs = Vec::new();
        if self.in_live_hand(index) {
            let seat = self.seats[index].as_mut().expect("seat exists");
            if seat.leaving.is_none() {
                seat.leaving = Some(DepartureReason::Requested);
                seat.finish_hand = finish_hand;
            } else if !finish_hand {
                seat.finish_hand = false;
            }
            self.advance(now, &mut outs);
        } else {
            let seat = self.seats[index].take().expect("seat exists");
            outs.push(CashOut {
                player,
                chips: seat.stack,
                reason: DepartureReason::Requested,
            });
        }
        Ok(outs)
    }

    /// Plays `action` for `player`. Returns seats released because the action
    /// ended the hand (leavers and busted players).
    pub fn act(
        &mut self,
        player: Uuid,
        action: Action,
        now: u64,
    ) -> Result<Vec<CashOut>, RuleError> {
        let index = self.seat_of(player).ok_or(RuleError::NotSeated)?;
        if !self.hand_live {
            return Err(RuleError::NoHand);
        }
        if !self.in_live_hand(index) {
            return Err(RuleError::NotYourTurn);
        }
        self.hand
            .as_mut()
            .expect("live hand exists")
            .act_at(index, action, now)?;
        self.seats[index]
            .as_mut()
            .expect("seat exists")
            .missed_turns = 0;
        self.turn_started_at = now;
        let mut outs = Vec::new();
        self.advance(now, &mut outs);
        Ok(outs)
    }

    /// Whether a hand can and should be dealt at `now`: none in progress, two
    /// funded players, and the pause after the last hand (see
    /// [`TableTiming::pause_after`]) elapsed.
    pub fn ready_to_deal(&self, now: u64, timing: &TableTiming) -> bool {
        !self.hand_live && self.funded() >= 2 && self.pause_over(now, timing)
    }

    /// The pause after the latest hand is over (also when there is none).
    fn pause_over(&self, now: u64, timing: &TableTiming) -> bool {
        self.hand_ended_at
            .is_none_or(|ended| now >= ended.saturating_add(self.pause(timing)))
    }

    /// How long the latest hand stays on show: by how it ended.
    fn pause(&self, timing: &TableTiming) -> u64 {
        let (showdown, pots) = self.hand.as_ref().map_or((false, 0), Hand::outcome);
        timing.pause_after(showdown, pots)
    }

    /// Deals a hand immediately (the delay is the caller's concern, see
    /// [`CashTable::ready_to_deal`]). Returns seats released if the hand ended
    /// at once (everyone all-in on the blinds).
    pub fn deal(&mut self, now: u64) -> Result<Vec<CashOut>, RuleError> {
        if self.hand_live {
            return Err(RuleError::HandInProgress);
        }
        let stacks: Vec<u64> = self
            .seats
            .iter()
            .map(|seat| {
                seat.as_ref()
                    .filter(|s| s.leaving.is_none())
                    .map_or(0, |s| s.stack)
            })
            .collect();
        let funded = stacks.iter().filter(|&&stack| stack > 0).count();
        if funded < 2 {
            return Err(RuleError::NotEnoughPlayers);
        }
        // Heads-up the previous big blind takes the button (small blind), so
        // nobody posts the big blind twice in a row; otherwise move the button
        // to the next funded seat.
        let previous_bb = self
            .last_big_blind
            .and_then(|player| self.seat_of(player))
            .filter(|&idx| funded == 2 && stacks[idx] > 0);
        let first = self.button.map_or(0, |button| (button + 1) % stacks.len());
        let button = previous_bb.unwrap_or_else(|| {
            (0..stacks.len())
                .map(|distance| (first + distance) % stacks.len())
                .find(|&idx| stacks[idx] > 0)
                .expect("at least two funded seats")
        });
        let entering = self.entering(&stacks);
        let hand = Hand::with_rake_at(
            &stacks,
            button,
            self.config.small_blind,
            self.config.big_blind,
            self.config.rake,
            entering.as_deref().unwrap_or_default(),
            now,
        )?;
        for (index, seat) in self.seats.iter_mut().enumerate() {
            self.dealt[index] = None;
            if let Some(seat) = seat.as_mut().filter(|_| stacks[index] > 0) {
                self.dealt[index] = Some(seat.player);
                seat.stack = 0; // the chips now live in the hand
                // Paying only the small blind first leaves the big one due.
                if entering.is_none() || index != hand.small_blind_seat() {
                    seat.owes_blind = false;
                }
            }
        }
        self.hand = Some(hand);
        self.hand_live = true;
        self.hand_id = Some(Uuid::new_v4());
        self.hand_started_at = now;
        self.hand_number += 1;
        self.button = Some(button);
        self.turn_started_at = now;
        let mut outs = Vec::new();
        self.advance(now, &mut outs);
        Ok(outs)
    }

    /// The funded seats that still owe their entry blind, or `None` when this
    /// deal starts a new game: everybody just sat down.
    fn entering(&self, stacks: &[u64]) -> Option<Vec<usize>> {
        let owing = |index: &usize| {
            self.seats[*index]
                .as_ref()
                .is_some_and(|seat| seat.owes_blind)
        };
        let funded: Vec<usize> = (0..stacks.len()).filter(|&i| stacks[i] > 0).collect();
        if funded.iter().all(owing) {
            return None;
        }
        Some(if funded.len() == 2 {
            Vec::new()
        } else {
            funded.into_iter().filter(owing).collect()
        })
    }

    /// The earliest time at which [`CashTable::tick`] can change the table, or
    /// `None` when only a player's action can (an empty table, or a table
    /// waiting for a second funded player). A time that has passed means
    /// "due now". The runtime ticks only tables that are due, so an idle
    /// table costs one comparison per tick instead of a clone.
    pub fn next_due(&self, timing: &TableTiming) -> Option<u64> {
        self.next_due_with_deal(timing, true)
    }

    pub(crate) fn next_due_with_deal(&self, timing: &TableTiming, allow_deal: bool) -> Option<u64> {
        if self.hand_live {
            let hand = self.hand.as_ref()?;
            let actor_leaves = hand
                .actor()
                .is_some_and(|actor| self.seats[actor].as_ref().is_some_and(Seat::folds_on_leave));
            return Some(if hand.is_finished() || actor_leaves {
                0
            } else {
                self.turn_started_at.saturating_add(timing.turn_timeout_ms)
            });
        }
        // Either the next hand is dealt or the finished one stops being shown,
        // both once the display window has passed.
        (self.hand.is_some() || (allow_deal && self.funded() >= 2)).then(|| {
            self.hand_ended_at
                .map_or(0, |ended| ended.saturating_add(self.pause(timing)))
        })
    }

    /// Advances time-driven state: folds leaving players, applies an expired
    /// turn (check if legal, else fold), and deals when due. Safe to call as
    /// often as desired; it does nothing when nothing is due.
    pub fn tick(&mut self, now: u64, timing: &TableTiming) -> TickOutcome {
        self.tick_with_deal(now, timing, true)
    }

    pub(crate) fn tick_with_deal(
        &mut self,
        now: u64,
        timing: &TableTiming,
        allow_deal: bool,
    ) -> TickOutcome {
        let mut out = TickOutcome::default();
        let rake_before = self.rake_taken;
        out.changed |= self.advance(now, &mut out.cash_outs);
        if let Some(player) = self.expire_turn(now, timing) {
            out.timed_out.push(player);
            out.changed = true;
            self.advance(now, &mut out.cash_outs);
        }
        if allow_deal && self.ready_to_deal(now, timing) {
            match self.deal(now) {
                Ok(outs) => {
                    out.dealt = true;
                    out.changed = true;
                    out.cash_outs.extend(outs);
                }
                Err(err) => debug_assert!(false, "ready table failed to deal: {err}"),
            }
        } else if self.result_expired(now, timing) {
            // No hand is being dealt: the result has been on show long enough.
            self.hand = None;
            out.changed = true;
        }
        out.rake = self.rake_taken - rake_before;
        out
    }

    /// What `viewer` (a seated player, or `None` for a spectator) may see.
    pub fn view(&self, viewer: Option<Uuid>) -> CashView {
        let hand_seat = viewer.and_then(|v| self.dealt.iter().position(|dealt| *dealt == Some(v)));
        let actor_clock = self
            .hand
            .as_ref()
            .filter(|hand| self.hand_live && hand.actor().is_some())
            .map(|_| self.turn_started_at);
        CashView {
            config: self.config,
            dealt: (!self.hand_live && self.hand.is_some()).then(|| self.dealt.clone()),
            seats: (0..self.seats.len())
                .map(|index| {
                    self.seats[index].as_ref().map(|seat| SeatView {
                        player: seat.player,
                        stack: self.seat_total(index),
                        missed_turns: seat.missed_turns,
                        leaving: seat.leaving.is_some(),
                        in_hand: self.in_live_hand(index),
                        agent: false,
                        agent_alias: None,
                    })
                })
                .collect(),
            you: viewer.and_then(|v| self.seat_of(v)),
            button: self.button,
            hand_number: self.hand_number,
            hand_live: self.hand_live,
            turn_started_at: actor_clock,
            hand_ended_at: self.hand_ended_at,
            hand: self.hand.as_ref().map(|hand| hand.view(hand_seat)),
        }
    }

    /// Whether a finished hand has outlived its display window (the pause after
    /// it), so `tick` must drop it.
    fn result_expired(&self, now: u64, timing: &TableTiming) -> bool {
        !self.hand_live && self.hand.is_some() && self.pause_over(now, timing)
    }

    fn funded(&self) -> usize {
        self.seats
            .iter()
            .flatten()
            .filter(|seat| seat.leaving.is_none() && seat.stack > 0)
            .count()
    }

    /// Seat `index` is dealt into the hand being played.
    fn in_live_hand(&self, index: usize) -> bool {
        self.hand_live
            && self.dealt[index].is_some()
            && self.dealt[index] == self.seats[index].as_ref().map(|s| s.player)
    }

    fn seat_total(&self, index: usize) -> u64 {
        let Some(seat) = &self.seats[index] else {
            return 0;
        };
        let in_hand = match &self.hand {
            Some(hand) if self.in_live_hand(index) => hand.stack(index),
            _ => 0,
        };
        seat.stack + in_hand
    }

    /// Times out the actor if their clock ran out.
    fn expire_turn(&mut self, now: u64, timing: &TableTiming) -> Option<Uuid> {
        if !self.hand_live || now.saturating_sub(self.turn_started_at) < timing.turn_timeout_ms {
            return None;
        }
        let (index, _) = self.hand.as_mut()?.act_on_timeout_at(now)?;
        self.turn_started_at = now;
        let seat = self.seats[index].as_mut().expect("actor is seated");
        seat.missed_turns += 1;
        if seat.missed_turns >= timing.max_missed_turns {
            if seat.leaving.is_none() || seat.finish_hand {
                seat.leaving = Some(DepartureReason::Inactive);
            }
            seat.finish_hand = false;
        }
        Some(seat.player)
    }

    /// Folds leaving players whose turn it is and settles a finished hand.
    /// Returns whether anything changed; released seats are appended to `outs`.
    fn advance(&mut self, now: u64, outs: &mut Vec<CashOut>) -> bool {
        let mut changed = false;
        while self.hand_live {
            let hand = self.hand.as_mut().expect("live hand exists");
            if hand.is_finished() {
                self.finish_hand(now, outs);
                return true;
            }
            let Some(actor) = hand.actor() else { break };
            let leaving = self.seats[actor].as_ref().is_some_and(Seat::folds_on_leave);
            if !leaving {
                break;
            }
            hand.act_at(actor, Action::Fold, now)
                .expect("the actor may always fold");
            self.turn_started_at = now;
            changed = true;
        }
        changed
    }

    /// Moves the hand's chips back to the seats and removes leaving and
    /// busted seats.
    fn finish_hand(&mut self, now: u64, outs: &mut Vec<CashOut>) {
        let hand = self.hand.as_ref().expect("hand exists");
        for (index, stack) in hand.stack_iter().enumerate() {
            if self.dealt[index].is_some() {
                self.seats[index]
                    .as_mut()
                    .expect("dealt seat is held")
                    .stack += stack;
            }
        }
        self.last_big_blind = self.dealt[hand.big_blind_seat()];
        // Bounded by the chips ever bought in, which the ledger caps at i64::MAX
        // per game, so saturating is only a formality.
        self.rake_taken = self.rake_taken.saturating_add(hand.rake());
        self.hand_live = false;
        self.hand_ended_at = Some(now);
        if let Some(record) = hand.record() {
            let id = self.hand_id.unwrap_or_else(Uuid::new_v4);
            self.last_hand = Some(id);
            self.completed.push(CompletedHand {
                id,
                number: self.hand_number,
                table: None,
                started_at: self.hand_started_at,
                ended_at: now,
                players: self.dealt.clone(),
                record,
            });
        }
        for slot in &mut self.seats {
            let Some(seat) = slot else { continue };
            let reason = seat
                .leaving
                .or_else(|| (seat.stack == 0).then_some(DepartureReason::Busted));
            if let Some(reason) = reason {
                outs.push(CashOut {
                    player: seat.player,
                    chips: seat.stack,
                    reason,
                });
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod tests;
