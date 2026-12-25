//! How the room presents itself: `GET /v1/room` and the images and fonts it
//! refers to (`GET /v1/room/assets/{name}`).

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;

use super::{
    documents::{json, serialize},
    error::ApiError,
    state::AppState,
};
use crate::config::{AssetKind, Config, RoomConfig};

/// Body of `GET /v1/room`: the `[room]` section plus what the room offers.
#[derive(Debug, Serialize)]
pub struct RoomInfo {
    #[serde(flatten)]
    room: RoomConfig,
    /// The room has a look of its own; without one the visitor picks one.
    themed: bool,
    money_mode: MoneyMode,
    voice: VoiceInfo,
    web_url: Option<String>,
    invitations: InvitationRates,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum MoneyMode {
    Play,
    Real,
    Both,
}

#[derive(Debug, Serialize)]
struct InvitationRates {
    inviter_bps: u16,
    friend_bps: u16,
}

/// `voice` of `GET /v1/room`.
#[derive(Debug, Serialize)]
struct VoiceInfo {
    /// Table voice chat is available.
    enabled: bool,
    /// ... also at tables whose asset is not play chips.
    real_money: bool,
}

/// `GET /v1/room`: the room's name, layout and look for the web client (the
/// `[room]` section laid over the look it names) and whether table voice chat is on
/// (`voice`). Public.
pub async fn show(State(state): State<AppState>) -> Response {
    json(state.documents().room.clone())
}

/// The body of `GET /v1/room`; `voice` is whether voice chat runs.
pub(super) fn document(cfg: &Config, voice: bool) -> Bytes {
    let money_mode = match (
        cfg.assets.iter().any(|asset| asset.kind == AssetKind::Play),
        cfg.has_onchain_assets(),
    ) {
        (true, true) => MoneyMode::Both,
        (false, true) => MoneyMode::Real,
        (_, false) => MoneyMode::Play, // Valid configurations have at least one asset.
    };
    serialize(&RoomInfo {
        themed: cfg.room.themed(),
        room: cfg.room.clone(),
        money_mode,
        web_url: cfg.server.web_url.clone(),
        invitations: InvitationRates {
            inviter_bps: cfg.referrals.inviter_bps,
            friend_bps: cfg.referrals.friend_bps,
        },
        voice: VoiceInfo {
            enabled: voice,
            real_money: cfg.voice.real_money,
        },
    })
}

/// `GET /v1/room/assets/{name}`: a file of `room.assets`. Names are stable, so
/// clients revalidate with the entity tag instead of trusting a lifetime.
/// Any page may embed the file, but an SVG opened on its own runs nothing.
pub async fn asset(
    State(state): State<AppState>,
    Path(name): Path<String>,
    request: HeaderMap,
) -> Result<Response, ApiError> {
    let asset = state
        .config()
        .room
        .files
        .get(&name)
        .ok_or_else(|| ApiError::not_found("no such room asset"))?;
    let etag = HeaderValue::from_str(&asset.etag).map_err(ApiError::internal)?;
    let headers = [
        (header::ETAG, etag),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        ),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            HeaderValue::from_static("cross-origin"),
        ),
    ];
    if matches(&request, &asset.etag) {
        return Ok((StatusCode::NOT_MODIFIED, headers).into_response());
    }
    let content_type = [(
        header::CONTENT_TYPE,
        HeaderValue::from_static(asset.content_type),
    )];
    Ok((headers, content_type, asset.body.clone()).into_response())
}

/// Whether `If-None-Match` lists `etag`. The comparison is weak (RFC 9110).
fn matches(request: &HeaderMap, etag: &str) -> bool {
    request
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
}
