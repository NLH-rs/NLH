//! Treasury report and the global accounting invariant.
//!
//! Per asset:
//! `Σ balances + Σ escrow + Σ holds + Σ confirmed withdrawn chips + Σ house revenue
//!  == Σ credited deposits + Σ play grants`
//! where holds are `chips + fee` of pending/signed/broadcast withdrawals, a
//! confirmed withdrawal leaves the books as `chips` sent on chain plus its
//! `fee` booked as `withdrawal_fee` revenue, and rake and tournament fees move
//! from game escrow to revenue. A second check ties balances back to the
//! journal: `Σ balances == Σ journal deltas`.
//!
//! In JSON, every `u128` (sums and base units) is a decimal string and every
//! `u64` (counts) a number.

use std::collections::BTreeSet;

use serde::Serialize;

use super::{CachedSql, Result, StoreError, Tx, deposits::ser_u128, revenue::RevenueTotals};

/// Accounting totals of one asset (chips, except `dust` and
/// `rejected_base_units` in base units). All `u128` fields serialize as
/// decimal strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AssetTreasury {
    /// Asset id.
    pub asset: String,
    /// Deposits credited.
    #[serde(serialize_with = "ser_u128")]
    pub deposited: u128,
    /// Play starting balances granted.
    #[serde(serialize_with = "ser_u128")]
    pub granted: u128,
    /// Chips of confirmed withdrawals (sent on chain, without fees).
    #[serde(serialize_with = "ser_u128")]
    pub withdrawn: u128,
    /// Sum of account balances.
    #[serde(serialize_with = "ser_u128")]
    pub balances: u128,
    /// Sum of game escrow.
    #[serde(serialize_with = "ser_u128")]
    pub escrow: u128,
    /// Chips held by pending/signed/broadcast withdrawals (`chips + fee`).
    #[serde(serialize_with = "ser_u128")]
    pub holds: u128,
    /// House revenue so far, by kind.
    pub revenue: RevenueTotals,
    /// Count of pending/signed/broadcast withdrawals.
    pub open_withdrawals: u64,
    /// Total dust (base units) left on deposit receipts.
    #[serde(serialize_with = "ser_u128")]
    pub dust: u128,
    /// Deposits that could not be credited and were recorded as rejected.
    pub rejected_deposits: u64,
    /// Base units of the rejected deposits (held by the house, not credited).
    #[serde(serialize_with = "ser_u128")]
    pub rejected_base_units: u128,
    /// `balances + escrow + holds + withdrawn + revenue == deposited + granted`
    /// and balances match the journal.
    pub invariant_ok: bool,
}

/// All assets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreasuryReport {
    /// One entry per asset, sorted by id.
    pub assets: Vec<AssetTreasury>,
    /// All assets satisfy the invariant.
    pub invariant_ok: bool,
}

impl TreasuryReport {
    /// Errors with the offending assets when the invariant fails.
    pub fn ensure_ok(&self) -> Result<()> {
        let bad: Vec<&str> = self
            .assets
            .iter()
            .filter(|a| !a.invariant_ok)
            .map(|a| a.asset.as_str())
            .collect();
        if bad.is_empty() {
            Ok(())
        } else {
            Err(StoreError::Invariant(format!(
                "treasury invariant failed for asset(s): {}",
                bad.join(", ")
            )))
        }
    }
}

impl Tx<'_> {
    /// Computes the report for all assets seen in the database plus `configured`.
    pub fn treasury_report(&self, configured: &[&str]) -> Result<TreasuryReport> {
        let mut ids: BTreeSet<String> = configured.iter().map(|s| (*s).to_string()).collect();
        for table in [
            "journal",
            "escrow",
            "balances",
            "withdrawals",
            "revenue",
            "receipts",
        ] {
            let mut st = self
                .conn()
                .prepare_cached(&format!("SELECT DISTINCT asset FROM {table}"))?;
            for a in st.query_map([], |r| r.get::<_, String>(0))? {
                ids.insert(a?);
            }
        }
        let mut assets = Vec::with_capacity(ids.len());
        for id in ids {
            assets.push(self.asset_treasury(&id)?);
        }
        let invariant_ok = assets.iter().all(|a| a.invariant_ok);
        Ok(TreasuryReport {
            assets,
            invariant_ok,
        })
    }

    /// Fails with [`StoreError::Invariant`] when any asset's accounting is off.
    pub fn check_treasury(&self, configured: &[&str]) -> Result<TreasuryReport> {
        let r = self.treasury_report(configured)?;
        r.ensure_ok()?;
        Ok(r)
    }

    fn asset_treasury(&self, asset: &str) -> Result<AssetTreasury> {
        let p: &[&dyn rusqlite::ToSql] = &[&asset];
        let deposited = self.sum_u128(
            "delta",
            "FROM journal WHERE asset = ?1 AND kind = 'deposit'",
            p,
        )?;
        let granted = self.sum_u128(
            "delta",
            "FROM journal WHERE asset = ?1 AND kind = 'play_grant'",
            p,
        )?;
        let balances = self.sum_u128("chips", "FROM balances WHERE asset = ?1", p)?;
        let escrow = self.sum_u128("chips", "FROM escrow WHERE asset = ?1", p)?;
        let live =
            "FROM withdrawals WHERE asset = ?1 AND status IN ('pending', 'signed', 'broadcast')";
        let done = "FROM withdrawals WHERE asset = ?1 AND status = 'confirmed'";
        let holds = self.sum_u128("chips", live, p)? + self.sum_u128("fee", live, p)?;
        let withdrawn = self.sum_u128("chips", done, p)?;
        let revenue = self.revenue_totals(asset, None)?;
        let open: i64 =
            self.conn()
                .query_row_cached(&format!("SELECT COUNT(*) {live}"), p, |r| r.get(0))?;
        let credited = self.sum_u128("delta", "FROM journal WHERE asset = ?1 AND delta > 0", p)?;
        let debited = self.sum_u128("-delta", "FROM journal WHERE asset = ?1 AND delta < 0", p)?;

        let mut dust = 0u128;
        let mut st = self
            .conn()
            .prepare_cached("SELECT dust FROM receipts WHERE asset = ?1 AND dust <> '0'")?;
        for d in st.query_map(p, |r| r.get::<_, String>(0))? {
            let d: u128 = d?
                .parse()
                .map_err(|_| StoreError::Invariant("bad dust in database".into()))?;
            dust = dust.saturating_add(d);
        }

        let mut rejected_deposits = 0u64;
        let mut rejected_base_units = 0u128;
        let mut st = self.conn().prepare_cached(
            "SELECT amount FROM receipts WHERE asset = ?1 AND status = 'rejected'",
        )?;
        for amount in st.query_map(p, |r| r.get::<_, String>(0))? {
            let amount: u128 = amount?
                .parse()
                .map_err(|_| StoreError::Invariant("bad amount in database".into()))?;
            rejected_deposits += 1;
            rejected_base_units = rejected_base_units.saturating_add(amount);
        }

        // `None` on overflow, which can only mean corrupted data.
        let lhs = [balances, escrow, holds, withdrawn, revenue.total]
            .into_iter()
            .try_fold(0u128, u128::checked_add);
        let rhs = deposited.checked_add(granted);
        let journal_net = credited.checked_sub(debited);
        // Σ balances == Σ journal deltas − (chips moved into escrow and holds net of refunds)
        let journal_ok = journal_net.is_some_and(|net| {
            // net = balances (journal deltas are exactly what the trigger applied)
            net == balances
        });
        Ok(AssetTreasury {
            asset: asset.to_string(),
            deposited,
            granted,
            withdrawn,
            balances,
            escrow,
            holds,
            revenue,
            open_withdrawals: u64::try_from(open).unwrap_or(0),
            dust,
            rejected_deposits,
            rejected_base_units,
            invariant_ok: lhs.is_some() && lhs == rhs && journal_ok,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{WithdrawalStatus, fixtures::*};

    const DEST: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    #[test]
    fn invariant_holds_through_the_whole_lifecycle() {
        let s = store();
        let (a, b) = (account(&s, "alice"), account(&s, "bob"));
        let eth = asset("eth");
        let check = |label: &str| {
            s.with_read(|tx| tx.check_treasury(&["eth", "play", "usdt"]))
                .unwrap_or_else(|e| panic!("{label}: {e}"))
        };
        check("empty");
        fund(&s, &a.id, "eth", 20_000, "t1");
        fund(&s, &b.id, "eth", 10_000, "t2");
        check("deposits");
        s.with_tx(|tx| {
            tx.game_debit(&a.id, "eth", "g1", 5000, 1)?;
            tx.game_debit(&b.id, "eth", "g1", 4000, 1)?;
            tx.game_debit(&a.id, "play", "g2", 100, 1)
        })
        .expect("seat");
        let r = check("in game");
        let e = r.assets.iter().find(|x| x.asset == "eth").expect("eth");
        assert_eq!((e.escrow, e.balances, e.holds), (9000, 21_000, 0));
        let w1 = s
            .with_tx(|tx| {
                tx.request_withdrawal(
                    &a.id,
                    &eth,
                    3000,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    2,
                )
            })
            .expect("w1");
        let w2 = s
            .with_tx(|tx| {
                tx.request_withdrawal(
                    &b.id,
                    &eth,
                    1000,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    2,
                )
            })
            .expect("w2");
        let e = check("holds")
            .assets
            .into_iter()
            .find(|x| x.asset == "eth")
            .expect("eth");
        assert_eq!((e.holds, e.open_withdrawals), (4020, 2));
        s.with_tx(|tx| tx.cancel_withdrawal(&b.id, &w2.id, 3))
            .expect("cancel");
        s.with_tx(|tx| {
            tx.mark_signed(&w1.id, 0, &[1], "0x01", 3)?;
            tx.mark_broadcast(&w1.id, 3)?;
            tx.mark_confirmed(&w1.id, 5, 4)
        })
        .expect("confirm");
        s.with_tx(|tx| {
            tx.game_credit(&a.id, "eth", "g1", 6000, 5)?;
            tx.game_credit(&b.id, "eth", "g1", 3000, 5)
        })
        .expect("settle");
        let e = check("settled")
            .assets
            .into_iter()
            .find(|x| x.asset == "eth")
            .expect("eth");
        assert_eq!(
            (
                e.deposited,
                e.withdrawn,
                e.revenue.withdrawal_fee,
                e.escrow,
                e.holds
            ),
            (30_000, 3000, 10, 0, 0)
        );
        assert_eq!(e.revenue.total, 10);
        assert_eq!(e.balances, 30_000 - 3010);
        // a failed payout refunds, a confirmed one stays withdrawn
        let w3 = s
            .with_tx(|tx| {
                tx.request_withdrawal(
                    &a.id,
                    &eth,
                    1000,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    6,
                )
            })
            .expect("w3");
        s.with_tx(|tx| tx.mark_failed(&w3.id, "x", 7))
            .expect("fail");
        check("failed");
        assert_eq!(
            s.with_read(|tx| tx.count_withdrawals(WithdrawalStatus::Failed))
                .expect("n"),
            1
        );
    }

    #[test]
    fn invariant_detects_tampering() {
        let s = store();
        let a = account(&s, "alice");
        fund(&s, &a.id, "eth", 100, "t1");
        // Simulate corruption: inflate a balance behind the ledger's back.
        s.with_tx(|tx| {
            tx.conn().execute_cached(
                "UPDATE balances SET chips = chips + 1 WHERE asset = 'eth'",
                [],
            )?;
            Ok(())
        })
        .expect("tamper");
        let err = s
            .with_read(|tx| tx.check_treasury(&[]))
            .expect_err("detected");
        assert!(matches!(err, StoreError::Invariant(m) if m.contains("eth")));
        let r = s.with_read(|tx| tx.treasury_report(&[])).expect("report");
        assert!(!r.invariant_ok);
    }

    #[test]
    fn dust_is_reported() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth");
        s.with_tx(|tx| {
            tx.credit_deposit(
                &eth,
                &crate::store::DepositInput {
                    transfer: "t",
                    account: &a.id,
                    amount: 1_000_000_000_007,
                    tx: "0x",
                    block_height: 1,
                    block_hash: "0x",
                },
                1,
            )
        })
        .expect("deposit");
        let r = s.with_read(|tx| tx.check_treasury(&["eth"])).expect("ok");
        assert_eq!(
            r.assets
                .iter()
                .find(|x| x.asset == "eth")
                .expect("eth")
                .dust,
            7
        );
    }
}
