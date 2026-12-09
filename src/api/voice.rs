//! Table voice and video chat signalling (see [`crate::voice`]).
//!
//! The routes exist only when `[voice]` is enabled; otherwise the standard 404
//! answers. Joining needs a seat: a cash seat, or an alive entrant of that
//! tournament table. Voice is for the people at the table, so it takes the
//! account token: an agent key (which plays, but may leak) cannot listen in.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    auth::OwnerAuthed,
    error::{ApiError, ApiJson, ApiPath},
    state::AppState,
};
use crate::{
    config::AssetKind,
    games::{GameError, VoiceRoom},
    voice::VoiceError,
};

/// Body of the voice endpoints.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceOffer {
    /// The browser's SDP offer.
    pub sdp: String,
}

/// Response of the voice endpoints.
#[derive(Debug, Serialize)]
pub struct VoiceAnswer {
    /// The server's SDP answer.
    pub sdp: String,
}

/// `POST /v1/tables/{id}/voice`: joins the voice room of a cash table you sit at.
pub async fn table(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(body): ApiJson<VoiceOffer>,
) -> Result<Json<VoiceAnswer>, ApiError> {
    join(state, auth, VoiceRoom::Cash(id), body).await
}

/// `POST /v1/tournaments/{id}/tables/{table}/voice`: joins the voice room of a
/// tournament table you are playing at.
pub async fn tournament_table(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiPath((id, table)): ApiPath<(Uuid, u32)>,
    ApiJson(body): ApiJson<VoiceOffer>,
) -> Result<Json<VoiceAnswer>, ApiError> {
    join(state, auth, VoiceRoom::Tournament(id, table), body).await
}

async fn join(
    state: AppState,
    auth: OwnerAuthed,
    room: VoiceRoom,
    body: VoiceOffer,
) -> Result<Json<VoiceAnswer>, ApiError> {
    let voice = state
        .voice()
        .ok_or_else(|| ApiError::not_found("voice chat is disabled"))?;
    let player = auth.id;
    let asset = state
        .blocking(move |s| match s.games().voice_asset(room, player) {
            Ok(asset) => Ok(asset),
            Err(GameError::NotFound(what)) => Err(ApiError::not_found(format!("{what} not found"))),
            Err(e) => Err(ApiError::from(e)),
        })
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "not_seated",
                "only players seated at this table can join its voice chat",
            )
        })?;
    let play = state
        .config()
        .asset(&asset)
        .is_none_or(|a| a.kind == AssetKind::Play);
    if !play && !voice.real_money() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "voice_not_allowed",
            "voice chat is not allowed at real-money tables on this server",
        ));
    }
    match voice.join(room, player, body.sdp).await {
        Ok(sdp) => Ok(Json(VoiceAnswer { sdp })),
        Err(VoiceError::InvalidSdp(message)) => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_sdp",
            message,
        )),
        Err(VoiceError::Full) => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "voice_full",
            "voice chat is at capacity",
        )
        .retry_after(30)),
        Err(VoiceError::Unavailable) => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "voice_unavailable",
            "voice chat is temporarily unavailable",
        )
        .retry_after(5)),
    }
}
