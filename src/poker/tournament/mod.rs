//! Multi-table tournament (MTT) with independent tables.
//!
//! # Lifecycle
//! `Registering -> Running -> Finished`, or `Registering -> Cancelled`.
//!
//! * While registering, players [`register`](Tournament::register) and
//!   [`unregister`](Tournament::unregister). The runtime debits the buy-in
//!   (`entry_fee + fee`) on registration and credits the refund returned by
//!   `unregister` / [`cancel`](Tournament::cancel).
//!   [`chips_in_escrow`](Tournament::chips_in_escrow) is what the tournament
//!   holds until prizes are paid.
//! * At the start the house fees (`fee` per entrant, see
//!   [`fees_collected`](Tournament::fees_collected)) leave the escrow as house
//!   revenue; only the prize pool stays. Tournaments take no rake.
//! * [`start`](Tournament::start) shuffles the entrants onto
//!   `ceil(n / 9)` balanced tables with random seats and a random button each.
//! * Tables are **not** synchronized: each deals its next hand
//!   [`TableTiming::pause_after`] its previous one ended
//!   ([`hand_delay_ms`](TableTiming::hand_delay_ms), or the longer
//!   [`showdown_delay_ms`](TableTiming::showdown_delay_ms) after a showdown),
//!   using the blind level for the current time (`elapsed / level_secs`, the last
//!   level repeats). Drive everything with [`tick`](Tournament::tick).
//! * Turn timeouts check when legal, otherwise fold. Individual inactivity
//!   does not remove a player. If nobody acts for the tournament's configured
//!   interval, no new hands are dealt and the survivors split the prizes for
//!   the remaining places once the live hands finish.
//! * When a hand ends, players left with no chips are eliminated and placed
//!   (see "Ranking"), then the field is rebalanced.
//! * When the tournament finishes, prizes are returned **once**, in the
//!   [`TournamentUpdate`] of the call that finished it.
//!
//! # Ranking
//! Places are assigned from last. A player busting in an earlier hand end ranks
//! lower. Players busting at the same instant (same `now`) are ordered by the
//! stack they started the hand with (larger ranks higher); a remaining tie is
//! broken deterministically by table id and seat (lower ranks higher).
//!
//! # Rebalancing
//! After every state change, repeatedly: (1) if the players fit on fewer tables
//! (`ceil(alive / 9)`), break the smallest table that is between hands, seating
//! its players at random free seats of the smallest remaining tables; (2) else
//! move a random player from a table between hands that has at least two more
//! players than the smallest table to a smallest table. Only tables between
//! hands ever lose players, so nobody is pulled out of a live hand. Players
//! arriving at a table that is mid-hand are not dealt in until its next hand.
//!
//! # Prizes
//! `pool = entry_fee * entrants`. Place `i` receives
//! `floor(pool * share_i / total)`, and the rounding remainder goes to first
//! place. When there are fewer entrants than configured paid places, only the
//! first `entrants` shares are used and `total` is their sum, i.e. the shares
//! are renormalized to the places that exist (so the pool is always paid out
//! in full). With enough entrants `total` is 10 000.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    CompletedHand, MAX_SEATS, TableTiming,
    engine::{Action, BASIS_POINTS, Hand, HandView, Rake},
    error::RuleError,
    rng,
};

/// Default whole-field inactivity window, in seconds.
pub const DEFAULT_INACTIVITY_TIMEOUT_SECS: u64 = 900;
/// Longest blind level: a week.
pub const MAX_LEVEL_SECS: u64 = 7 * 24 * 3600;

/// Checks a blind schedule and returns the index of the first bad level with
/// the reason. Each level needs `0 < small < big`, and from level to level the
/// big blind must strictly increase while the small blind never decreases.
/// Shared by [`TournamentConfig::validate`] and the `nlh.toml` validation so
/// that templates and API-created tournaments obey the same rules.
pub fn check_blind_schedule(blinds: &[[u64; 2]]) -> Result<(), (usize, &'static str)> {
    if blinds.is_empty() {
        return Err((0, "blinds must contain at least one level"));
    }
    let mut previous: Option<[u64; 2]> = None;
    for (index, &[small, big]) in blinds.iter().enumerate() {
        if small == 0 || small >= big {
            return Err((index, "blinds must be [small, big] with 0 < small < big"));
        }
        if let Some([prev_small, prev_big]) = previous
            && (big <= prev_big || small < prev_small)
        {
            return Err((
                index,
                "blind levels must increase (big strictly, small not decreasing)",
            ));
        }
        previous = Some([small, big]);
    }
    Ok(())
}

/// Static tournament parameters.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TournamentConfig {
    /// Cost to enter that goes into the prize pool, in ledger chips (may be
    /// zero for a free roll).
    pub entry_fee: u64,
    /// House fee charged on top of `entry_fee` in ledger chips (may be zero).
    /// It is refunded with the entry fee until the tournament starts and
    /// becomes house revenue at the start.
    pub fee: u64,
    /// Fewest entrants allowed to start (at least 2).
    pub min_entrants: usize,
    /// Registration closes at this many entrants.
    pub max_entrants: usize,
    /// Tournament chips every entrant starts with (not ledger chips).
    pub starting_stack: u64,
    /// Seconds per blind level.
    pub level_secs: u64,
    /// `[small_blind, big_blind]` per level; the last level repeats.
    pub blinds: Vec<[u64; 2]>,
    /// Prize share per finishing place in basis points; sums to 10 000.
    pub payouts_bps: Vec<u16>,
}

impl TournamentConfig {
    /// Checks every field; the error text names the offending key.
    pub fn validate(&self) -> Result<(), RuleError> {
        let invalid = |what| Err(RuleError::InvalidConfig(what));
        if self.min_entrants < 2 {
            return invalid("min_entrants must be at least 2");
        }
        if self.max_entrants < self.min_entrants {
            return invalid("max_entrants must be at least min_entrants");
        }
        let fits = |amount: u64| {
            amount
                .checked_mul(self.max_entrants as u64)
                .is_some_and(|total| i64::try_from(total).is_ok())
        };
        if self.starting_stack == 0 || !fits(self.starting_stack) {
            return invalid(
                "starting_stack must be positive and starting_stack * max_entrants must fit i64",
            );
        }
        if !fits(self.entry_fee) {
            return invalid("entry_fee * max_entrants must fit i64");
        }
        if !self.entry_fee.checked_add(self.fee).is_some_and(fits) {
            return invalid("(entry_fee + fee) * max_entrants must fit i64");
        }
        if !(1..=MAX_LEVEL_SECS).contains(&self.level_secs) {
            return invalid("level_secs must be between 1 and 604800 (a week)");
        }
        check_blind_schedule(&self.blinds)
            .map_err(|(_, reason)| RuleError::InvalidConfig(reason))?;
        let total: u64 = self.payouts_bps.iter().map(|&bps| u64::from(bps)).sum();
        if self.payouts_bps.is_empty()
            || self.payouts_bps.contains(&0)
            || total != BASIS_POINTS
            || self.payouts_bps.len() > self.max_entrants
        {
            return invalid(
                "payouts_bps must be positive shares summing to 10000 with at most max_entrants places",
            );
        }
        Ok(())
    }
}

/// Tournament phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Registering,
    Running,
    Finished,
    Cancelled,
}

/// Chips to credit to a player (a prize or a refund).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Payout {
    pub player: Uuid,
    pub chips: u64,
}

/// A finishing place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Standing {
    pub player: Uuid,
    /// 1 is the winner.
    pub place: usize,
    /// Prize in ledger chips; zero until the tournament finishes.
    pub prize: u64,
}

/// A blind level in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct BlindLevel {
    /// One-based level number.
    pub level: usize,
    pub small_blind: u64,
    pub big_blind: u64,
}

/// What a state-changing call did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TournamentUpdate {
    /// Whether anything changed (so a new snapshot/view is due).
    pub changed: bool,
    /// Prizes to credit; `Some` in exactly one update, the one that finished
    /// the tournament. Escrow drops to zero with it.
    pub settlement: Option<Vec<Payout>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Entrant {
    player: Uuid,
    /// Tournament chips at the start of the current hand (or between hands,
    /// the current stack).
    stack: u64,
    place: Option<usize>,
    prize: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Table {
    /// Stable for the tournament's lifetime; never reused.
    id: u32,
    /// Last published tournament revision. A new, changed or restored table
    /// is unstamped until the enclosing update has finished rebalancing.
    #[serde(skip)]
    revision: Option<u64>,
    /// Entrant index per seat.
    seats: Vec<Option<usize>>,
    button: Option<usize>,
    last_big_blind: Option<usize>,
    /// Latest hand (kept after it ends so its result can be shown).
    hand: Option<Hand>,
    hand_live: bool,
    /// Entrants dealt into the latest hand, by seat. Movers and later arrivals
    /// are seated but not in here until the next deal.
    dealt: Vec<Option<usize>>,
    hand_number: u64,
    turn_started_at: u64,
    hand_ended_at: u64,
    /// Id of the latest dealt hand.
    #[serde(default)]
    hand_id: Option<Uuid>,
    /// When the latest hand was dealt (Unix ms).
    #[serde(default)]
    hand_started_at: u64,
    /// Id of the latest finished hand that was queued for the history.
    #[serde(default)]
    last_hand: Option<Uuid>,
}

impl Table {
    fn count(&self) -> usize {
        self.seats.iter().flatten().count()
    }

    fn idle(&self) -> bool {
        !self.hand_live
    }

    fn seat_of(&self, entrant: usize) -> Option<usize> {
        self.seats.iter().position(|&seat| seat == Some(entrant))
    }

    /// How long the latest hand stays on show before the next deal.
    fn pause(&self, timing: &TableTiming) -> u64 {
        let (showdown, pots) = self.hand.as_ref().map_or((false, 0), Hand::outcome);
        timing.pause_after(showdown, pots)
    }

    fn ready(&self, now: u64, timing: &TableTiming) -> bool {
        !self.hand_live
            && self.count() >= 2
            && now >= self.hand_ended_at.saturating_add(self.pause(timing))
    }

    /// Button for the next hand: the random initial one for the first hand,
    /// heads-up the previous big blind (so nobody posts it twice), otherwise
    /// the next occupied seat clockwise.
    fn next_button(&self) -> usize {
        let occupied = |seat: usize| self.seats[seat].is_some();
        if self.hand_number == 0
            && let Some(button) = self.button.filter(|&b| occupied(b))
        {
            return button;
        }
        if self.count() == 2
            && let Some(seat) = self.last_big_blind.and_then(|p| self.seat_of(p))
        {
            return seat;
        }
        let start = self.button.unwrap_or(0);
        (1..=self.seats.len())
            .map(|step| (start + step) % self.seats.len())
            .find(|&seat| occupied(seat))
            .expect("a dealable table has players")
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Bust {
    entrant: usize,
    ended_at: u64,
    start_stack: u64,
    table: u32,
    seat: usize,
}

/// A tournament. See the [module documentation](self).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Tournament {
    config: TournamentConfig,
    phase: Phase,
    /// Registration order.
    entrants: Vec<Entrant>,
    started_at: Option<u64>,
    /// Fixed when the runtime opens the tournament; a restart with another
    /// config does not change an announced policy.
    inactivity_timeout_secs: u64,
    /// Time of the last accepted player action, or the first deal if none;
    /// `None` until the first deal.
    last_activity_at: Option<u64>,
    finished_inactive: bool,
    tables: Vec<Table>,
    next_table_id: u32,
    /// Busted entrant indices, worst place first. The champion is not in here;
    /// [`Tournament::alive`] therefore counts the survivors at the finish.
    eliminated: Vec<usize>,
    /// Busts of the operation in progress, ranked by [`Tournament::flush_busts`]
    /// before any public call returns.
    #[serde(default)]
    pending_busts: Vec<Bust>,
    /// House fees moved out of escrow at the start (zero before). The runtime
    /// books the growth of this counter as house revenue in the transaction
    /// that persists the start.
    fees_collected: u64,
    /// Finished hands the runtime has not collected yet; always empty in a
    /// snapshot because the runtime drains it before persisting.
    #[serde(skip)]
    completed: Vec<CompletedHand>,
}

/// A player in the tournament as shown to clients.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct EntrantView {
    pub player: Uuid,
    /// Chips behind (not counting chips already wagered in a live hand).
    pub stack: u64,
    /// Table the player is seated at; `None` once eliminated.
    pub table: Option<u32>,
    /// Final place once eliminated.
    pub place: Option<usize>,
}

/// One line of the tables overview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct TableSummary {
    pub id: u32,
    pub players: usize,
    pub hand_number: u64,
    pub hand_live: bool,
}

/// Lobby line for a tournament.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct TournamentSummary {
    pub phase: Phase,
    pub entrants: usize,
    pub min_entrants: usize,
    pub max_entrants: usize,
    pub entry_fee: u64,
    /// House fee per entrant, on top of `entry_fee`.
    pub fee: u64,
    pub starting_stack: u64,
    pub prize_pool: u64,
    pub started_at: Option<u64>,
    /// Whether play ended in an inactivity split rather than a normal win.
    pub finished_inactive: bool,
    /// Players not busted, including survivors after the finish.
    pub alive: usize,
    pub tables: usize,
}

/// Tournament overview for a viewer (revision-free; the runtime adds that).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct TournamentView {
    pub phase: Phase,
    pub config: TournamentConfig,
    pub entrants: Vec<EntrantView>,
    pub alive: usize,
    /// Best place first; includes only busted players until the finish.
    pub standings: Vec<Standing>,
    pub started_at: Option<u64>,
    /// Seconds without a voluntary action before the driver stops new deals.
    pub inactivity_timeout_secs: u64,
    /// When the driver stops new deals if nobody acts (Unix ms).
    pub inactivity_deadline: Option<u64>,
    /// Whether play ended in an inactivity split rather than a normal win.
    pub finished_inactive: bool,
    /// Level in force at the `now` given to [`Tournament::view`]; `None` unless
    /// running.
    pub blind_level: Option<BlindLevel>,
    /// When the next level starts (Unix ms); `None` on the last level.
    pub next_level_at: Option<u64>,
    pub prize_pool: u64,
    pub tables: Vec<TableSummary>,
    /// The viewer's table, if they are still playing.
    pub your_table: Option<u32>,
}

/// A seat at a tournament table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct TableSeatView {
    pub player: Uuid,
    /// Chips behind (not counting chips already wagered in a live hand).
    pub stack: u64,
    /// Dealt into the live hand.
    pub in_hand: bool,
    /// The player's latest accepted action came from an AI agent's key. The
    /// engine does not know; the games layer fills it in.
    #[serde(default)]
    pub agent: bool,
    /// The latest key's public benchmark alias, only with profile consent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_alias: Option<String>,
}

/// One tournament table as shown to a viewer; hole cards only for their owner.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct TournamentTableView {
    pub id: u32,
    pub seats: Vec<Option<TableSeatView>>,
    /// Original seat owners while displaying the last result, before moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dealt: Option<Vec<Option<Uuid>>>,
    /// The viewer's seat at this table.
    pub you: Option<usize>,
    pub button: Option<usize>,
    pub hand_number: u64,
    pub hand_live: bool,
    /// When the actor's clock started (Unix ms); `None` between hands.
    pub turn_started_at: Option<u64>,
    pub hand_ended_at: u64,
    pub hand: Option<HandView>,
}

/// Splits `pool` over the first `places` configured shares (see the module
/// docs: renormalized to the shares that exist, remainder to first place).
fn split_prizes(pool: u64, payouts_bps: &[u16], places: usize) -> Vec<u64> {
    let shares = &payouts_bps[..places.min(payouts_bps.len())];
    let total: u128 = shares.iter().map(|&s| u128::from(s)).sum();
    let mut prizes: Vec<u64> = shares
        .iter()
        .map(|&s| (u128::from(pool) * u128::from(s) / total) as u64)
        .collect();
    let paid: u64 = prizes.iter().sum();
    prizes[0] += pool - paid;
    prizes
}

impl Tournament {
    /// Opens registration after validating `config`.
    pub fn new(config: TournamentConfig) -> Result<Self, RuleError> {
        config.validate()?;
        Ok(Self {
            config,
            phase: Phase::Registering,
            entrants: Vec::new(),
            started_at: None,
            inactivity_timeout_secs: DEFAULT_INACTIVITY_TIMEOUT_SECS,
            last_activity_at: None,
            finished_inactive: false,
            tables: Vec::new(),
            next_table_id: 0,
            eliminated: Vec::new(),
            pending_busts: Vec::new(),
            fees_collected: 0,
            completed: Vec::new(),
        })
    }

    /// Assigns the house policy when the runtime opens a new tournament.
    pub(crate) fn set_inactivity_policy(&mut self, timeout_secs: u64) {
        self.inactivity_timeout_secs = timeout_secs;
    }

    fn inactivity_deadline(&self) -> Option<u64> {
        self.last_activity_at
            .filter(|_| self.phase == Phase::Running)
            .map(|last| last.saturating_add(self.inactivity_timeout_secs.saturating_mul(1000)))
    }

    /// Removes and returns the hands that finished since the last call, oldest
    /// first. The runtime stores them with the tournament.
    pub fn take_completed(&mut self) -> Vec<CompletedHand> {
        std::mem::take(&mut self.completed)
    }

    /// Forgets the finished hands the tables still show. Used when a
    /// tournament is restored from a snapshot: nothing has been played since
    /// the restart, so no table shows an old result.
    pub fn clear_finished_hands(&mut self) {
        for t in self.tables.iter_mut().filter(|t| !t.hand_live) {
            if t.hand.take().is_some() {
                t.revision = None;
            }
        }
    }

    /// Id of the latest finished hand of table `table` that went to the
    /// history.
    pub fn last_hand(&self, table: u32) -> Option<Uuid> {
        self.tables[self.table_index(table)?].last_hand
    }

    /// The static parameters.
    pub fn config(&self) -> &TournamentConfig {
        &self.config
    }

    /// Current phase.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Entry fee per player (the part that feeds the prize pool).
    pub fn entry_fee(&self) -> u64 {
        self.config.entry_fee
    }

    /// House fee per player, charged on top of the entry fee.
    pub fn fee(&self) -> u64 {
        self.config.fee
    }

    /// What one registration costs and what unregistering refunds:
    /// `entry_fee + fee`.
    pub fn buy_in(&self) -> u64 {
        // Validated at construction: (entry_fee + fee) * max_entrants fits an i64.
        self.config.entry_fee.saturating_add(self.config.fee)
    }

    /// Fees the house took out of escrow when play started; zero before.
    pub fn fees_collected(&self) -> u64 {
        self.fees_collected
    }

    /// Registered players in registration order.
    pub fn entrants(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.entrants.iter().map(|e| e.player)
    }

    /// Whether `player` is registered.
    pub fn contains(&self, player: Uuid) -> bool {
        self.index_of(player).is_some()
    }

    /// Whether `player` is registered and not eliminated.
    pub fn is_alive(&self, player: Uuid) -> bool {
        self.index_of(player)
            .is_some_and(|i| self.entrants[i].place.is_none())
    }

    pub(crate) fn live_players(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.tables
            .iter()
            .filter(|t| t.hand_live)
            .flat_map(|t| t.dealt.iter().flatten())
            .map(|&i| self.entrants[i].player)
    }

    /// Registration is at `max_entrants`.
    pub fn is_full(&self) -> bool {
        self.entrants.len() >= self.config.max_entrants
    }

    /// Players not yet eliminated (all entrants before the start).
    pub fn alive(&self) -> usize {
        self.entrants.len() - self.eliminated.len()
    }

    /// Prize pool: `entry_fee * entrants`.
    pub fn prize_pool(&self) -> u64 {
        // Validated at construction: entry_fee * max_entrants fits an i64.
        self.config.entry_fee * self.entrants.len() as u64
    }

    /// Chips held until prizes or refunds are paid: entry fees plus house fees
    /// while registering, the prize pool once running (the house fees left at
    /// the start). Drops to zero in the update that returns the settlement (or
    /// refunds).
    pub fn chips_in_escrow(&self) -> u64 {
        match self.phase {
            // Validated at construction: (entry_fee + fee) * max_entrants fits an i64.
            Phase::Registering => self.buy_in() * self.entrants.len() as u64,
            Phase::Running => self.prize_pool(),
            Phase::Finished | Phase::Cancelled => 0,
        }
    }

    /// Tournament chips across all entrants (stacks as of the start of each
    /// table's current hand). Constant while running: `starting_stack * n`.
    pub fn tournament_chips(&self) -> u64 {
        self.entrants.iter().map(|e| e.stack).sum()
    }

    /// Adds `player`; the caller has debited [`Tournament::buy_in`].
    pub fn register(&mut self, player: Uuid) -> Result<(), RuleError> {
        if self.phase != Phase::Registering {
            return Err(RuleError::WrongPhase);
        }
        if self.contains(player) {
            return Err(RuleError::AlreadyRegistered);
        }
        if self.is_full() {
            return Err(RuleError::TournamentFull);
        }
        self.entrants.push(Entrant {
            player,
            stack: self.config.starting_stack,
            place: None,
            prize: 0,
        });
        Ok(())
    }

    /// Removes `player` and returns the refund to credit.
    pub fn unregister(&mut self, player: Uuid) -> Result<Payout, RuleError> {
        if self.phase != Phase::Registering {
            return Err(RuleError::WrongPhase);
        }
        let index = self.index_of(player).ok_or(RuleError::NotRegistered)?;
        self.entrants.remove(index);
        Ok(Payout {
            player,
            chips: self.buy_in(),
        })
    }

    /// Cancels a tournament that has not started; returns every refund.
    pub fn cancel(&mut self) -> Result<Vec<Payout>, RuleError> {
        if self.phase != Phase::Registering {
            return Err(RuleError::WrongPhase);
        }
        self.phase = Phase::Cancelled;
        Ok(self
            .entrants
            .iter()
            .map(|e| Payout {
                player: e.player,
                chips: self.buy_in(),
            })
            .collect())
    }

    /// Starts play at `now` with at least `min_entrants` players: random
    /// balanced seating, random buttons, first hands after the hand delay.
    pub fn start(&mut self, now: u64) -> Result<(), RuleError> {
        if self.phase != Phase::Registering {
            return Err(RuleError::WrongPhase);
        }
        if self.entrants.len() < self.config.min_entrants {
            return Err(RuleError::TooFewEntrants);
        }
        let fees = self
            .config
            .fee
            .checked_mul(self.entrants.len() as u64)
            .ok_or(RuleError::ChipOverflow)?;
        let mut order: Vec<usize> = (0..self.entrants.len()).collect();
        rng::shuffle(&mut order);
        let table_count = order.len().div_ceil(MAX_SEATS);
        let mut order = order.into_iter();
        for index in 0..table_count {
            let size = self.entrants.len() / table_count
                + usize::from(index < self.entrants.len() % table_count);
            let mut seats = vec![None; MAX_SEATS];
            for (seat, entrant) in seats.iter_mut().zip(order.by_ref().take(size)) {
                *seat = Some(entrant);
            }
            let button = rng::below(size);
            let id = self.next_table_id;
            self.next_table_id += 1;
            self.tables.push(Table {
                id,
                revision: None,
                seats,
                button: Some(button),
                last_big_blind: None,
                hand: None,
                hand_live: false,
                dealt: vec![None; MAX_SEATS],
                hand_number: 0,
                turn_started_at: now,
                hand_ended_at: now,
                hand_id: None,
                hand_started_at: 0,
                last_hand: None,
            });
        }
        self.started_at = Some(now);
        self.phase = Phase::Running;
        self.fees_collected = fees;
        Ok(())
    }

    /// The blind level in force at `now`; `None` before the start.
    pub fn blind_level(&self, now: u64) -> Option<BlindLevel> {
        let started = self.started_at?;
        let period = self.config.level_secs * 1000;
        let last = self.config.blinds.len() - 1;
        let level = (now.saturating_sub(started) / period).min(last as u64) as usize;
        let [small_blind, big_blind] = self.config.blinds[level];
        Some(BlindLevel {
            level: level + 1,
            small_blind,
            big_blind,
        })
    }

    /// Plays `action` for `player` at table `table`.
    pub fn act(
        &mut self,
        table: u32,
        player: Uuid,
        action: Action,
        now: u64,
    ) -> Result<TournamentUpdate, RuleError> {
        if self.phase != Phase::Running {
            return Err(RuleError::WrongPhase);
        }
        let ti = self.table_index(table).ok_or(RuleError::UnknownTable)?;
        let entrant = self.index_of(player).ok_or(RuleError::NotRegistered)?;
        let t = &mut self.tables[ti];
        let seat = t.seat_of(entrant).ok_or(RuleError::NotAtTable)?;
        if !t.hand_live {
            return Err(RuleError::NoHand);
        }
        if t.dealt[seat] != Some(entrant) {
            return Err(RuleError::NotYourTurn);
        }
        t.hand
            .as_mut()
            .expect("live hand exists")
            .act_at(seat, action, now)?;
        t.revision = None;
        t.turn_started_at = now;
        self.last_activity_at = Some(now);
        self.settle_table(ti, now);
        let settlement = self.after_change();
        Ok(TournamentUpdate {
            changed: true,
            settlement,
        })
    }

    /// The earliest time at which [`Tournament::tick`] can change the
    /// tournament (a turn expires, a hand is due, the inactivity limit is
    /// reached), or `None` when it is not running. A time that has passed
    /// means "due now". Every other change goes through an action or a tick,
    /// both of which settle and rebalance, so ticking before this time is a
    /// no-op and the runtime skips it.
    pub fn next_due(&self, timing: &TableTiming) -> Option<u64> {
        if self.phase != Phase::Running {
            return None;
        }
        self.tables
            .iter()
            .filter_map(|t| {
                if t.hand_live {
                    Some(t.turn_started_at.saturating_add(timing.turn_timeout_ms))
                } else if t.count() >= 2 {
                    Some(t.hand_ended_at.saturating_add(t.pause(timing)))
                } else {
                    None
                }
            })
            // A passed deadline only matters once every hand is over (see
            // `tick`); counting it while hands run would make the driver tick
            // this tournament on every pass until they end.
            .chain(
                self.inactivity_deadline()
                    .filter(|_| self.tables.iter().all(Table::idle)),
            )
            .min()
    }

    /// Advances time: expires turns, deals due hands, rebalances, finishes.
    /// Does nothing unless the tournament is running.
    pub fn tick(&mut self, now: u64, timing: &TableTiming) -> TournamentUpdate {
        let mut update = TournamentUpdate::default();
        if self.phase != Phase::Running {
            return update;
        }
        for ti in 0..self.tables.len() {
            let t = &mut self.tables[ti];
            if t.hand_live && now.saturating_sub(t.turn_started_at) >= timing.turn_timeout_ms {
                let acted = t
                    .hand
                    .as_mut()
                    .and_then(|hand| hand.act_on_timeout_at(now))
                    .is_some();
                if acted {
                    t.revision = None;
                    t.turn_started_at = now;
                    update.changed = true;
                    self.settle_table(ti, now);
                }
            }
        }
        update.settlement = self.after_change();
        if self.phase == Phase::Running {
            if self.inactivity_deadline().is_some_and(|until| now >= until) {
                // Drain existing hands under normal clocks, never by guessing
                // who's connected. An accepted action can still resume play.
                if self.tables.iter().all(Table::idle) {
                    update.settlement = Some(self.finish_inactive());
                }
            } else {
                for ti in 0..self.tables.len() {
                    if self.tables[ti].ready(now, timing) {
                        update.changed |= self.deal_table(ti, now);
                    }
                }
                update.settlement = self.after_change();
            }
        }
        update.changed |= update.settlement.is_some();
        update
    }

    /// Busts, best place first. After the finish, the survivors head the list.
    pub fn standings(&self) -> Vec<Standing> {
        let survivors = self
            .entrants
            .iter()
            .enumerate()
            .filter(|(_, e)| self.phase == Phase::Finished && e.place == Some(1))
            .map(|(i, _)| i);
        survivors
            .chain(self.eliminated.iter().rev().copied())
            .map(|i| Standing {
                player: self.entrants[i].player,
                place: self.entrants[i].place.expect("ranked players have a place"),
                prize: self.entrants[i].prize,
            })
            .collect()
    }

    /// Table id the player currently sits at.
    pub fn table_of(&self, player: Uuid) -> Option<u32> {
        let entrant = self.index_of(player)?;
        self.tables
            .iter()
            .find(|t| t.seat_of(entrant).is_some())
            .map(|t| t.id)
    }

    /// Stamp only changed tables. On snapshot load all tables are unstamped,
    /// so the restored tournament revision is a lower bound for future reads.
    pub(crate) fn stamp_tables(&mut self, revision: u64) {
        for table in &mut self.tables {
            table.revision.get_or_insert(revision);
        }
    }

    pub(crate) fn table_revision(&self, table: u32) -> Option<u64> {
        self.tables[self.table_index(table)?].revision
    }

    pub(crate) fn table_ids(&self) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.tables.iter().map(|t| t.id)
    }

    pub(crate) fn changed_tables(&self, revision: u64) -> impl Iterator<Item = u32> + '_ {
        self.tables
            .iter()
            .filter(move |t| t.revision == Some(revision))
            .map(|t| t.id)
    }

    /// Entrant indices are stable once registration closes.
    pub(crate) fn same_running_seats(&self, old: &Self) -> bool {
        self.phase == Phase::Running
            && old.phase == Phase::Running
            && self.tables.len() == old.tables.len()
            && self
                .tables
                .iter()
                .zip(&old.tables)
                .all(|(a, b)| a.id == b.id && a.seats == b.seats)
    }

    pub(crate) fn turn_mark_at(&self, table: u32) -> Option<(Uuid, super::TurnMark)> {
        self.mark_for(&self.tables[self.table_index(table)?])
    }

    fn mark_for(&self, t: &Table) -> Option<(Uuid, super::TurnMark)> {
        if !t.hand_live {
            return None;
        }
        let seat = t.hand.as_ref()?.actor()?;
        let entrant = (*t.seats.get(seat)?)?;
        Some((
            self.entrants[entrant].player,
            super::TurnMark {
                table: t.id,
                hand: t.hand_number,
                since: t.turn_started_at,
            },
        ))
    }

    /// Overview of every table.
    pub fn tables(&self) -> Vec<TableSummary> {
        self.table_summaries_with_players()
            .map(|(summary, _)| summary)
            .collect()
    }

    /// The remaining tables, in table-number order, with their current seats
    /// (not the seats from the previous deal).
    pub(crate) fn table_summaries_with_players(
        &self,
    ) -> impl Iterator<Item = (TableSummary, impl Iterator<Item = Uuid> + '_)> + '_ {
        self.tables.iter().map(move |t| {
            let summary = TableSummary {
                id: t.id,
                players: t.count(),
                hand_number: t.hand_number,
                hand_live: t.hand_live,
            };
            let players = t
                .seats
                .iter()
                .flatten()
                .map(move |&seat| self.entrants[seat].player);
            (summary, players)
        })
    }

    /// Lobby line.
    pub fn summary(&self) -> TournamentSummary {
        TournamentSummary {
            phase: self.phase,
            entrants: self.entrants.len(),
            min_entrants: self.config.min_entrants,
            max_entrants: self.config.max_entrants,
            entry_fee: self.config.entry_fee,
            fee: self.config.fee,
            starting_stack: self.config.starting_stack,
            prize_pool: self.prize_pool(),
            started_at: self.started_at,
            finished_inactive: self.finished_inactive,
            alive: self.alive(),
            tables: self.tables.len(),
        }
    }

    /// Full overview for `viewer`; `now` selects the blind level shown.
    pub fn view(&self, viewer: Option<Uuid>, now: u64) -> TournamentView {
        let blind_level = (self.phase == Phase::Running)
            .then(|| self.blind_level(now))
            .flatten();
        let next_level_at = blind_level.and_then(|level| {
            (level.level < self.config.blinds.len()).then(|| {
                self.started_at.unwrap_or(0).saturating_add(
                    (level.level as u64).saturating_mul(self.config.level_secs * 1000),
                )
            })
        });
        // Start with the settled stacks in registration order. Each current
        // seat then updates exactly one entry, even mid-hand or after a move.
        let mut entrants: Vec<_> = self
            .entrants
            .iter()
            .map(|e| EntrantView {
                player: e.player,
                stack: e.stack,
                table: None,
                place: e.place,
            })
            .collect();
        let mut your_table = None;
        for table in &self.tables {
            for (seat, &index) in table.seats.iter().enumerate() {
                let Some(index) = index else { continue };
                let entrant = &mut entrants[index];
                entrant.table = Some(table.id);
                entrant.stack = self.seat_stack(table, seat, index);
                if Some(entrant.player) == viewer {
                    your_table = entrant.table;
                }
            }
        }
        TournamentView {
            phase: self.phase,
            config: self.config.clone(),
            entrants,
            alive: self.alive(),
            standings: self.standings(),
            started_at: self.started_at,
            inactivity_timeout_secs: self.inactivity_timeout_secs,
            inactivity_deadline: self.inactivity_deadline(),
            finished_inactive: self.finished_inactive,
            blind_level,
            next_level_at,
            prize_pool: self.prize_pool(),
            tables: self.tables(),
            your_table,
        }
    }

    /// One table as seen by `viewer`.
    pub fn table_view(
        &self,
        table: u32,
        viewer: Option<Uuid>,
    ) -> Result<TournamentTableView, RuleError> {
        let t = &self.tables[self.table_index(table).ok_or(RuleError::UnknownTable)?];
        // A finished hand can still be displayed after a table break. Resolve
        // the viewer independently in the dealt and current seat maps.
        let viewer_seat = |seats: &[Option<usize>]| {
            viewer.and_then(|player| {
                seats
                    .iter()
                    .position(|s| s.is_some_and(|i| self.entrants[i].player == player))
            })
        };
        let live_hand = t.hand.as_ref().filter(|_| t.hand_live);
        Ok(TournamentTableView {
            id: t.id,
            dealt: (!t.hand_live && t.hand.is_some()).then(|| {
                t.dealt
                    .iter()
                    .map(|index| index.map(|i| self.entrants[i].player))
                    .collect()
            }),
            seats: (0..t.seats.len())
                .map(|seat| {
                    t.seats[seat].map(|e| TableSeatView {
                        player: self.entrants[e].player,
                        stack: self.seat_stack(t, seat, e),
                        in_hand: t.hand_live && t.dealt[seat] == Some(e),
                        agent: false,
                        agent_alias: None,
                    })
                })
                .collect(),
            you: viewer_seat(&t.seats),
            button: t.button,
            hand_number: t.hand_number,
            hand_live: t.hand_live,
            turn_started_at: live_hand
                .filter(|hand| hand.actor().is_some())
                .map(|_| t.turn_started_at),
            hand_ended_at: t.hand_ended_at,
            hand: t.hand.as_ref().map(|hand| hand.view(viewer_seat(&t.dealt))),
        })
    }

    fn index_of(&self, player: Uuid) -> Option<usize> {
        self.entrants.iter().position(|e| e.player == player)
    }

    fn table_index(&self, id: u32) -> Option<usize> {
        // start() assigns increasing ids; table breaks preserve their order.
        self.tables.binary_search_by_key(&id, |t| t.id).ok()
    }

    /// Chips behind for an entrant, live hand included.
    fn seat_stack(&self, t: &Table, seat: usize, entrant: usize) -> u64 {
        if t.hand_live
            && t.dealt[seat] == Some(entrant)
            && let Some(hand) = &t.hand
        {
            return hand.stack(seat);
        }
        self.entrants[entrant].stack
    }

    /// Deals the next hand at table `ti`. Returns whether a hand was dealt.
    fn deal_table(&mut self, ti: usize, now: u64) -> bool {
        let level = self
            .blind_level(now)
            .expect("running tournaments have levels");
        let t = &self.tables[ti];
        let stacks: Vec<u64> = t
            .seats
            .iter()
            .map(|seat| seat.map_or(0, |e| self.entrants[e].stack))
            .collect();
        let button = t.next_button();
        let hand = match Hand::with_rake_at(
            &stacks,
            button,
            level.small_blind,
            level.big_blind,
            Rake::NONE,
            &[],
            now,
        ) {
            Ok(hand) => hand,
            Err(err) => {
                debug_assert!(false, "validated table failed to deal: {err}");
                return false;
            }
        };
        let t = &mut self.tables[ti];
        t.dealt = t.seats.clone();
        t.hand = Some(hand);
        t.revision = None;
        t.hand_live = true;
        t.hand_id = Some(Uuid::new_v4());
        t.hand_started_at = now;
        t.hand_number += 1;
        t.button = Some(button);
        t.turn_started_at = now;
        self.last_activity_at.get_or_insert(now);
        // Blinds alone can put everyone all-in and finish the hand at once.
        self.settle_table(ti, now);
        true
    }

    /// If the hand at `ti` just ended: bring the stacks back, queue busts.
    fn settle_table(&mut self, ti: usize, now: u64) {
        let t = &mut self.tables[ti];
        let Some(hand) = t.hand.as_ref().filter(|h| t.hand_live && h.is_finished()) else {
            return;
        };
        t.hand_live = false;
        t.hand_ended_at = now;
        t.last_big_blind = t.dealt[hand.big_blind_seat()];
        if let Some(record) = hand.record() {
            let id = t.hand_id.unwrap_or_else(Uuid::new_v4);
            t.last_hand = Some(id);
            self.completed.push(CompletedHand {
                id,
                number: t.hand_number,
                table: Some(t.id),
                started_at: t.hand_started_at,
                ended_at: now,
                players: t
                    .dealt
                    .iter()
                    .map(|dealt| dealt.map(|e| self.entrants[e].player))
                    .collect(),
                record,
            });
        }
        for (seat, stack) in hand.stack_iter().enumerate() {
            let Some(entrant) = t.dealt[seat] else {
                continue;
            };
            let start_stack = std::mem::replace(&mut self.entrants[entrant].stack, stack);
            if stack == 0 {
                t.seats[seat] = None;
                self.pending_busts.push(Bust {
                    entrant,
                    ended_at: now,
                    start_stack,
                    table: t.id,
                    seat,
                });
            }
        }
    }

    /// Ranks queued busts, finishes the tournament if one player is left, and
    /// otherwise rebalances. Returns the settlement when finishing.
    fn after_change(&mut self) -> Option<Vec<Payout>> {
        self.flush_busts();
        if self.phase != Phase::Running {
            return None;
        }
        if self.alive() == 1 {
            return Some(self.finish());
        }
        self.rebalance();
        None
    }

    fn flush_busts(&mut self) {
        let mut busts = std::mem::take(&mut self.pending_busts);
        // Worst first: ended earlier, started smaller, then higher table/seat.
        busts.sort_by_key(|b| (b.ended_at, b.start_stack, Reverse((b.table, b.seat))));
        for bust in busts {
            self.entrants[bust.entrant].place = Some(self.entrants.len() - self.eliminated.len());
            self.eliminated.push(bust.entrant);
        }
    }

    fn finish(&mut self) -> Vec<Payout> {
        let champion = self
            .entrants
            .iter()
            .position(|e| e.place.is_none())
            .expect("one player remains");
        self.entrants[champion].place = Some(1);
        self.phase = Phase::Finished;
        let places = self.entrants.len();
        let prizes = split_prizes(self.prize_pool(), &self.config.payouts_bps, places);
        for entrant in &mut self.entrants {
            let place = entrant.place.expect("every place is assigned");
            entrant.prize = prizes.get(place - 1).copied().unwrap_or(0);
        }
        self.prizes()
    }

    fn finish_inactive(&mut self) -> Vec<Payout> {
        let survivors = self.alive();
        let prizes = split_prizes(
            self.prize_pool(),
            &self.config.payouts_bps,
            self.entrants.len(),
        );
        let remaining: u64 = prizes.iter().take(survivors).sum();
        let share = remaining / survivors as u64;
        let odd = (remaining % survivors as u64) as usize;
        let mut tied = 0;
        for e in &mut self.entrants {
            if let Some(place) = e.place {
                e.prize = prizes.get(place - 1).copied().unwrap_or(0);
            } else {
                // All surviving players tie for first. Registration order
                // breaks rounding ties only, not the tournament result.
                e.place = Some(1);
                e.prize = share + u64::from(tied < odd);
                tied += 1;
            }
        }
        self.phase = Phase::Finished;
        self.finished_inactive = true;
        // Finishing clears the agent flags on all surviving seats.
        for table in &mut self.tables {
            table.revision = None;
        }
        self.prizes()
    }

    fn prizes(&self) -> Vec<Payout> {
        self.standings()
            .into_iter()
            .filter(|s| s.prize > 0)
            .map(|s| Payout {
                player: s.player,
                chips: s.prize,
            })
            .collect()
    }

    fn rebalance(&mut self) {
        loop {
            self.tables.retain(|t| t.hand_live || t.count() > 0);
            if self.tables.len() < 2 {
                return;
            }
            let required = self.alive().div_ceil(MAX_SEATS);
            if self.tables.len() > required {
                let smallest_idle = (0..self.tables.len())
                    .filter(|&i| self.tables[i].idle())
                    .min_by_key(|&i| self.tables[i].count());
                if let Some(source) = smallest_idle {
                    self.break_table(source);
                    continue;
                }
            }
            let smallest = self.tables.iter().map(Table::count).min().unwrap_or(0);
            let donor = (0..self.tables.len())
                .filter(|&i| self.tables[i].idle() && self.tables[i].count() >= smallest + 2)
                .max_by_key(|&i| self.tables[i].count());
            let Some(donor) = donor else { return };
            let players: Vec<usize> = self.tables[donor].seats.iter().flatten().copied().collect();
            let mover = players[rng::below(players.len())];
            self.move_player(mover, donor);
        }
    }

    fn break_table(&mut self, source: usize) {
        let table = self.tables.remove(source);
        for entrant in table.seats.into_iter().flatten() {
            self.seat_at_smallest_table(entrant);
        }
    }

    /// Takes `entrant` out of table `from` and seats them at a smallest table.
    fn move_player(&mut self, entrant: usize, from: usize) {
        let seat = self.tables[from]
            .seat_of(entrant)
            .expect("player is seated");
        self.tables[from].seats[seat] = None;
        self.tables[from].revision = None;
        self.seat_at_smallest_table(entrant);
    }

    /// Random free seat at a random table among those with the fewest players.
    fn seat_at_smallest_table(&mut self, entrant: usize) {
        let smallest = self
            .tables
            .iter()
            .filter(|t| t.count() < MAX_SEATS)
            .map(Table::count)
            .min()
            .expect("rebalancing always leaves room");
        let candidates: Vec<usize> = (0..self.tables.len())
            .filter(|&i| self.tables[i].count() == smallest)
            .collect();
        let table = &mut self.tables[candidates[rng::below(candidates.len())]];
        let free: Vec<usize> = (0..table.seats.len())
            .filter(|&s| table.seats[s].is_none())
            .collect();
        table.seats[free[rng::below(free.len())]] = Some(entrant);
        table.revision = None;
    }
}

#[cfg(test)]
mod tests;
