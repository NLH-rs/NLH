//! Balances, game escrow and game snapshots.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::{CachedSql, Result, StoreError, Tx, Withdrawal, to_i64, to_u64};
use crate::config::{AssetConfig, MAX_CHIPS, WithdrawalsConfig};

/// A persisted game document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Game id (table or tournament).
    pub id: String,
    /// `table`, `tournament`, ...
    pub kind: String,
    /// Serialized state.
    pub json: String,
    /// Monotonic state revision.
    pub revision: u64,
    /// Last write, Unix ms.
    pub updated_at: u64,
}

impl Tx<'_> {
    /// Chips of `asset` available to `account` (0 if none).
    pub fn balance(&self, account: &str, asset: &str) -> Result<u64> {
        let v: Option<i64> = self
            .conn()
            .query_row_cached(
                "SELECT chips FROM balances WHERE account = ?1 AND asset = ?2",
                [account, asset],
                |r| r.get(0),
            )
            .optional()?;
        v.map_or(Ok(0), to_u64)
    }

    /// All non-zero balances of an account, by asset id.
    pub fn balances(&self, account: &str) -> Result<BTreeMap<String, u64>> {
        let mut st = self.conn().prepare_cached(
            "SELECT asset, chips FROM balances WHERE account = ?1 AND chips > 0 ORDER BY asset",
        )?;
        let rows = st.query_map([account], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (asset, chips) = row?;
            out.insert(asset, to_u64(chips)?);
        }
        Ok(out)
    }

    /// Moves `chips` from the account's balance into the game's escrow.
    /// A game's escrow holds a single asset; a mismatch is a `Conflict`.
    pub fn game_debit(
        &self,
        account: &str,
        asset: &str,
        game: &str,
        chips: u64,
        now: u64,
    ) -> Result<()> {
        if chips == 0 {
            return Ok(());
        }
        let delta = to_i64(chips)?;
        if self.balance(account, asset)? < chips {
            return Err(StoreError::InsufficientFunds);
        }
        let held = self.escrow(game)?;
        held.checked_add(chips)
            .filter(|t| *t <= MAX_CHIPS)
            .ok_or(StoreError::AmountTooLarge)?;
        self.check_escrow_asset(game, asset)?;
        self.journal(account, asset, "game_debit", -delta, game, now)
    }

    /// Moves `chips` from the game's escrow back to the account's balance
    /// (cash-out, refund, prize). Does not trigger auto-withdrawal; see
    /// [`Tx::game_cash_out`].
    pub fn game_credit(
        &self,
        account: &str,
        asset: &str,
        game: &str,
        chips: u64,
        now: u64,
    ) -> Result<()> {
        self.escrow_credit(account, asset, game, chips, "game_credit", now)
    }

    /// Credits from escrow, including referral shares, have the same limits.
    pub(super) fn escrow_credit(
        &self,
        account: &str,
        asset: &str,
        game: &str,
        chips: u64,
        kind: &str,
        now: u64,
    ) -> Result<()> {
        if chips == 0 {
            return Ok(());
        }
        let delta = to_i64(chips)?;
        if self.escrow(game)? < chips {
            return Err(StoreError::InsufficientEscrow);
        }
        self.check_escrow_asset(game, asset)?;
        self.balance(account, asset)?
            .checked_add(chips)
            .filter(|t| *t <= MAX_CHIPS)
            .ok_or(StoreError::AmountTooLarge)?;
        self.journal(account, asset, kind, delta, game, now)
    }

    /// [`Tx::game_credit`] for chips the player earned or keeps (cash-out,
    /// tournament prize), then queues an automatic withdrawal in the same
    /// transaction when the account enabled it (see [`Tx::queue_auto_withdrawal`]).
    pub fn game_cash_out(
        &self,
        account: &str,
        asset: &AssetConfig,
        game: &str,
        chips: u64,
        policy: &WithdrawalsConfig,
        now: u64,
    ) -> Result<Option<Withdrawal>> {
        self.game_credit(account, &asset.id, game, chips, now)?;
        self.queue_auto_withdrawal(account, asset, chips, policy, now)
    }

    fn check_escrow_asset(&self, game: &str, asset: &str) -> Result<()> {
        let existing: Option<String> = self
            .conn()
            .query_row_cached("SELECT asset FROM escrow WHERE game = ?1", [game], |r| {
                r.get(0)
            })
            .optional()?;
        match existing {
            Some(a) if a != asset => Err(StoreError::Conflict(format!(
                "game {game} holds asset {a}, not {asset}"
            ))),
            _ => Ok(()),
        }
    }

    /// Chips currently escrowed for a game (0 if none).
    pub fn escrow(&self, game: &str) -> Result<u64> {
        let v: Option<i64> = self
            .conn()
            .query_row_cached("SELECT chips FROM escrow WHERE game = ?1", [game], |r| {
                r.get(0)
            })
            .optional()?;
        v.map_or(Ok(0), to_u64)
    }

    /// Asserts the game invariant: escrow equals the chips the game holds
    /// (stacks, pots, entry fees...). Call before committing a game mutation.
    pub fn check_escrow(&self, game: &str, expected: u64) -> Result<()> {
        let actual = self.escrow(game)?;
        if actual == expected {
            Ok(())
        } else {
            Err(StoreError::Invariant(format!(
                "game {game}: escrow {actual} != chips held by game {expected}"
            )))
        }
    }

    /// Inserts or replaces a game snapshot. The revision may not decrease.
    pub fn upsert_snapshot(
        &self,
        id: &str,
        kind: &str,
        json: &str,
        revision: u64,
        now: u64,
    ) -> Result<()> {
        let rev = to_i64(revision)?;
        let old: Option<i64> = self
            .conn()
            .query_row_cached(
                "SELECT revision FROM game_snapshots WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        if old.is_some_and(|o| o > rev) {
            return Err(StoreError::Conflict(format!(
                "snapshot {id}: revision would decrease"
            )));
        }
        self.conn().execute_cached(
            "INSERT INTO game_snapshots (id, kind, json, revision, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, json = excluded.json,
                 revision = excluded.revision, updated_at = excluded.updated_at",
            params![id, kind, json, rev, to_i64(now)?],
        )?;
        Ok(())
    }

    /// Loads snapshots (optionally of one kind), ordered by id, for startup recovery.
    pub fn load_snapshots(&self, kind: Option<&str>) -> Result<Vec<Snapshot>> {
        let mut st = self.conn().prepare_cached(
            "SELECT id, kind, json, revision, updated_at FROM game_snapshots
             WHERE (?1 IS NULL OR kind = ?1) ORDER BY id",
        )?;
        let rows = st.query_map([kind], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, kind, json, rev, at) = row?;
            out.push(Snapshot {
                id,
                kind,
                json,
                revision: to_u64(rev)?,
                updated_at: to_u64(at)?,
            });
        }
        Ok(out)
    }

    /// Deletes a finished game: its escrow must be empty. Removes the snapshot
    /// and the zero escrow row.
    pub fn close_game(&self, game: &str) -> Result<()> {
        let held = self.escrow(game)?;
        if held != 0 {
            return Err(StoreError::Invariant(format!(
                "game {game} closed with {held} chips in escrow"
            )));
        }
        self.conn()
            .execute_cached("DELETE FROM escrow WHERE game = ?1", [game])?;
        self.conn()
            .execute_cached("DELETE FROM game_snapshots WHERE id = ?1", [game])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    #[test]
    fn debit_credit_round_trip_with_snapshot() {
        let s = store();
        let a = account(&s, "alice");
        let b = account(&s, "bob");
        s.with_tx(|tx| {
            tx.game_debit(&a.id, "play", "t1", 400, 10)?;
            tx.game_debit(&b.id, "play", "t1", 600, 10)?;
            tx.upsert_snapshot("t1", "table", "{}", 1, 10)?;
            tx.check_escrow("t1", 1000)
        })
        .expect("seat");
        let (ba, esc) = s
            .with_read(|tx| Ok((tx.balance(&a.id, "play")?, tx.escrow("t1")?)))
            .expect("read");
        assert_eq!((ba, esc), (9600, 1000));
        s.with_tx(|tx| {
            tx.game_credit(&a.id, "play", "t1", 100, 20)?;
            tx.game_credit(&b.id, "play", "t1", 900, 20)?;
            tx.check_escrow("t1", 0)
        })
        .expect("cash out");
        assert_eq!(
            s.with_read(|tx| tx.balance(&b.id, "play")).expect("b"),
            10_300
        );
        s.with_tx(|tx| tx.close_game("t1")).expect("close");
        assert!(
            s.with_read(|tx| tx.load_snapshots(None))
                .expect("snaps")
                .is_empty()
        );
    }

    #[test]
    fn failure_rolls_back_ledger_and_snapshot_together() {
        let s = store();
        let a = account(&s, "alice");
        let r = s.with_tx(|tx| {
            tx.game_debit(&a.id, "play", "t1", 500, 10)?;
            tx.upsert_snapshot("t1", "table", "{\"x\":1}", 1, 10)?;
            tx.check_escrow("t1", 499) // runtime bug: state disagrees with ledger
        });
        assert!(matches!(r, Err(StoreError::Invariant(_))));
        assert_eq!(
            s.with_read(|tx| tx.balance(&a.id, "play")).expect("bal"),
            10_000
        );
        assert!(
            s.with_read(|tx| tx.load_snapshots(None))
                .expect("snaps")
                .is_empty()
        );
        assert_eq!(s.with_read(|tx| tx.escrow("t1")).expect("esc"), 0);
    }

    #[test]
    fn overdraw_and_over_credit_rejected() {
        let s = store();
        let a = account(&s, "alice");
        assert!(matches!(
            s.with_tx(|tx| tx.game_debit(&a.id, "play", "t1", 10_001, 1)),
            Err(StoreError::InsufficientFunds)
        ));
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "t1", 100, 1))
            .expect("debit");
        assert!(matches!(
            s.with_tx(|tx| tx.game_credit(&a.id, "play", "t1", 101, 1)),
            Err(StoreError::InsufficientEscrow)
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.game_credit(&a.id, "play", "other", 1, 1)),
            Err(StoreError::InsufficientEscrow)
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.game_debit(&a.id, "play", "t1", u64::MAX, 1)),
            Err(StoreError::AmountTooLarge)
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.close_game("t1")),
            Err(StoreError::Invariant(_))
        ));
        // zero amounts are no-ops
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "t1", 0, 1))
            .expect("zero");
    }

    #[test]
    fn escrow_holds_one_asset_and_triggers_back_it_up() {
        let s = store();
        let a = account(&s, "alice");
        fund(&s, &a.id, "eth", 5000, "trf-a");
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "t1", 10, 1))
            .expect("debit");
        assert!(matches!(
            s.with_tx(|tx| tx.game_debit(&a.id, "eth", "t1", 10, 1)),
            Err(StoreError::Conflict(_))
        ));
        // Even bypassing the Rust checks the database refuses.
        let r = s.with_tx(|tx| tx.journal(&a.id, "eth", "game_debit", -10, "t1", 1));
        assert!(r.is_err());
        let r = s.with_tx(|tx| tx.journal(&a.id, "play", "game_credit", 11, "t1", 1));
        assert!(r.is_err(), "credit beyond escrow violates CHECK");
    }

    #[test]
    fn journal_is_append_only_and_consistent() {
        let s = store();
        let a = account(&s, "alice");
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "t1", 50, 1))
            .expect("debit");
        for sql in [
            "UPDATE journal SET delta = 1",
            "DELETE FROM journal",
            "UPDATE balances SET chips = chips + 1000000 WHERE 0", // allowed no-op sanity
        ] {
            let r = s.with_tx(|tx| Ok(tx.conn().execute_cached(sql, [])?));
            if sql.starts_with("UPDATE balances") {
                assert!(r.is_ok());
            } else {
                assert!(r.is_err(), "{sql}");
            }
        }
        // balance == sum of journal
        let (bal, j): (i64, i64) = s
            .with_read(|tx| {
                Ok((
                    tx.conn()
                        .query_row_cached("SELECT chips FROM balances", [], |r| r.get(0))?,
                    tx.conn()
                        .query_row_cached("SELECT SUM(delta) FROM journal", [], |r| r.get(0))?,
                ))
            })
            .expect("sums");
        assert_eq!(bal, j);
        // duplicate play grant impossible
        let r = s.with_tx(|tx| tx.journal(&a.id, "play", "play_grant", 5, &a.id, 1));
        assert!(r.is_err());
    }

    #[test]
    fn snapshots_upsert_and_revision_monotonic() {
        let s = store();
        s.with_tx(|tx| {
            tx.upsert_snapshot("a", "table", "{}", 3, 1)?;
            tx.upsert_snapshot("b", "tournament", "{}", 1, 1)?;
            tx.upsert_snapshot("a", "table", "{\"n\":2}", 3, 2)
        })
        .expect("upsert");
        let all = s.with_read(|tx| tx.load_snapshots(None)).expect("all");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].json, "{\"n\":2}");
        assert_eq!(
            s.with_read(|tx| tx.load_snapshots(Some("tournament")))
                .expect("t")
                .len(),
            1
        );
        assert!(matches!(
            s.with_tx(|tx| tx.upsert_snapshot("a", "table", "{}", 2, 3)),
            Err(StoreError::Conflict(_))
        ));
    }

    #[test]
    fn cash_out_queues_auto_withdrawal_in_same_tx() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth");
        fund(&s, &a.id, "eth", 5000, "trf-1");
        s.with_tx(|tx| {
            tx.set_payout_settings(
                &a.id,
                Some("0x70997970c51812dc3a010c7d01b50e0d17dc79c8"),
                true,
                1,
            )
        })
        .expect("settings");
        s.with_tx(|tx| tx.game_debit(&a.id, "eth", "t1", 3000, 1))
            .expect("sit");
        let w = s
            .with_tx(|tx| {
                tx.game_cash_out(
                    &a.id,
                    &eth,
                    "t1",
                    3000,
                    &crate::config::WithdrawalsConfig::off(),
                    2,
                )
            })
            .expect("cash out")
            .expect("withdrawal queued");
        assert_eq!((w.chips, w.fee), (2990, 10));
        assert_eq!(
            s.with_read(|tx| tx.balance(&a.id, "eth")).expect("bal"),
            2000
        );
    }
}
