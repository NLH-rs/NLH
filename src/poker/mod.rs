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
pub mod error;
mod evaluator;
pub mod rng;
#[cfg(test)]
mod test_util;
pub mod timing;
pub mod tournament;

pub use completed::CompletedHand;
pub use error::RuleError;
pub use timing::TableTiming;

/// Most seats a table may have (a rule of the game, not a tunable).
pub const MAX_SEATS: usize = 9;
