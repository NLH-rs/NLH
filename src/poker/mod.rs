//! Pure poker domain: no I/O, no async, no clock, no storage.
//!
//! * [`engine`] - one hand of no-limit hold'em ([`engine::Hand`]).
//! * [`cash`] - a cash table with seats, rebuys, timeouts and auto-dealing
//!   ([`cash::CashTable`]).
//! * [`tournament`] - a multi-table tournament with blind levels, rebalancing
//!   and prizes ([`tournament::Tournament`]).
//! * [`CompletedHand`] - what a table hands to the runtime when a hand ends.
//! * [`rng`] - the single source of randomness (OS entropy).
//! * [`timing`] - pacing parameters passed in by the runtime.
//! * [`error`] - the typed [`RuleError`].
//!
//! # Contract with the runtime
//! * Time is an explicit `now: u64` in Unix milliseconds; nothing here reads a
//!   clock. Drive tables with `tick(now, &TableTiming)`.
//! * Chips are `u64`. Every call that releases chips back to a player returns
//!   them explicitly (`CashOut`, `Payout`) so the caller can credit its ledger
//!   in the same transaction that persists the snapshot.
//! * All state types derive `Serialize`/`Deserialize` for snapshots (decks
//!   included). View types never contain the deck, and a hole card appears only
//!   in the view of its owner (or at showdown for hands that reach one).
//! * Revisions/versioning belong to the runtime; views carry no revision.

pub mod cash;
mod completed;
pub mod engine;
pub(crate) mod equity;
pub mod error;
pub(crate) mod evaluator;
pub mod rng;
#[cfg(test)]
mod testutil;
pub mod timing;
pub mod tournament;

pub use completed::CompletedHand;
pub use error::RuleError;
pub use timing::TableTiming;

/// Identifies one turn at a table: who is to act is told by the caller; this
/// says *which* of that player's turns it is. It differs between any two turns
/// of the same player, so a change of mark means "a new turn began" (used to
/// wake long polls, see `crate::notify::Topic::Turn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnMark {
    /// Tournament table number (0 at cash tables).
    pub table: u32,
    /// The hand being played.
    pub hand: u64,
    /// When the actor's clock started (Unix ms).
    pub since: u64,
}

/// Most seats a table may have (a rule of the game, not a tunable).
pub const MAX_SEATS: usize = 9;
