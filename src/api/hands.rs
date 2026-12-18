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
use crate::{
    config::AssetKind,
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

/// Which money a hand list covers (`?money=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Money {
    /// Play-money assets.
    Play,
    /// Real-money (on-chain) assets.
    Real,
}

/// The room's assets of one kind of money.
fn money_assets(config: &crate::config::Config, money: Money) -> Vec<String> {
    config
        .assets
        .iter()
        .filter(|a| (a.kind == AssetKind::Play) == (money == Money::Play))
        .map(|a| a.id.clone())
        .collect()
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
/// tournament or player. Summaries carry no hole cards.
pub async fn list(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<HandsQuery>,
) -> Result<Json<Shaped<HandPage, HandPage<AgentHandLine>>>, ApiError> {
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
    let before = q.before.as_deref().map(parse_cursor).transpose()?;
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    state
        .blocking(move |s| {
            // One more than asked tells whether another page exists.
            let assets = q.money.map(|m| money_assets(s.config(), m));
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
            Ok(Json(hand_reply(
                format.format,
                HandDetail::of(&hand, viewer, policy, finished_at),
            )))
        })
        .await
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
