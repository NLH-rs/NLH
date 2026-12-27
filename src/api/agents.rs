//! Agent keys: scoped credentials for the owner's AI agents.
//!
//! An agent key authenticates as the owner's account for playing but cannot
//! withdraw, change the payout settings, rotate the token or manage keys (see
//! [`auth`](super::auth) for the scope rule). All endpoints here are owner
//! only: an agent key cannot mint, edit or revoke keys, not even itself.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Deserializer, Serialize};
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
/// secret. Owner only. An account without a default key (the owner revoked
/// it) gets a fresh one here, so there is always one to hand to an agent.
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
        .await?;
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

/// Body of `PATCH /v1/me/agent-keys/{id}`. Omit fields to leave them alone.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAgentKey {
    #[serde(default, deserialize_with = "present_name")]
    name: Option<String>,
    #[serde(default, deserialize_with = "present_label")]
    benchmark_label: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_profile")]
    benchmark_profile: Option<bool>,
}

fn present_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

fn present_label<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

fn present_profile<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(d).map(Some)
}

/// Edits key metadata (200), without rotating the secret. An explicit
/// `benchmark_label: null` hides the key and clears profile linking consent.
/// `benchmark_profile: true` permits linking a published alias to its owner.
pub async fn update(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiPath(key): ApiPath<Uuid>,
    ApiJson(body): ApiJson<UpdateAgentKey>,
) -> Result<Json<AgentKey>, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| {
                    tx.update_agent_key(
                        &auth.account.id,
                        &key.to_string(),
                        body.name.as_deref(),
                        body.benchmark_label.as_ref().map(|label| label.as_deref()),
                        body.benchmark_profile,
                        &s.config().accounts,
                    )
                })
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `DELETE /v1/me/agent-keys/{id}/apps/{app}`: disconnects an app from the key
/// at once (204); the key and its other apps keep working. Owner only; 404
/// unless the app is connected to that key of the account.
pub async fn disconnect(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiPath((key, app)): ApiPath<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| {
                    tx.disconnect_oauth_app(&auth.account.id, &key.to_string(), &app.to_string())
                })
                .map_err(ApiError::from)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/me/agent-keys/{id}`: revokes a key at once (204), which also
/// disconnects its apps. Owner only;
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
