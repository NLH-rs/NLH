//! Agent keys: scoped credentials for the owner's AI agents.
//!
//! An agent key authenticates as the owner's account for playing but cannot
//! withdraw, change the payout settings, rotate the token or manage keys (see
//! [`auth`](super::auth) for the scope rule). All endpoints here are owner
//! only: an agent key cannot mint or revoke keys, not even itself.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    auth::OwnerAuthed,
    error::{ApiError, ApiJson, ApiPath},
    state::AppState,
};
use crate::store::AgentKey;

/// Response of `GET /v1/me/agent-keys`.
#[derive(Debug, Serialize)]
pub struct AgentKeys {
    /// The account's keys, oldest first. Secrets are never listed.
    pub keys: Vec<AgentKey>,
    /// Most keys one account may create (`accounts.max_agent_keys`); the default
    /// key is extra.
    pub max: u64,
}

/// `GET /v1/me/agent-keys`: the account's agent keys, the default key first.
/// Owner only.
pub async fn list(
    State(state): State<AppState>,
    auth: OwnerAuthed,
) -> Result<Json<AgentKeys>, ApiError> {
    let id = auth.account.id.clone();
    let keys = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.agent_keys(&id))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(AgentKeys {
        keys,
        max: state.config().accounts.max_agent_keys,
    }))
}

/// Response of `GET /v1/me/agent-keys/default`.
#[derive(Debug, Serialize)]
pub struct DefaultAgentKey {
    /// Key id, for `DELETE /v1/me/agent-keys/{id}`.
    pub id: String,
    /// The key (`nlh_agent_...`), derived from the account token: the same
    /// secret every time until the account token is rotated.
    pub token: String,
}

/// `GET /v1/me/agent-keys/default`: the account's default key with its
/// secret, provisioned on first use (accounts created before default keys
/// existed get theirs here). Owner only; 404 `no_default_agent_key` once the
/// owner has revoked it, after which it is never provisioned again.
pub async fn default_key(
    State(state): State<AppState>,
    auth: OwnerAuthed,
) -> Result<Json<DefaultAgentKey>, ApiError> {
    let id = auth.account.id.clone();
    let token = auth.account_token().to_owned();
    let (key, secret) = state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.ensure_default_agent_key(&id, &token, s.clock().now()))
                .map_err(ApiError::from)
        })
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_default_agent_key",
                "the default agent key was revoked; create a key instead",
            )
        })?;
    Ok(Json(DefaultAgentKey {
        id: key.id,
        token: secret,
    }))
}

/// Body of `POST /v1/me/agent-keys`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateAgentKey {
    /// A label for the key, such as the agent or device using it (same rules
    /// as account names, but not unique).
    pub name: String,
}

/// Response of `POST /v1/me/agent-keys`.
#[derive(Debug, Serialize)]
pub struct CreatedAgentKey {
    /// Key id, for `DELETE /v1/me/agent-keys/{id}`.
    pub id: String,
    /// The label.
    pub name: String,
    /// The key (`nlh_agent_...`); shown exactly once.
    pub token: String,
    /// Creation time, Unix ms.
    pub created_at: u64,
}

/// `POST /v1/me/agent-keys`: mints a key (201). Owner only. 409
/// `agent_keys_limit` at `accounts.max_agent_keys` keys (the default key does not count).
pub async fn create(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiJson(body): ApiJson<CreateAgentKey>,
) -> Result<(StatusCode, Json<CreatedAgentKey>), ApiError> {
    let id = auth.account.id.clone();
    let (key, token) = state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| {
                    tx.create_agent_key(&id, &body.name, &s.config().accounts, s.clock().now())
                })
                .map_err(ApiError::from)
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedAgentKey {
            id: key.id,
            name: key.name,
            token,
            created_at: key.created_at,
        }),
    ))
}

/// `DELETE /v1/me/agent-keys/{id}`: revokes a key at once (204). Owner only;
/// 404 for a key that does not exist or belongs to someone else.
pub async fn revoke(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiPath(key): ApiPath<Uuid>,
) -> Result<StatusCode, ApiError> {
    let id = auth.account.id.clone();
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.delete_agent_key(&id, &key.to_string()))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
