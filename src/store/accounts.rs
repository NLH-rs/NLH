//! Accounts and API tokens.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Result, StoreError, Tx, to_i64, to_u64};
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

/// Name of the migration whose data step is [`backfill_name_keys`].
pub(super) const NAME_KEYS_MIGRATION: &str = "0005_players";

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

/// Fills `accounts.name_key` of the accounts that existed before names had to
/// be unique (migration 0005). The oldest account keeps a name; each later
/// account with the same key gets `-` and the first characters of its id
/// appended (four, or more until the result is unused). Deterministic: accounts
/// are processed by `created_at`, then insertion order.
pub(super) fn backfill_name_keys(conn: &rusqlite::Connection) -> Result<()> {
    let mut stmt = conn.prepare("SELECT id, name FROM accounts ORDER BY created_at, rowid")?;
    let accounts: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);
    let mut taken = HashSet::new();
    let mut renamed = Vec::new();
    for (id, name) in accounts {
        let key = name_key(&name);
        if taken.insert(key.clone()) {
            conn.execute(
                "UPDATE accounts SET name_key = ?1 WHERE id = ?2",
                params![key, id],
            )?;
        } else {
            renamed.push((id, name));
        }
    }
    for (id, name) in renamed {
        let digits: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
        let unique = (4..=digits.len()).find_map(|len| {
            let candidate = format!("{name}-{}", &digits[..len]);
            taken.insert(name_key(&candidate)).then_some(candidate)
        });
        let candidate = unique.ok_or_else(|| {
            StoreError::Setup(format!("cannot find a unique name for account {id}"))
        })?;
        conn.execute(
            "UPDATE accounts SET name = ?1, name_key = ?2 WHERE id = ?3",
            params![candidate, name_key(&candidate), id],
        )?;
        tracing::warn!(account = %id, old = %name, new = %candidate, "renamed an account with a duplicate name");
    }
    Ok(())
}

const COLS: &str = "id, name, payout_address, auto_withdraw, created_at";

fn read_account(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, Option<String>, i64, i64)> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
}

fn build(row: (String, String, Option<String>, i64, i64)) -> Result<Account> {
    Ok(Account {
        id: row.0,
        name: row.1,
        payout_address: row.2,
        auto_withdraw: row.3 != 0,
        created_at: to_u64(row.4)?,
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
        let name = validate_name(name, limits)?;
        if self.account_count()? >= limits.max_accounts {
            return Err(StoreError::LimitReached("accounts"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let token = generate_token()?;
        // The unique index on `name_key` decides, so racing sign-ups cannot
        // both take a name.
        self.conn()
            .execute(
                "INSERT INTO accounts (id, name, name_key, token_hash, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, name, name_key(name), hash_token(&token).as_slice(), to_i64(now)?],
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
            .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?;
        to_u64(n)
    }

    /// Account by id.
    pub fn account(&self, id: &str) -> Result<Option<Account>> {
        self.conn()
            .query_row(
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
            .query_row(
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
            .query_row(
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
        let n = self.conn().execute(
            "UPDATE accounts SET token_hash = ?1 WHERE id = ?2",
            params![hash_token(&token).as_slice(), id],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        self.rederive_default_agent_key(id, &token)?;
        Ok(token)
    }

    /// Sets the payout address (validated, stored lowercase) and the auto-withdraw flag.
    pub fn set_payout_settings(
        &self,
        id: &str,
        address: Option<&str>,
        auto_withdraw: bool,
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
        let n = self.conn().execute(
            "UPDATE accounts SET payout_address = ?1, auto_withdraw = ?2 WHERE id = ?3",
            params![address, i64::from(auto_withdraw), id],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound);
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
        self.conn().execute(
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
    use crate::store::fixtures::*;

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
                    .query_row("SELECT token_hash FROM accounts", [], |r| r.get(0))?)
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
            .with_tx(|tx| tx.set_payout_settings(&a.id, Some(addr), true))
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
                s.with_tx(|tx| tx.set_payout_settings(&a.id, address, auto)),
                Err(StoreError::Invalid(_))
            ));
        }
        let u = s
            .with_tx(|tx| tx.set_payout_settings(&a.id, None, false))
            .expect("clear");
        assert!(u.payout_address.is_none() && !u.auto_withdraw);
        assert!(matches!(
            s.with_tx(|tx| tx.set_payout_settings("zzz", None, false)),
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
                .execute(
                    "INSERT INTO accounts (id, name, name_key, token_hash, created_at) VALUES ('x', 'ALICE', 'alice', zeroblob(32), 1)",
                    [],
                )
                .map_err(StoreError::from)
        });
        assert!(direct.is_err());
        // A row without a key is refused outright.
        let keyless = s.with_tx(|tx| {
            tx.conn()
                .execute(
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

    /// Opens a database at schema 0004, the last one before unique names.
    fn legacy() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().expect("conn");
        for (_, sql) in &crate::store::MIGRATIONS[..4] {
            conn.execute_batch(sql).expect("old migration");
        }
        conn.pragma_update(None, "user_version", 4)
            .expect("version");
        conn
    }

    #[test]
    fn migration_renames_duplicate_names_deterministically_and_keeps_the_data() {
        let mut conn = legacy();
        let account = |id: &str, name: &str, at: i64| {
            conn.execute(
                "INSERT INTO accounts (id, name, token_hash, created_at) VALUES (?1, ?2, randomblob(32), ?3)",
                params![id, name, at],
            )
            .expect("insert");
        };
        // Insertion order differs from age on purpose; ties are broken by rowid.
        account("c3000000-0000-4000-8000-000000000003", "Bob", 30);
        account("a1000000-0000-4000-8000-000000000001", "bob", 10);
        account("b2000000-0000-4000-8000-000000000002", "BOB", 20);
        account("d4000000-0000-4000-8000-000000000004", "dave", 40);
        // A name the rename would pick must be skipped.
        account("e5000000-0000-4000-8000-000000000005", "bob-b200", 50);
        account("f6000000-0000-4000-8000-000000000006", "Dave", 40);
        conn.execute(
            "INSERT INTO balances (account, asset, chips) VALUES ('a1000000-0000-4000-8000-000000000001', 'play', 77)",
            [],
        )
        .expect("balance");
        let before: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
            .unwrap();

        crate::store::migrate(&mut conn).expect("migrate");

        let names: Vec<(String, String)> = conn
            .prepare("SELECT id, name FROM accounts ORDER BY created_at, rowid")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let by = |prefix: &str| {
            names
                .iter()
                .find(|(id, _)| id.starts_with(prefix))
                .map(|(_, n)| n.as_str())
                .unwrap()
        };
        assert_eq!(by("a1"), "bob", "the oldest keeps the name");
        assert_eq!(
            by("b2"),
            "BOB-b2000",
            "the next gets a suffix of its id, longer if taken"
        );
        assert_eq!(by("c3"), "Bob-c300");
        assert_eq!(by("e5"), "bob-b200", "an existing name is never renamed");
        assert_eq!(by("d4"), "dave");
        assert_eq!(by("f6"), "Dave-f600");
        // Every account is keyed, the keys are unique, nothing was lost.
        let keys: std::collections::HashSet<String> = conn
            .prepare("SELECT name_key FROM accounts")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(keys.len() as i64, before);
        assert!(!keys.contains(""));
        let chips: i64 = conn
            .query_row("SELECT chips FROM balances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(chips, 77);
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version as usize, crate::store::MIGRATIONS.len());
    }
}
