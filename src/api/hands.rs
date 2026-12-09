//! Hand history endpoints. Public: anyone may read finished hands; signing in
//! only adds the viewer's own hole cards (see [`crate::history`] for what is
//! revealed to whom, and when).

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    auth::MaybeAuthed,
    error::{ApiError, ApiPath, ApiQuery},
    state::AppState,
};
use crate::{
    history::{Cursor, HandDetail, HandSummary, RevealPolicy, StoredHand, Viewer},
    store::HandFilter,
};

/// Hands per page when `limit` is not given.
const DEFAULT_LIMIT: u32 = 20;
/// Most hands per page.
const MAX_LIMIT: u32 = 100;

/// Query of `GET /v1/hands`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandsQuery {
    /// Only hands of this cash table.
    #[serde(default)]
    pub table: Option<Uuid>,
    /// Only hands of this tournament (every table of it).
    #[serde(default)]
    pub tournament: Option<Uuid>,
    /// Only hands this player was dealt into.
    #[serde(default)]
    pub player: Option<Uuid>,
    /// The `next` cursor of the previous page.
    #[serde(default)]
    pub before: Option<String>,
    /// Hands per page: 1 to 100, default 20.
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Response of `GET /v1/hands`.
#[derive(Debug, Serialize)]
pub struct HandPage {
    /// Hands, newest first.
    pub hands: Vec<HandSummary>,
    /// Pass as `before` to get the next (older) page; `null` on the last page.
    pub next: Option<String>,
}

fn stored(json: &str) -> Result<StoredHand, ApiError> {
    serde_json::from_str(json).map_err(|e| ApiError::internal(format!("unreadable hand: {e}")))
}

/// `GET /v1/hands`: finished hands, newest first, optionally of one table,
/// tournament or player. Summaries carry no hole cards.
pub async fn list(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<HandsQuery>,
) -> Result<Json<HandPage>, ApiError> {
    let filter = match (q.table, q.tournament, q.player) {
        (None, None, None) => HandFilter::All,
        (Some(id), None, None) => HandFilter::Table(id.to_string()),
        (None, Some(id), None) => HandFilter::Tournament(id.to_string()),
        (None, None, Some(id)) => HandFilter::Player(id.to_string()),
        _ => {
            return Err(ApiError::invalid(
                "give at most one of table, tournament and player",
            ));
        }
    };
    let before = q
        .before
        .as_deref()
        .map(|text| {
            Cursor::decode(text).ok_or_else(|| {
                ApiError::new(
                    axum::http::StatusCode::BAD_REQUEST,
                    "invalid_cursor",
                    "before is not a cursor returned by this endpoint",
                )
            })
        })
        .transpose()?;
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    state
        .blocking(move |s| {
            // One more than asked tells whether another page exists.
            let rows = s
                .store()
                .with_read(|tx| {
                    let before = before.map(|c| (c.ended_at, c.id.to_string()));
                    tx.list_hands(
                        &filter,
                        before.as_ref().map(|(at, id)| (*at, id.as_str())),
                        limit + 1,
                    )
                })
                .map_err(ApiError::from)?;
            let mut hands = rows
                .iter()
                .map(|json| stored(json).map(|h| HandSummary::of(&h)))
                .collect::<Result<Vec<_>, _>>()?;
            let more = hands.len() > limit;
            hands.truncate(limit);
            let next = hands
                .last()
                .filter(|_| more)
                .map(|last| Cursor::after(last).encode());
            Ok(Json(HandPage { hands, next }))
        })
        .await
}

/// `GET /v1/hands/{id}`: one hand in full. Hole cards are included for the
/// signed-in viewer's own seat, for cards tabled at showdown, and for every
/// seat once the hand is public (`reveal_at`).
pub async fn get(
    State(state): State<AppState>,
    viewer: MaybeAuthed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<HandDetail>, ApiError> {
    let viewer = viewer.viewer();
    state
        .blocking(move |s| {
            let (json, finished_at) = s
                .store()
                .with_read(|tx| {
                    let Some(json) = tx.hand(&id.to_string())? else {
                        return Ok(None);
                    };
                    // The tournament's finish time lives next to the hands.
                    let tournament = stored(&json).ok().and_then(|h| h.tournament);
                    let finished_at = match tournament {
                        Some(t) => tx.tournament_finished_at(&t.to_string())?,
                        None => None,
                    };
                    Ok(Some((json, finished_at)))
                })
                .map_err(ApiError::from)?
                .ok_or_else(|| {
                    ApiError::new(
                        axum::http::StatusCode::NOT_FOUND,
                        "hand_not_found",
                        "hand not found",
                    )
                })?;
            let hand = stored(&json)?;
            let viewer = Viewer {
                player: viewer,
                now: s.clock().now(),
            };
            let policy = RevealPolicy::new(&s.config().history);
            Ok(Json(HandDetail::of(&hand, viewer, policy, finished_at)))
        })
        .await
}

/// The newest `limit` hands matching `filter`, each in full as `viewer` may
/// see it (shared with the MCP `hand_history` tool).
pub(super) async fn recent_details(
    state: &AppState,
    filter: HandFilter,
    limit: usize,
    viewer: Option<Uuid>,
) -> Result<Vec<HandDetail>, ApiError> {
    state
        .blocking(move |s| {
            let rows = s
                .store()
                .with_read(|tx| {
                    let rows = tx.list_hands(&filter, None, limit)?;
                    rows.into_iter()
                        .map(|json| {
                            let tournament = stored(&json).ok().and_then(|h| h.tournament);
                            let finished_at = match tournament {
                                Some(t) => tx.tournament_finished_at(&t.to_string())?,
                                None => None,
                            };
                            Ok((json, finished_at))
                        })
                        .collect::<Result<Vec<_>, crate::store::StoreError>>()
                })
                .map_err(ApiError::from)?;
            let policy = RevealPolicy::new(&s.config().history);
            let viewer = Viewer {
                player: viewer,
                now: s.clock().now(),
            };
            rows.iter()
                .map(|(json, finished_at)| {
                    Ok(HandDetail::of(&stored(json)?, viewer, policy, *finished_at))
                })
                .collect()
        })
        .await
}
