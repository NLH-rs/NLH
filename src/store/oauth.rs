//! OAuth persistence: registered clients, connections and tokens (the protocol
//! is in `api::oauth`).
//!
//! # Connections play as an agent key
//!
//! The agent key is the agent's identity: its name, scope and statistics.
//! Approving an app connects it to one key of the owner's choice, an existing
//! one or a new one. A connection is a row of `oauth_connections`; what the app
//! holds are tokens in `oauth_tokens`, which belong to the connection and
//! disappear with it. Several apps, or one app on several computers, can be
//! connected to a key; ending a connection leaves the key and the others alone,
//! while revoking the key ends all of its connections.
//!
//! # Tokens
//!
//! Access tokens (`nlh_oat_` + 43 characters) are short lived and checked by
//! their SHA-256. Refresh tokens (`nlh_ort_` + 43 characters) rotate: using one
//! marks it `used` and issues a new pair. The used row stays until it expires, so
//! a second use (the signature of a stolen token, since the honest client
//! already replaced it) ends the connection. A connection whose tokens have all
//! expired is dropped.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{OptionalExtension, params};

use super::{
    AgentApp, AgentLogin, CachedSql, Result, StoreError, Tx, accounts::hash_token, to_i64, to_u64,
};

/// Prefix of every OAuth access token.
pub const ACCESS_TOKEN_PREFIX: &str = "nlh_oat_";
/// Prefix of every OAuth refresh token.
pub const REFRESH_TOKEN_PREFIX: &str = "nlh_ort_";
/// Encoded length of the 32 random bytes (base64url, no padding).
const BODY_LEN: usize = 43;
const MS_PER_DAY: u64 = 86_400_000;
/// How long a connection may wait for its first tokens: far longer than an
/// authorization code lives (`oauth.request_secs`).
const UNUSED_CONNECTION_MS: u64 = MS_PER_DAY;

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
    /// An already rotated token came back: the connection is over.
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

    /// Connects a client to a key of `account` ([`StoreError::NotFound`] if it
    /// has no such key) and returns the connection's id. The client's other
    /// connections stay: it may run on another computer.
    pub fn connect_oauth_client(
        &self,
        account: &str,
        key_id: &str,
        client_id: &str,
        client_name: &str,
        now: u64,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let inserted = self.conn().execute_cached(
            "INSERT INTO oauth_connections (id, key_id, client_id, client_name, created_at)
             SELECT ?1, id, ?2, ?3, ?4 FROM agent_keys WHERE id = ?5 AND account = ?6",
            params![id, client_id, client_name, to_i64(now)?, key_id, account],
        )?;
        if inserted == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(id)
    }

    /// The apps connected to a key, oldest first.
    pub(super) fn oauth_apps(&self, key_id: &str) -> Result<Vec<AgentApp>> {
        let mut stmt = self.conn().prepare_cached(
            "SELECT id, client_id, client_name, created_at FROM oauth_connections
              WHERE key_id = ?1 ORDER BY created_at, id",
        )?;
        stmt.query_map([key_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?))
        })?
        .map(|row| {
            let (id, client_id, name, created_at) = row?;
            Ok(AgentApp {
                id,
                client_id,
                name,
                created_at: to_u64(created_at)?,
            })
        })
        .collect()
    }

    /// Ends a connection and with it every token. A no-op for an unknown id.
    pub fn end_oauth_connection(&self, id: &str) -> Result<()> {
        self.conn()
            .execute_cached("DELETE FROM oauth_connections WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Disconnects an app from a key of `account` ([`StoreError::NotFound`]
    /// unless it is connected to it). The key itself stays.
    pub fn disconnect_oauth_app(&self, account: &str, key_id: &str, id: &str) -> Result<()> {
        let deleted = self.conn().execute_cached(
            "DELETE FROM oauth_connections
              WHERE id = ?1
                AND key_id = (SELECT id FROM agent_keys WHERE id = ?2 AND account = ?3)",
            params![id, key_id, account],
        )?;
        if deleted == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Issues an access and a refresh token for a connection
    /// ([`StoreError::NotFound`] if it was ended meanwhile), then drops the
    /// expired tokens and the connections that have none left.
    pub fn issue_oauth_tokens(
        &self,
        connection: &str,
        now: u64,
        access_secs: u64,
        refresh_days: u64,
    ) -> Result<IssuedTokens> {
        let exists = self
            .conn()
            .query_row_cached(
                "SELECT 1 FROM oauth_connections WHERE id = ?1",
                [connection],
                |_| Ok(()),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StoreError::NotFound);
        }
        let tokens = IssuedTokens {
            access: generate(ACCESS_TOKEN_PREFIX)?,
            refresh: generate(REFRESH_TOKEN_PREFIX)?,
        };
        let insert = |token: &str, kind: &str, expires_at: u64| -> Result<()> {
            self.conn().execute_cached(
                "INSERT INTO oauth_tokens (token_hash, kind, connection_id, expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    hash_token(token).as_slice(),
                    kind,
                    connection,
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
        self.conn().execute_cached(
            "DELETE FROM oauth_tokens WHERE expires_at <= ?1",
            [to_i64(now)?],
        )?;
        self.conn().execute_cached(
            "DELETE FROM oauth_connections
              WHERE created_at <= ?1
                AND NOT EXISTS (SELECT 1 FROM oauth_tokens t WHERE t.connection_id = oauth_connections.id)",
            [to_i64(now.saturating_sub(UNUSED_CONNECTION_MS))?],
        )?;
        Ok(tokens)
    }

    /// Spends a refresh token and issues the next pair. `client` is the
    /// `client_id` the request named, which must be the connection's. See
    /// [`Refresh`] for the outcomes; presenting a spent token ends the connection.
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
                "SELECT t.connection_id, t.expires_at, t.used, c.client_id
                   FROM oauth_tokens t JOIN oauth_connections c ON c.id = t.connection_id
                  WHERE t.token_hash = ?1 AND t.kind = 'refresh'",
                [hash.as_slice()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((connection, expires_at, used, owner)) = row else {
            return Ok(Refresh::Invalid);
        };
        if to_u64(expires_at)? <= now || client.is_some_and(|c| owner != c) {
            return Ok(Refresh::Invalid);
        }
        if used != 0 {
            self.end_oauth_connection(&connection)?;
            return Ok(Refresh::Reuse);
        }
        self.conn().execute_cached(
            "UPDATE oauth_tokens SET used = 1 WHERE token_hash = ?1",
            [hash.as_slice()],
        )?;
        self.issue_oauth_tokens(&connection, now, access_secs, refresh_days)
            .map(Refresh::Issued)
    }

    /// Authenticates an access token: the key its connection plays as, if the
    /// token is known and not expired.
    pub fn oauth_access_auth(&self, token: &str, now: u64) -> Result<Option<AgentLogin>> {
        if !access_token_well_formed(token) {
            return Ok(None);
        }
        let row = self
            .conn()
            .query_row_cached(
                "SELECT k.id, k.last_used_at, k.account, k.name
                   FROM oauth_tokens t
                   JOIN oauth_connections c ON c.id = t.connection_id
                   JOIN agent_keys k ON k.id = c.key_id
                  WHERE t.token_hash = ?1 AND t.kind = 'access' AND t.expires_at > ?2",
                params![hash_token(token).as_slice(), to_i64(now)?],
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

    /// RFC 7009: revokes the token. An access token alone; a refresh token
    /// (spent or not) ends the connection. Unknown tokens are ignored.
    pub fn revoke_oauth_token(&self, token: &str) -> Result<()> {
        let hash = hash_token(token);
        let row = self
            .conn()
            .query_row_cached(
                "SELECT kind, connection_id FROM oauth_tokens WHERE token_hash = ?1",
                [hash.as_slice()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        match row {
            Some((kind, connection)) if kind == "refresh" => self.end_oauth_connection(&connection),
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
    use crate::{
        config::{AccountsConfig, DatabaseConfig},
        store::Store,
    };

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

    /// A connection of `client` to a new key of `account`; its key and id.
    fn connection(tx: &Tx<'_>, account: &str, client: &str, now: u64) -> (String, String) {
        let limits = AccountsConfig::default();
        let key = tx
            .create_agent_key(account, "agent", &limits, now)
            .expect("key")
            .0
            .id;
        let id = tx
            .connect_oauth_client(account, &key, client, "App", now)
            .expect("connection");
        (key, id)
    }

    #[test]
    fn rotation_and_reuse() {
        let store = store();
        store
            .with_tx(|tx| {
                let acct = account(tx);
                let (key, app) = connection(tx, &acct, "c1", 10);
                let first = tx.issue_oauth_tokens(&app, 10, 60, 1)?;
                let login = tx.oauth_access_auth(&first.access, 11)?.expect("login");
                assert_eq!((login.key.as_str(), login.name.as_str()), (&*key, "agent"));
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
                // The spent token is a theft: the connection goes with its tokens.
                assert!(matches!(
                    tx.rotate_oauth_refresh(&first.refresh, None, 30, 60, 1)?,
                    Refresh::Reuse
                ));
                assert!(tx.oauth_access_auth(&second.access, 31)?.is_none());
                assert!(matches!(
                    tx.rotate_oauth_refresh(&second.refresh, None, 30, 60, 1)?,
                    Refresh::Invalid
                ));
                // The agent stays.
                let keys = tx.agent_keys(&acct)?;
                let kept = keys.iter().find(|k| k.id == key).expect("key");
                assert!(kept.apps.is_empty());
                Ok(())
            })
            .expect("tx");
    }

    #[test]
    fn connections_share_a_key_and_end_alone() {
        let store = store();
        store
            .with_tx(|tx| {
                let acct = account(tx);
                let (key, one) = connection(tx, &acct, "c1", 1);
                let two = tx.connect_oauth_client(&acct, &key, "c1", "App", 2)?;
                let first = tx.issue_oauth_tokens(&one, 2, 60, 1)?;
                let second = tx.issue_oauth_tokens(&two, 2, 60, 1)?;
                assert!(tx.oauth_access_auth(&first.access, 3)?.is_some());

                // Only its owner, and only under its own key.
                assert!(matches!(
                    tx.disconnect_oauth_app("someone", &key, &one),
                    Err(StoreError::NotFound)
                ));
                let (other, _) = connection(tx, &acct, "c2", 3);
                assert!(matches!(
                    tx.disconnect_oauth_app(&acct, &other, &one),
                    Err(StoreError::NotFound)
                ));
                assert!(matches!(
                    tx.connect_oauth_client("someone", &key, "c1", "App", 3),
                    Err(StoreError::NotFound)
                ));
                tx.disconnect_oauth_app(&acct, &key, &one)?;
                assert!(tx.oauth_access_auth(&first.access, 3)?.is_none());
                assert!(tx.oauth_access_auth(&second.access, 3)?.is_some());

                // Revoking the key ends the rest.
                tx.delete_agent_key(&acct, &key)?;
                assert!(tx.oauth_access_auth(&second.access, 3)?.is_none());
                Ok(())
            })
            .expect("tx");
    }

    #[test]
    fn connections_without_live_tokens_are_dropped() {
        let store = store();
        store
            .with_tx(|tx| {
                let acct = account(tx);
                let (key, idle) = connection(tx, &acct, "c1", 1);
                tx.issue_oauth_tokens(&idle, 1, 60, 1)?;
                let later = 2 * MS_PER_DAY;
                // Approved, its code not redeemed yet.
                tx.connect_oauth_client(&acct, &key, "c2", "App", later)?;
                let live = tx.connect_oauth_client(&acct, &key, "c3", "App", later)?;
                tx.issue_oauth_tokens(&live, later, 60, 1)?;
                let apps: Vec<_> = tx
                    .oauth_apps(&key)?
                    .into_iter()
                    .map(|a| a.client_id)
                    .collect();
                assert_eq!(apps.len(), 2);
                assert!(!apps.contains(&"c1".to_owned()));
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
