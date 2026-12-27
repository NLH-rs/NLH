//! OAuth 2.1 for the MCP server, so an MCP client (Claude, Claude Code, VS
//! Code, Cursor...) connects with nothing but `https://<host>/mcp` and the
//! person approves in the browser.
//!
//! This server is both the protected resource and its own authorization server
//! (same origin, `server.public_url`, which is the issuer). The consent page is
//! not served here: it belongs to the web client (`server.web_url`), which
//! calls the three `/v1/oauth/requests` endpoints below. Everything is off, and
//! its routes unregistered, unless `[oauth]` is enabled (see
//! [`OauthConfig`](crate::config::OauthConfig)). Specifications followed: MCP
//! authorization (2026-07-28), OAuth 2.1 drafts with PKCE (RFC 7636, `S256`
//! only), protected resource metadata (RFC 9728), authorization server metadata
//! (RFC 8414), resource indicators (RFC 8707), issuer identification (RFC 9207),
//! token revocation (RFC 7009), loopback and private-use redirects (RFC 8252),
//! client ID metadata documents (CIMD) and dynamic registration (RFC 7591).
//!
//! # The flow
//!
//! ```text
//! client                     api (this server)                      web client
//!   |  POST /mcp (no token)         |                                     |
//!   |<-- 401 WWW-Authenticate: Bearer resource_metadata=".../oauth-protected-resource/mcp"
//!   |  GET  /.well-known/oauth-protected-resource/mcp, .../oauth-authorization-server
//!   |  POST /register   (unless the client_id is a metadata URL)          |
//!   |  open GET /authorize?client_id&redirect_uri&code_challenge&resource&state
//!   |                               |-- 302 {web_url}/authorize?request=<id> -->
//!   |                               |<-- GET  /v1/oauth/requests/{id}      |
//!   |                               |<-- POST /v1/oauth/requests/{id}/approve  (account token)
//!   |<============ 302-style redirect to redirect_uri?code&state&iss =======|
//!   |  POST /token (code, code_verifier)  ->  access + refresh token
//!   |  POST /mcp, Authorization: Bearer <access token>
//! ```
//!
//! # Endpoints
//!
//! | Endpoint | Purpose |
//! |---|---|
//! | `GET /.well-known/oauth-protected-resource[/mcp]` | RFC 9728 document of `{public_url}/mcp` |
//! | `GET /.well-known/oauth-authorization-server` | RFC 8414 document |
//! | `POST /register` | RFC 7591 registration of a public client |
//! | `GET /authorize` | validates the request, hands the person to the web client |
//! | `POST /token` | code and refresh token grants |
//! | `POST /revoke` | RFC 7009 |
//! | `GET /v1/oauth/requests/{id}` | what the consent page shows |
//! | `POST /v1/oauth/requests/{id}/approve` | the owner allows: answers the address to return to |
//! | `POST /v1/oauth/requests/{id}/deny` | the person refuses: same |
//!
//! The metadata documents, `/register`, `/token` and `/revoke` answer browsers
//! of every origin (CORS), independent of `server.cors_origins`; the
//! `/v1/oauth/requests` endpoints use `server.cors_origins` like the rest of the
//! API. `/token`, `/register` and `/revoke` are rate limited per address (see
//! [`guard`](super::guard)).
//!
//! # Decisions worth knowing
//!
//! * **The redirect URI is validated before anything else.** If the client or
//!   its redirect URI is unknown the person is sent to the web client with an
//!   `error`, never to the unverified address. Every later error goes to the
//!   redirect URI with `error`, `error_description`, `state` and `iss`.
//! * **PKCE `S256` is mandatory**, `plain` and a missing challenge are refused.
//!   **`resource` is mandatory** at `/authorize` and must be `{public_url}/mcp`;
//!   a token request may repeat it. Clients are public (no secret).
//! * **The owner picks the agent when approving** (see
//!   [`store::oauth`](crate::store)): one of the account's agent keys, or a new
//!   one, which counts toward `accounts.max_agent_keys`. The app then plays as
//!   that key, with the agent scope only, and lists under it in Profile, where
//!   it can be disconnected alone. Approving again adds a connection: the same
//!   app may run on several computers.
//! * **Pending requests and authorization codes live in memory**, are single
//!   use, expire after `oauth.request_secs` and are bounded; a restart only
//!   asks the person to start over. Tokens and registered clients are in the
//!   database, by hash where secret.
//! * **Refresh tokens rotate**; presenting a rotated one again ends the
//!   connection (it can only be a stolen copy). Presenting an authorization code
//!   twice ends the connection it was issued for. The agent key stays.
//! * **Access tokens are good for `/mcp` only.** Their audience is the MCP
//!   resource, so the rest of the API refuses them (401) and, because the app
//!   plays as an agent key, even at `/mcp` they cannot do what a key cannot.

mod authorize;
mod clients;
mod metadata;
mod token;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError, RwLock},
};

use axum::{
    Router,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub use clients::{
    Client, FetchError, FetchFuture, Fetched, HttpFetcher, MetadataFetcher, ip_allowed,
    parse_client_id_url, redirect_matches, validate_redirect_uri,
};

use super::{error::ApiError, state::AppState};
use crate::config::{Config, OauthConfig};

/// The one scope: play at the tables, as an agent key does.
pub const SCOPE: &str = "play";
/// Pending requests (and, separately, authorization codes) held at once.
const MAX_PENDING: usize = 10_000;
/// Cached client metadata documents held at once.
const MAX_DOCUMENTS: usize = 1_000;
/// Metadata documents fetched at the same time.
const MAX_FETCHES: usize = 8;

/// An authorization request that passed `GET /authorize` and waits for the
/// person's answer.
#[derive(Debug, Clone)]
struct Pending {
    client: Client,
    redirect_uri: String,
    code_challenge: String,
    state: Option<String>,
    expires_at: u64,
}

/// An authorization code, bound to everything the token request must repeat.
#[derive(Debug)]
struct Code {
    // Held from before the connection is stored through the replay window.
    _slot: OwnedSemaphorePermit,
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    /// The connection approving created.
    connection: String,
    expires_at: u64,
    /// Redeemed once already: a second presentation ends the connection.
    redeemed: bool,
}

/// Why a code cannot be redeemed.
#[derive(Debug)]
enum CodeError {
    /// Unknown, expired, or not matching the request.
    Invalid,
    /// Already redeemed: end the connection of the first redemption.
    Reuse(String),
}

/// The OAuth service: configuration, the endpoints' derived URLs, and the
/// short-lived state that is kept in memory.
pub(crate) struct Oauth {
    cfg: OauthConfig,
    issuer: String,
    web_url: String,
    web_routing: crate::config::WebRouting,
    resource: String,
    room_name: String,
    requests: Mutex<HashMap<String, Pending>>,
    code_slots: Arc<Semaphore>,
    codes: Mutex<HashMap<String, Code>>,
    documents: Mutex<HashMap<String, (Client, u64)>>,
    fetcher: RwLock<Arc<dyn MetadataFetcher>>,
    fetches: tokio::sync::Semaphore,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 32 random bytes as base64url: an id, a code.
fn random_id() -> Result<String, ApiError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| ApiError::internal(format!("random: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Oauth {
    /// The service for `cfg`, or `None` when OAuth is off.
    pub(crate) fn new(cfg: &Config) -> Option<Self> {
        if !cfg.oauth.is_on(&cfg.server) {
            return None;
        }
        // Validated: both URLs are set when OAuth is on.
        let issuer = cfg.server.public_url.clone()?;
        let web_url = cfg.server.web_url.clone()?;
        Some(Self {
            cfg: cfg.oauth.clone(),
            resource: format!("{issuer}/mcp"),
            issuer,
            web_url,
            web_routing: cfg.server.web_routing,
            room_name: cfg.room.name.clone(),
            requests: Mutex::new(HashMap::new()),
            code_slots: Arc::new(Semaphore::new(MAX_PENDING)),
            codes: Mutex::new(HashMap::new()),
            documents: Mutex::new(HashMap::new()),
            fetcher: RwLock::new(Arc::new(HttpFetcher)),
            fetches: tokio::sync::Semaphore::new(MAX_FETCHES),
        })
    }

    /// Replaces the metadata document fetcher (see [`MetadataFetcher`]).
    pub(crate) fn set_fetcher(&self, fetcher: Arc<dyn MetadataFetcher>) {
        *self.fetcher.write().unwrap_or_else(PoisonError::into_inner) = fetcher;
        lock(&self.documents).clear();
    }

    /// The `WWW-Authenticate` challenge of `/mcp`: where to find the resource
    /// metadata, and why the credential was refused if one was sent.
    pub(crate) fn challenge(&self, invalid_token: bool) -> HeaderValue {
        let error = if invalid_token {
            "error=\"invalid_token\", "
        } else {
            ""
        };
        let value = format!(
            "Bearer {error}resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\", scope=\"{SCOPE}\"",
            self.issuer
        );
        HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static("Bearer"))
    }

    fn ttl_ms(&self) -> u64 {
        self.cfg.request_secs.saturating_mul(1000)
    }

    /// Stores a pending request; `None` when too many are waiting.
    fn put_request(&self, mut pending: Pending, now: u64) -> Result<Option<String>, ApiError> {
        pending.expires_at = now.saturating_add(self.ttl_ms());
        let id = random_id()?;
        let mut requests = lock(&self.requests);
        if requests.len() >= MAX_PENDING {
            requests.retain(|_, p| p.expires_at > now);
            if requests.len() >= MAX_PENDING {
                return Ok(None);
            }
        }
        requests.insert(id.clone(), pending);
        Ok(Some(id))
    }

    fn get_request(&self, id: &str, now: u64) -> Option<Pending> {
        lock(&self.requests)
            .get(id)
            .filter(|p| p.expires_at > now)
            .cloned()
    }

    /// Removes a request: answering it uses it up.
    fn take_request(&self, id: &str, now: u64) -> Option<Pending> {
        lock(&self.requests)
            .remove(id)
            .filter(|p| p.expires_at > now)
    }

    /// Do all fallible code and redirect preparation before committing a
    /// connection. Don't hold either in-memory lock while waiting for SQLite.
    fn approve_request(
        &self,
        id: String,
        now: u64,
        connect: impl FnOnce(&Client) -> Result<String, ApiError>,
    ) -> Result<String, ApiError> {
        let pending = self.take_request(&id, now).ok_or_else(request_not_found)?;
        let issue = || {
            let slot = self
                .code_slots
                .clone()
                .try_acquire_owned()
                .or_else(|_| {
                    lock(&self.codes).retain(|_, code| code.expires_at > now);
                    self.code_slots.clone().try_acquire_owned()
                })
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "capacity",
                        "too many authorization codes are pending, try again shortly",
                    )
                    .retry_after(5)
                })?;
            let code = random_id()?;
            let redirect = self
                .code_redirect(&pending.redirect_uri, &code, pending.state.as_deref())
                .ok_or_else(|| ApiError::internal("redirect uri cannot take a query"))?;
            let connection = connect(&pending.client)?;
            lock(&self.codes).insert(
                code,
                Code {
                    _slot: slot,
                    client_id: pending.client.id.clone(),
                    redirect_uri: pending.redirect_uri.clone(),
                    code_challenge: pending.code_challenge.clone(),
                    connection,
                    expires_at: now.saturating_add(self.ttl_ms()),
                    redeemed: false,
                },
            );
            Ok(redirect)
        };
        let result = issue();
        if result.is_err() {
            lock(&self.requests).insert(id, pending);
        }
        result
    }

    /// Redeems a code for the connection it was issued for. The code is spent
    /// whatever the outcome, except that a code that was redeemed successfully
    /// is kept until it expires so that a replay can be told from an unknown
    /// code (and end the connection).
    fn redeem_code(
        &self,
        code: &str,
        client_id: &str,
        redirect_uri: &str,
        verifier: &str,
        now: u64,
    ) -> Result<String, CodeError> {
        let mut codes = lock(&self.codes);
        let entry = codes.remove(code).ok_or(CodeError::Invalid)?;
        if entry.expires_at <= now {
            return Err(CodeError::Invalid);
        }
        if entry.redeemed {
            return Err(CodeError::Reuse(entry.connection));
        }
        let proof = URL_SAFE_NO_PAD.encode(<sha2::Sha256 as sha2::Digest>::digest(verifier));
        if entry.client_id != client_id
            || entry.redirect_uri != redirect_uri
            || !constant_time_eq(proof.as_bytes(), entry.code_challenge.as_bytes())
        {
            return Err(CodeError::Invalid);
        }
        let connection = entry.connection.clone();
        codes.insert(
            code.to_owned(),
            Code {
                redeemed: true,
                ..entry
            },
        );
        Ok(connection)
    }

    /// The client behind a `client_id`: a metadata document (fetched, checked
    /// and cached) or a registered client. `Err` carries a reason fit for the
    /// person.
    async fn resolve_client(&self, state: &AppState, client_id: &str) -> Result<Client, String> {
        let now = state.clock().now();
        if client_id.starts_with("https://") {
            if let Some((client, expires)) = lock(&self.documents).get(client_id)
                && *expires > now
            {
                return Ok(client.clone());
            }
            parse_client_id_url(client_id).map_err(str::to_owned)?;
            let _slot = self
                .fetches
                .try_acquire()
                .map_err(|_| "too many client metadata requests, try again".to_owned())?;
            let fetcher = Arc::clone(&self.fetcher.read().unwrap_or_else(PoisonError::into_inner));
            let fetched = fetcher.fetch(client_id).await.map_err(|e| {
                tracing::info!(client_id, error = %e, "client metadata fetch failed");
                format!("the client metadata document could not be fetched: {e}")
            })?;
            let client = clients::parse_document(client_id, &fetched.body).map_err(|e| {
                tracing::info!(client_id, error = %e, "client metadata rejected");
                format!("the client metadata document is not valid: {e}")
            })?;
            let expires = now.saturating_add(clients::cache_secs(fetched.max_age) * 1000);
            let mut documents = lock(&self.documents);
            if documents.len() >= MAX_DOCUMENTS {
                documents.retain(|_, (_, e)| *e > now);
                if documents.len() >= MAX_DOCUMENTS {
                    documents.clear();
                }
            }
            documents.insert(client_id.to_owned(), (client.clone(), expires));
            return Ok(client);
        }
        let id = client_id.to_owned();
        let found = state
            .blocking(move |s| {
                s.store()
                    .with_read(|tx| tx.oauth_client(&id))
                    .map_err(ApiError::from)
            })
            .await
            .map_err(|_| "temporarily unavailable".to_owned())?;
        found
            .map(|c| Client {
                id: c.id,
                name: c.name,
                uri: c.client_uri,
                logo_uri: c.logo_uri,
                redirect_uris: c.redirect_uris,
                verified: false,
            })
            .ok_or_else(|| "unknown client_id".to_owned())
    }

    /// `{url}?k=v&...` with the pairs appended to any query `url` has.
    fn with_query(url: &str, pairs: &[(&str, Option<&str>)]) -> Option<String> {
        let mut url = Url::parse(url).ok()?;
        {
            let mut query = url.query_pairs_mut();
            for (k, v) in pairs {
                if let Some(v) = v {
                    query.append_pair(k, v);
                }
            }
        }
        Some(url.into())
    }

    /// The address to return to with an error (`iss` per RFC 9207).
    fn error_redirect(
        &self,
        redirect_uri: &str,
        error: &str,
        description: &str,
        state: Option<&str>,
    ) -> Option<String> {
        Self::with_query(
            redirect_uri,
            &[
                ("error", Some(error)),
                ("error_description", Some(description)),
                ("state", state),
                ("iss", Some(&self.issuer)),
            ],
        )
    }

    /// The address to return to with a code.
    fn code_redirect(&self, redirect_uri: &str, code: &str, state: Option<&str>) -> Option<String> {
        Self::with_query(
            redirect_uri,
            &[
                ("code", Some(code)),
                ("state", state),
                ("iss", Some(&self.issuer)),
            ],
        )
    }

    /// The consent page, or its error page.
    fn web_redirect(&self, pairs: &[(&str, Option<&str>)]) -> Option<String> {
        let route = Self::with_query(&format!("{}/authorize", self.web_url), pairs)?;
        let url = Url::parse(&route).ok()?;
        Some(self.web_routing.client_link(url, Some(&self.issuer)).into())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A 302 with `Location`.
fn found(location: Option<String>) -> Response {
    match location.and_then(|l| HeaderValue::from_str(&l).ok()) {
        Some(location) => (StatusCode::FOUND, [(header::LOCATION, location)]).into_response(),
        None => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the authorization request cannot be answered",
        )
        .into_response(),
    }
}

/// An error answered by the token, registration and revocation endpoints:
/// RFC 6749 section 5.2 (`error`, `error_description`), with RFC 7591's
/// registration errors.
#[derive(Debug)]
pub(crate) struct OauthError {
    status: StatusCode,
    error: &'static str,
    description: String,
}

impl OauthError {
    fn new(status: StatusCode, error: &'static str, description: impl Into<String>) -> Self {
        Self {
            status,
            error,
            description: description.into(),
        }
    }

    fn bad(error: &'static str, description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, error, description)
    }
}

impl From<ApiError> for OauthError {
    fn from(e: ApiError) -> Self {
        if e.status() == StatusCode::SERVICE_UNAVAILABLE {
            Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "temporarily_unavailable",
                e.message(),
            )
        } else {
            Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "internal error",
            )
        }
    }
}

impl IntoResponse for OauthError {
    fn into_response(self) -> Response {
        let body = json!({"error": self.error, "error_description": self.description});
        (
            self.status,
            [(header::PRAGMA, HeaderValue::from_static("no-cache"))],
            axum::Json(body),
        )
            .into_response()
    }
}

/// The error of a registration without usable redirect URIs.
const MAX_REDIRECT_URIS_NOTE: &str = "redirect_uris must list 1 to 10 URIs: https, http on a loopback address, or a private-use scheme";

/// `404 oauth_request_not_found`.
fn request_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "oauth_request_not_found",
        "this connection request is unknown, expired or already answered",
    )
}

/// Routes of the endpoints that answer browsers of any origin (CORS is
/// widened for these paths, see [`open_cors_path`]).
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(metadata::resource),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(metadata::resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(metadata::authorization_server),
        )
        .route("/authorize", get(authorize::authorize))
        .route("/token", post(token::token))
        .route("/register", post(token::register))
        .route("/revoke", post(token::revoke))
        .route("/v1/oauth/requests/{id}", get(authorize::request))
        .route("/v1/oauth/requests/{id}/approve", post(authorize::approve))
        .route("/v1/oauth/requests/{id}/deny", post(authorize::deny))
}

/// Paths browsers of any origin may call: the metadata documents and the
/// token, registration and revocation endpoints.
pub(super) fn open_cors_path(path: &str) -> bool {
    path.starts_with("/.well-known/oauth-") || matches!(path, "/token" | "/register" | "/revoke")
}

/// A JSON value for the metadata endpoints.
fn json_ok(value: Value) -> axum::Json<Value> {
    axum::Json(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_reserves_a_code_before_granting_and_releases_it_on_failure() {
        let mut cfg = Config::default();
        cfg.server.public_url = Some("https://room.example".into());
        cfg.server.web_url = cfg.server.public_url.clone();
        let oauth = Oauth::new(&cfg).unwrap();
        let pending = Pending {
            client: Client {
                id: "client".into(),
                name: "Test".into(),
                verified: false,
                uri: None,
                logo_uri: None,
                redirect_uris: vec![],
            },
            redirect_uri: "https://client.example/callback".into(),
            code_challenge: "challenge".into(),
            state: None,
            expires_at: 0,
        };
        let id = oauth.put_request(pending.clone(), 10).unwrap().unwrap();
        let reserved = oauth
            .code_slots
            .try_acquire_many(MAX_PENDING as u32)
            .unwrap();
        assert!(
            oauth
                .approve_request(id.clone(), 10, |_| panic!("no grant without a code"))
                .is_err()
        );
        assert!(oauth.get_request(&id, 10).is_some());
        drop(reserved);
        assert!(
            oauth
                .approve_request(id.clone(), 11, |_| Err(ApiError::internal("store error")))
                .is_err()
        );
        assert_eq!(oauth.code_slots.available_permits(), MAX_PENDING);
        let redirect = oauth
            .approve_request(id.clone(), 12, |_| Ok("key".into()))
            .unwrap();
        assert!(redirect.contains("code="));
        assert!(oauth.get_request(&id, 12).is_none());
        assert_eq!(oauth.code_slots.available_permits(), MAX_PENDING - 1);
        let _others = oauth
            .code_slots
            .try_acquire_many(MAX_PENDING as u32 - 1)
            .unwrap();
        let now = 12 + oauth.ttl_ms();
        let next = oauth.put_request(pending, now).unwrap().unwrap();
        oauth
            .approve_request(next, now, |_| Ok("second".into()))
            .unwrap();
        assert_eq!(lock(&oauth.codes).len(), 1, "the expired code made room");
    }
}
