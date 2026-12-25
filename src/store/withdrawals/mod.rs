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
    config::{AssetConfig, MAX_CHIPS, WithdrawalsConfig},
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
    /// From when the payout worker may take a pending withdrawal, Unix ms
    /// (the withdrawal delay; longer for an address the account never used).
    pub available_at: u64,
}

impl Withdrawal {
    /// Chips debited from the balance for this withdrawal (`chips + fee`).
    pub fn held(&self) -> u64 {
        self.chips.saturating_add(self.fee)
    }
}

const COLS: &str = "id, seq, account, asset, chips, fee, amount, address, status, nonce, raw_tx, tx_hash, error, block, created_at, updated_at, chain, available_at";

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
        available_at: to_u64(r.get(17)?)?,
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
    /// `chips + fee` from the balance (status `pending`). Deposits that are
    /// not played through yet cannot be withdrawn ([`StoreError::WithdrawalLocked`]),
    /// and the payout waits for the delays of `policy`.
    pub fn request_withdrawal(
        &self,
        account: &str,
        asset: &AssetConfig,
        chips: u64,
        address: Option<&str>,
        policy: &WithdrawalsConfig,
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
        self.insert_withdrawal(account, asset, chips, &address, policy, now)
    }

    /// Holds `chips + fee` of `asset` and queues a `pending` withdrawal to
    /// `address`, due after the delays of `policy`.
    fn insert_withdrawal(
        &self,
        account: &str,
        asset: &AssetConfig,
        chips: u64,
        address: &str,
        policy: &WithdrawalsConfig,
        now: u64,
    ) -> Result<Withdrawal> {
        let fee = asset.withdrawal_fee;
        let unit = asset.unit_value();
        let held = chips
            .checked_add(fee)
            .filter(|h| *h <= MAX_CHIPS)
            .ok_or(StoreError::AmountTooLarge)?;
        let amount = u128::from(chips)
            .checked_mul(unit)
            .ok_or(StoreError::AmountTooLarge)?;
        let balance = self.balance(account, &asset.id)?;
        if balance < held {
            return Err(StoreError::InsufficientFunds);
        }
        let lock = self.playthrough(account, &asset.id)?;
        let locked = lock.locked(policy.playthrough_bps);
        let withdrawable = balance.saturating_sub(locked);
        if held > withdrawable {
            return Err(StoreError::WithdrawalLocked {
                max_chips: withdrawable.saturating_sub(fee),
                locked,
                to_play: lock.to_play(policy.playthrough_bps),
            });
        }
        let first_seen = self.note_payout_address(account, address, now)?;
        let delay_ms = |secs: u64| secs.saturating_mul(1000);
        let available_at = now
            .saturating_add(delay_ms(policy.delay_secs))
            .max(first_seen.saturating_add(delay_ms(policy.new_address_delay_secs)));
        let chain = to_i64(
            asset
                .chain
                .ok_or_else(|| StoreError::Invalid(format!("asset {} has no chain", asset.id)))?,
        )?;
        let id = uuid::Uuid::new_v4().to_string();
        self.conn().execute_cached(
            "INSERT INTO withdrawals (id, account, asset, chain, chips, fee, amount, address, status, created_at, updated_at, available_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?9, ?10)",
            params![id, account, asset.id, chain, to_i64(chips)?, to_i64(fee)?, amount.to_string(), address, to_i64(now)?, to_i64(available_at)?],
        )?;
        self.touch(account);
        self.withdrawal(&id)?.ok_or(StoreError::NotFound)
    }

    /// Remembers that `account` uses `address` and returns when it first did
    /// (Unix ms): `now` for an address seen for the first time.
    pub(super) fn note_payout_address(
        &self,
        account: &str,
        address: &str,
        now: u64,
    ) -> Result<u64> {
        self.conn().execute_cached(
            "INSERT OR IGNORE INTO payout_addresses (account, address, first_seen_at) VALUES (?1, ?2, ?3)",
            params![account, address, to_i64(now)?],
        )?;
        let first: i64 = self.conn().query_row_cached(
            "SELECT first_seen_at FROM payout_addresses WHERE account = ?1 AND address = ?2",
            [account, address],
            |r| r.get(0),
        )?;
        to_u64(first)
    }

    /// Auto-withdraw hook, call in the same transaction that returned `returned`
    /// chips of `asset` to the balance (cash-out or tournament prize).
    ///
    /// Queues a withdrawal when the asset is withdrawable, the account enabled
    /// auto-withdraw with a payout address and `returned - fee >= min_withdrawal`.
    /// The amount sent is `min(returned - fee, max_withdrawal)`; the fee is
    /// charged on top, so it never exceeds `returned`. Deposits still locked
    /// by the play-through are never queued: only what the account may
    /// withdraw now is, and the rest stays in the balance.
    pub fn queue_auto_withdrawal(
        &self,
        account: &str,
        asset: &AssetConfig,
        returned: u64,
        policy: &WithdrawalsConfig,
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
        let withdrawable = self.withdrawable(account, &asset.id, policy.playthrough_bps)?;
        let Some(spendable) = returned.min(withdrawable).checked_sub(asset.withdrawal_fee) else {
            return Ok(None);
        };
        let send = spendable.min(asset.max_withdrawal);
        if send < asset.min_withdrawal {
            return Ok(None);
        }
        self.insert_withdrawal(account, asset, send, &address, policy, now)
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

    /// Pending withdrawals on `chain` in FIFO order that are due at `now`
    /// (Unix ms): the ones whose delay has passed.
    pub fn pending_withdrawals(&self, chain: u64, limit: u32, now: u64) -> Result<Vec<Withdrawal>> {
        self.query_withdrawals(
            "WHERE chain = ?1 AND status = 'pending' AND available_at <= ?2 ORDER BY seq LIMIT ?3",
            &[&to_i64(chain)?, &to_i64(now)?, &i64::from(limit)],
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
        let account = self
            .conn()
            .query_row_cached(
                "UPDATE withdrawals SET status = 'signed', nonce = ?2, raw_tx = ?3, tx_hash = ?4, updated_at = ?5
                 WHERE id = ?1 AND status = 'pending' RETURNING account",
                params![id, to_i64(nonce)?, format!("0x{}", hex::encode(raw_tx)), tx_hash, to_i64(now)?],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .ok_or_else(|| StoreError::Conflict("withdrawal is not pending".into()))?;
        self.touch(&account);
        Ok(())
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
        let account = self
            .conn()
            .query_row_cached(
                "UPDATE withdrawals SET status = 'failed', error = ?2, updated_at = ?3
                 WHERE id = ?1 AND status IN ('pending', 'signed', 'broadcast') RETURNING account",
                params![id, error, to_i64(now)?],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .ok_or_else(|| StoreError::Conflict("withdrawal is already final or missing".into()))?;
        // The refund changed the balance.
        self.touch(&account);
        Ok(())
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
mod tests;
