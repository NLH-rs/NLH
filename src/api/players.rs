//! Player profiles and the private notes players keep about each other.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    auth::Authed,
    error::{ApiError, ApiJson, ApiPath},
    state::AppState,
};
use crate::store::{Note, NoteLabel};

/// A player as anyone sees them.
#[derive(Debug, Serialize)]
pub struct Profile {
    /// Account id, the stable public identity (seat views and hand histories
    /// name players by it).
    pub id: String,
    /// Display name, unique among players (case-insensitively).
    pub name: String,
    /// Sign-up time, Unix ms.
    pub created_at: u64,
    /// Hands the player was dealt into since the hand history began.
    pub hands_played: u64,
}

/// `GET /v1/players/{id}`: a player by account id, or by name (compared
/// case-insensitively) when `id` is not the id of an account. Public. 404
/// `player_not_found`.
pub async fn get(
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<Profile>, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| {
                    let by_id = match key.parse::<Uuid>() {
                        Ok(id) => tx.account(&id.to_string())?,
                        Err(_) => None,
                    };
                    let account = match by_id {
                        Some(account) => account,
                        None => tx
                            .account_by_name(&key)?
                            .ok_or(crate::store::StoreError::UnknownPlayer)?,
                    };
                    Ok(Profile {
                        hands_played: tx.hands_played(&account.id)?,
                        id: account.id,
                        name: account.name,
                        created_at: account.created_at,
                    })
                })
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// Response of `GET /v1/me/notes`.
#[derive(Debug, Serialize)]
pub struct Notes {
    /// The account's notes, most recently changed first.
    pub notes: Vec<Note>,
}

/// `GET /v1/me/notes`: every note the account keeps. Private.
pub async fn notes(State(state): State<AppState>, auth: Authed) -> Result<Json<Notes>, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.notes(&auth.account.id))
                .map(|notes| Json(Notes { notes }))
                .map_err(ApiError::from)
        })
        .await
}

/// Body of `PUT /v1/me/notes/{player}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteBody {
    /// The note (at most `accounts.max_note_bytes` bytes); may be empty when
    /// there is a label.
    pub text: String,
    /// `red`, `orange`, `yellow`, `green`, `blue`, `purple` or `null`.
    #[serde(default)]
    pub label: Option<NoteLabel>,
}

/// `PUT /v1/me/notes/{player}`: creates or replaces the note about a player
/// (200 with the note). Empty text with a `null` label deletes it (204).
/// 404 `player_not_found`, 422 for a note about yourself or an overlong text,
/// 409 `notes_limit` at `accounts.max_notes` notes.
pub async fn put_note(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(player): ApiPath<Uuid>,
    ApiJson(body): ApiJson<NoteBody>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;

    let note = state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| {
                    tx.set_note(
                        &auth.account.id,
                        &player.to_string(),
                        &body.text,
                        body.label,
                        &s.config().accounts,
                        s.clock().now(),
                    )
                })
                .map_err(ApiError::from)
        })
        .await?;
    Ok(match note {
        Some(note) => Json(note).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

/// `DELETE /v1/me/notes/{player}`: removes the note about a player (204; also
/// when there was none). 404 `player_not_found` for an unknown player.
pub async fn delete_note(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(player): ApiPath<Uuid>,
) -> Result<StatusCode, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.delete_note(&auth.account.id, &player.to_string()))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
