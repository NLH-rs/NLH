//! House revenue: the append-only `revenue` table.
//!
//! Three kinds of chips end up with the house:
//! * `rake` taken from cash-game pots and `tournament_fee` taken at the start
//!   of a tournament leave the game's escrow ([`Tx::game_revenue`]); the
//!   runtime books them in the same transaction that persists the game.
//! * `withdrawal_fee` is booked by a database trigger in the statement that
//!   confirms a withdrawal; a failed or cancelled withdrawal refunds its fee
//!   with the chips instead.

use serde::Serialize;

use super::{CachedSql, Result, StoreError, Tx, deposits::ser_u128, to_i64};

/// Why chips became house revenue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RevenueKind {
    /// Taken from a cash-game pot at settlement.
    Rake,
    /// House share of tournament buy-ins, taken when play starts.
    TournamentFee,
    /// Fee of a confirmed withdrawal.
    WithdrawalFee,
}

impl RevenueKind {
    /// The value stored in the `kind` column.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rake => "rake",
            Self::TournamentFee => "tournament_fee",
            Self::WithdrawalFee => "withdrawal_fee",
        }
    }
}

/// House revenue of one asset, in chips, as decimal strings in JSON (totals
/// are `u128` sums and may exceed what a JSON number holds exactly).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RevenueTotals {
    /// Cash-game rake.
    #[serde(serialize_with = "ser_u128")]
    pub rake: u128,
    /// Tournament fees.
    #[serde(serialize_with = "ser_u128")]
    pub tournament_fee: u128,
    /// Withdrawal fees of confirmed withdrawals.
    #[serde(serialize_with = "ser_u128")]
    pub withdrawal_fee: u128,
    /// Sum of the three.
    #[serde(serialize_with = "ser_u128")]
    pub total: u128,
}

/// [`RevenueTotals`] of one asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AssetRevenue {
    /// Asset id.
    pub asset: String,
    /// Chips by kind.
    #[serde(flatten)]
    pub totals: RevenueTotals,
}

impl Tx<'_> {
    /// Moves `chips` from the game's escrow to house revenue (`Rake` or
    /// `TournamentFee`). The game's escrow must hold at least that much, in
    /// the same asset.
    pub fn game_revenue(
        &self,
        game: &str,
        asset: &str,
        kind: RevenueKind,
        chips: u64,
        now: u64,
    ) -> Result<()> {
        if kind == RevenueKind::WithdrawalFee {
            return Err(StoreError::Invalid(
                "withdrawal fees are booked when the withdrawal confirms".into(),
            ));
        }
        if chips == 0 {
            return Ok(());
        }
        let amount = to_i64(chips)?;
        if self.escrow(game)? < chips {
            return Err(StoreError::InsufficientEscrow);
        }
        self.conn().execute_cached(
            "INSERT INTO revenue (asset, kind, chips, ref, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![asset, kind.as_str(), amount, game, to_i64(now)?],
        )?;
        Ok(())
    }

    /// Revenue per asset (optionally of one asset), counting only bookings made
    /// at or after `since` (Unix ms). Assets without revenue appear with zeros
    /// when named in `include`.
    pub fn revenue(
        &self,
        asset: Option<&str>,
        since: Option<u64>,
        include: &[&str],
    ) -> Result<Vec<AssetRevenue>> {
        let mut ids: std::collections::BTreeSet<String> = include
            .iter()
            .filter(|id| asset.is_none_or(|a| a == **id))
            .map(|id| (*id).to_owned())
            .collect();
        let mut st = self.conn().prepare_cached(
            "SELECT DISTINCT asset FROM revenue WHERE (?1 IS NULL OR asset = ?1)",
        )?;
        for id in st.query_map([asset], |r| r.get::<_, String>(0))? {
            ids.insert(id?);
        }
        ids.into_iter()
            .map(|id| {
                Ok(AssetRevenue {
                    totals: self.revenue_totals(&id, since)?,
                    asset: id,
                })
            })
            .collect()
    }

    /// Revenue of one asset by kind.
    pub fn revenue_totals(&self, asset: &str, since: Option<u64>) -> Result<RevenueTotals> {
        let since = to_i64(since.unwrap_or(0))?;
        let sum = |kind: RevenueKind| {
            self.sum_u128(
                "chips",
                "FROM revenue WHERE asset = ?1 AND kind = ?2 AND created_at >= ?3",
                &[&asset, &kind.as_str(), &since],
            )
        };
        let (rake, tournament_fee, withdrawal_fee) = (
            sum(RevenueKind::Rake)?,
            sum(RevenueKind::TournamentFee)?,
            sum(RevenueKind::WithdrawalFee)?,
        );
        let total = rake
            .checked_add(tournament_fee)
            .and_then(|t| t.checked_add(withdrawal_fee))
            .ok_or_else(|| StoreError::Invariant("revenue total overflows u128".into()))?;
        Ok(RevenueTotals {
            rake,
            tournament_fee,
            withdrawal_fee,
            total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    const DEST: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    #[test]
    fn game_revenue_leaves_escrow_and_keeps_the_invariant() {
        let s = store();
        let a = account(&s, "alice");
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "g1", 1000, 1))
            .expect("seat");
        s.with_tx(|tx| {
            tx.game_revenue("g1", "play", RevenueKind::Rake, 30, 2)?;
            tx.game_revenue("g1", "play", RevenueKind::Rake, 0, 2)?; // zero is a no-op
            tx.game_revenue("g1", "play", RevenueKind::TournamentFee, 70, 3)?;
            tx.check_escrow("g1", 900)
        })
        .expect("book");
        let totals = s
            .with_read(|tx| tx.revenue_totals("play", None))
            .expect("totals");
        assert_eq!(
            totals,
            RevenueTotals {
                rake: 30,
                tournament_fee: 70,
                withdrawal_fee: 0,
                total: 100
            }
        );
        // `since` counts bookings at or after the time given.
        let late = s
            .with_read(|tx| tx.revenue_totals("play", Some(3)))
            .expect("late");
        assert_eq!((late.rake, late.tournament_fee), (0, 70));
        s.with_read(|tx| tx.check_treasury(&["play"]))
            .expect("invariant");
        let all = s
            .with_read(|tx| tx.revenue(None, None, &["eth"]))
            .expect("all");
        assert_eq!(
            all.iter().map(|r| r.asset.as_str()).collect::<Vec<_>>(),
            ["eth", "play"]
        );
        let one = s
            .with_read(|tx| tx.revenue(Some("eth"), None, &["eth", "play"]))
            .expect("one");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].totals, RevenueTotals::default());
    }

    #[test]
    fn game_revenue_is_checked_against_the_escrow() {
        let s = store();
        let a = account(&s, "alice");
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "g1", 100, 1))
            .expect("seat");
        assert!(matches!(
            s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::Rake, 101, 2)),
            Err(StoreError::InsufficientEscrow)
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.game_revenue("nobody", "play", RevenueKind::Rake, 1, 2)),
            Err(StoreError::InsufficientEscrow)
        ));
        // The database refuses revenue booked against another asset's escrow.
        assert!(
            s.with_tx(|tx| tx.game_revenue("g1", "eth", RevenueKind::Rake, 1, 2))
                .is_err()
        );
        assert!(matches!(
            s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::WithdrawalFee, 1, 2)),
            Err(StoreError::Invalid(_))
        ));
        // A tournament starts once.
        s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::TournamentFee, 5, 2))
            .expect("first");
        assert!(
            s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::TournamentFee, 5, 3))
                .is_err()
        );
        assert_eq!(s.with_read(|tx| tx.escrow("g1")).expect("escrow"), 95);
    }

    #[test]
    fn revenue_is_append_only() {
        let s = store();
        let a = account(&s, "alice");
        s.with_tx(|tx| {
            tx.game_debit(&a.id, "play", "g1", 100, 1)?;
            tx.game_revenue("g1", "play", RevenueKind::Rake, 5, 2)
        })
        .expect("book");
        for sql in ["DELETE FROM revenue", "UPDATE revenue SET chips = 99"] {
            assert!(
                s.with_tx(|tx| Ok(tx.conn().execute_cached(sql, [])?))
                    .is_err(),
                "{sql}"
            );
        }
    }

    #[test]
    fn a_confirmed_withdrawal_books_its_fee_and_a_failed_one_refunds_it() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth"); // withdrawal_fee = 10
        fund(&s, &a.id, "eth", 10_000, "t1");
        let w1 = s
            .with_tx(|tx| tx.request_withdrawal(&a.id, &eth, 1000, Some(DEST), 2))
            .expect("w1");
        let w2 = s
            .with_tx(|tx| tx.request_withdrawal(&a.id, &eth, 1500, Some(DEST), 2))
            .expect("w2");
        let w3 = s
            .with_tx(|tx| tx.request_withdrawal(&a.id, &eth, 1500, Some(DEST), 2))
            .expect("w3");
        let fees = |s: &crate::store::Store| {
            s.with_read(|tx| tx.revenue_totals("eth", None))
                .expect("totals")
                .withdrawal_fee
        };
        assert_eq!(fees(&s), 0, "holds are not revenue yet");
        s.with_tx(|tx| {
            tx.mark_signed(&w1.id, 0, &[1], "0x01", 3)?;
            tx.mark_broadcast(&w1.id, 3)?;
            tx.mark_confirmed(&w1.id, 9, 4)?;
            tx.mark_signed(&w2.id, 1, &[2], "0x02", 3)?;
            tx.mark_failed(&w2.id, "reverted", 4)?;
            tx.cancel_withdrawal(&a.id, &w3.id, 4).map(|_| ())
        })
        .expect("lifecycle");
        assert_eq!(fees(&s), 10);
        let r = s
            .with_read(|tx| tx.check_treasury(&["eth"]))
            .expect("invariant");
        let e = r.assets.iter().find(|x| x.asset == "eth").expect("eth");
        assert_eq!((e.withdrawn, e.holds, e.revenue.total), (1000, 0, 10));
        // Once per withdrawal: the unique index also guards the trigger.
        assert!(
            s.with_tx(|tx| {
                Ok(tx.conn().execute_cached(
                    "INSERT INTO revenue (asset, kind, chips, ref, created_at)
                     VALUES ('eth', 'withdrawal_fee', 10, ?1, 5)",
                    [&w1.id],
                )?)
            })
            .is_err()
        );
    }

    #[test]
    fn revenue_breaks_the_invariant_when_it_is_not_backed_by_escrow() {
        let s = store();
        let a = account(&s, "alice");
        fund(&s, &a.id, "eth", 100, "t1");
        // A booking that bypasses the escrow trigger (a withdrawal fee with no
        // withdrawal) must be caught by the invariant.
        s.with_tx(|tx| {
            Ok(tx.conn().execute_cached(
                "INSERT INTO revenue (asset, kind, chips, ref, created_at)
                 VALUES ('eth', 'withdrawal_fee', 1, 'phantom', 1)",
                [],
            )?)
        })
        .expect("insert");
        assert!(s.with_read(|tx| tx.check_treasury(&["eth"])).is_err());
    }
}
