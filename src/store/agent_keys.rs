//! Agent keys: revocable credentials an account owner gives to an AI agent.
//!
//! A key authenticates as its owner's account but carries a narrower scope
//! (see `api::auth`): it may play, never move money or change credentials.
//! Keys look like `nlh_agent_` + base64url(32 random bytes); the prefix is
//! distinct from account tokens (`nlh_` + 43 characters), so the two kinds
//! never collide and a leaked key is recognisable by secret scanners. Only the
//! SHA-256 is stored.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{
    Result, StoreError, Tx,
    accounts::{Account, hash_token, validate_name},
    to_i64, to_u64,
};
use crate::config::AccountsConfig;

/// Prefix of every agent key.
pub const AGENT_TOKEN_PREFIX: &str = "nlh_agent_";
/// Encoded length of the 32 random key bytes (base64url, no padding).
const TOKEN_BODY_LEN: usize = 43;

/// An agent key as listed to its owner (the secret is never exposed again).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentKey {
    /// Key id (UUID), used to revoke it.
    pub id: String,
    /// The owner's label for the key.
    pub name: String,
    /// Creation time, Unix ms.
    pub created_at: u64,
    /// Last authenticated use, Unix ms (at most a minute stale); `null` if unused.
    pub last_used_at: Option<u64>,
}

/// The result of authenticating with an agent key.
#[derive(Debug, Clone)]
pub struct AgentLogin {
    /// The owning account.
    pub account: Account,
    /// The key's id.
    pub key: String,
    /// When the key was last recorded as used, Unix ms.
    pub last_used_at: Option<u64>,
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

impl Tx<'_> {
    /// Creates a key for `account`; returns it with the plaintext token, which
    /// is shown exactly once. At most `max` keys per account
    /// ([`StoreError::AgentKeysLimit`]).
    pub fn create_agent_key(
        &self,
        account: &str,
        name: &str,
        limits: &AccountsConfig,
        now: u64,
    ) -> Result<(AgentKey, String)> {
        let name = validate_name(name, limits)?;
        let count: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM agent_keys WHERE account = ?1",
            [account],
            |r| r.get(0),
        )?;
        if to_u64(count)? >= limits.max_agent_keys {
            return Err(StoreError::AgentKeysLimit(limits.max_agent_keys));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let token = generate_agent_token()?;
        self.conn().execute(
            "INSERT INTO agent_keys (id, account, name, token_hash, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, account, name, hash_token(&token).as_slice(), to_i64(now)?],
        )?;
        let key = AgentKey {
            id,
            name: name.to_owned(),
            created_at: now,
            last_used_at: None,
        };
        Ok((key, token))
    }

    /// The account's keys, oldest first.
    pub fn agent_keys(&self, account: &str) -> Result<Vec<AgentKey>> {
        let mut stmt = self.conn().prepare(
            "SELECT id, name, created_at, last_used_at FROM agent_keys
              WHERE account = ?1 ORDER BY created_at, id",
        )?;
        let rows = stmt.query_map([account], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, Option<i64>>(3)?))
        })?;
        rows.map(|row| {
            let (id, name, created_at, last_used_at) = row?;
            Ok(AgentKey {
                id,
                name,
                created_at: to_u64(created_at)?,
                last_used_at: last_used_at.map(to_u64).transpose()?,
            })
        })
        .collect()
    }

    /// Revokes a key of `account`; it stops working at once.
    pub fn delete_agent_key(&self, account: &str, id: &str) -> Result<()> {
        let n = self.conn().execute(
            "DELETE FROM agent_keys WHERE id = ?1 AND account = ?2",
            params![id, account],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Authenticates a plaintext agent key (looked up by its SHA-256).
    pub fn agent_key_auth(&self, token: &str) -> Result<Option<AgentLogin>> {
        if !agent_token_well_formed(token) {
            return Ok(None);
        }
        let row = self
            .conn()
            .query_row(
                "SELECT k.id, k.last_used_at, k.account FROM agent_keys k WHERE k.token_hash = ?1",
                [hash_token(token).as_slice()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((key, last_used_at, account)) = row else {
            return Ok(None);
        };
        let account = self.account(&account)?.ok_or(StoreError::NotFound)?;
        Ok(Some(AgentLogin {
            account,
            key,
            last_used_at: last_used_at.map(to_u64).transpose()?,
        }))
    }

    /// Records a use of the key.
    pub fn mark_agent_key_used(&self, id: &str, now: u64) -> Result<()> {
        self.conn().execute(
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
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].last_used_at, Some(99));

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
                Ok(tx.conn().query_row(
                    "SELECT token_hash FROM agent_keys WHERE account = ?1 LIMIT 1",
                    [&alice.id],
                    |r| r.get(0),
                )?)
            })
            .expect("hash");
        assert_eq!(stored.len(), 32);
    }
}
