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
        let hand = Hand::with_rake_at(
            &stacks,
            button,
            self.config.small_blind,
            self.config.big_blind,
            self.config.rake,
            now,
        )?;
        for (index, seat) in self.seats.iter_mut().enumerate() {
            self.dealt[index] = None;
            if let Some(seat) = seat.as_mut().filter(|_| stacks[index] > 0) {
                self.dealt[index] = Some(seat.player);
                seat.stack = 0; // the chips now live in the hand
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
mod tests {
    use super::*;
    use crate::poker::test_util::{XorShift, random_action};

    fn config(seats: usize) -> CashConfig {
        CashConfig {
            seats,
            small_blind: 1,
            big_blind: 2,
            min_buy_in: 20,
            max_buy_in: 200,
            rake: Rake::NONE,
        }
    }

    #[test]
    fn live_hand_and_widened_buy_ins_share_the_escrow_limit() {
        let mut table = CashTable::new(config(3)).unwrap();
        let max = i64::MAX as u64;
        assert_eq!(
            table.join_within(id(1), u64::MAX, None, 1..=u64::MAX),
            Err(RuleError::ChipOverflow)
        );
        table
            .join_within(id(1), max - 101, Some(0), 1..=max)
            .unwrap();
        table.join(id(2), 100, Some(1)).unwrap();
        table.deal(1).unwrap();
        assert!(table.hand_live());
        assert_eq!(table.chips_in_play(), max - 1);
        assert_eq!(table.join(id(3), 20, None), Err(RuleError::ChipOverflow));
        assert_eq!(table.rebuy(id(2), 2), Err(RuleError::ChipOverflow));
        assert_eq!(table.seat_of(id(3)), None);
        assert_eq!(table.chips_in_play(), max - 1);
        table.rebuy(id(2), 1).unwrap();
        assert_eq!(table.chips_in_play(), max);
    }

    #[test]
    fn join_within_replaces_the_table_limits_for_one_join() {
        let mut table = CashTable::new(config(4)).expect("table");
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        // Widened above the maximum: only the given range counts.
        assert_eq!(
            table.join_within(a, 100, None, 300..=500),
            Err(RuleError::BuyInOutOfRange)
        );
        assert_eq!(
            table.join_within(a, 20, None, 300..=500),
            Err(RuleError::BuyInOutOfRange)
        );
        table.join_within(a, 300, None, 300..=500).expect("join");
        assert_eq!(table.stack_of(a), Some(300));
        // The plain join keeps the table limits, and seated players are refused.
        assert_eq!(table.join(b, 300, None), Err(RuleError::BuyInOutOfRange));
        assert_eq!(
            table.join_within(a, 300, None, 300..=500),
            Err(RuleError::AlreadySeated)
        );
        // Never an empty buy-in, whatever range is passed.
        assert_eq!(
            table.join_within(c, 0, None, 0..=10),
            Err(RuleError::BuyInOutOfRange)
        );
        table.join(b, 20, None).expect("plain join");
    }

    fn timing() -> TableTiming {
        TableTiming {
            turn_timeout_ms: 1_000,
            hand_delay_ms: 500,
            showdown_delay_ms: 500,
            showdown_pot_delay_ms: 0,
            max_missed_turns: 2,
        }
    }

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn table_with(seats: usize, players: &[(u128, u64)]) -> CashTable {
        let mut table = CashTable::new(config(seats)).unwrap();
        for (i, &(player, buy_in)) in players.iter().enumerate() {
            table.join(id(player), buy_in, Some(i)).unwrap();
        }
        table
    }

    #[test]
    fn validates_config() {
        assert!(CashTable::new(config(2)).is_ok());
        assert!(CashTable::new(config(9)).is_ok());
        let bad = [
            CashConfig {
                seats: 1,
                ..config(2)
            },
            CashConfig {
                seats: 10,
                ..config(2)
            },
            CashConfig {
                small_blind: 0,
                ..config(2)
            },
            CashConfig {
                small_blind: 2,
                ..config(2)
            },
            CashConfig {
                min_buy_in: 1,
                ..config(2)
            },
            CashConfig {
                max_buy_in: 19,
                ..config(2)
            },
            CashConfig {
                max_buy_in: i64::MAX as u64 / 2 + 1,
                ..config(2)
            },
            CashConfig {
                max_buy_in: u64::MAX,
                ..config(2)
            },
            CashConfig {
                rake: Rake {
                    bps: 10_001,
                    ..Rake::NONE
                },
                ..config(2)
            },
        ];
        for config in bad {
            let err = CashTable::new(config).unwrap_err();
            assert_eq!(err.code(), "invalid_config", "{config:?}");
        }
        let edge = CashConfig {
            max_buy_in: i64::MAX as u64 / 9,
            ..config(9)
        };
        assert!(CashTable::new(edge).is_ok());
    }

    #[test]
    fn join_rules_and_random_seat() {
        let mut table = CashTable::new(config(3)).unwrap();
        assert_eq!(table.join(id(1), 19, None), Err(RuleError::BuyInOutOfRange));
        assert_eq!(
            table.join(id(1), 201, None),
            Err(RuleError::BuyInOutOfRange)
        );
        assert_eq!(
            table.join(id(1), 100, Some(3)),
            Err(RuleError::SeatUnavailable)
        );
        table.join(id(1), 100, Some(1)).unwrap();
        assert_eq!(table.join(id(1), 100, None), Err(RuleError::AlreadySeated));
        assert_eq!(
            table.join(id(2), 100, Some(1)),
            Err(RuleError::SeatUnavailable)
        );
        let seat = table.join(id(2), 100, None).unwrap();
        assert!([0, 2].contains(&seat));
        table.join(id(3), 100, None).unwrap();
        assert_eq!(table.join(id(4), 100, None), Err(RuleError::TableFull));
        assert_eq!(table.free_seats(), 0);
        assert_eq!(table.chips_in_play(), 300);

        // The random seat draw eventually uses every free seat.
        let mut seen = [false; 5];
        for _ in 0..200 {
            let mut table = CashTable::new(config(5)).unwrap();
            seen[table.join(id(1), 100, None).unwrap()] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn rebuy_rules() {
        let mut table = table_with(2, &[(1, 100)]);
        assert_eq!(table.rebuy(id(9), 10), Err(RuleError::NotSeated));
        assert_eq!(table.rebuy(id(1), 0), Err(RuleError::RebuyOutOfRange));
        assert_eq!(table.rebuy(id(1), 101), Err(RuleError::RebuyOutOfRange));
        assert_eq!(
            table.rebuy(id(1), u64::MAX),
            Err(RuleError::RebuyOutOfRange)
        );
        table.rebuy(id(1), 100).unwrap();
        assert_eq!(table.stack_of(id(1)), Some(200));
        assert_eq!(table.chips_in_play(), 200);
    }

    #[test]
    fn leave_outside_a_hand_is_immediate() {
        let mut table = table_with(3, &[(1, 100), (2, 50)]);
        let outs = table.leave(id(2), 0).unwrap();
        assert_eq!(
            outs,
            [CashOut {
                player: id(2),
                chips: 50,
                reason: DepartureReason::Requested
            }]
        );
        assert_eq!(table.leave(id(2), 0), Err(RuleError::NotSeated));
        assert_eq!(table.chips_in_play(), 100);
    }

    #[test]
    fn heads_up_transition_does_not_repeat_the_big_blind() {
        let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
        table.deal(0).unwrap();
        assert_eq!(table.hand.as_ref().unwrap().big_blind_seat(), 2);
        table.act(id(1), Action::Fold, 1).unwrap();
        let outs = table.act(id(2), Action::Fold, 2).unwrap();
        assert!(outs.is_empty());
        assert!(!table.hand_live());
        table.leave(id(1), 3).unwrap();
        table.deal(4).unwrap();
        assert_eq!(table.button, Some(2));
        assert_eq!(table.hand.as_ref().unwrap().big_blind_seat(), 1);
    }

    #[test]
    fn mid_hand_join_waits_and_hand_privacy_follows_the_dealt_player() {
        let mut table = table_with(4, &[(1, 100), (2, 100)]);
        assert_eq!(table.view(None).hand, None);
        table.deal(0).unwrap();
        table.join(id(3), 100, Some(2)).unwrap();
        assert!(!table.view(Some(id(3))).seats[2].as_ref().unwrap().in_hand);
        assert_eq!(table.chips_in_play(), 300);
        // The late joiner cannot act and sees no hole cards.
        assert_eq!(
            table.act(id(3), Action::Fold, 1),
            Err(RuleError::NotYourTurn)
        );
        let late = table.view(Some(id(3)));
        assert!(late.dealt.is_none());
        assert!(
            late.hand
                .unwrap()
                .players
                .iter()
                .all(|p| p.hole_cards.is_none())
        );
        let actor = table.actor().unwrap();
        let other = if actor == id(1) { id(2) } else { id(1) };
        let mine = table.view(Some(actor)).hand.unwrap();
        assert_eq!(
            mine.players
                .iter()
                .filter(|p| p.hole_cards.is_some())
                .count(),
            1
        );
        assert!(
            table.view(Some(other)).hand.unwrap().players[table.seat_of(actor).unwrap()]
                .hole_cards
                .is_none()
        );
        // Finish the hand; the next occupant of a vacated seat sees no old cards.
        table.act(actor, Action::Fold, 2).unwrap();
        table.leave(id(1), 3).unwrap();
        table.join(id(4), 100, Some(0)).unwrap();
        let result = table.view(Some(id(4)));
        assert_eq!(result.seats[0].as_ref().unwrap().player, id(4));
        assert_eq!(
            result.dealt.unwrap(),
            [Some(id(1)), Some(id(2)), None, None]
        );
        let newcomer = result.hand.unwrap();
        assert!(newcomer.players.iter().all(|p| p.hole_cards.is_none()));
        assert!(table.deal(10).is_ok());
    }

    #[test]
    fn leaving_mid_hand_folds_on_turn_and_pays_out_at_hand_end() {
        let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
        table.deal(0).unwrap();
        let actor = table.actor().unwrap();
        // The small blind acts right after the button (the first actor).
        let sb_seat = table.view(None).hand.unwrap().small_blind_seat;
        let other = table.seats[sb_seat].as_ref().unwrap().player;
        assert_ne!(actor, other);
        // A non-actor leaves: marked, not removed, still counted in chips.
        let outs = table.leave(other, 5).unwrap();
        assert!(outs.is_empty());
        assert!(table.is_leaving(other));
        assert_eq!(table.rebuy(other, 10), Err(RuleError::PlayerLeaving));
        assert_eq!(table.chips_in_play(), 300);
        // Once the action reaches them they are folded without waiting.
        table.act(actor, Action::Call, 6).unwrap();
        assert_ne!(table.actor(), Some(other));
        assert!(table.view(None).hand.unwrap().players[sb_seat].folded);
        // Finish the hand: the leaver is removed with their remaining stack.
        let mut released = Vec::new();
        let mut now = 7;
        while let Some(actor) = table.actor() {
            let legal = table.view(None).hand.unwrap().legal.unwrap();
            let action = if legal.can_check {
                Action::Check
            } else {
                Action::Call
            };
            released.extend(table.act(actor, action, now).unwrap());
            now += 1;
        }
        assert!(!table.hand_live());
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].player, other);
        assert_eq!(released[0].reason, DepartureReason::Requested);
        assert_eq!(released[0].chips, 99, "the small blind was lost");
        assert!(!table.contains(other));
        assert_eq!(table.chips_in_play() + released[0].chips, 300);
    }

    #[test]
    fn leaving_actor_is_folded_immediately_and_hand_end_releases_them() {
        let mut table = table_with(2, &[(1, 100), (2, 100)]);
        table.deal(0).unwrap();
        let actor = table.actor().unwrap();
        let outs = table.leave(actor, 1).unwrap();
        // Heads-up: the fold ends the hand, so the leaver is removed now.
        assert_eq!(outs.len(), 1);
        assert_eq!(outs[0].player, actor);
        assert_eq!(outs[0].chips + table.chips_in_play(), 200);
        assert!(!table.hand_live());
        assert_eq!(table.occupied(), 1);
    }

    #[test]
    fn queued_departure_keeps_the_turn_and_survives_a_snapshot() {
        let timing = timing();
        let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
        table.deal(0).unwrap();
        let actor = table.actor().unwrap();
        let due = table.next_due(&timing);
        assert!(table.leave_after_hand(actor, 1).unwrap().is_empty());
        let mut table: CashTable =
            serde_json::from_str(&serde_json::to_string(&table).unwrap()).unwrap();
        assert!(table.is_leaving(actor));
        assert_eq!(table.next_due(&timing), due);
        assert!(!table.tick(2, &timing).changed);
        assert_eq!(table.actor(), Some(actor));
        table.act(actor, Action::Call, 3).unwrap();
        let mut released = Vec::new();
        let mut now = 4;
        while let Some(current) = table.actor() {
            let legal = table.view(None).hand.unwrap().legal.unwrap();
            let action = if legal.can_check {
                Action::Check
            } else {
                Action::Call
            };
            released.extend(table.act(current, action, now).unwrap());
            now += 1;
        }
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].player, actor);
        assert_eq!(released[0].reason, DepartureReason::Requested);
        assert_eq!(table.chips_in_play() + released[0].chips, 300);
        assert!(!table.contains(actor));
        assert!(table.tick(now + 10_000, &timing).dealt);
        assert!(!table.contains(actor));
    }

    #[test]
    fn timeouts_check_or_fold_and_remove_after_max_missed_turns() {
        let timing = timing();
        let mut table = table_with(2, &[(1, 100), (2, 100)]);
        table.deal(0).unwrap();
        assert!(!table.tick(999, &timing).changed);
        // Small blind faces the big blind: timeout folds, hand ends.
        let actor = table.actor().unwrap();
        let tick = table.tick(1_000, &timing);
        assert_eq!(tick.timed_out, [actor]);
        assert!(tick.changed && tick.cash_outs.is_empty());
        assert!(!table.hand_live());
        let view = table.view(None);
        let missed = |view: &CashView, p: Uuid| {
            view.seats
                .iter()
                .flatten()
                .find(|s| s.player == p)
                .unwrap()
                .missed_turns
        };
        assert_eq!(missed(&view, actor), 1);

        // Not dealt again before the hand delay.
        assert!(!table.ready_to_deal(1_499, &timing));
        assert!(table.ready_to_deal(1_500, &timing));
        assert!(!table.tick(1_499, &timing).dealt);
        assert!(table.tick(1_500, &timing).dealt);

        // Same player times out again: reaches the limit and is removed once
        // the hand ends. Whoever acts first heads-up is the small blind, who
        // must fold, so the hand ends on the timeout itself.
        let actor2 = table.actor().unwrap();
        let tick = table.tick(2_500, &timing);
        assert_eq!(tick.timed_out, [actor2]);
        if actor2 == actor {
            assert_eq!(tick.cash_outs.len(), 1);
            assert_eq!(tick.cash_outs[0].reason, DepartureReason::Inactive);
            assert!(!table.contains(actor));
        } else {
            assert_eq!(missed(&table.view(None), actor2), 1);
        }
        assert_eq!(
            table.chips_in_play() + tick.cash_outs.iter().map(|c| c.chips).sum::<u64>(),
            200
        );
    }

    #[test]
    fn voluntary_action_resets_missed_turns() {
        let timing = timing();
        let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
        table.deal(0).unwrap();
        let slow = table.actor().unwrap();
        assert_eq!(table.tick(1_000, &timing).timed_out, [slow]);
        let seat = table.seat_of(slow).unwrap();
        assert_eq!(table.seats[seat].as_ref().unwrap().missed_turns, 1);
        // Everyone else calls and checks down; no more timeouts.
        let mut now = 1_000;
        let calm = |table: &mut CashTable, now: &mut u64, stop_at: Option<Uuid>| {
            while let Some(actor) = table.actor().filter(|&a| Some(a) != stop_at) {
                let legal = table.view(None).hand.unwrap().legal.unwrap();
                let action = if legal.can_check {
                    Action::Check
                } else {
                    Action::Call
                };
                table.act(actor, action, *now).unwrap();
                *now += 1;
            }
        };
        calm(&mut table, &mut now, None);
        assert!(!table.hand_live());
        now += 500;
        assert!(table.tick(now, &timing).dealt);
        calm(&mut table, &mut now, Some(slow));
        assert_eq!(table.actor(), Some(slow));
        let legal = table.view(None).hand.unwrap().legal.unwrap();
        let action = if legal.can_check {
            Action::Check
        } else {
            Action::Call
        };
        table.act(slow, action, now).unwrap();
        assert_eq!(table.seats[seat].as_ref().unwrap().missed_turns, 0);
    }

    #[test]
    fn busted_player_is_removed_with_zero_chips() {
        let mut table = table_with(2, &[(1, 20), (2, 200)]);
        table.rebuy(id(1), 0).unwrap_err();
        table.deal(0).unwrap();
        let mut now = 0;
        let mut released = Vec::new();
        // Everyone shoves until the short stack loses (or the hand is a chop).
        while table.hand_live() {
            now += 1;
            let actor = table.actor().unwrap();
            let legal = table.view(None).hand.unwrap().legal.unwrap();
            let action = if legal.all_in_to.is_some() {
                Action::AllIn
            } else {
                Action::Call
            };
            released.extend(table.act(actor, action, now).unwrap());
        }
        let total: u64 = released.iter().map(|c| c.chips).sum::<u64>() + table.chips_in_play();
        assert_eq!(total, 220);
        for cash_out in &released {
            assert_eq!(cash_out.reason, DepartureReason::Busted);
            assert_eq!(cash_out.chips, 0);
        }
    }

    #[test]
    fn snapshot_roundtrip_keeps_hand_but_views_never_show_the_deck() {
        let mut table = table_with(2, &[(1, 100), (2, 100)]);
        table.deal(0).unwrap();
        let actor = table.actor().unwrap();
        let json = serde_json::to_string(&table).unwrap();
        let mut restored: CashTable = serde_json::from_str(&json).unwrap();
        for t in [&mut table, &mut restored] {
            t.act(actor, Action::Call, 5).unwrap();
        }
        let viewer = Some(id(1));
        let a = serde_json::to_value(table.view(viewer)).unwrap();
        let b = serde_json::to_value(restored.view(viewer)).unwrap();
        assert_eq!(a, b);
        assert!(!a.to_string().contains("deck"));
        // The opponent's hole cards stay hidden from the viewer.
        let other = table.seat_of(id(2)).unwrap();
        assert!(a["hand"]["players"][other]["hole_cards"].is_null());
        assert!(!format!("{table:?}").contains("hole"));
        let spectator = table.view(None);
        assert!(
            spectator
                .hand
                .unwrap()
                .players
                .iter()
                .all(|p| p.hole_cards.is_none())
        );
        assert_eq!(table.summary().occupied, 2);
    }

    #[test]
    fn tick_deals_when_two_players_are_funded() {
        let timing = timing();
        let mut table = table_with(3, &[(1, 100)]);
        assert!(!table.tick(0, &timing).dealt);
        assert_eq!(table.deal(0), Err(RuleError::NotEnoughPlayers));
        table.join(id(2), 100, None).unwrap();
        assert!(table.tick(0, &timing).dealt);
        assert_eq!(table.deal(0), Err(RuleError::HandInProgress));
        assert_eq!(table.view(None).hand_number, 1);
    }

    #[test]
    fn chips_are_conserved_across_random_play() {
        conserve_chips(Rake::NONE);
    }

    #[test]
    fn chips_plus_rake_are_conserved_across_random_play() {
        conserve_chips(Rake {
            bps: 500,
            cap: 6,
            no_flop_no_drop: true,
        });
        conserve_chips(Rake {
            bps: 10_000,
            cap: 0,
            no_flop_no_drop: false,
        });
    }

    /// Random joins, rebuys, leaves, actions and ticks; the chips in play plus
    /// the rake the house took always equal buy-ins minus cash-outs.
    fn conserve_chips(rake: Rake) {
        let players: Vec<Uuid> = (1..=12).map(id).collect();
        let timing = timing();
        let mut total_rake = 0;
        for seed in 0..150 {
            let mut rng = XorShift::new(seed);
            let mut table = CashTable::new(CashConfig {
                rake,
                ..config(2 + rng.below(8))
            })
            .unwrap();
            let mut expected = 0_u64;
            let mut now = 1_000_u64;
            let mut hands = 0;
            for step in 0..500 {
                let who = players[rng.below(players.len())];
                let seated_before: Vec<_> = table.players().collect();
                let mut outs = Vec::new();
                match rng.below(12) {
                    0 | 1 => {
                        let buy_in = 20 + rng.below(181) as u64;
                        if table.join(who, buy_in, None).is_ok() {
                            expected += buy_in;
                        }
                    }
                    2 => outs.extend(table.leave(who, now).unwrap_or_default()),
                    3 => {
                        let amount = 1 + rng.below(100) as u64;
                        if table.rebuy(who, amount).is_ok() {
                            expected += amount;
                        }
                    }
                    4..=7 => {
                        if let Some(actor) = table.actor() {
                            let legal = table.view(Some(actor)).hand.unwrap().legal.unwrap();
                            let action = random_action(&mut rng, &legal);
                            outs.extend(table.act(actor, action, now).expect("legal action"));
                        }
                    }
                    _ => {
                        now += rng.below(1_800) as u64;
                        let before = table.rake_taken();
                        let tick = table.tick(now, &timing);
                        assert_eq!(tick.rake, table.rake_taken() - before);
                        hands += usize::from(tick.dealt);
                        outs.extend(tick.cash_outs);
                    }
                }
                for out in &outs {
                    assert!(
                        seated_before.contains(&out.player),
                        "seed {seed} step {step}"
                    );
                    assert!(!table.contains(out.player), "seed {seed} step {step}");
                    expected -= out.chips;
                }
                assert_eq!(
                    table.chips_in_play() + table.rake_taken(),
                    expected,
                    "seed {seed} step {step}"
                );
                let view = table.view(None);
                for seat in view.seats.iter().flatten() {
                    // Leavers exist only inside a live hand.
                    assert!(!seat.leaving || view.hand_live, "seed {seed} step {step}");
                    assert!(seat.stack > 0 || view.hand_live, "seed {seed} step {step}");
                }
                if !table.hand_live() {
                    assert_eq!(
                        table.chips_in_play(),
                        table
                            .players()
                            .map(|p| table.stack_of(p).unwrap())
                            .sum::<u64>()
                    );
                }
            }
            // Everyone leaves: leavers fold on their turn, the hand ends, and
            // every remaining chip comes back.
            for player in &players {
                if let Ok(outs) = table.leave(*player, now) {
                    outs.iter().for_each(|o| expected -= o.chips);
                }
            }
            assert!(!table.hand_live() && table.is_empty(), "seed {seed}");
            // Once everybody left, only the house's rake is left of the chips.
            assert_eq!(expected, table.rake_taken(), "seed {seed}");
            assert_eq!(table.chips_in_play(), 0, "seed {seed}");
            assert!(hands > 0, "seed {seed}: no hand was ever dealt");
            total_rake += table.rake_taken();
        }
        assert_eq!(total_rake > 0, rake.bps > 0, "{rake:?}");
    }

    #[test]
    fn rake_is_taken_when_a_hand_settles_and_reported_by_the_tick() {
        let mut cfg = config(2);
        cfg.rake = Rake {
            bps: 1_000,
            cap: 0,
            no_flop_no_drop: true,
        };
        let mut table = CashTable::new(cfg).unwrap();
        table.join(id(1), 100, Some(0)).unwrap();
        table.join(id(2), 100, Some(1)).unwrap();
        assert!(table.tick(0, &timing()).dealt);
        // Everybody all-in: the pot of 200 is raked 10%.
        let mut rake = 0;
        while let Some(actor) = table.actor() {
            let legal = table.view(Some(actor)).hand.unwrap().legal.unwrap();
            let action = if legal.all_in_to.is_some() {
                Action::AllIn
            } else {
                Action::Call
            };
            table.act(actor, action, 1).unwrap();
        }
        rake += table.rake_taken();
        assert_eq!(rake, 20);
        let view = table.view(None);
        assert_eq!(view.hand.unwrap().rake, 20);
        assert_eq!(view.config.rake.bps, 1_000);
        let stacks: u64 = table.players().filter_map(|p| table.stack_of(p)).sum();
        assert_eq!(stacks + rake, 200);
        assert_eq!(table.chips_in_play() + table.rake_taken(), 200);
    }

    #[test]
    fn a_finished_hand_is_shown_for_its_display_window_only() {
        let t = timing();
        let mut table = table_with(3, &[(1, 100), (2, 100)]);
        assert!(table.tick(0, &t).dealt);
        let actor = table.actor().expect("a live hand");
        table
            .act(actor, Action::Fold, 10)
            .expect("fold ends the hand");
        assert!(!table.hand_live() && table.view(None).hand.is_some());
        // One player leaves between hands, so no next hand can be dealt.
        let other = if actor == id(1) { id(2) } else { id(1) };
        table.leave(other, 11).expect("leave");
        assert!(table.shows_hand());

        let quiet = table.tick(10 + t.hand_delay_ms - 1, &t);
        assert!(
            !quiet.changed && table.shows_hand(),
            "still within the window"
        );
        let cleared = table.tick(10 + t.hand_delay_ms, &t);
        assert!(cleared.changed && !cleared.dealt);
        let view = table.view(None);
        assert!(view.hand.is_none() && !view.hand_live);
        assert_eq!(view.hand_number, 1, "the hand count is kept");
        assert!(
            !table.tick(10 + 10 * t.hand_delay_ms, &t).changed,
            "nothing left to clear"
        );
    }

    #[test]
    fn a_tick_before_next_due_changes_nothing() {
        let t = timing();
        let mut table = table_with(3, &[(1, 100), (2, 100)]);
        assert_eq!(table.next_due(&t), Some(0), "two funded players: deal now");
        // Time alone plays hands out: turns expire, hands end, leaving seats are
        // released, and a lone player waits. At every step a tick that is not
        // due must be a no-op, and a due one is allowed to act.
        let mut ticks_that_acted = 0;
        for step in 0..2_000u64 {
            let now = step * 137;
            // Players come back after timing out, and one leaves between hands.
            if step % 100 == 0 {
                for player in 1..=3 {
                    let _ = table.join(id(player), 100, None);
                }
            }
            if step % 300 == 250 {
                let _ = table.leave(id(2), now);
            }
            let due = table.next_due(&t);
            let out = table.tick(now, &t);
            let acted = out.changed || !out.cash_outs.is_empty();
            if due.is_none_or(|d| d > now) {
                assert!(!acted, "step {step}: ticked at {now} before {due:?}");
            }
            ticks_that_acted += usize::from(acted);
        }
        assert!(
            ticks_that_acted > 20,
            "the scenario must exercise the table"
        );
        assert_eq!(CashTable::new(config(2)).unwrap().next_due(&t), None);
    }

    #[test]
    fn the_next_deal_replaces_the_result_before_it_expires() {
        let t = timing();
        let mut table = table_with(3, &[(1, 100), (2, 100)]);
        table.tick(0, &t);
        let actor = table.actor().expect("actor");
        table.act(actor, Action::Fold, 10).unwrap();
        let out = table.tick(10 + t.hand_delay_ms, &t);
        assert!(out.dealt && table.hand_live());
        assert_eq!(table.view(None).hand_number, 2);
    }

    #[test]
    fn a_showdown_stays_on_show_longer_than_a_hand_won_by_folding() {
        let t = TableTiming {
            showdown_delay_ms: 2_000,
            ..timing()
        };
        // Folded: dealt again after `hand_delay_ms`.
        let mut table = table_with(3, &[(1, 100), (2, 100)]);
        table.tick(0, &t);
        let actor = table.actor().expect("actor");
        table.act(actor, Action::Fold, 10).unwrap();
        assert!(!table.ready_to_deal(10 + t.hand_delay_ms - 1, &t));
        assert!(table.ready_to_deal(10 + t.hand_delay_ms, &t));

        // Shoved and called: the result stays for `showdown_delay_ms`.
        // (A third player folds, so that two are still funded afterwards.)
        let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
        table.tick(0, &t);
        for action in [Action::AllIn, Action::Call, Action::Fold] {
            if let Some(actor) = table.actor() {
                table.act(actor, action, 10).unwrap();
            }
        }
        let view = table.view(None).hand.expect("result");
        assert!(view.finished && view.showdown);
        assert_eq!(table.next_due(&t), Some(10 + 2_000));
        assert!(!table.tick(10 + t.hand_delay_ms, &t).dealt);
        assert!(table.view(None).hand.is_some(), "still on show");
        assert!(!table.ready_to_deal(10 + 1_999, &t));
        assert!(table.tick(10 + 2_000, &t).dealt);
    }

    #[test]
    fn a_restored_table_shows_no_finished_hand() {
        let t = timing();
        let mut table = table_with(3, &[(1, 100), (2, 100)]);
        table.tick(0, &t);
        let actor = table.actor().expect("actor");
        table.act(actor, Action::Fold, 10).unwrap();
        let mut restored: CashTable =
            serde_json::from_str(&serde_json::to_string(&table).unwrap()).unwrap();
        restored.clear_finished_hand();
        assert!(restored.view(None).hand.is_none());
        assert_eq!(
            restored.last_hand(),
            table.last_hand(),
            "the history link survives"
        );
        // A live hand is never dropped.
        let mut live = table_with(3, &[(1, 100), (2, 100)]);
        live.tick(0, &t);
        live.clear_finished_hand();
        assert!(live.view(None).hand.is_some());
    }

    #[test]
    fn finished_hands_are_queued_once_for_the_history() {
        let t = timing();
        let mut table = table_with(3, &[(1, 100), (2, 100)]);
        assert_eq!(table.last_hand(), None);
        table.tick(1_000, &t);
        assert!(
            table.take_completed().is_empty(),
            "a live hand is not complete"
        );
        let actor = table.actor().expect("actor");
        table.act(actor, Action::Fold, 1_200).unwrap();
        let done = table.take_completed();
        assert_eq!(done.len(), 1);
        let hand = &done[0];
        assert_eq!(table.last_hand(), Some(hand.id));
        assert_eq!((hand.number, hand.table), (1, None));
        assert_eq!((hand.started_at, hand.ended_at), (1_000, 1_200));
        assert_eq!(hand.players, [Some(id(1)), Some(id(2)), None]);
        assert_eq!(hand.record.actions.last().map(|a| a.at), Some(1_200));
        assert!(table.take_completed().is_empty(), "taken means gone");
        // Hand ids are unique, and what was taken is not part of a snapshot.
        table.tick(1_200 + t.hand_delay_ms, &t);
        let actor = table.actor().expect("actor");
        table.act(actor, Action::Fold, 2_000).unwrap();
        let json = serde_json::to_string(&table).unwrap();
        assert!(!json.contains("completed"));
        let second = table.take_completed();
        assert_ne!(second[0].id, hand.id);
        assert_eq!(second[0].number, 2);
    }
}
