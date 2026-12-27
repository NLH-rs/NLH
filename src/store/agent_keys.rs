//! Agent keys: revocable credentials an account owner gives to an AI agent.
//!
//! A key authenticates as its owner's account but carries a narrower scope
//! (see `api::auth`): it may play, never move money or change credentials.
//! Keys look like `nlh_agent_` + base64url(32 random bytes); the prefix is
//! distinct from account tokens (`nlh_` + 43 characters), so the two kinds
//! never collide and a leaked key is recognisable by secret scanners. Only the
//! SHA-256 is stored.
//!
//! A key is the identity of one agent. Its secret is one way to play as it;
//! an app its owner connected with OAuth ([`store::oauth`](super::oauth)) is
//! another. The key lists those `apps`, and revoking it cuts them all off.
//!
//! # The default key
//!
//! Every account has one **default key**, so that an owner who knows nothing
//! about keys can hand an agent a working credential. Because only hashes are
//! stored, the default key's secret is not random but derived from the owner's
//! account token, which the server sees (and verifies) on every owner request:
//!
//! ```text
//! secret = "nlh_agent_" + base64url(HMAC-SHA256(key = account token,
//!                                                msg = "nlh agent key v1" || key id))
//! ```
//!
//! The derivation is domain separated (a different context string would give
//! an unrelated key), one way (a key reveals nothing about the token) and
//! deterministic, so the owner's next request re-derives exactly the same
//! secret and only its hash is persisted. Anyone who holds the token could
//! derive it, but the token already grants more than the key.
//!
//! * New accounts get the key when they are created.
//! * Any account without one gets it on its next owner request
//!   ([`Tx::ensure_default_agent_key`]): only a request carrying the token can
//!   derive the secret.
//! * Rotating the account token re-derives the key, so **the default key
//!   changes with the token** (the old secret stops working at once).
//! * Revoking the default key invalidates it; the next owner request provisions
//!   a fresh one (new id, hence a new secret). Revoking it is a reset: the
//!   owner always has a default key to hand to an agent.
//! * The default key does not count towards `accounts.max_agent_keys`.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::Sha256;
use uuid::Uuid;

use super::{
    CachedSql, LiveAgentAliases, Result, StoreError, Tx,
    accounts::{Account, hash_token, name_key, validate_name},
    to_i64, to_u64,
};
use crate::config::AccountsConfig;

pub(super) fn load_live_agent_aliases(conn: &Connection) -> Result<LiveAgentAliases> {
    let mut stmt = conn.prepare_cached(
        "SELECT account, id, benchmark_label FROM agent_keys
         WHERE benchmark_profile = 1 AND benchmark_label IS NOT NULL",
    )?;
    let mut rows = stmt.query([])?;
    let mut aliases = LiveAgentAliases::new();
    while let Some(row) = rows.next()? {
        if let (Ok(account), Ok(key)) = (
            row.get::<_, String>(0)?.parse(),
            row.get::<_, String>(1)?.parse(),
        ) {
            aliases.insert((account, key), row.get(2)?);
        }
    }
    Ok(aliases)
}

/// Prefix of every agent key.
pub const AGENT_TOKEN_PREFIX: &str = "nlh_agent_";
/// Encoded length of the 32 random key bytes (base64url, no padding).
const TOKEN_BODY_LEN: usize = 43;
/// Domain separator of the default key's derivation; bump the version to
/// change every derived key.
const DEFAULT_KEY_CONTEXT: &[u8] = b"nlh agent key v1";
/// Label of the default key.
pub const DEFAULT_KEY_NAME: &str = "Default";

/// An agent key as listed to its owner (the secret is never exposed again).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentKey {
    /// Private key id (UUID), used to edit or revoke it.
    pub id: String,
    /// The owner's private name for the key.
    pub name: String,
    /// Optional public alias on per-key benchmarks; `null` keeps it private.
    pub benchmark_label: Option<String>,
    /// Explicit consent to link a published benchmark alias to this account.
    pub benchmark_profile: bool,
    /// Creation time, Unix ms.
    pub created_at: u64,
    /// Last authenticated use, Unix ms (at most a minute stale); `null` if unused.
    pub last_used_at: Option<u64>,
    /// The account's default key: the owner can have it shown again.
    pub default: bool,
    /// The apps that play as this key after an OAuth approval, oldest first
    /// (see [`store::oauth`](super::oauth)).
    pub apps: Vec<AgentApp>,
}

/// An app connected to an agent key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentApp {
    /// The connection's id (UUID), used to disconnect the app.
    pub id: String,
    /// The client id: a registered id or the URL of its metadata document.
    pub client_id: String,
    /// The app's name as it showed on the approval page.
    pub name: String,
    /// When the owner approved it, Unix ms.
    pub created_at: u64,
}

/// The result of authenticating with an agent key.
#[derive(Debug, Clone)]
pub struct AgentLogin {
    /// The owning account.
    pub account: Account,
    /// The key's id.
    pub key: String,
    /// The owner's name for the key.
    pub name: String,
    /// When the key was last recorded as used, Unix ms.
    pub last_used_at: Option<u64>,
}

const KEY_COLUMNS: &str =
    "id, name, created_at, last_used_at, is_default, benchmark_label, benchmark_profile";

struct KeyRow {
    id: String,
    name: String,
    created_at: i64,
    last_used_at: Option<i64>,
    default: bool,
    benchmark_label: Option<String>,
    benchmark_profile: bool,
}

impl KeyRow {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            name: row.get(1)?,
            created_at: row.get(2)?,
            last_used_at: row.get(3)?,
            default: row.get(4)?,
            benchmark_label: row.get(5)?,
            benchmark_profile: row.get(6)?,
        })
    }

    fn into_key(self, tx: &Tx<'_>) -> Result<AgentKey> {
        Ok(AgentKey {
            apps: tx.oauth_apps(&self.id)?,
            id: self.id,
            name: self.name,
            benchmark_label: self.benchmark_label,
            benchmark_profile: self.benchmark_profile,
            created_at: to_u64(self.created_at)?,
            last_used_at: self.last_used_at.map(to_u64).transpose()?,
            default: self.default,
        })
    }
}

/// Cheap syntax check performed before touching the database.
pub fn agent_token_well_formed(token: &str) -> bool {
    token.strip_prefix(AGENT_TOKEN_PREFIX).is_some_and(|b| {
        b.len() == TOKEN_BODY_LEN
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    })
}

fn generate_agent_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| StoreError::Random)?;
    Ok(format!(
        "{AGENT_TOKEN_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(bytes)
    ))
}

/// The default key's secret for `account_token` and the key's `id`.
fn derive_default_token(account_token: &str, id: &str) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(account_token.as_bytes())
        // Any key length is valid for HMAC.
        .expect("HMAC accepts keys of any length");
    mac.update(DEFAULT_KEY_CONTEXT);
    mac.update(id.as_bytes());
    format!(
        "{AGENT_TOKEN_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
}

impl Tx<'_> {
    /// Creates a key for `account`; returns it with the plaintext token, which
    /// is shown exactly once. At most `max_agent_keys` keys per account, not
    /// counting the default key ([`StoreError::AgentKeysLimit`]).
    pub fn create_agent_key(
        &self,
        account: &str,
        name: &str,
        limits: &AccountsConfig,
        now: u64,
    ) -> Result<(AgentKey, String)> {
        let name = validate_name(name, limits)?;
        let count: i64 = self.conn().query_row_cached(
            "SELECT COUNT(*) FROM agent_keys WHERE account = ?1 AND is_default = 0",
            [account],
            |r| r.get(0),
        )?;
        if to_u64(count)? >= limits.max_agent_keys {
            return Err(StoreError::AgentKeysLimit(limits.max_agent_keys));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let token = generate_agent_token()?;
        self.conn().execute_cached(
            "INSERT INTO agent_keys (id, account, name, token_hash, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, account, name, hash_token(&token).as_slice(), to_i64(now)?],
        )?;
        let key = AgentKey {
            id,
            name: name.to_owned(),
            benchmark_label: None,
            benchmark_profile: false,
            created_at: now,
            last_used_at: None,
            default: false,
            apps: Vec::new(),
        };
        Ok((key, token))
    }

    /// The account's default key with its secret, provisioning it first if the
    /// account has none (it never had one, or the owner revoked it).
    /// `account_token` is the verified plaintext account token of the current
    /// owner request. An existing key whose hash no longer matches the token
    /// is re-derived, so the result always authenticates.
    pub fn ensure_default_agent_key(
        &self,
        account: &str,
        account_token: &str,
        now: u64,
    ) -> Result<(AgentKey, String)> {
        let existing = self
            .conn()
            .query_row_cached(
                &format!(
                    "SELECT {KEY_COLUMNS}, token_hash FROM agent_keys
                     WHERE account = ?1 AND is_default = 1"
                ),
                [account],
                |r| Ok((KeyRow::read(r)?, r.get::<_, Vec<u8>>(7)?)),
            )
            .optional()?;
        if let Some((key, hash)) = existing {
            let token = derive_default_token(account_token, &key.id);
            let current = hash_token(&token);
            if hash != current {
                self.conn().execute_cached(
                    "UPDATE agent_keys SET token_hash = ?1 WHERE id = ?2",
                    params![current.as_slice(), key.id],
                )?;
            }
            return Ok((key.into_key(self)?, token));
        }
        self.create_default_agent_key(account, account_token, now)
    }

    /// Inserts the default key of a new account.
    pub(super) fn create_default_agent_key(
        &self,
        account: &str,
        account_token: &str,
        now: u64,
    ) -> Result<(AgentKey, String)> {
        let id = uuid::Uuid::new_v4().to_string();
        let token = derive_default_token(account_token, &id);
        self.conn().execute_cached(
            "INSERT INTO agent_keys (id, account, name, token_hash, created_at, is_default)
             VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            params![
                id,
                account,
                DEFAULT_KEY_NAME,
                hash_token(&token).as_slice(),
                to_i64(now)?
            ],
        )?;
        let key = AgentKey {
            id,
            name: DEFAULT_KEY_NAME.to_owned(),
            benchmark_label: None,
            benchmark_profile: false,
            created_at: now,
            last_used_at: None,
            default: true,
            apps: Vec::new(),
        };
        Ok((key, token))
    }

    /// Re-derives the default key after the account token changed to
    /// `new_token` (a no-op without a default key).
    pub(super) fn rederive_default_agent_key(&self, account: &str, new_token: &str) -> Result<()> {
        let id = self
            .conn()
            .query_row_cached(
                "SELECT id FROM agent_keys WHERE account = ?1 AND is_default = 1",
                [account],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if let Some(id) = id {
            self.conn().execute_cached(
                "UPDATE agent_keys SET token_hash = ?1 WHERE id = ?2",
                params![
                    hash_token(&derive_default_token(new_token, &id)).as_slice(),
                    id
                ],
            )?;
        }
        Ok(())
    }

    /// The account's keys: the default key first, then oldest first.
    pub fn agent_keys(&self, account: &str) -> Result<Vec<AgentKey>> {
        let mut stmt = self.conn().prepare_cached(&format!(
            "SELECT {KEY_COLUMNS} FROM agent_keys
             WHERE account = ?1 ORDER BY is_default DESC, created_at, id"
        ))?;
        stmt.query_map([account], KeyRow::read)?
            .map(|row| row?.into_key(self))
            .collect()
    }

    /// Updates owner-facing metadata without changing the key or its secret.
    /// For the public label, `None` leaves it alone and `Some(None)` hides it
    /// and clears profile disclosure consent.
    pub fn update_agent_key(
        &self,
        account: &str,
        id: &str,
        name: Option<&str>,
        benchmark_label: Option<Option<&str>>,
        benchmark_profile: Option<bool>,
        limits: &AccountsConfig,
    ) -> Result<AgentKey> {
        if name.is_none() && benchmark_label.is_none() && benchmark_profile.is_none() {
            return Err(StoreError::Invalid(
                "provide a name, benchmark_label or benchmark_profile".into(),
            ));
        }
        let name = name.map(|s| validate_name(s, limits)).transpose()?;
        let label = benchmark_label
            .flatten()
            .map(|s| validate_name(s, limits))
            .transpose()?;
        if benchmark_profile == Some(true) && label.is_none() {
            let published = if benchmark_label.is_some() {
                false
            } else {
                self.conn()
                    .query_row_cached(
                        "SELECT benchmark_label IS NOT NULL FROM agent_keys WHERE account = ?1 AND id = ?2",
                        params![account, id],
                        |row| row.get::<_, bool>(0),
                    )
                    .optional()?
                    .ok_or(StoreError::NotFound)?
            };
            if !published {
                return Err(StoreError::Invalid(
                    "benchmark_profile requires a public benchmark_label".into(),
                ));
            }
        }
        let public_id = label.map(|_| uuid::Uuid::new_v4().to_string());
        let key = self
            .conn()
            .query_row_cached(
                &format!(
                    "UPDATE agent_keys
                        SET name = coalesce(?1, name),
                            benchmark_label = CASE WHEN ?2 THEN ?3 ELSE benchmark_label END,
                            benchmark_name_key = CASE WHEN ?2 THEN ?4 ELSE benchmark_name_key END,
                            benchmark_id = coalesce(benchmark_id, ?5),
                            benchmark_profile = CASE WHEN ?2 AND ?3 IS NULL THEN 0
                                                     ELSE coalesce(?6, benchmark_profile) END
                      WHERE account = ?7 AND id = ?8
                      RETURNING {KEY_COLUMNS}"
                ),
                params![
                    name,
                    benchmark_label.is_some(),
                    label,
                    label.map(name_key),
                    public_id,
                    benchmark_profile,
                    account,
                    id
                ],
                KeyRow::read,
            )
            .optional()?
            .ok_or(StoreError::NotFound)?
            .into_key(self)?;
        if benchmark_label.is_some() || benchmark_profile.is_some() {
            let alias = key
                .benchmark_label
                .as_ref()
                .filter(|_| key.benchmark_profile);
            self.set_live_agent_alias(account, id, alias.cloned());
        }
        Ok(key)
    }

    pub(super) fn set_live_agent_alias(&self, account: &str, key: &str, alias: Option<String>) {
        if let (Ok(account), Ok(key)) = (account.parse::<Uuid>(), key.parse::<Uuid>()) {
            self.live_agent_alias_changes
                .borrow_mut()
                .insert((account, key), alias);
        }
    }

    /// Revokes a key of `account`; it stops working at once, for the
    /// apps connected to it too. Revoking the
    /// default key resets it: the next [`Tx::ensure_default_agent_key`]
    /// provisions a new one.
    pub fn delete_agent_key(&self, account: &str, id: &str) -> Result<()> {
        let deleted = self.conn().execute_cached(
            "DELETE FROM agent_keys WHERE id = ?1 AND account = ?2",
            params![id, account],
        )?;
        if deleted == 0 {
            return Err(StoreError::NotFound);
        }
        self.set_live_agent_alias(account, id, None);
        Ok(())
    }

    /// Authenticates a plaintext agent key (looked up by its SHA-256).
    pub fn agent_key_auth(&self, token: &str) -> Result<Option<AgentLogin>> {
        if !agent_token_well_formed(token) {
            return Ok(None);
        }
        let row = self
            .conn()
            .query_row_cached(
                "SELECT k.id, k.last_used_at, k.account, k.name FROM agent_keys k WHERE k.token_hash = ?1",
                [hash_token(token).as_slice()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((key, last_used_at, account, name)) = row else {
            return Ok(None);
        };
        let account = self.account(&account)?.ok_or(StoreError::NotFound)?;
        Ok(Some(AgentLogin {
            account,
            key,
            name,
            last_used_at: last_used_at.map(to_u64).transpose()?,
        }))
    }

    /// Records a use of the key.
    pub fn mark_agent_key_used(&self, id: &str, now: u64) -> Result<()> {
        self.conn().execute_cached(
            "UPDATE agent_keys SET last_used_at = ?1 WHERE id = ?2",
            params![to_i64(now)?, id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    #[test]
    fn token_format_is_distinct_from_account_tokens() {
        let t = generate_agent_token().expect("token");
        assert!(agent_token_well_formed(&t) && !crate::store::token_well_formed(&t));
        let account = crate::store::generate_token().expect("token");
        assert!(!agent_token_well_formed(&account));
        assert!(!agent_token_well_formed("nlh_agent_short"));
    }

    #[test]
    fn lifecycle_limit_and_isolation() {
        let s = store();
        let cfg = cfg();
        let limits = AccountsConfig {
            max_agent_keys: 2,
            ..cfg.accounts.clone()
        };
        let (alice, bob) = (account(&s, "alice"), account(&s, "bob"));
        let (k1, t1) = s
            .with_tx(|tx| tx.create_agent_key(&alice.id, " laptop ", &limits, 10))
            .expect("create");
        assert_eq!((k1.name.as_str(), k1.last_used_at), ("laptop", None));
        s.with_tx(|tx| tx.create_agent_key(&alice.id, "phone", &limits, 11))
            .expect("second");
        assert!(matches!(
            s.with_tx(|tx| tx.create_agent_key(&alice.id, "third", &limits, 12)),
            Err(StoreError::AgentKeysLimit(2))
        ));
        // The limit is per account.
        s.with_tx(|tx| tx.create_agent_key(&bob.id, "bot", &limits, 13))
            .expect("bob");
        assert!(matches!(
            s.with_tx(|tx| tx.create_agent_key(&bob.id, "  ", &limits, 14)),
            Err(StoreError::Invalid(_))
        ));

        let login = s
            .with_read(|tx| tx.agent_key_auth(&t1))
            .expect("auth")
            .expect("found");
        assert_eq!(
            (login.account.id.as_str(), login.key.as_str()),
            (alice.id.as_str(), k1.id.as_str())
        );
        // An account token is not an agent key and vice versa.
        assert!(
            s.with_read(|tx| tx.account_by_token(&t1))
                .expect("read")
                .is_none()
        );
        s.with_tx(|tx| tx.mark_agent_key_used(&k1.id, 99))
            .expect("mark");
        let listed = s.with_read(|tx| tx.agent_keys(&alice.id)).expect("list");
        // The default key comes first and does not count towards the limit.
        assert_eq!(listed.len(), 3);
        assert!(listed[0].default && !listed[1].default);
        assert_eq!(listed[1].last_used_at, Some(99));

        // Only the owner can revoke.
        assert!(matches!(
            s.with_tx(|tx| tx.delete_agent_key(&bob.id, &k1.id)),
            Err(StoreError::NotFound)
        ));
        s.with_tx(|tx| tx.delete_agent_key(&alice.id, &k1.id))
            .expect("revoke");
        assert!(
            s.with_read(|tx| tx.agent_key_auth(&t1))
                .expect("auth")
                .is_none()
        );
        // Only the hash is stored.
        let stored: Vec<u8> = s
            .with_read(|tx| {
                Ok(tx.conn().query_row_cached(
                    "SELECT token_hash FROM agent_keys WHERE account = ?1 AND is_default = 0 LIMIT 1",
                    [&alice.id],
                    |r| r.get(0),
                )?)
            })
            .expect("hash");
        assert_eq!(stored.len(), 32);
    }

    /// The account with its real token (the fixture hides it).
    fn signup(s: &crate::store::Store, name: &str) -> (Account, String) {
        let cfg = cfg();
        let new = s
            .with_tx(|tx| tx.create_account(name, &cfg.accounts, &cfg.assets, 1000))
            .expect("account");
        (new.account, new.token)
    }

    fn stored_hashes(s: &crate::store::Store, account: &str) -> Vec<Vec<u8>> {
        s.with_read(|tx| {
            let mut stmt = tx.conn().prepare_cached(
                "SELECT token_hash FROM agent_keys WHERE account = ?1 ORDER BY created_at, id",
            )?;
            let rows = stmt.query_map([account], |r| r.get(0))?;
            Ok(rows.collect::<std::result::Result<Vec<Vec<u8>>, _>>()?)
        })
        .expect("hashes")
    }

    #[test]
    fn new_accounts_get_a_default_key_that_is_derived_and_stored_hashed() {
        let s = store();
        let (alice, token) = signup(&s, "alice");
        let keys = s.with_read(|tx| tx.agent_keys(&alice.id)).expect("list");
        assert_eq!(keys.len(), 1);
        assert!(keys[0].default && keys[0].name == DEFAULT_KEY_NAME);

        let (key, secret) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &token, 2000))
            .expect("ensure");
        assert_eq!(key.id, keys[0].id);
        assert!(agent_token_well_formed(&secret));
        // Deterministic: asking again re-displays the same secret.
        let (_, again) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &token, 3000))
            .expect("ensure");
        assert_eq!(again, secret);
        // It authenticates, and only its hash is stored.
        let login = s
            .with_read(|tx| tx.agent_key_auth(&secret))
            .expect("auth")
            .expect("found");
        assert_eq!(login.key, key.id);
        assert_eq!(
            stored_hashes(&s, &alice.id),
            vec![hash_token(&secret).to_vec()]
        );
        // Another account's token derives an unrelated key; the key is not the token.
        let (_, bob_token) = signup(&s, "bob");
        assert_ne!(derive_default_token(&bob_token, &key.id), secret);
        assert!(!secret.contains(&token));
    }

    #[test]
    fn rotating_the_account_token_re_derives_the_default_key_only() {
        let s = store();
        let (alice, token) = signup(&s, "alice");
        let (_, old) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &token, 1))
            .expect("ensure");
        let (_, other) = s
            .with_tx(|tx| tx.create_agent_key(&alice.id, "laptop", &cfg().accounts, 5))
            .expect("create");
        let new_token = s.with_tx(|tx| tx.rotate_token(&alice.id)).expect("rotate");
        assert!(
            s.with_read(|tx| tx.agent_key_auth(&old))
                .expect("auth")
                .is_none()
        );
        let (_, new) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &new_token, 6))
            .expect("ensure");
        assert_ne!(new, old);
        assert!(
            s.with_read(|tx| tx.agent_key_auth(&new))
                .expect("auth")
                .is_some()
        );
        assert!(
            s.with_read(|tx| tx.agent_key_auth(&other))
                .expect("auth")
                .is_some(),
            "ordinary keys survive a rotation"
        );
        // A stale hash is healed from the verified token.
        s.with_tx(|tx| {
            tx.conn().execute_cached(
                "UPDATE agent_keys SET token_hash = zeroblob(32) WHERE is_default = 1",
                [],
            )?;
            Ok(())
        })
        .expect("corrupt");
        let (_, healed) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &new_token, 7))
            .expect("ensure");
        assert_eq!(healed, new);
        assert!(
            s.with_read(|tx| tx.agent_key_auth(&healed))
                .expect("auth")
                .is_some()
        );
    }

    #[test]
    fn revoking_the_default_key_resets_it() {
        let s = store();
        let (alice, token) = signup(&s, "alice");
        let (key, old) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &token, 1))
            .expect("ensure");
        s.with_tx(|tx| tx.delete_agent_key(&alice.id, &key.id))
            .expect("revoke");
        assert!(
            s.with_read(|tx| tx.agent_keys(&alice.id))
                .expect("list")
                .is_empty()
        );
        assert!(
            s.with_read(|tx| tx.agent_key_auth(&old))
                .expect("auth")
                .is_none(),
            "the revoked secret stops working"
        );
        // The next request provisions a fresh key with a different secret.
        let (fresh, secret) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &token, 9))
            .expect("ensure");
        assert_ne!(fresh.id, key.id);
        assert_ne!(secret, old);
        assert_eq!(fresh.created_at, 9);
        assert!(fresh.default);
        assert!(
            s.with_read(|tx| tx.agent_key_auth(&secret))
                .expect("auth")
                .is_some()
        );
        // And it is stable from then on.
        let (same, again) = s
            .with_tx(|tx| tx.ensure_default_agent_key(&alice.id, &token, 10))
            .expect("ensure");
        assert_eq!((same.id, again), (fresh.id, secret));
        // Revoking an unknown or foreign key is NotFound.
        assert!(matches!(
            s.with_tx(|tx| tx.delete_agent_key(&alice.id, "nope")),
            Err(StoreError::NotFound)
        ));
    }
}
