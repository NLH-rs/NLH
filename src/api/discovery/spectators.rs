//! Public concrete cash and tournament tables, separate from the play lobby.

use axum::{Json, extract::State};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    api::{
        error::{ApiError, ApiQuery},
        money::{DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT},
        state::AppState,
    },
    games::{Discovery, DiscoveryPage, SpectatorMoney, TableInfo, TournamentWatch},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
    asset: Option<String>,
    money: Option<SpectatorMoney>,
    q: Option<String>,
    scope: Option<String>,
    after: Option<String>,
    limit: Option<u32>,
}

impl Query {
    fn filters(&self) -> Result<Discovery, ApiError> {
        let q = self.q.as_deref().unwrap_or_default().trim();
        if q.chars().count() > 100 {
            return Err(ApiError::invalid("q is limited to 100 characters"));
        }
        Ok(Discovery {
            asset: self.asset.clone(),
            money: self.money,
            text: q.to_lowercase(),
            terms: q.split_whitespace().map(str::to_lowercase).collect(),
            limit: self
                .limit
                .unwrap_or(DEFAULT_LIST_LIMIT)
                .clamp(1, MAX_LIST_LIMIT) as usize,
        })
    }
}

fn uuid(value: &str) -> Result<Uuid, ApiError> {
    value
        .parse()
        .map_err(|_| ApiError::invalid("expected a UUID"))
}

/// `GET /v1/tables/discover`: occupied cash tables (all tables in a `scope`
/// cash game). Search by table name, asset, raw stakes or ID. Exact name or ID
/// also finds empty tables outside the game scope. Public.
pub(crate) async fn cash(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<Query>,
) -> Result<Json<DiscoveryPage<TableInfo>>, ApiError> {
    let filters = query.filters()?;
    let after = query.after.as_deref().map(uuid).transpose()?;
    state
        .blocking(move |s| {
            Ok(Json(s.games().discover_cash(
                &filters,
                query.scope.as_deref(),
                after,
            )))
        })
        .await
}

/// `GET /v1/tournaments/discover`: tables in running tournaments. Search by
/// tournament name, seated player name, asset or table number; `scope`
/// restricts to a UUID. Public.
pub(crate) async fn tournaments(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<Query>,
) -> Result<Json<DiscoveryPage<TournamentWatch>>, ApiError> {
    let filters = query.filters()?;
    let scope = query.scope.as_deref().map(uuid).transpose()?;
    let after = query
        .after
        .as_deref()
        .map(|raw| {
            let (id, table) = raw
                .split_once(':')
                .ok_or_else(|| ApiError::invalid("invalid cursor"))?;
            Ok::<_, ApiError>((
                uuid(id)?,
                table
                    .parse()
                    .map_err(|_| ApiError::invalid("invalid cursor"))?,
            ))
        })
        .transpose()?;
    if matches!((scope, after), (Some(scope), Some((id, _))) if scope != id) {
        return Err(ApiError::invalid("cursor is outside the tournament scope"));
    }
    state
        .blocking(move |s| Ok(Json(s.games().discover_tournaments(&filters, scope, after))))
        .await
}
