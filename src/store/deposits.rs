//! Deposit addresses and idempotent deposit crediting.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{CachedSql, Result, StoreError, Tx, to_i64, to_u64};
use crate::{chain::address::normalize_address, config::AssetConfig};

/// Payroof reference of an account, `acct-<uuid>`.
pub fn reference_for_account(account_id: &str) -> String {
    format!("acct-{account_id}")
}

/// Inverse of [`reference_for_account`].
pub fn account_id_from_reference(reference: &str) -> Option<&str> {
    reference.strip_prefix("acct-").filter(|id| !id.is_empty())
}

pub(crate) fn ser_u128<S: serde::Serializer>(
    v: &u128,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(v)
}

/// The account's deposit addresses, one per chain Payroof offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepositAddresses {
    /// Account id.
    pub account: String,
    /// Payroof reference.
    pub reference: String,
    /// Payroof's address index.
    pub index: u32,
    /// Until when unpaid addresses are watched (Unix ms); `None` for good.
    pub watch_until: Option<u64>,
    /// When Payroof last confirmed them (Unix ms).
    pub refreshed_at: u64,
    /// EIP-155 chain id to lowercase `0x` address.
    pub addresses: BTreeMap<u64, String>,
}

/// Input of [`Tx::credit_deposit`], from a confirmed webhook event.
#[derive(Debug, Clone, Copy)]
pub struct DepositInput<'a> {
    /// Payroof transfer id (idempotency key).
    pub transfer: &'a str,
    /// Account to credit.
    pub account: &'a str,
    /// Amount in base units.
    pub amount: u128,
    /// Transaction hash.
    pub tx: &'a str,
    /// Block height.
    pub block_height: u64,
    /// Block hash.
    pub block_hash: &'a str,
}

/// Result of [`Tx::credit_deposit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepositOutcome {
    /// Newly credited: whole chips and the remainder in base units.
    Credited {
        /// Chips added to the balance.
        chips: u64,
        /// Base units that did not make a whole chip.
        dust: u128,
    },
    /// The deposit cannot be credited (it would overflow the balance or the
    /// supported chip range). The event is recorded as a `rejected` receipt
    /// with this reason, so it is neither lost nor worth retrying.
    Rejected {
        /// Why nothing was credited.
        reason: &'static str,
    },
    /// This transfer was already processed; nothing changed.
    Duplicate,
}

/// What became of a receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    /// The chips were credited.
    Credited,
    /// Nothing was credited; see the receipt's `reason`.
    Rejected,
}

impl ReceiptStatus {
    /// The stored text.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Credited => "credited",
            Self::Rejected => "rejected",
        }
    }

    /// Parses the stored text.
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "credited" => Ok(Self::Credited),
            "rejected" => Ok(Self::Rejected),
            other => Err(StoreError::Invalid(format!(
                "unknown receipt status {other:?}"
            ))),
        }
    }
}

const REJECT_TOO_LARGE: &str = "amount exceeds the supported chip range";
const REJECT_BALANCE_OVERFLOW: &str = "crediting would overflow the account balance";

/// A recorded deposit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DepositReceipt {
    /// Transfer id.
    pub transfer: String,
    /// Account.
    pub account: String,
    /// Asset id.
    pub asset: String,
    /// Base units received.
    #[serde(serialize_with = "ser_u128")]
    pub amount: u128,
    /// Chips credited.
    pub chips: u64,
    /// Base units left over.
    #[serde(serialize_with = "ser_u128")]
    pub dust: u128,
    /// Transaction hash.
    pub tx: String,
    /// Block height.
    pub block: u64,
    /// Block hash.
    pub block_hash: String,
    /// Credit (or rejection) time, Unix ms.
    pub created_at: u64,
    /// `credited`, or `rejected` when nothing could be credited.
    pub status: ReceiptStatus,
    /// Why a rejected receipt credited nothing.
    pub reason: Option<String>,
}

fn parse_u128(s: &str) -> Result<u128> {
    s.parse()
        .map_err(|_| StoreError::Invariant(format!("bad decimal {s:?} in database")))
}

impl Tx<'_> {
    /// The account's current deposit addresses, if allocated.
    pub fn deposit_addresses(&self, account: &str) -> Result<Option<DepositAddresses>> {
        let Some((reference, index, watch_until, refreshed_at)) = self
            .conn()
            .query_row_cached(
                "SELECT reference, address_index, watch_until, refreshed_at
                 FROM deposit_references WHERE account = ?1",
                [account],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut stmt = self.conn().prepare_cached(
            "SELECT chain, address FROM deposit_addresses WHERE account = ?1 AND address_index = ?2",
        )?;
        let rows = stmt.query_map(params![account, index], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut addresses = BTreeMap::new();
        for row in rows {
            let (chain, address) = row?;
            addresses.insert(to_u64(chain)?, address);
        }
        Ok(Some(DepositAddresses {
            account: account.into(),
            reference,
            index,
            watch_until: watch_until.map(to_u64).transpose()?,
            refreshed_at: to_u64(refreshed_at)?,
            addresses,
        }))
    }

    /// Stores what Payroof answered for the account's reference and returns the current
    /// addresses. An index below the stored one is an outdated answer and changes
    /// nothing; addresses of former indexes stay known to [`Tx::owns_deposit_address`].
    pub fn save_deposit_addresses(&self, new: &DepositAddresses) -> Result<DepositAddresses> {
        if self.account(&new.account)?.is_none() {
            return Err(StoreError::NotFound);
        }
        let conflict = || {
            StoreError::Conflict(
                "deposit address or reference already assigned to another account".into(),
            )
        };
        if let Some(stored) = self.deposit_addresses(&new.account)? {
            if stored.reference != new.reference {
                return Err(conflict());
            }
            if stored.index > new.index {
                return Ok(stored);
            }
        }
        let now = to_i64(new.refreshed_at)?;
        let saved = self.conn().execute_cached(
            "INSERT INTO deposit_references (account, reference, address_index, watch_until, refreshed_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account) DO UPDATE SET address_index = excluded.address_index,
                 watch_until = excluded.watch_until, refreshed_at = excluded.refreshed_at
             ON CONFLICT DO NOTHING",
            params![
                new.account,
                new.reference,
                new.index,
                new.watch_until.map(to_i64).transpose()?,
                now
            ],
        )?;
        if saved == 0 {
            return Err(conflict());
        }
        for (chain, address) in &new.addresses {
            let address =
                normalize_address(address).map_err(|e| StoreError::Invalid(e.to_string()))?;
            let chain = to_i64(*chain)?;
            self.conn().execute_cached(
                "INSERT INTO deposit_addresses (account, address_index, chain, address, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
                params![new.account, new.index, chain, address, now],
            )?;
            let known: bool = self.conn().query_row_cached(
                "SELECT EXISTS (SELECT 1 FROM deposit_addresses
                 WHERE account = ?1 AND address_index = ?2 AND chain = ?3 AND address = ?4)",
                params![new.account, new.index, chain, address],
                |r| r.get(0),
            )?;
            if !known {
                return Err(conflict());
            }
        }
        self.deposit_addresses(&new.account)?
            .ok_or_else(|| StoreError::Invariant("deposit reference vanished".into()))
    }

    /// Whether the account has or had this deposit address (any case/checksum form). The
    /// chain does not matter: on a chain added later the same address belongs to the
    /// same account.
    pub fn owns_deposit_address(&self, account: &str, address: &str) -> Result<bool> {
        let Ok(norm) = normalize_address(address) else {
            return Ok(false);
        };
        Ok(self.conn().query_row_cached(
            "SELECT EXISTS (SELECT 1 FROM deposit_addresses WHERE address = ?1 AND account = ?2)",
            [norm.as_str(), account],
            |r| r.get(0),
        )?)
    }

    /// Account owning a Payroof reference.
    pub fn account_by_reference(&self, reference: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row_cached(
                "SELECT account FROM deposit_references WHERE reference = ?1",
                [reference],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Credits a confirmed deposit, idempotently by transfer id.
    ///
    /// `chips = amount / unit`; the remainder is recorded as `dust` on the
    /// receipt. An amount below one chip still records a receipt (chips 0).
    /// A deposit whose chips exceed `i64::MAX`, or that would push the balance
    /// past it, is recorded as a rejected receipt and credits nothing
    /// ([`DepositOutcome::Rejected`]): the on-chain transfer happened, so the
    /// event must stay visible to the operator and must not be retried.
    pub fn credit_deposit(
        &self,
        asset: &AssetConfig,
        input: &DepositInput<'_>,
        now: u64,
    ) -> Result<DepositOutcome> {
        let unit = asset.unit_value();
        if !asset.is_onchain() || unit == 0 {
            return Err(StoreError::Invalid(format!(
                "asset {} cannot be deposited",
                asset.id
            )));
        }
        let seen: Option<i64> = self
            .conn()
            .query_row_cached(
                "SELECT 1 FROM receipts WHERE transfer = ?1",
                [input.transfer],
                |r| r.get(0),
            )
            .optional()?;
        if seen.is_some() {
            return Ok(DepositOutcome::Duplicate);
        }
        if self.account(input.account)?.is_none() {
            return Err(StoreError::NotFound);
        }
        let dust = input.amount % unit;
        let current = self.balance(input.account, &asset.id)?;
        let credit = u64::try_from(input.amount / unit)
            .map_err(|_| REJECT_TOO_LARGE)
            .and_then(|chips| {
                to_i64(chips).map_err(|_| REJECT_TOO_LARGE)?;
                current
                    .checked_add(chips)
                    .filter(|total| *total <= crate::config::MAX_CHIPS)
                    .map(|_| chips)
                    .ok_or(REJECT_BALANCE_OVERFLOW)
            });
        let (chips, status, reason, dust_stored) = match credit {
            Ok(chips) => (chips, ReceiptStatus::Credited, None, dust),
            Err(reason) => (0, ReceiptStatus::Rejected, Some(reason), 0),
        };
        self.conn().execute_cached(
            "INSERT INTO receipts (transfer, account, asset, amount, chips, dust, tx, block, block_hash, created_at, status, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                input.transfer,
                input.account,
                asset.id,
                input.amount.to_string(),
                to_i64(chips)?,
                dust_stored.to_string(),
                input.tx,
                to_i64(input.block_height)?,
                input.block_hash,
                to_i64(now)?,
                status.as_str(),
                reason
            ],
        )?;
        self.touch(input.account);
        if let Some(reason) = reason {
            return Ok(DepositOutcome::Rejected { reason });
        }
        if chips > 0 {
            self.journal(
                input.account,
                &asset.id,
                "deposit",
                to_i64(chips)?,
                input.transfer,
                now,
            )?;
            self.add_deposited(input.account, &asset.id, chips)?;
        }
        Ok(DepositOutcome::Credited { chips, dust })
    }

    /// Latest receipts of an account, newest first.
    pub fn list_receipts(&self, account: &str, limit: u32) -> Result<Vec<DepositReceipt>> {
        self.query_receipts("WHERE account = ?1", account, limit)
    }

    /// Latest receipts of all accounts with `status`, newest first.
    pub fn list_receipts_by_status(
        &self,
        status: ReceiptStatus,
        limit: u32,
    ) -> Result<Vec<DepositReceipt>> {
        self.query_receipts("WHERE status = ?1", status.as_str(), limit)
    }

    fn query_receipts(&self, filter: &str, arg: &str, limit: u32) -> Result<Vec<DepositReceipt>> {
        let mut st = self.conn().prepare_cached(&format!(
            "SELECT transfer, account, asset, amount, chips, dust, tx, block, block_hash, created_at, status, reason
             FROM receipts {filter} ORDER BY created_at DESC, rowid DESC LIMIT ?2"
        ))?;
        let rows = st.query_map(params![arg, i64::from(limit)], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, Option<String>>(11)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                transfer,
                account,
                asset,
                amount,
                chips,
                dust,
                tx,
                block,
                block_hash,
                at,
                status,
                reason,
            ) = row?;
            out.push(DepositReceipt {
                transfer,
                account,
                asset,
                amount: parse_u128(&amount)?,
                chips: to_u64(chips)?,
                dust: parse_u128(&dust)?,
                tx,
                block: to_u64(block)?,
                block_hash,
                created_at: to_u64(at)?,
                status: ReceiptStatus::parse(&status)?,
                reason,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    const ADDR: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    fn input<'a>(transfer: &'a str, account: &'a str, amount: u128) -> DepositInput<'a> {
        DepositInput {
            transfer,
            account,
            amount,
            tx: "0xaa",
            block_height: 7,
            block_hash: "0xbb",
        }
    }

    #[test]
    fn reference_round_trip() {
        let r = reference_for_account("abc-1");
        assert_eq!(r, "acct-abc-1");
        assert_eq!(account_id_from_reference(&r), Some("abc-1"));
        assert_eq!(account_id_from_reference("acct-"), None);
        assert_eq!(account_id_from_reference("x-1"), None);
    }

    fn allocation(account: &str, index: u32, addresses: &[(u64, &str)]) -> DepositAddresses {
        DepositAddresses {
            account: account.into(),
            reference: reference_for_account(account),
            index,
            watch_until: Some(100),
            refreshed_at: 1,
            addresses: addresses
                .iter()
                .map(|(chain, address)| (*chain, (*address).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn addresses_follow_the_newest_index() {
        const SECOND: &str = "0x0000000000000000000000000000000000000002";
        const THIRD: &str = "0x0000000000000000000000000000000000000003";
        let s = store();
        let a = account(&s, "alice");
        assert_eq!(
            s.with_read(|tx| tx.deposit_addresses(&a.id)).expect("none"),
            None
        );
        let save = |new: &DepositAddresses| s.with_tx(|tx| tx.save_deposit_addresses(new));
        let first = save(&allocation(&a.id, 4, &[(1, ADDR)])).expect("insert");
        assert_eq!(first.addresses[&1], ADDR.to_lowercase());
        assert_eq!((first.watch_until, first.refreshed_at), (Some(100), 1));

        // The same index: a later answer moves the times and may add a chain.
        let mut paid = allocation(&a.id, 4, &[(1, ADDR), (8453, SECOND)]);
        (paid.watch_until, paid.refreshed_at) = (None, 9);
        let paid = save(&paid).expect("again");
        assert_eq!((paid.watch_until, paid.refreshed_at), (None, 9));
        assert_eq!(paid.addresses.len(), 2);
        // An index never gets another address.
        assert!(matches!(
            save(&allocation(&a.id, 4, &[(1, THIRD)])),
            Err(StoreError::Conflict(_))
        ));

        // A new index replaces the addresses; the former ones still belong to the account.
        let next = save(&allocation(&a.id, 6, &[(1, THIRD)])).expect("next");
        assert_eq!(next.addresses, [(1, THIRD.to_owned())].into());
        assert_eq!(save(&paid).expect("outdated"), next);
        let owns = |account: &str, address: &str| {
            s.with_read(|tx| tx.owns_deposit_address(account, address))
                .expect("owns")
        };
        assert!(owns(&a.id, ADDR) && owns(&a.id, SECOND) && owns(&a.id, THIRD));
        assert!(!owns(&a.id, "garbage"));
        assert_eq!(
            s.with_read(|tx| tx.account_by_reference(&next.reference))
                .expect("by ref")
                .as_deref(),
            Some(a.id.as_str())
        );

        // No address or reference belongs to two accounts.
        let b = account(&s, "bob");
        assert!(!owns(&b.id, ADDR));
        assert!(matches!(
            save(&allocation(&b.id, 7, &[(1, ADDR)])),
            Err(StoreError::Conflict(_))
        ));
        let mut stolen = allocation(&b.id, 7, &[(1, SECOND)]);
        stolen.reference = next.reference;
        assert!(matches!(save(&stolen), Err(StoreError::Conflict(_))));
        assert_eq!(
            s.with_read(|tx| tx.deposit_addresses(&b.id)).expect("none"),
            None,
            "a refused allocation leaves nothing behind"
        );
        assert!(matches!(
            save(&allocation("ghost", 8, &[(1, SECOND)])),
            Err(StoreError::NotFound)
        ));
    }

    #[test]
    fn credit_with_dust_is_idempotent() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth"); // unit 1e12
        let amount = 2_500_000_000_000_000u128 + 123; // 2500 chips + 123 wei
        let out = s
            .with_tx(|tx| tx.credit_deposit(&eth, &input("trf-1", &a.id, amount), 10))
            .expect("credit");
        assert_eq!(
            out,
            DepositOutcome::Credited {
                chips: 2500,
                dust: 123
            }
        );
        let again = s
            .with_tx(|tx| tx.credit_deposit(&eth, &input("trf-1", &a.id, amount), 11))
            .expect("dup");
        assert_eq!(again, DepositOutcome::Duplicate);
        assert_eq!(
            s.with_read(|tx| tx.balance(&a.id, "eth")).expect("bal"),
            2500
        );
        let rc = s
            .with_read(|tx| tx.list_receipts(&a.id, 10))
            .expect("receipts");
        assert_eq!(rc.len(), 1);
        assert_eq!((rc[0].chips, rc[0].dust, rc[0].amount), (2500, 123, amount));
        assert!(
            serde_json::to_string(&rc[0])
                .expect("json")
                .contains("\"dust\":\"123\"")
        );
    }

    #[test]
    fn sub_chip_deposit_records_receipt_only() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth");
        let out = s
            .with_tx(|tx| tx.credit_deposit(&eth, &input("t", &a.id, 999_999_999_999), 1))
            .expect("credit");
        assert_eq!(
            out,
            DepositOutcome::Credited {
                chips: 0,
                dust: 999_999_999_999
            }
        );
        assert_eq!(s.with_read(|tx| tx.balance(&a.id, "eth")).expect("bal"), 0);
        assert_eq!(
            s.with_read(|tx| tx.list_receipts(&a.id, 10))
                .expect("r")
                .len(),
            1
        );
    }

    #[test]
    fn huge_deposits_are_recorded_as_rejected() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth");
        let too_big = u128::from(u64::MAX) * 1_000_000_000_000;
        for (transfer, amount) in [("big", too_big), ("big2", u128::MAX)] {
            assert_eq!(
                s.with_tx(|tx| tx.credit_deposit(&eth, &input(transfer, &a.id, amount), 1))
                    .expect("recorded"),
                DepositOutcome::Rejected {
                    reason: REJECT_TOO_LARGE
                }
            );
        }
        let receipts = s
            .with_read(|tx| tx.list_receipts(&a.id, 10))
            .expect("receipts");
        assert_eq!(receipts.len(), 2);
        assert!(receipts.iter().all(|r| {
            r.status == ReceiptStatus::Rejected
                && r.chips == 0
                && r.dust == 0
                && r.reason.as_deref() == Some(REJECT_TOO_LARGE)
        }));
        assert_eq!(s.with_read(|tx| tx.balance(&a.id, "eth")).expect("bal"), 0);
        // A redelivery of a rejected transfer is a duplicate, not a second try.
        assert_eq!(
            s.with_tx(|tx| tx.credit_deposit(&eth, &input("big", &a.id, 1), 2))
                .expect("dup"),
            DepositOutcome::Duplicate
        );
        let report = s
            .with_read(|tx| tx.check_treasury(&["eth"]))
            .expect("invariant holds");
        let e = report
            .assets
            .iter()
            .find(|x| x.asset == "eth")
            .expect("eth");
        assert_eq!(e.rejected_deposits, 2);
        assert_eq!(e.rejected_base_units, too_big.saturating_add(u128::MAX));
    }

    #[test]
    fn overflowing_balance_is_rejected_without_losing_the_event() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth");
        assert!(matches!(
            s.with_tx(|tx| tx.credit_deposit(&eth, &input("x", "ghost", 1), 1)),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.credit_deposit(&asset("play"), &input("p", &a.id, 1), 1)),
            Err(StoreError::Invalid(_))
        ));
        let max_chips = u128::from(i64::MAX as u64) * 1_000_000_000_000;
        s.with_tx(|tx| tx.credit_deposit(&eth, &input("m1", &a.id, max_chips), 1))
            .expect("max");
        let out = s
            .with_tx(|tx| tx.credit_deposit(&eth, &input("m2", &a.id, 1_000_000_000_000), 2))
            .expect("recorded");
        assert_eq!(
            out,
            DepositOutcome::Rejected {
                reason: REJECT_BALANCE_OVERFLOW
            }
        );
        assert_eq!(
            s.with_read(|tx| tx.balance(&a.id, "eth")).expect("bal"),
            i64::MAX as u64
        );
        let rejected = s
            .with_read(|tx| tx.list_receipts_by_status(ReceiptStatus::Rejected, 10))
            .expect("rejected");
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].transfer, "m2");
        assert_eq!(rejected[0].amount, 1_000_000_000_000);
        s.with_read(|tx| tx.check_treasury(&["eth"]))
            .expect("invariant holds");
    }

    #[test]
    fn receipts_are_append_only() {
        let s = store();
        let a = account(&s, "alice");
        fund(&s, &a.id, "eth", 10, "t");
        assert!(
            s.with_tx(|tx| Ok(tx.conn().execute_cached("DELETE FROM receipts", [])?))
                .is_err()
        );
        assert!(
            s.with_tx(|tx| Ok(tx
                .conn()
                .execute_cached("UPDATE receipts SET chips = 99", [])?))
                .is_err()
        );
    }
}
