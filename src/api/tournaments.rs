//! Tournament endpoints.

use axum::{Json, extract::State, http::StatusCode};
use uuid::Uuid;

use super::{
    agent_view::{AgentTable, FormatQuery, Shaped},
    altcha::Proof,
    auth::{Authed, MaybeAuthed},
    error::{ApiError, ApiJson, ApiPath, ApiQuery},
    guard::ClientIp,
    state::AppState,
    tables::GameListQuery,
};
use crate::games::{
    ActionRequest, CreateTournament, TournamentDetail, TournamentInfo, TournamentTableDetail,
};

/// `GET /v1/tournaments`: the lobby (registration, live play, then history). Public.
pub async fn list(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<GameListQuery>,
) -> Result<Json<Vec<TournamentInfo>>, ApiError> {
    let limit = q.limit();
    state
        .blocking(move |s| Ok(Json(s.games().list_tournaments(q.asset.as_deref(), limit))))
        .await
}

/// `POST /v1/tournaments`: opens a tournament you own (201). It starts by
/// itself when `max_entrants` have registered, or when you start it. Needs a
/// proof of work (the `Altcha` header).
pub async fn create(
    State(state): State<AppState>,
    auth: Authed,
    proof: Proof,
    ApiJson(body): ApiJson<CreateTournament>,
) -> Result<(StatusCode, Json<TournamentDetail>), ApiError> {
    proof.require(&state)?;
    let detail = state
        .blocking(move |s| {
            s.games()
                .create_tournament(auth.id, &body, s.clock().now())
                .map_err(ApiError::from)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `GET /v1/tournaments/{id}`: overview with standings, table list and your
/// table. Authentication is optional.
pub async fn get(
    State(state): State<AppState>,
    viewer: MaybeAuthed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<TournamentDetail>, ApiError> {
    let viewer = viewer.viewer();
    state
        .blocking(move |s| {
            s.games()
                .tournament(id, viewer, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tournaments/{id}/register`: pays the entry fee and enters.
pub async fn register(
    State(state): State<AppState>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<TournamentDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .register(id, auth.id, &auth.account.name, ip, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tournaments/{id}/unregister`: leaves before the start, refunded.
pub async fn unregister(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<TournamentDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .unregister(id, auth.id, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tournaments/{id}/start`: owner only; needs `min_entrants`.
pub async fn start(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<TournamentDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .start_tournament(id, auth.id, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tournaments/{id}/cancel`: owner only, before the start; refunds everyone.
pub async fn cancel(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<Uuid>,
) -> Result<Json<TournamentDetail>, ApiError> {
    state
        .blocking(move |s| {
            s.games()
                .cancel_tournament(id, auth.id, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// `GET /v1/tournaments/{id}/tables/{table}`: one table of a running
/// tournament (hole cards only your own). Authentication is optional.
/// `?format=compact` answers with the [compact view](super::agent_view).
pub async fn table(
    State(state): State<AppState>,
    viewer: MaybeAuthed,
    ApiPath((id, table)): ApiPath<(Uuid, u32)>,
    ApiQuery(format): ApiQuery<FormatQuery>,
) -> Result<Json<Shaped<TournamentTableDetail, AgentTable>>, ApiError> {
    let viewer = viewer.viewer();
    state
        .blocking(move |s| {
            s.games()
                .tournament_table(id, table, viewer)
                .map(|d| Json(format.tournament(d)))
                .map_err(ApiError::from)
        })
        .await
}

/// `POST /v1/tournaments/{id}/tables/{table}/actions`: plays
/// `{"revision": N, "action": {...}}` where `revision` is the table's own
/// revision (from the table endpoint); 409 `stale_revision` if it moved.
/// Answers with the tournament overview.
pub async fn act(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath((id, table)): ApiPath<(Uuid, u32)>,
    ApiJson(body): ApiJson<ActionRequest>,
) -> Result<Json<TournamentDetail>, ApiError> {
    let control = auth.control();
    state
        .blocking(move |s| {
            s.games()
                .tournament_act(id, table, auth.id, control, &body, s.clock().now())
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}
