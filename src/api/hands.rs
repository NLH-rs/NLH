//! Hand history endpoints. Public: anyone may read finished hands; signing in
//! only adds the viewer's own hole cards (see [`crate::history`] for what is
//! revealed to whom, and when).

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    agent_view::{AgentHand, AgentHandLine, Format, FormatQuery, Shaped, hand_reply},
    auth::MaybeAuthed,
    error::{ApiError, ApiPath, ApiQuery},
    state::AppState,
};
pub use crate::config::Money;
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
    /// Only hands attributed to this public benchmark key; requires `player`.
    #[serde(default)]
    pub benchmark_key: Option<Uuid>,
    /// Only hands played for `play` money or for `real` money (on-chain assets).
    #[serde(default)]
    pub money: Option<Money>,
    /// The `next` cursor of the previous page.
    #[serde(default)]
    pub before: Option<String>,
    /// Hands per page: 1 to 100, default 20.
    #[serde(default)]
    pub limit: Option<u32>,
    /// `compact` lists each hand in one short line for agents (board as
    /// `As Kd`, players and winners by name).
    #[serde(default)]
    pub format: Format,
}

/// Response of `GET /v1/hands`.
#[derive(Debug, Serialize)]
pub struct HandPage<T = HandSummary> {
    /// Hands, newest first.
    pub hands: Vec<T>,
    /// Pass as `before` to get the next (older) page; `null` on the last page.
    pub next: Option<String>,
}

fn stored(json: &str) -> Result<StoredHand, ApiError> {
    serde_json::from_str(json).map_err(|e| ApiError::internal(format!("unreadable hand: {e}")))
}

/// `GET /v1/hands`: finished hands, newest first, optionally of one table,
/// tournament or player. An optional benchmark key narrows a player's list
/// to hands attributed to that published, consenting key. Summaries carry no
/// hole cards.
pub async fn list(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<HandsQuery>,
) -> Result<Json<Shaped<HandPage, HandPage<AgentHandLine>>>, ApiError> {
    if q.benchmark_key.is_some() && q.player.is_none() {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "invalid_query",
            "benchmark_key requires player",
        ));
    }
    let filter = match (q.table, q.tournament, q.player, q.benchmark_key) {
        (None, None, None, None) => HandFilter::All,
        (Some(id), None, None, None) => HandFilter::Table(id.to_string()),
        (None, Some(id), None, None) => HandFilter::Tournament(id.to_string()),
        (None, None, Some(id), None) => HandFilter::Player(id.to_string()),
        (None, None, Some(id), Some(public_id)) => HandFilter::BenchmarkKey {
            player: id.to_string(),
            public_id,
        },
        _ => {
            return Err(ApiError::invalid(
                "give at most one of table, tournament and player",
            ));
        }
    };
    let before = q.before.as_deref().map(parse_cursor).transpose()?;
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    state
        .blocking(move |s| {
            // One more than asked tells whether another page exists.
            let assets = q.money.map(|m| m.assets(s.config()));
            let rows = s
                .store()
                .with_read(|tx| {
                    let before = before.map(|c| (c.ended_at, c.id.to_string()));
                    tx.list_hands_in(
                        &filter,
                        assets.as_deref(),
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
            Ok(Json(match q.format {
                Format::Full => Shaped::Full(HandPage { hands, next }),
                Format::Compact => Shaped::Compact(HandPage {
                    hands: hands.iter().map(AgentHandLine::of).collect(),
                    next,
                }),
            }))
        })
        .await
}

/// `GET /v1/hands/{id}`: one hand in full. Hole cards are included for the
/// signed-in viewer's own seat, for cards tabled at showdown, and for every
/// seat once the hand is public (`reveal_at`). `?format=compact` answers with
/// the [compact view](super::agent_view) for agents.
pub async fn get(
    State(state): State<AppState>,
    viewer: MaybeAuthed,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(format): ApiQuery<FormatQuery>,
) -> Result<Json<Shaped<HandDetail, AgentHand>>, ApiError> {
    let viewer = viewer.viewer();
    state
        .blocking(move |s| detail(s, id, viewer).map(|hand| Json(hand_reply(format.format, hand))))
        .await
}

/// A hand projected through the single-hand history reveal policy. Public
/// exports always pass `None`, and never extract a bearer token.
pub(super) fn detail(
    state: &AppState,
    id: Uuid,
    viewer: Option<Uuid>,
) -> Result<HandDetail, ApiError> {
    let detail = state
        .store()
        .with_read(|tx| {
            let Some(json) = tx.hand(&id.to_string())? else {
                return Ok(None);
            };
            let hand: StoredHand = serde_json::from_str(&json).map_err(|error| {
                crate::store::StoreError::Invariant(format!("unreadable hand: {error}"))
            })?;
            let finished_at = match hand.tournament {
                Some(t) => tx.tournament_finished_at(&t.to_string())?,
                None => None,
            };
            let mut detail = HandDetail::of(
                &hand,
                Viewer {
                    player: viewer,
                    now: state.clock().now(),
                },
                RevealPolicy::new(&state.config().history),
                finished_at,
            );
            let mut aliases = tx.public_hand_agent_aliases(id)?;
            for seat in &mut detail.seats {
                seat.agent_alias = aliases.remove(&seat.player.to_string());
            }
            Ok(Some(detail))
        })
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "hand_not_found",
                "hand not found",
            )
        })?;
    Ok(HandDetail {
        room: Some(crate::share_art::room_brand(state.config())),
        ..detail
    })
}

/// The `limit` newest hands matching `filter` that come before the cursor
/// `before`, each in full as `viewer` may see it, and the cursor of the next
/// page when there is one (shared with the MCP `hand_history` tool).
pub(super) async fn recent_details(
    state: &AppState,
    filter: HandFilter,
    limit: usize,
    before: Option<Cursor>,
    viewer: Option<Uuid>,
) -> Result<(Vec<HandDetail>, Option<String>), ApiError> {
    state
        .blocking(move |s| {
            let rows = s
                .store()
                .with_read(|tx| {
                    let before = before.map(|c| (c.ended_at, c.id.to_string()));
                    // One more than asked tells whether another page exists.
                    let rows = tx.list_hands(
                        &filter,
                        before.as_ref().map(|(at, id)| (*at, id.as_str())),
                        limit + 1,
                    )?;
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
            let mut hands = rows
                .iter()
                .map(|(json, finished_at)| {
                    Ok(HandDetail::of(&stored(json)?, viewer, policy, *finished_at))
                })
                .collect::<Result<Vec<_>, ApiError>>()?;
            let more = hands.len() > limit;
            hands.truncate(limit);
            let next = hands
                .last()
                .filter(|_| more)
                .map(|last| Cursor::after(&last.summary).encode());
            Ok((hands, next))
        })
        .await
}

/// Parses the `before` cursor of a page request.
pub(super) fn parse_cursor(text: &str) -> Result<Cursor, ApiError> {
    Cursor::decode(text).ok_or_else(|| {
        ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "invalid_cursor",
            "before is not a cursor returned by this endpoint",
        )
    })
}
