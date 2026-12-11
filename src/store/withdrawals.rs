//! Withdrawals: request, cancel, auto-withdraw, and the payout state machine.
//!
//! The database enforces the status machine and the money movements: inserting
//! a withdrawal journals a `withdrawal_hold` of `chips + fee`; moving it to
//! `cancelled` or `failed` journals the `withdrawal_refund` of the same amount.

use std::{fmt, str::FromStr};

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::{CachedSql, Result, StoreError, Tx, deposits::ser_u128, to_i64, to_u64};
use crate::{
    chain::address::{normalize_address, to_lower_hex},
    config::{AssetConfig, MAX_CHIPS},
};

/// Withdrawal lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WithdrawalStatus {
    /// Funds held, waiting for the payout worker.
    Pending,
    /// Signed transaction persisted (may or may not be broadcast yet).
    Signed,
    /// Broadcast, waiting for confirmations.
    Broadcast,
    /// Final: paid out.
    Confirmed,
    /// Final: not paid, hold refunded.
    Failed,
    /// Final: cancelled by the user while pending, hold refunded.
    Cancelled,
}

impl WithdrawalStatus {
    /// Database / API spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Signed => "signed",
            Self::Broadcast => "broadcast",
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for WithdrawalStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WithdrawalStatus {
    type Err = StoreError;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "pending" => Self::Pending,
            "signed" => Self::Signed,
            "broadcast" => Self::Broadcast,
            "confirmed" => Self::Confirmed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            other => {
                return Err(StoreError::Invalid(format!(
                    "unknown withdrawal status {other:?}"
                )));
            }
        })
    }
}

/// A withdrawal row. `raw_tx` is internal and not serialized.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Withdrawal {
    /// UUID.
    pub id: String,
    /// FIFO sequence number.
    #[serde(skip)]
    pub seq: u64,
    /// Owner.
    pub account: String,
    /// Asset id.
    pub asset: String,
    /// EIP-155 id of the chain the withdrawal is paid on.
    #[serde(rename = "chain_id")]
    pub chain: u64,
    /// Chips sent (excluding the fee).
    pub chips: u64,
    /// Chips kept by the house.
    pub fee: u64,
    /// Base units sent on chain.
    #[serde(serialize_with = "ser_u128")]
    pub amount: u128,
    /// Destination (lowercase `0x`).
    pub address: String,
    /// Status.
    pub status: WithdrawalStatus,
    /// Payout nonce once signed.
    pub nonce: Option<u64>,
    /// Signed transaction (`0x` hex) once signed.
    #[serde(skip)]
    pub raw_tx: Option<String>,
    /// Transaction hash once signed.
    pub tx_hash: Option<String>,
    /// Failure reason.
    pub error: Option<String>,
    /// Block of confirmation.
    pub block: Option<u64>,
    /// Creation time, Unix ms.
    pub created_at: u64,
    /// Last change, Unix ms.
    pub updated_at: u64,
}

impl Withdrawal {
    /// Chips debited from the balance for this withdrawal (`chips + fee`).
    pub fn held(&self) -> u64 {
        self.chips.saturating_add(self.fee)
    }
}

const COLS: &str = "id, seq, account, asset, chips, fee, amount, address, status, nonce, raw_tx, tx_hash, error, block, created_at, updated_at, chain";

fn read(r: &Row<'_>) -> Result<Withdrawal> {
    let opt = |v: Option<i64>| v.map(to_u64).transpose();
    let amount: String = r.get(6)?;
    Ok(Withdrawal {
        id: r.get(0)?,
        seq: to_u64(r.get(1)?)?,
        account: r.get(2)?,
        asset: r.get(3)?,
        chain: to_u64(r.get(16)?)?,
        chips: to_u64(r.get(4)?)?,
        fee: to_u64(r.get(5)?)?,
        amount: amount
            .parse()
            .map_err(|_| StoreError::Invariant("bad withdrawal amount".into()))?,
        address: r.get(7)?,
        status: r.get::<_, String>(8)?.parse()?,
        nonce: opt(r.get(9)?)?,
        raw_tx: r.get(10)?,
        tx_hash: r.get(11)?,
        error: r.get(12)?,
        block: opt(r.get(13)?)?,
        created_at: to_u64(r.get(14)?)?,
        updated_at: to_u64(r.get(15)?)?,
    })
}

impl Tx<'_> {
    fn query_withdrawals(
        &self,
        sql_tail: &str,
        p: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<Withdrawal>> {
        let mut st = self
            .conn()
            .prepare_cached(&format!("SELECT {COLS} FROM withdrawals {sql_tail}"))?;
        let mut rows = st.query(p)?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(read(r)?);
        }
        Ok(out)
    }

    /// Withdrawal by id.
    pub fn withdrawal(&self, id: &str) -> Result<Option<Withdrawal>> {
        Ok(self.query_withdrawals("WHERE id = ?1", &[&id])?.pop())
    }

    /// Withdrawal by id, only if it belongs to `account`.
    pub fn withdrawal_of(&self, account: &str, id: &str) -> Result<Option<Withdrawal>> {
        Ok(self.withdrawal(id)?.filter(|w| w.account == account))
    }

    /// An account's withdrawals, newest first.
    pub fn list_withdrawals(&self, account: &str, limit: u32) -> Result<Vec<Withdrawal>> {
        self.query_withdrawals(
            "WHERE account = ?1 ORDER BY seq DESC LIMIT ?2",
            &[&account, &i64::from(limit)],
        )
    }

    /// Admin listing by status (all statuses when `None`), newest first.
    pub fn list_withdrawals_by_status(
        &self,
        status: Option<WithdrawalStatus>,
        limit: u32,
    ) -> Result<Vec<Withdrawal>> {
        let s = status.map(WithdrawalStatus::as_str);
        self.query_withdrawals(
            "WHERE (?1 IS NULL OR status = ?1) ORDER BY seq DESC LIMIT ?2",
            &[&s, &i64::from(limit)],
        )
    }

    /// Requests a withdrawal: validates asset, address and limits, then holds
    /// `chips + fee` from the balance (status `pending`).
    pub fn request_withdrawal(
        &self,
        account: &str,
        asset: &AssetConfig,
        chips: u64,
        address: Option<&str>,
        now: u64,
    ) -> Result<Withdrawal> {
        let unit = asset.unit_value();
        if !asset.is_onchain() || unit == 0 || asset.chain.is_none() {
            return Err(StoreError::Invalid(format!(
                "asset {} cannot be withdrawn",
                asset.id
            )));
        }
        if chips < asset.min_withdrawal || chips > asset.max_withdrawal {
            return Err(StoreError::Invalid(format!(
                "chips must be between {} and {}",
                asset.min_withdrawal, asset.max_withdrawal
            )));
        }
        let acct = self.account(account)?.ok_or(StoreError::NotFound)?;
        let address = match address.or(acct.payout_address.as_deref()) {
            Some(a) => {
                normalize_address(a).map_err(|e| StoreError::Invalid(format!("address: {e}")))?
            }
            None => {
                return Err(StoreError::Invalid(
                    "no address given and no payout address saved".into(),
                ));
            }
        };
        if address == to_lower_hex(&alloy_primitives::Address::ZERO) {
            return Err(StoreError::Invalid(
                "address: the zero address is not allowed".into(),
            ));
        }
        self.insert_withdrawal(account, asset, chips, unit, &address, now)
    }

    fn insert_withdrawal(
        &self,
        account: &str,
        asset: &AssetConfig,
        chips: u64,
        unit: u128,
        address: &str,
        now: u64,
    ) -> Result<Withdrawal> {
        let fee = asset.withdrawal_fee;
        let held = chips
            .checked_add(fee)
            .filter(|h| *h <= MAX_CHIPS)
            .ok_or(StoreError::AmountTooLarge)?;
        let amount = u128::from(chips)
            .checked_mul(unit)
            .ok_or(StoreError::AmountTooLarge)?;
        if self.balance(account, &asset.id)? < held {
            return Err(StoreError::InsufficientFunds);
        }
        let chain = to_i64(
            asset
                .chain
                .ok_or_else(|| StoreError::Invalid(format!("asset {} has no chain", asset.id)))?,
        )?;
        let id = uuid::Uuid::new_v4().to_string();
        self.conn().execute_cached(
            "INSERT INTO withdrawals (id, account, asset, chain, chips, fee, amount, address, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?9)",
            params![id, account, asset.id, chain, to_i64(chips)?, to_i64(fee)?, amount.to_string(), address, to_i64(now)?],
        )?;
        self.touch(account);
        self.withdrawal(&id)?.ok_or(StoreError::NotFound)
    }

    /// Auto-withdraw hook, call in the same transaction that returned `returned`
    /// chips of `asset` to the balance (cash-out or tournament prize).
    ///
    /// Queues a withdrawal when the asset is withdrawable, the account enabled
    /// auto-withdraw with a payout address and `returned - fee >= min_withdrawal`.
    /// The amount sent is `min(returned - fee, max_withdrawal)`; the fee is
    /// charged on top, so it never exceeds `returned`.
    pub fn queue_auto_withdrawal(
        &self,
        account: &str,
        asset: &AssetConfig,
        returned: u64,
        now: u64,
    ) -> Result<Option<Withdrawal>> {
        let unit = asset.unit_value();
        if !asset.is_onchain() || unit == 0 || asset.chain.is_none() {
            return Ok(None);
        }
        let Some(acct) = self.account(account)? else {
            return Ok(None);
        };
        let (true, Some(address)) = (acct.auto_withdraw, acct.payout_address) else {
            return Ok(None);
        };
        let Some(spendable) = returned.checked_sub(asset.withdrawal_fee) else {
            return Ok(None);
        };
        let send = spendable.min(asset.max_withdrawal);
        if send < asset.min_withdrawal {
            return Ok(None);
        }
        self.insert_withdrawal(account, asset, send, unit, &address, now)
            .map(Some)
    }

    /// Cancels a `pending` withdrawal of `account` and refunds the hold.
    pub fn cancel_withdrawal(&self, account: &str, id: &str, now: u64) -> Result<Withdrawal> {
        let w = self
            .withdrawal_of(account, id)?
            .ok_or(StoreError::NotFound)?;
        if w.status != WithdrawalStatus::Pending {
            return Err(StoreError::Conflict(format!(
                "withdrawal is {}, only pending can be cancelled",
                w.status
            )));
        }
        self.set_status(id, WithdrawalStatus::Cancelled, now, None)?;
        self.withdrawal(id)?.ok_or(StoreError::NotFound)
    }

    // ---- payout worker API ----

    /// Pending withdrawals on `chain` in FIFO order.
    pub fn pending_withdrawals(&self, chain: u64, limit: u32) -> Result<Vec<Withdrawal>> {
        self.query_withdrawals(
            "WHERE chain = ?1 AND status = 'pending' ORDER BY seq LIMIT ?2",
            &[&to_i64(chain)?, &i64::from(limit)],
        )
    }

    /// Signed or broadcast withdrawals on `chain` ordered by nonce (in flight).
    pub fn in_flight_withdrawals(&self, chain: u64) -> Result<Vec<Withdrawal>> {
        self.query_withdrawals(
            "WHERE chain = ?1 AND status IN ('signed', 'broadcast') ORDER BY nonce",
            &[&to_i64(chain)?],
        )
    }

    /// Reserves the next payout nonce on `chain`: `max(stored next,
    /// chain_pending)`; stores `nonce + 1`. Roll back the transaction to
    /// release it.
    pub fn reserve_nonce(&self, chain: u64, chain_pending: u64) -> Result<u64> {
        let chain = to_i64(chain)?;
        let stored: Option<i64> = self
            .conn()
            .query_row_cached(
                "SELECT next FROM payout_nonces WHERE chain = ?1",
                [chain],
                |r| r.get(0),
            )
            .optional()?;
        let nonce = stored
            .map(to_u64)
            .transpose()?
            .unwrap_or(0)
            .max(chain_pending);
        let next = nonce.checked_add(1).ok_or(StoreError::AmountTooLarge)?;
        self.conn().execute_cached(
            "INSERT INTO payout_nonces (chain, next) VALUES (?1, ?2)
             ON CONFLICT (chain) DO UPDATE SET next = excluded.next",
            params![chain, to_i64(next)?],
        )?;
        Ok(nonce)
    }

    /// `pending -> signed`: persists the signed transaction before broadcast.
    pub fn mark_signed(
        &self,
        id: &str,
        nonce: u64,
        raw_tx: &[u8],
        tx_hash: &str,
        now: u64,
    ) -> Result<()> {
        let n = self.conn().execute_cached(
            "UPDATE withdrawals SET status = 'signed', nonce = ?2, raw_tx = ?3, tx_hash = ?4, updated_at = ?5
             WHERE id = ?1 AND status = 'pending'",
            params![id, to_i64(nonce)?, format!("0x{}", hex::encode(raw_tx)), tx_hash, to_i64(now)?],
        )?;
        if n == 0 {
            Err(StoreError::Conflict("withdrawal is not pending".into()))
        } else {
            Ok(())
        }
    }

    /// `signed -> broadcast`.
    pub fn mark_broadcast(&self, id: &str, now: u64) -> Result<()> {
        self.set_status(id, WithdrawalStatus::Broadcast, now, None)
    }

    /// `signed|broadcast -> confirmed` at `block`.
    pub fn mark_confirmed(&self, id: &str, block: u64, now: u64) -> Result<()> {
        self.set_status(id, WithdrawalStatus::Confirmed, now, Some(block))?;
        Ok(())
    }

    /// `pending|signed|broadcast -> failed` with `error`; the hold (chips + fee) is refunded.
    pub fn mark_failed(&self, id: &str, error: &str, now: u64) -> Result<()> {
        let n = self.conn().execute_cached(
            "UPDATE withdrawals SET status = 'failed', error = ?2, updated_at = ?3
             WHERE id = ?1 AND status IN ('pending', 'signed', 'broadcast')",
            params![id, error, to_i64(now)?],
        )?;
        if n == 0 {
            Err(StoreError::Conflict(
                "withdrawal is already final or missing".into(),
            ))
        } else {
            Ok(())
        }
    }

    fn set_status(
        &self,
        id: &str,
        to: WithdrawalStatus,
        now: u64,
        block: Option<u64>,
    ) -> Result<()> {
        let block = block.map(to_i64).transpose()?;
        let n = self
            .conn()
            .execute_cached(
                "UPDATE withdrawals SET status = ?2, updated_at = ?3, block = COALESCE(?4, block) WHERE id = ?1",
                params![id, to.as_str(), to_i64(now)?, block],
            )
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(_, Some(ref m)) if m.contains("invalid withdrawal status transition") => {
                    StoreError::Conflict(format!("cannot move withdrawal to {to}"))
                }
                other => other.into(),
            })?;
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        if let Some(account) = self
            .conn()
            .query_row_cached("SELECT account FROM withdrawals WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            self.touch(&account);
        }
        Ok(())
    }

    /// Number of withdrawals in `status`.
    pub fn count_withdrawals(&self, status: WithdrawalStatus) -> Result<u64> {
        let n: i64 = self
            .conn()
            .query_row_cached(
                "SELECT COUNT(*) FROM withdrawals WHERE status = ?1",
                [status.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        to_u64(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    const DEST: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    fn funded() -> (crate::store::Store, String) {
        let s = store();
        let a = account(&s, "alice");
        fund(&s, &a.id, "eth", 50_000, "trf-1");
        (s, a.id)
    }

    #[test]
    fn request_holds_chips_plus_fee_and_cancel_refunds() {
        let (s, a) = funded();
        let eth = asset("eth");
        let w = s
            .with_tx(|tx| tx.request_withdrawal(&a, &eth, 2000, Some(DEST), 5))
            .expect("request");
        assert_eq!(
            (w.chips, w.fee, w.status),
            (2000, 10, WithdrawalStatus::Pending)
        );
        assert_eq!(w.amount, 2000 * 1_000_000_000_000);
        assert_eq!(w.address, DEST.to_lowercase());
        assert_eq!(
            s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
            50_000 - 2010
        );
        let c = s
            .with_tx(|tx| tx.cancel_withdrawal(&a, &w.id, 6))
            .expect("cancel");
        assert_eq!(c.status, WithdrawalStatus::Cancelled);
        assert_eq!(
            s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
            50_000
        );
        assert!(matches!(
            s.with_tx(|tx| tx.cancel_withdrawal(&a, &w.id, 7)),
            Err(StoreError::Conflict(_))
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.cancel_withdrawal("other", &w.id, 7)),
            Err(StoreError::NotFound)
        ));
        let json = serde_json::to_value(&c).expect("json");
        assert_eq!(json["status"], "cancelled");
        assert!(json.get("raw_tx").is_none());
        assert_eq!(json["amount"], "2000000000000000");
    }

    #[test]
    fn request_validation() {
        let (s, a) = funded();
        let eth = asset("eth");
        let req = |chips: u64, addr: Option<&str>| {
            s.with_tx(|tx| tx.request_withdrawal(&a, &eth, chips, addr, 1))
        };
        assert!(
            matches!(req(999, Some(DEST)), Err(StoreError::Invalid(m)) if m.contains("between"))
        );
        assert!(matches!(
            req(100_000_001, Some(DEST)),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(req(1000, None), Err(StoreError::Invalid(m)) if m.contains("no address")));
        assert!(matches!(
            req(1000, Some("0xnope")),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            req(1000, Some("0x0000000000000000000000000000000000000000")),
            Err(StoreError::Invalid(_))
        ));
        assert!(
            matches!(req(50_000, Some(DEST)), Err(StoreError::InsufficientFunds)),
            "fee does not fit"
        );
        assert!(matches!(
            s.with_tx(|tx| tx.request_withdrawal(&a, &asset("play"), 1000, Some(DEST), 1)),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.request_withdrawal("ghost", &eth, 1000, Some(DEST), 1)),
            Err(StoreError::NotFound)
        ));
        // a saved payout address is the default
        s.with_tx(|tx| tx.set_payout_settings(&a, Some(DEST), false))
            .expect("settings");
        assert_eq!(
            req(1000, None).expect("default address").address,
            DEST.to_lowercase()
        );
        assert_eq!(
            s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
            50_000 - 1010
        );
    }

    #[test]
    fn status_machine_and_refund_on_failure() {
        let (s, a) = funded();
        let eth = asset("eth");
        let w = s
            .with_tx(|tx| tx.request_withdrawal(&a, &eth, 1000, Some(DEST), 1))
            .expect("request");
        // cannot skip states
        assert!(matches!(
            s.with_tx(|tx| tx.mark_broadcast(&w.id, 2)),
            Err(StoreError::Conflict(_))
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.mark_confirmed(&w.id, 1, 2)),
            Err(StoreError::Conflict(_))
        ));
        let nonce = s.with_tx(|tx| tx.reserve_nonce(31337, 0)).expect("nonce");
        s.with_tx(|tx| tx.mark_signed(&w.id, nonce, &[1, 2, 3], "0xabc", 2))
            .expect("signed");
        let signed = s
            .with_read(|tx| tx.withdrawal(&w.id))
            .expect("read")
            .expect("some");
        assert_eq!(
            (signed.status, signed.nonce, signed.raw_tx.as_deref()),
            (WithdrawalStatus::Signed, Some(0), Some("0x010203"))
        );
        assert!(matches!(
            s.with_tx(|tx| tx.cancel_withdrawal(&a, &w.id, 3)),
            Err(StoreError::Conflict(_))
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.mark_signed(&w.id, 9, &[9], "0xdef", 3)),
            Err(StoreError::Conflict(_))
        ));
        s.with_tx(|tx| tx.mark_broadcast(&w.id, 3))
            .expect("broadcast");
        s.with_tx(|tx| tx.mark_failed(&w.id, "reverted", 4))
            .expect("failed");
        let f = s
            .with_read(|tx| tx.withdrawal(&w.id))
            .expect("read")
            .expect("some");
        assert_eq!(
            (f.status, f.error.as_deref()),
            (WithdrawalStatus::Failed, Some("reverted"))
        );
        assert_eq!(
            s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
            50_000,
            "chips + fee refunded"
        );
        // terminal
        assert!(s.with_tx(|tx| tx.mark_confirmed(&w.id, 5, 5)).is_err());
        assert!(matches!(
            s.with_tx(|tx| tx.mark_failed(&w.id, "again", 5)),
            Err(StoreError::Conflict(_))
        ));
        assert_eq!(
            s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
            50_000,
            "no double refund"
        );
    }

    #[test]
    fn confirmed_keeps_the_hold_consumed() {
        let (s, a) = funded();
        let eth = asset("eth");
        let w = s
            .with_tx(|tx| tx.request_withdrawal(&a, &eth, 1000, Some(DEST), 1))
            .expect("request");
        s.with_tx(|tx| {
            tx.mark_signed(&w.id, 0, &[1], "0xabc", 2)?;
            tx.mark_broadcast(&w.id, 2)?;
            tx.mark_confirmed(&w.id, 77, 3)
        })
        .expect("flow");
        let c = s
            .with_read(|tx| tx.withdrawal(&w.id))
            .expect("read")
            .expect("some");
        assert_eq!((c.status, c.block), (WithdrawalStatus::Confirmed, Some(77)));
        assert_eq!(
            s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
            50_000 - 1010
        );
        assert_eq!(
            s.with_read(|tx| tx.count_withdrawals(WithdrawalStatus::Confirmed))
                .expect("n"),
            1
        );
    }

    #[test]
    fn db_guards_terms_and_deletes() {
        let (s, a) = funded();
        let w = s
            .with_tx(|tx| tx.request_withdrawal(&a, &asset("eth"), 1000, Some(DEST), 1))
            .expect("request");
        for sql in [
            "UPDATE withdrawals SET chips = 1",
            "UPDATE withdrawals SET address = '0x'",
            "DELETE FROM withdrawals",
            "UPDATE withdrawals SET status = 'confirmed'",
        ] {
            assert!(
                s.with_tx(|tx| Ok(tx.conn().execute_cached(sql, [])?))
                    .is_err(),
                "{sql}"
            );
        }
        let _ = w;
    }

    #[test]
    fn nonce_reservation_uses_max_of_db_and_chain() {
        let s = store();
        assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 5)).expect("n"), 5);
        assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 0)).expect("n"), 6);
        assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 3)).expect("n"), 7);
        assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 20)).expect("n"), 20);
        // rollback releases the nonce
        let _ = s.with_tx(|tx| {
            tx.reserve_nonce(31337, 0)?;
            Err::<(), _>(StoreError::NotFound)
        });
        assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 0)).expect("n"), 21);
    }

    #[test]
    fn fifo_and_in_flight_listing() {
        let (s, a) = funded();
        let eth = asset("eth");
        let ids: Vec<String> = (0..3)
            .map(|i| {
                s.with_tx(|tx| tx.request_withdrawal(&a, &eth, 1000 + i, Some(DEST), 1 + i))
                    .expect("w")
                    .id
            })
            .collect();
        let pending = s
            .with_read(|tx| tx.pending_withdrawals(31337, 2))
            .expect("pending");
        assert_eq!(
            pending.iter().map(|w| w.id.clone()).collect::<Vec<_>>(),
            ids[..2]
        );
        s.with_tx(|tx| tx.mark_signed(&ids[0], 0, &[1], "0x01", 9))
            .expect("signed");
        let fl = s
            .with_read(|tx| tx.in_flight_withdrawals(31337))
            .expect("flight");
        assert_eq!(fl.len(), 1);
        let all = s.with_read(|tx| tx.list_withdrawals(&a, 10)).expect("list");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].id, ids[2], "newest first");
        let signed = s
            .with_read(|tx| tx.list_withdrawals_by_status(Some(WithdrawalStatus::Signed), 10))
            .expect("by status");
        assert_eq!(signed.len(), 1);
    }

    #[test]
    fn auto_withdrawal_rules() {
        let (s, a) = funded();
        let eth = asset("eth"); // min 1000, max 100_000_000, fee 10
        // off by default
        assert!(
            s.with_tx(|tx| tx.queue_auto_withdrawal(&a, &eth, 5000, 1))
                .expect("off")
                .is_none()
        );
        s.with_tx(|tx| tx.set_payout_settings(&a, Some(DEST), true))
            .expect("on");
        // amount - fee < min => nothing
        assert!(
            s.with_tx(|tx| tx.queue_auto_withdrawal(&a, &eth, 1009, 1))
                .expect("small")
                .is_none()
        );
        let w = s
            .with_tx(|tx| tx.queue_auto_withdrawal(&a, &eth, 1010, 1))
            .expect("exact")
            .expect("queued");
        assert_eq!((w.chips, w.fee), (1000, 10));
        // play assets never auto-withdraw
        assert!(
            s.with_tx(|tx| tx.queue_auto_withdrawal(&a, &asset("play"), 5000, 1))
                .expect("play")
                .is_none()
        );
        // capped at max_withdrawal
        let mut capped = eth.clone();
        capped.max_withdrawal = 2000;
        let w = s
            .with_tx(|tx| tx.queue_auto_withdrawal(&a, &capped, 10_000, 1))
            .expect("cap")
            .expect("queued");
        assert_eq!((w.chips, w.fee), (2000, 10));
    }
}
