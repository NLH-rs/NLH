//! OAuth persistence: registered clients, grants and tokens (the protocol is in
//! `api::oauth`).
//!
//! # Grants are agent keys
//!
//! Approving an app creates an `agent_keys` row with `oauth_client` set. Its
//! secret is random and thrown away, so it can never authenticate by itself;
//! what the app holds are tokens in `oauth_tokens`, which belong to the row and
//! disappear with it. Everything that already works for keys follows: the grant
//! lists in `GET /v1/me/agent-keys` (with its `app`), counts toward
//! `accounts.max_agent_keys` and is revoked by `DELETE /v1/me/agent-keys/{id}`,
//! and since it is an agent key it acts with the agent scope only.
//!
//! # Tokens
//!
//! Access tokens (`nlh_oat_` + 43 characters) are short lived and checked by
//! their SHA-256. Refresh tokens (`nlh_ort_` + 43 characters) rotate: using one
//! marks it `used` and issues a new pair. The used row stays until it expires, so
//! a second use (the signature of a stolen token, since the honest client
//! already replaced it) revokes the whole grant.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{OptionalExtension, params};

use super::{AgentLogin, CachedSql, Result, StoreError, Tx, accounts::hash_token, to_i64, to_u64};
use crate::config::AccountsConfig;

/// Prefix of every OAuth access token.
pub const ACCESS_TOKEN_PREFIX: &str = "nlh_oat_";
/// Prefix of every OAuth refresh token.
pub const REFRESH_TOKEN_PREFIX: &str = "nlh_ort_";
/// Encoded length of the 32 random bytes (base64url, no padding).
const BODY_LEN: usize = 43;
const MS_PER_DAY: u64 = 86_400_000;

fn body_well_formed(body: &str) -> bool {
    body.len() == BODY_LEN
        && body
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Cheap syntax check of an access token, done before touching the database.
pub fn access_token_well_formed(token: &str) -> bool {
    token
        .strip_prefix(ACCESS_TOKEN_PREFIX)
        .is_some_and(body_well_formed)
}

fn refresh_token_well_formed(token: &str) -> bool {
    token
        .strip_prefix(REFRESH_TOKEN_PREFIX)
        .is_some_and(body_well_formed)
}

fn generate(prefix: &str) -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| StoreError::Random)?;
    Ok(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// A client registered with `POST /register`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OauthClient {
    /// The random client id.
    pub id: String,
    /// Its display name.
    pub name: String,
    /// The redirect URIs it registered.
    pub redirect_uris: Vec<String>,
    /// Its home page, if given.
    pub client_uri: Option<String>,
    /// Its logo, if given.
    pub logo_uri: Option<String>,
    /// Registration time, Unix ms.
    pub created_at: u64,
}

/// A fresh access and refresh token (plaintext, shown once).
#[derive(Debug, Clone)]
pub struct IssuedTokens {
    /// `nlh_oat_...`
    pub access: String,
    /// `nlh_ort_...`
    pub refresh: String,
}

/// The result of presenting a refresh token.
#[derive(Debug)]
pub enum Refresh {
    /// Rotated: the old token is spent, these replace it.
    Issued(IssuedTokens),
    /// Unknown, expired or issued to another client.
    Invalid,
    /// An already rotated token came back: the grant is revoked.
    Reuse,
}

impl Tx<'_> {
    /// Stores a registered client and keeps at most `max` of them, dropping the
    /// oldest that no owner ever approved ([`StoreError::LimitReached`] when
    /// every one of them was).
    pub fn register_oauth_client(&self, client: &OauthClient, max: u64) -> Result<()> {
        let uris = serde_json::to_string(&client.redirect_uris)
            .map_err(|e| StoreError::Invalid(e.to_string()))?;
        self.conn().execute_cached(
            "INSERT INTO oauth_clients (id, name, redirect_uris, client_uri, logo_uri, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                client.id,
                client.name,
                uris,
                client.client_uri,
                client.logo_uri,
                to_i64(client.created_at)?
            ],
        )?;
        let count = |tx: &Self| -> Result<u64> {
            to_u64(
                tx.conn()
                    .query_row_cached("SELECT COUNT(*) FROM oauth_clients", [], |r| r.get(0))?,
            )
        };
        let excess = count(self)?.saturating_sub(max);
        if excess > 0 {
            self.conn().execute_cached(
                "DELETE FROM oauth_clients WHERE id IN (
                     SELECT id FROM oauth_clients WHERE last_used_at IS NULL AND id <> ?1
                      ORDER BY created_at, id LIMIT ?2)",
                params![client.id, to_i64(excess)?],
            )?;
            if count(self)? > max {
                return Err(StoreError::LimitReached("oauth clients"));
            }
        }
        Ok(())
    }

    /// A registered client by id.
    pub fn oauth_client(&self, id: &str) -> Result<Option<OauthClient>> {
        let row = self
            .conn()
            .query_row_cached(
                "SELECT id, name, redirect_uris, client_uri, logo_uri, created_at
                   FROM oauth_clients WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(id, name, uris, client_uri, logo_uri, created_at)| {
            Ok(OauthClient {
                id,
                name,
                redirect_uris: serde_json::from_str(&uris)
                    .map_err(|e| StoreError::Invariant(format!("oauth client uris: {e}")))?,
                client_uri,
                logo_uri,
                created_at: to_u64(created_at)?,
            })
        })
        .transpose()
    }

    /// Records that an owner approved the client, which protects it from the
    /// eviction of never-used clients.
    pub fn touch_oauth_client(&self, id: &str, now: u64) -> Result<()> {
        self.conn().execute_cached(
            "UPDATE oauth_clients SET last_used_at = ?1 WHERE id = ?2",
            params![to_i64(now)?, id],
        )?;
        Ok(())
    }

    /// Creates the grant of `client_id` for `account`, replacing (and so
    /// revoking) the one it had. Returns the key id. A new grant counts toward
    /// `max_agent_keys` ([`StoreError::AgentKeysLimit`]); replacing one never
    /// fails on the limit.
    pub fn create_oauth_grant(
        &self,
        account: &str,
        client_id: &str,
        client_name: &str,
        limits: &AccountsConfig,
        now: u64,
    ) -> Result<String> {
        let replaced = self
            .conn()
            .query_row_cached(
                "DELETE FROM agent_keys WHERE account = ?1 AND oauth_client = ?2 RETURNING id",
                params![account, client_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if let Some(key) = replaced {
            self.set_live_agent_alias(account, &key, None);
        }
        let count: i64 = self.conn().query_row_cached(
            "SELECT COUNT(*) FROM agent_keys WHERE account = ?1 AND is_default = 0",
            [account],
            |r| r.get(0),
        )?;
        if to_u64(count)? >= limits.max_agent_keys {
            return Err(StoreError::AgentKeysLimit(limits.max_agent_keys));
        }
        let id = uuid::Uuid::new_v4().to_string();
        // The key's own secret is never revealed: the app works with tokens.
        let secret = generate(super::AGENT_TOKEN_PREFIX)?;
        let label: String = {
            let mut label = String::new();
            for c in client_name.chars() {
                if label.len() + c.len_utf8() > limits.max_name_bytes {
                    break;
                }
                label.push(c);
            }
            if label.trim().is_empty() {
                "App".to_owned()
            } else {
                label
            }
        };
        self.conn().execute_cached(
            "INSERT INTO agent_keys (id, account, name, token_hash, created_at, oauth_client, oauth_client_name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                account,
                label,
                hash_token(&secret).as_slice(),
                to_i64(now)?,
                client_id,
                client_name
            ],
        )?;
        Ok(id)
    }

    /// Revokes an OAuth grant (and with it every token). A no-op for an
    /// unknown id; never touches an ordinary key.
    pub fn delete_oauth_grant(&self, key_id: &str) -> Result<()> {
        let account = self.conn().query_row_cached(
            "DELETE FROM agent_keys WHERE id = ?1 AND oauth_client IS NOT NULL RETURNING account",
            [key_id],
            |row| row.get::<_, String>(0),
        ).optional()?;
        if let Some(account) = account {
            self.set_live_agent_alias(&account, key_id, None);
        }
        Ok(())
    }

    /// Issues an access and a refresh token for a grant
    /// ([`StoreError::NotFound`] if the grant was revoked meanwhile) and drops
    /// the expired tokens of every grant.
    pub fn issue_oauth_tokens(
        &self,
        key_id: &str,
        now: u64,
        access_secs: u64,
        refresh_days: u64,
    ) -> Result<IssuedTokens> {
        let exists = self
            .conn()
            .query_row_cached(
                "SELECT 1 FROM agent_keys WHERE id = ?1 AND oauth_client IS NOT NULL",
                [key_id],
                |_| Ok(()),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StoreError::NotFound);
        }
        self.conn().execute_cached(
            "DELETE FROM oauth_tokens WHERE expires_at <= ?1",
            [to_i64(now)?],
        )?;
        let tokens = IssuedTokens {
            access: generate(ACCESS_TOKEN_PREFIX)?,
            refresh: generate(REFRESH_TOKEN_PREFIX)?,
        };
        let insert = |token: &str, kind: &str, expires_at: u64| -> Result<()> {
            self.conn().execute_cached(
                "INSERT INTO oauth_tokens (token_hash, kind, key_id, expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    hash_token(token).as_slice(),
                    kind,
                    key_id,
                    to_i64(expires_at)?,
                    to_i64(now)?
                ],
            )?;
            Ok(())
        };
        insert(
            &tokens.access,
            "access",
            now.saturating_add(access_secs.saturating_mul(1000)),
        )?;
        insert(
            &tokens.refresh,
            "refresh",
            now.saturating_add(refresh_days.saturating_mul(MS_PER_DAY)),
        )?;
        Ok(tokens)
    }

    /// Spends a refresh token and issues the next pair. `client` is the
    /// `client_id` the request named, which must be the grant's. See
    /// [`Refresh`] for the outcomes; presenting a spent token revokes the grant.
    pub fn rotate_oauth_refresh(
        &self,
        token: &str,
        client: Option<&str>,
        now: u64,
        access_secs: u64,
        refresh_days: u64,
    ) -> Result<Refresh> {
        if !refresh_token_well_formed(token) {
            return Ok(Refresh::Invalid);
        }
        let hash = hash_token(token);
        let row = self
            .conn()
            .query_row_cached(
                "SELECT t.key_id, t.expires_at, t.used, k.oauth_client
                   FROM oauth_tokens t JOIN agent_keys k ON k.id = t.key_id
                  WHERE t.token_hash = ?1 AND t.kind = 'refresh'",
                [hash.as_slice()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((key_id, expires_at, used, owner)) = row else {
            return Ok(Refresh::Invalid);
        };
        if to_u64(expires_at)? <= now || client.is_some_and(|c| owner.as_deref() != Some(c)) {
            return Ok(Refresh::Invalid);
        }
        if used != 0 {
            self.delete_oauth_grant(&key_id)?;
            return Ok(Refresh::Reuse);
        }
        self.conn().execute_cached(
            "UPDATE oauth_tokens SET used = 1 WHERE token_hash = ?1",
            [hash.as_slice()],
        )?;
        self.issue_oauth_tokens(&key_id, now, access_secs, refresh_days)
            .map(Refresh::Issued)
    }

    /// Authenticates an access token: the grant's key, if the token is known
    /// and not expired.
    pub fn oauth_access_auth(&self, token: &str, now: u64) -> Result<Option<AgentLogin>> {
        if !access_token_well_formed(token) {
            return Ok(None);
        }
        let row = self
            .conn()
            .query_row_cached(
                "SELECT k.id, k.last_used_at, k.account
                   FROM oauth_tokens t JOIN agent_keys k ON k.id = t.key_id
                  WHERE t.token_hash = ?1 AND t.kind = 'access' AND t.expires_at > ?2",
                params![hash_token(token).as_slice(), to_i64(now)?],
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

    /// RFC 7009: revokes the token. An access token alone; a refresh token
    /// (spent or not) takes the whole grant. Unknown tokens are ignored.
    pub fn revoke_oauth_token(&self, token: &str) -> Result<()> {
        let hash = hash_token(token);
        let row = self
            .conn()
            .query_row_cached(
                "SELECT kind, key_id FROM oauth_tokens WHERE token_hash = ?1",
                [hash.as_slice()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        match row {
            Some((kind, key_id)) if kind == "refresh" => self.delete_oauth_grant(&key_id),
            Some(_) => {
                self.conn().execute_cached(
                    "DELETE FROM oauth_tokens WHERE token_hash = ?1",
                    [hash.as_slice()],
                )?;
                Ok(())
            }
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::DatabaseConfig, store::Store};

    fn store() -> Store {
        Store::open(&DatabaseConfig {
            path: ":memory:".into(),
            ..DatabaseConfig::default()
        })
        .expect("store")
    }

    fn account(tx: &Tx<'_>) -> String {
        tx.create_account("alice", &AccountsConfig::default(), &[], 1)
            .expect("account")
            .account
            .id
    }

    #[test]
    fn well_formedness() {
        let t = generate(ACCESS_TOKEN_PREFIX).expect("token");
        assert!(access_token_well_formed(&t));
        assert!(!access_token_well_formed(
            &t.replace("nlh_oat_", "nlh_ort_")
        ));
        assert!(!access_token_well_formed("nlh_oat_short"));
        assert!(refresh_token_well_formed(
            &generate(REFRESH_TOKEN_PREFIX).expect("token")
        ));
    }

    #[test]
    fn rotation_and_reuse() {
        let store = store();
        store
            .with_tx(|tx| {
                let acct = account(tx);
                let limits = AccountsConfig::default();
                let key = tx.create_oauth_grant(&acct, "c1", "App", &limits, 10)?;
                let first = tx.issue_oauth_tokens(&key, 10, 60, 1)?;
                assert!(tx.oauth_access_auth(&first.access, 11)?.is_some());
                assert!(tx.oauth_access_auth(&first.access, 10 + 60_000)?.is_none());

                // Another client's refresh does not rotate.
                assert!(matches!(
                    tx.rotate_oauth_refresh(&first.refresh, Some("other"), 20, 60, 1)?,
                    Refresh::Invalid
                ));
                let Refresh::Issued(second) =
                    tx.rotate_oauth_refresh(&first.refresh, Some("c1"), 20, 60, 1)?
                else {
                    panic!("rotated");
                };
                assert!(tx.oauth_access_auth(&second.access, 21)?.is_some());
                // The spent token is a theft: the grant goes with its tokens.
                assert!(matches!(
                    tx.rotate_oauth_refresh(&first.refresh, None, 30, 60, 1)?,
                    Refresh::Reuse
                ));
                assert!(tx.oauth_access_auth(&second.access, 31)?.is_none());
                assert!(matches!(
                    tx.rotate_oauth_refresh(&second.refresh, None, 30, 60, 1)?,
                    Refresh::Invalid
                ));
                Ok(())
            })
            .expect("tx");
    }

    #[test]
    fn grants_are_replaced_and_limited() {
        let store = store();
        store
            .with_tx(|tx| {
                let acct = account(tx);
                let limits = AccountsConfig {
                    max_agent_keys: 2,
                    ..AccountsConfig::default()
                };
                let a = tx.create_oauth_grant(&acct, "c1", "One", &limits, 1)?;
                let t = tx.issue_oauth_tokens(&a, 1, 60, 1)?;
                let b = tx.create_oauth_grant(&acct, "c1", "One", &limits, 2)?;
                assert_ne!(a, b);
                assert!(tx.oauth_access_auth(&t.access, 3)?.is_none(), "replaced");
                tx.create_oauth_grant(&acct, "c2", "Two", &limits, 3)?;
                assert!(matches!(
                    tx.create_oauth_grant(&acct, "c3", "Three", &limits, 4),
                    Err(StoreError::AgentKeysLimit(2))
                ));
                // Replacing still works at the limit.
                tx.create_oauth_grant(&acct, "c2", "Two", &limits, 5)?;
                let apps: Vec<_> = tx
                    .agent_keys(&acct)?
                    .into_iter()
                    .filter_map(|k| k.app.map(|a| a.client_id))
                    .collect();
                assert_eq!(apps.len(), 2);
                Ok(())
            })
            .expect("tx");
    }

    #[test]
    fn client_cap_evicts_the_oldest_unused() {
        let store = store();
        let client = |id: &str, at: u64| OauthClient {
            id: id.into(),
            name: id.into(),
            redirect_uris: vec!["https://a.example/cb".into()],
            client_uri: None,
            logo_uri: None,
            created_at: at,
        };
        store
            .with_tx(|tx| {
                tx.register_oauth_client(&client("a", 1), 2)?;
                tx.touch_oauth_client("a", 5)?;
                tx.register_oauth_client(&client("b", 2), 2)?;
                tx.register_oauth_client(&client("c", 3), 2)?;
                assert!(tx.oauth_client("a")?.is_some(), "approved ones stay");
                assert!(tx.oauth_client("b")?.is_none(), "oldest unused goes");
                assert!(tx.oauth_client("c")?.is_some());
                assert_eq!(
                    tx.oauth_client("c")?.expect("c").redirect_uris,
                    ["https://a.example/cb"]
                );
                Ok(())
            })
            .expect("tx");
    }
}
