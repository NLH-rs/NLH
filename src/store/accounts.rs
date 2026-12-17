//! Accounts and API tokens.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{CachedSql, Result, StoreError, Tx, to_i64, to_u64};
use crate::{
    chain::address::{normalize_address, to_lower_hex},
    config::{AccountsConfig, AssetConfig, AssetKind},
};

/// Prefix of every API token.
pub const TOKEN_PREFIX: &str = "nlh_";
/// Encoded length of the 32 random token bytes (base64url, no padding).
const TOKEN_BODY_LEN: usize = 43;

/// A registered account (the token hash is never exposed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Account {
    /// UUID.
    pub id: String,
    /// Stable public invite number, starting at one.
    pub invite_number: u64,
    /// The invite number used when this account registered, if any.
    pub invited_by: Option<u64>,
    /// Display name.
    pub name: String,
    /// Saved payout address (lowercase `0x`).
    pub payout_address: Option<String>,
    /// Queue a withdrawal automatically when chips return from a game.
    pub auto_withdraw: bool,
    /// Creation time, Unix ms.
    pub created_at: u64,
}

/// Result of [`Tx::create_account`]: the token is shown exactly once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    /// The stored account.
    pub account: Account,
    /// The plaintext API token.
    pub token: String,
}

/// `nlh_` + base64url(32 random bytes).
pub fn generate_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| StoreError::Random)?;
    Ok(format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// SHA-256 of the full token string, as stored in the database.
pub fn hash_token(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Cheap syntax check performed before touching the database.
pub fn token_well_formed(token: &str) -> bool {
    token.strip_prefix(TOKEN_PREFIX).is_some_and(|b| {
        b.len() == TOKEN_BODY_LEN
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    })
}

/// The comparison key of a display name: surrounding whitespace removed, runs
/// of whitespace collapsed to one space, Unicode-lowercased. Two names are the
/// same name exactly when their keys are equal (`accounts.name_key` is unique).
pub fn name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Checks a display name against `limits` and returns it trimmed.
pub fn validate_name<'a>(name: &'a str, limits: &AccountsConfig) -> Result<&'a str> {
    let name = name.trim();
    if name.is_empty() || name.len() > limits.max_name_bytes || name.chars().any(char::is_control) {
        return Err(StoreError::Invalid(format!(
            "name must be 1 to {} bytes without control characters",
            limits.max_name_bytes
        )));
    }
    Ok(name)
}

const COLS: &str = "id, name, payout_address, auto_withdraw, created_at, invite_number, invited_by";

type AccountRow = (String, String, Option<String>, bool, i64, i64, Option<i64>);

fn read_account(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccountRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
    ))
}

fn build(row: AccountRow) -> Result<Account> {
    Ok(Account {
        id: row.0,
        name: row.1,
        payout_address: row.2,
        auto_withdraw: row.3,
        created_at: to_u64(row.4)?,
        invite_number: to_u64(row.5)?,
        invited_by: row.6.map(to_u64).transpose()?,
    })
}

impl Tx<'_> {
    /// Creates an account with a fresh token and credits each `play` asset's
    /// `starting_balance` (journal kind `play_grant`).
    pub fn create_account(
        &self,
        name: &str,
        limits: &AccountsConfig,
        assets: &[AssetConfig],
        now: u64,
    ) -> Result<NewAccount> {
        self.create_account_with_invite(name, limits, assets, now, None)
    }

    /// Registers with an optional existing account's public invite number.
    pub fn create_account_with_invite(
        &self,
        name: &str,
        limits: &AccountsConfig,
        assets: &[AssetConfig],
        now: u64,
        invited_by: Option<u64>,
    ) -> Result<NewAccount> {
        let name = validate_name(name, limits)?;
        let invited_by = invited_by
            .map(to_i64)
            .transpose()
            .map_err(|_| StoreError::Invalid("unknown invite number".into()))?;
        if let Some(number) = invited_by
            && !self.conn().query_row_cached(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE invite_number = ?1)",
                [number],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(StoreError::Invalid("unknown invite number".into()));
        }
        if self.account_count()? >= limits.max_accounts {
            return Err(StoreError::LimitReached("accounts"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let token = generate_token()?;
        // The unique index on `name_key` decides, so racing sign-ups cannot
        // both take a name.
        self.conn()
            .execute_cached(
                "INSERT INTO accounts (id, name, name_key, token_hash, created_at, invited_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    name,
                    name_key(name),
                    hash_token(&token).as_slice(),
                    to_i64(now)?,
                    invited_by
                ],
            )
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, Some(msg))
                    if f.code == rusqlite::ErrorCode::ConstraintViolation
                        && msg.contains("name_key") =>
                {
                    StoreError::NameTaken
                }
                other => other.into(),
            })?;
        for a in assets
            .iter()
            .filter(|a| a.kind == AssetKind::Play && a.starting_balance > 0)
        {
            self.journal(
                &id,
                &a.id,
                "play_grant",
                i64::try_from(a.starting_balance).map_err(|_| StoreError::AmountTooLarge)?,
                &id,
                now,
            )?;
        }
        self.create_default_agent_key(&id, &token, now)?;
        let account = self.account(&id)?.ok_or(StoreError::NotFound)?;
        Ok(NewAccount { account, token })
    }

    /// Number of accounts.
    pub fn account_count(&self) -> Result<u64> {
        let n: i64 = self
            .conn()
            .query_row_cached("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?;
        to_u64(n)
    }

    /// Account by id.
    pub fn account(&self, id: &str) -> Result<Option<Account>> {
        self.conn()
            .query_row_cached(
                &format!("SELECT {COLS} FROM accounts WHERE id = ?1"),
                [id],
                read_account,
            )
            .optional()?
            .map(build)
            .transpose()
    }

    /// Account by display name, compared by [`name_key`].
    pub fn account_by_name(&self, name: &str) -> Result<Option<Account>> {
        self.conn()
            .query_row_cached(
                &format!("SELECT {COLS} FROM accounts WHERE name_key = ?1"),
                [name_key(name)],
                read_account,
            )
            .optional()?
            .map(build)
            .transpose()
    }

    /// Authenticates a plaintext token (looked up by its SHA-256).
    pub fn account_by_token(&self, token: &str) -> Result<Option<Account>> {
        if !token_well_formed(token) {
            return Ok(None);
        }
        self.conn()
            .query_row_cached(
                &format!("SELECT {COLS} FROM accounts WHERE token_hash = ?1"),
                [hash_token(token).as_slice()],
                read_account,
            )
            .optional()?
            .map(build)
            .transpose()
    }

    /// Replaces the account's token; the old one stops working immediately.
    /// The default agent key is derived from the token, so it is re-derived
    /// and changes too; other agent keys are unaffected.
    pub fn rotate_token(&self, id: &str) -> Result<String> {
        let token = generate_token()?;
        let n = self.conn().execute_cached(
            "UPDATE accounts SET token_hash = ?1 WHERE id = ?2",
            params![hash_token(&token).as_slice(), id],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        self.rederive_default_agent_key(id, &token)?;
        Ok(token)
    }

    /// Sets the payout address (validated, stored lowercase) and the auto-withdraw
    /// flag. A first-time address is remembered as first seen at `now`.
    pub fn set_payout_settings(
        &self,
        id: &str,
        address: Option<&str>,
        auto_withdraw: bool,
        now: u64,
    ) -> Result<Account> {
        let address = address
            .map(|a| normalize_address(a).map_err(|e| StoreError::Invalid(format!("address: {e}"))))
            .transpose()?;
        if auto_withdraw && address.is_none() {
            return Err(StoreError::Invalid(
                "auto_withdraw requires a payout address".into(),
            ));
        }
        if address.as_deref() == Some(to_lower_hex(&alloy_primitives::Address::ZERO).as_str()) {
            return Err(StoreError::Invalid(
                "address: the zero address is not allowed".into(),
            ));
        }
        let n = self.conn().execute_cached(
            "UPDATE accounts SET payout_address = ?1, auto_withdraw = ?2 WHERE id = ?3",
            params![address, i64::from(auto_withdraw), id],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        if let Some(address) = &address {
            // The address is new to the account from now on: withdrawals to it
            // wait for the new-address delay.
            self.note_payout_address(id, address, now)?;
        }
        self.touch(id);
        self.account(id)?.ok_or(StoreError::NotFound)
    }

    /// Appends a journal entry; the trigger updates balances and escrow.
    pub(crate) fn journal(
        &self,
        account: &str,
        asset: &str,
        kind: &str,
        delta: i64,
        reference: &str,
        now: u64,
    ) -> Result<()> {
        self.conn().execute_cached(
            "INSERT INTO journal (account, asset, kind, delta, ref, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![account, asset, kind, delta, reference, to_i64(now)?],
        )?;
        self.touch(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Store, fixtures::*};

    #[test]
    fn invites_are_sequential_durable_and_immutable() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = cfg();
        cfg.database.path = dir.path().join("invites.db").to_string_lossy().into();
        let s = Store::open(&cfg.database).unwrap();
        let first = account(&s, "first");
        assert_eq!((first.invite_number, first.invited_by), (1, None));
        drop(s);
        let s = Store::open(&cfg.database).unwrap();
        let register = |number| {
            s.with_tx(|tx| {
                tx.create_account_with_invite("friend", &cfg.accounts, &[], 1, Some(number))
            })
        };
        for invalid in [0, 2, u64::MAX] {
            assert!(matches!(register(invalid), Err(StoreError::Invalid(_))));
        }
        let friend = register(1).unwrap().account;
        assert_eq!((friend.invite_number, friend.invited_by), (2, Some(1)));
        for sql in [
            "UPDATE accounts SET invited_by = NULL WHERE invite_number = 2",
            "UPDATE accounts SET invite_number = 3 WHERE invite_number = 2",
        ] {
            assert!(
                s.with_tx(|tx| Ok(tx.conn().execute_cached(sql, [])?))
                    .is_err()
            );
        }
        assert_eq!(
            s.with_read(|tx| tx.account(&friend.id)).unwrap(),
            Some(friend)
        );
    }

    #[test]
    fn token_format() {
        let t = generate_token().expect("token");
        assert!(t.starts_with("nlh_") && token_well_formed(&t));
        assert_ne!(t, generate_token().expect("token"));
        assert!(!token_well_formed("nlh_short") && !token_well_formed(&t[1..]));
        assert!(!token_well_formed(&format!("nlh_{}", "!".repeat(43))));
    }

    #[test]
    fn create_auth_rotate() {
        let s = store();
        let cfg = cfg();
        let new = s
            .with_tx(|tx| tx.create_account("  alice ", &cfg.accounts, &cfg.assets, 5))
            .expect("create");
        assert_eq!(new.account.name, "alice");
        assert_eq!(new.account.created_at, 5);
        let found = s
            .with_read(|tx| tx.account_by_token(&new.token))
            .expect("auth")
            .expect("found");
        assert_eq!(found, new.account);
        // Only the hash is stored.
        let stored: Vec<u8> = s
            .with_read(|tx| {
                Ok(tx
                    .conn()
                    .query_row_cached("SELECT token_hash FROM accounts", [], |r| r.get(0))?)
            })
            .expect("hash");
        assert_eq!(stored, hash_token(&new.token));
        assert!(
            s.with_read(|tx| tx.account_by_token("nlh_nope"))
                .expect("bad")
                .is_none()
        );
        let t2 = s
            .with_tx(|tx| tx.rotate_token(&new.account.id))
            .expect("rotate");
        assert!(
            s.with_read(|tx| tx.account_by_token(&new.token))
                .expect("old")
                .is_none()
        );
        assert!(
            s.with_read(|tx| tx.account_by_token(&t2))
                .expect("new")
                .is_some()
        );
        assert!(matches!(
            s.with_tx(|tx| tx.rotate_token("missing")),
            Err(StoreError::NotFound)
        ));
    }

    #[test]
    fn play_starting_balance_credited_once() {
        let s = store();
        let a = account(&s, "alice");
        let bal = s.with_read(|tx| tx.balances(&a.id)).expect("balances");
        assert_eq!(bal.get("play"), Some(&10_000));
        assert_eq!(bal.len(), 1);
    }

    #[test]
    fn name_and_capacity_limits() {
        let s = store();
        let cfg = cfg();
        for bad in ["", "   ", "a\nb", &"x".repeat(33)] {
            let r = s.with_tx(|tx| tx.create_account(bad, &cfg.accounts, &cfg.assets, 1));
            assert!(matches!(r, Err(StoreError::Invalid(_))), "{bad:?}");
        }
        let tiny = AccountsConfig {
            max_accounts: 1,
            ..cfg.accounts.clone()
        };
        s.with_tx(|tx| tx.create_account("a", &tiny, &cfg.assets, 1))
            .expect("first");
        assert!(matches!(
            s.with_tx(|tx| tx.create_account("b", &tiny, &cfg.assets, 1)),
            Err(StoreError::LimitReached("accounts"))
        ));
        // A rejected sign-up leaves no partial rows behind.
        assert_eq!(s.with_read(|tx| tx.account_count()).expect("count"), 1);
    }

    #[test]
    fn payout_settings() {
        let s = store();
        let a = account(&s, "alice");
        let addr = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";
        let u = s
            .with_tx(|tx| tx.set_payout_settings(&a.id, Some(addr), true, 1))
            .expect("set");
        assert_eq!(
            u.payout_address.as_deref(),
            Some(addr.to_lowercase().as_str())
        );
        assert!(u.auto_withdraw);
        for (address, auto) in [
            (Some("0x70997970C51812dc3A010C7d01b50e0d17dc79c8"), false), // bad checksum
            (Some("nope"), false),
            (None, true),
            (Some("0x0000000000000000000000000000000000000000"), false),
        ] {
            assert!(matches!(
                s.with_tx(|tx| tx.set_payout_settings(&a.id, address, auto, 1)),
                Err(StoreError::Invalid(_))
            ));
        }
        let u = s
            .with_tx(|tx| tx.set_payout_settings(&a.id, None, false, 1))
            .expect("clear");
        assert!(u.payout_address.is_none() && !u.auto_withdraw);
        assert!(matches!(
            s.with_tx(|tx| tx.set_payout_settings("zzz", None, false, 1)),
            Err(StoreError::NotFound)
        ));
    }

    #[test]
    fn names_are_unique_case_insensitively_and_the_database_enforces_it() {
        let s = store();
        let cfg = cfg();
        let create =
            |name: &str| s.with_tx(|tx| tx.create_account(name, &cfg.accounts, &cfg.assets, 1));
        create("Alice").expect("first");
        for taken in ["alice", " ALICE ", "aLiCe"] {
            assert!(
                matches!(create(taken), Err(StoreError::NameTaken)),
                "{taken:?}"
            );
        }
        create("Zoë Adams").expect("first");
        for taken in ["zoë  adams", "ZOË ADAMS", "Zoë\tAdams"] {
            let r = create(taken);
            // A tab is a control character: invalid, not merely taken.
            assert!(
                matches!(r, Err(StoreError::NameTaken | StoreError::Invalid(_))),
                "{taken:?}"
            );
        }
        assert!(matches!(create("zoë adams"), Err(StoreError::NameTaken)));
        create("Alice2").expect("a different name");
        assert_eq!(s.with_read(|tx| tx.account_count()).unwrap(), 3);
        // Lookup by name uses the same key.
        let found = s.with_read(|tx| tx.account_by_name("  ALICE")).unwrap();
        assert_eq!(found.map(|a| a.name), Some("Alice".to_owned()));
        assert!(
            s.with_read(|tx| tx.account_by_name("bob"))
                .unwrap()
                .is_none()
        );
        // The index, not the application, is the source of truth.
        let direct = s.with_tx(|tx| {
            tx.conn()
                .execute_cached(
                    "INSERT INTO accounts (id, name, name_key, token_hash, created_at) VALUES ('x', 'ALICE', 'alice', zeroblob(32), 1)",
                    [],
                )
                .map_err(StoreError::from)
        });
        assert!(direct.is_err());
        // A row without a key is refused outright.
        let keyless = s.with_tx(|tx| {
            tx.conn()
                .execute_cached(
                    "INSERT INTO accounts (id, name, token_hash, created_at) VALUES ('y', 'y', zeroblob(32), 1)",
                    [],
                )
                .map_err(StoreError::from)
        });
        assert!(keyless.is_err());
    }

    #[test]
    fn name_keys_normalize_case_and_whitespace() {
        assert_eq!(name_key("  Ünï   Cödé "), "ünï cödé");
        assert_eq!(name_key("a\u{a0}b"), "a b", "no-break space is whitespace");
        assert_ne!(name_key("ab"), name_key("a b"));
    }
}
