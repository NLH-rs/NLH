//! Bearer authentication: account tokens (`nlh_...`) and agent keys
//! (`nlh_agent_...`), both looked up by SHA-256, and the optional admin token
//! (`NLH_ADMIN_TOKEN`, constant-time comparison).
//!
//! # Scopes
//! A request authenticates with either the **full account token** or one of the
//! account's **agent keys**; [`Authed::scope`] says which. An agent key acts
//! as the account for playing, but anything that moves money or changes
//! credentials takes [`OwnerAuthed`] instead of [`Authed`]: that extractor
//! refuses agent keys with 403 `agent_key_forbidden`. The scope is therefore
//! decided by a handler's signature, and a new endpoint is open to agents
//! only if its author picks the weaker extractor on purpose.
//!
//! OAuth access tokens (`nlh_oat_...`, see [`oauth`](super::oauth)) are agent
//! scope credentials for `POST /mcp` only: [`authenticate_mcp`] takes them,
//! [`authenticate`] (every other route) answers them with 401.

use std::ops::Deref;

use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION, request::Parts},
};
use uuid::Uuid;

use super::{error::ApiError, state::AppState};
use crate::{
    games::Control,
    store::{
        ACCESS_TOKEN_PREFIX, AGENT_TOKEN_PREFIX, Account, AgentLogin, access_token_well_formed,
        agent_token_well_formed, token_well_formed,
    },
};

/// How long a recorded `last_used_at` of an agent key stays unchanged.
const LAST_USED_GRANULARITY_MS: u64 = 60_000;

/// Extracts the bearer token, if the header is present.
pub(super) fn bearer(headers: &HeaderMap) -> Result<Option<&str>, ApiError> {
    let Some(value) = headers.get(AUTHORIZATION) else {
        return Ok(None);
    };
    let text = value
        .to_str()
        .map_err(|_| ApiError::unauthorized("malformed authorization header"))?;
    let (scheme, token) = text
        .split_once(' ')
        .ok_or_else(|| ApiError::unauthorized("expected \"Authorization: Bearer <token>\""))?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return Err(ApiError::unauthorized(
            "expected \"Authorization: Bearer <token>\"",
        ));
    }
    Ok(Some(token.trim()))
}

/// Authenticates a bearer token of either kind.
pub(super) async fn authenticate(state: &AppState, token: &str) -> Result<Authed, ApiError> {
    if token.starts_with(AGENT_TOKEN_PREFIX) {
        return authenticate_agent(state, token).await;
    }
    if token.starts_with(ACCESS_TOKEN_PREFIX) {
        return Err(ApiError::unauthorized(
            "OAuth access tokens are accepted at /mcp only",
        ));
    }
    if !token_well_formed(token) {
        return Err(ApiError::unauthorized("invalid token"));
    }
    let token = token.to_owned();
    let token_owned = token.clone();
    let account = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.account_by_token(&token))
                .map_err(ApiError::from)
        })
        .await?
        .ok_or_else(|| ApiError::unauthorized("invalid token"))?;
    Authed::new(account, Scope::Owner, Some(Secret(token_owned)))
}

/// Authenticates at `POST /mcp`, the one place that also takes OAuth access
/// tokens (`nlh_oat_...`, audience: the MCP resource): the app they belong
/// to plays as an agent key, so they act with the agent scope. Everything else behaves as
/// [`authenticate`].
pub(super) async fn authenticate_mcp(state: &AppState, token: &str) -> Result<Authed, ApiError> {
    if !token.starts_with(ACCESS_TOKEN_PREFIX) {
        return authenticate(state, token).await;
    }
    if !access_token_well_formed(token) {
        return Err(ApiError::unauthorized("invalid token"));
    }
    let token = token.to_owned();
    login_agent(state, move |s| {
        s.store()
            .with_read(|tx| tx.oauth_access_auth(&token, s.clock().now()))
            .map_err(ApiError::from)
    })
    .await
}

async fn authenticate_agent(state: &AppState, token: &str) -> Result<Authed, ApiError> {
    if !agent_token_well_formed(token) {
        return Err(ApiError::unauthorized("invalid token"));
    }
    let token = token.to_owned();
    login_agent(state, move |s| {
        s.store()
            .with_read(|tx| tx.agent_key_auth(&token))
            .map_err(ApiError::from)
    })
    .await
}

/// Looks an agent key (or the key an app plays as) up with `find`, records its use and
/// builds the request's identity.
async fn login_agent(
    state: &AppState,
    find: impl FnOnce(&AppState) -> Result<Option<AgentLogin>, ApiError> + Send + 'static,
) -> Result<Authed, ApiError> {
    let login = state
        .blocking(move |s| {
            let login = find(s)?;
            // Record the use at most once a minute per key, so the common
            // request stays a read.
            if let Some(login) = &login {
                let now = s.clock().now();
                if login
                    .last_used_at
                    .is_none_or(|t| now.saturating_sub(t) >= LAST_USED_GRANULARITY_MS)
                {
                    s.store()
                        .with_tx(|tx| tx.mark_agent_key_used(&login.key, now))
                        .map_err(ApiError::from)?;
                }
            }
            Ok(login)
        })
        .await?
        .ok_or_else(|| ApiError::unauthorized("invalid token"))?;
    let key = login
        .key
        .parse::<Uuid>()
        .map_err(|_| ApiError::internal("agent key id is not a uuid"))?;
    let mut auth = Authed::new(login.account, Scope::Agent(key), None)?;
    auth.agent = Some(login.name);
    Ok(auth)
}

/// Which credential a request used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The full account token.
    Owner,
    /// An agent key (its id): play only.
    Agent(Uuid),
}

/// A request authenticated with an account token or an agent key. Handlers
/// that must not be reachable with an agent key take [`OwnerAuthed`] instead.
#[derive(Debug, Clone)]
pub struct Authed {
    /// The account.
    pub account: Account,
    /// The account id as a UUID.
    pub id: Uuid,
    /// The credential used.
    pub scope: Scope,
    /// The owner's name for the agent key used.
    pub agent: Option<String>,
    /// The plaintext account token of an owner request; reachable only through
    /// [`OwnerAuthed::account_token`].
    token: Option<Secret>,
}

/// A secret that never shows up in `Debug` output or logs.
#[derive(Clone)]
struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Authed {
    fn new(account: Account, scope: Scope, token: Option<Secret>) -> Result<Self, ApiError> {
        let id = account
            .id
            .parse::<Uuid>()
            .map_err(|_| ApiError::internal("account id is not a uuid"))?;
        Ok(Self {
            account,
            id,
            scope,
            agent: None,
            token,
        })
    }

    /// Who acts, for the agent mark on seats.
    pub fn control(&self) -> Control {
        match self.scope {
            Scope::Owner => Control::Owner,
            Scope::Agent(key) => Control::Agent(key),
        }
    }

    /// Refuses agent keys (403 `agent_key_forbidden`).
    pub fn owner_only(self) -> Result<OwnerAuthed, ApiError> {
        match self.scope {
            Scope::Owner => Ok(OwnerAuthed(self)),
            Scope::Agent(_) => Err(ApiError::agent_key_forbidden()),
        }
    }
}

/// A request authenticated with the **full account token**. Use it for
/// everything an agent key must not do: moving money, payout settings,
/// credentials and agent-key management.
#[derive(Debug, Clone)]
pub struct OwnerAuthed(Authed);

impl Deref for OwnerAuthed {
    type Target = Authed;

    fn deref(&self) -> &Authed {
        &self.0
    }
}

impl OwnerAuthed {
    /// The plaintext account token this request authenticated with, for
    /// deriving the default agent key. Never log it.
    pub fn account_token(&self) -> &str {
        self.0.token.as_ref().map_or("", |t| t.0.as_str())
    }
}

impl FromRequestParts<AppState> for OwnerAuthed {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Authed::from_request_parts(parts, state).await?.owner_only()
    }
}

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(&parts.headers)?
            .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?
            .to_owned();
        authenticate(state, &token).await
    }
}

/// Optional authentication: no header means a spectator, but a header that is
/// present must be valid.
#[derive(Debug, Clone)]
pub struct MaybeAuthed(pub Option<Authed>);

impl MaybeAuthed {
    /// The viewing account, if any.
    pub fn viewer(&self) -> Option<Uuid> {
        self.0.as_ref().map(|a| a.id)
    }
}

impl FromRequestParts<AppState> for MaybeAuthed {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match bearer(&parts.headers)? {
            None => Ok(Self(None)),
            Some(token) => {
                let token = token.to_owned();
                Ok(Self(Some(authenticate(state, &token).await?)))
            }
        }
    }
}

/// A request carrying the admin token.
#[derive(Debug, Clone, Copy)]
pub struct AdminAuth;

impl FromRequestParts<AppState> for AdminAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let Some(secret) = state.admin_secret() else {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "admin_disabled",
                "the admin API is disabled (NLH_ADMIN_TOKEN is not set)",
            ));
        };
        let token = bearer(&parts.headers)?
            .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
        if secret.matches(token) {
            Ok(Self)
        } else {
            Err(ApiError::unauthorized("invalid admin token"))
        }
    }
}
