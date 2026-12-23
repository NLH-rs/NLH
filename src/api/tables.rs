//! Cash table endpoints.

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use uuid::Uuid;

use super::{
    agent_view::{AgentTable, FormatQuery, Shaped},
    altcha::Proof,
    auth::{Authed, MaybeAuthed},
    error::{ApiError, ApiJson, ApiPath, ApiQuery},
    guard::ClientIp,
    money::{DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT},
    state::AppState,
};
use crate::games::{
    ActionRequest, CreateTable, GameInfo, QuickSeat, Seating, TableDetail, TableInfo,
};

/// Query of the game list endpoints.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameListQuery {
    /// Only games of this asset.
    #[serde(default)]
    pub asset: Option<String>,
    /// Maximum items (default 50, at most 200).
    #[serde(default)]
    pub limit: Option<u32>,
}

impl GameListQuery {
    pub(super) fn limit(&self) -> usize {
        self.limit
            .unwrap_or(DEFAULT_LIST_LIMIT)
            .clamp(1, MAX_LIST_LIMIT) as usize
    }
}

/// `GET /v1/games`: the cash games, tables grouped by asset, preset, size and
/// stakes, with table, player and free-seat counts. Public.
pub async fn games(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<GameListQuery>,
) -> Result<Json<Vec<GameInfo>>, ApiError> {
    let limit = q.limit();
    state
        .blocking(move |s| Ok(Json(s.games().list_games(q.asset.as_deref(), limit))))
        .await
}

/// `GET /v1/games/{id}`: one cash game by its id (see [`GameInfo::id`]). Public.
pub async fn game(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<GameInfo>, ApiError> {
    state
        .blocking(move |s| s.games().game(&id).map(Json).map_err(ApiError::from))
        .await
}

/// `GET /v1/tables`: the lobby (lobby tables first). Public.
pub async fn list(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<GameListQuery>,
) -> Result<Json<Vec<TableInfo>>, ApiError> {
    let limit = q.limit();
    state
        .blocking(move |s| Ok(Json(s.games().list_tables(q.asset.as_deref(), limit))))
        .await
}

/// `POST /v1/tables`: opens a table you own (201). Needs a proof of work (the
/// `Altcha` header).
pub async fn create(
    State(state): State<AppState>,
    auth: Authed,
    proof: Proof,
    ApiJson(body): ApiJson<CreateTable>,
) -> Result<(StatusCode, Json<TableDetail>), ApiError> {
    proof.require(&state)?;
    let detail = state
        .blocking(move |s| {
            s.games()
                .create_table(auth.id, &body, s.clock().now())
                .map_err(ApiError::from)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `POST /v1/tables/seat`: random matching. Seats you at a uniformly random
/// matching table with a free seat, one with players before an empty one
/// (opening a lobby preset table if needed).
/// Name the game by its `game` id (from `GET /v1/games`), or by `preset`, or
/// by `asset`.
pub async fn quick_seat(
    State(state): State<AppState>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    ApiQuery(format): ApiQuery<FormatQuery>,
    ApiJson(body): ApiJson<QuickSeat>,
) -> Result<Json<Shaped<TableDetail, AgentTable>>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .quick_seat(
                    Seating {
                        player: auth.id,
                        name: &auth.account.name,
                        ip,
                    },
                    &body,
                    s.clock().now(),
                )
                .map(|d| Json(format.cash(d)))
                .map_err(ApiError::from)
        })
        .await
}

/// `GET /v1/tables/{id}`: the table as you see it (hole cards only your own).
/// Authentication is optional; without a token you are a spectator.
/// `?format=compact` answers with the [compact view](super::agent_view) for
/// agents.
pub async fn get(
    State(state): State<AppState>,
    viewer: MaybeAuthed,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(format): ApiQuery<FormatQuery>,
) -> Result<Json<Shaped<TableDetail, AgentTable>>, ApiError> {
    let viewer = viewer.viewer();
    state
        .blocking(move |s| {
            s.games()
                .table(id, viewer, s.clock().now())
                .map(|d| Json(format.cash(d)))
                .map_err(ApiError::from)
        })
        .await
}

/// Body of `POST /v1/tables/{id}/join`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinRequest {
    /// Chips to bring (within the table's buy-in limits).
    pub buy_in: u64,
    /// Seat index; a random free seat when absent.
    #[serde(default)]
    pub seat: Option<usize>,
}

/// `POST /v1/tables/{id}/join`: takes a seat; you are dealt in from the next hand.
pub async fn join(
    State(state): State<AppState>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(body): ApiJson<JoinRequest>,
) -> Result<Json<TableDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .join(
                    id,
                    Seating {
                        player: auth.id,
                        name: &auth.account.name,
                        ip,
                    },
                    body.buy_in,
                    body.seat,
                    s.clock().now(),
                )
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// Body of `POST /v1/tables/{id}/rebuy`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebuyRequest {
    /// Chips to add; the stack must stay within the buy-in limits.
    pub chips: u64,
}

/// `POST /v1/tables/{id}/rebuy`: adds chips to your stack.
pub async fn rebuy(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(body): ApiJson<RebuyRequest>,
) -> Result<Json<TableDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .rebuy(id, auth.id, body.chips, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tables/{id}/leave`: leaves the table. Between hands the stack is
/// returned at once; mid-hand you fold at your turn and are paid out when the
/// hand ends (auto-withdraw applies to the payout).
pub async fn leave(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<TableDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .leave(id, auth.id, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tables/{id}/leave-after-hand`: cashes out immediately between
/// hands, otherwise play continues normally and cashes out before the next deal.
pub async fn leave_after_hand(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<TableDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .leave_after_hand(id, auth.id, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tables/{id}/actions`: plays `{"revision": N, "action": {...}}`;
/// 409 `stale_revision` unless `revision` is the table's current one.
/// `?format=compact` answers with the compact table view.
pub async fn act(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(format): ApiQuery<FormatQuery>,
    ApiJson(body): ApiJson<ActionRequest>,
) -> Result<Json<Shaped<TableDetail, AgentTable>>, ApiError> {
    let control = auth.control();
    state
        .blocking(move |s| {
            s.games()
                .act(id, auth.id, control, &body, s.clock().now())
                .map(|d| Json(format.cash(d)))
                .map_err(ApiError::from)
        })
        .await
}

/// `DELETE /v1/tables/{id}`: removes an empty table you own (204).
pub async fn delete(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<StatusCode, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .delete_table(id, auth.id, s.clock().now())
                .map_err(ApiError::from)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
