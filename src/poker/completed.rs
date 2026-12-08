//! The hand a table finished, as it leaves the pure rules for the history.

use uuid::Uuid;

use super::engine::HandRecord;

/// A finished hand with the identity of everyone dealt into it.
///
/// Tables queue these as hands end; the runtime drains them (see
/// `CashTable::take_completed` and `Tournament::take_completed`) and stores
/// them in the same transaction that persists the table, so the history can
/// never contain a hand the game did not commit, nor miss one it did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedHand {
    /// Hand id, assigned when the hand was dealt.
    pub id: Uuid,
    /// Hand number at its table (1 for the first).
    pub number: u64,
    /// Tournament table number; `None` at cash tables.
    pub table: Option<u32>,
    /// When the hand was dealt (Unix ms).
    pub started_at: u64,
    /// When the hand ended (Unix ms).
    pub ended_at: u64,
    /// Who was dealt in, by seat index (`None` for seats that were not).
    pub players: Vec<Option<Uuid>>,
    /// Blinds, actions, cards, pots.
    pub record: HandRecord,
}
