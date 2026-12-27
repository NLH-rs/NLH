//! The HTTP API (axum 0.8). [`router`] assembles every endpoint.
//!
//! JSON in, JSON out; every error is `{"error": "<snake_code>", "message":
//! "..."}` (see [`ApiError`]). Authentication is `Authorization: Bearer
//! nlh_...` for players and the `NLH_ADMIN_TOKEN` for `/v1/admin`.
//!
//! | Method and path | Auth | Purpose |
//! |---|---|---|
//! | `GET /healthz` | none | liveness |
//! | `GET /readyz` | none | database (and chain RPC) reachable |
//! | `GET /v1/assets` | none | configured assets and limits |
//! | `GET /v1/room` | none | the room's name, layout and look |
//! | `GET /v1/room/assets/{name}` | none | an image or font of the room |
//! | `GET /v1/altcha` | none | proof-of-work challenge (when `[altcha]` is enabled) |
//! | `POST /v1/accounts` | none, `Altcha` header | sign up |
//! | `GET /v1/players/{id}` | none | a player's public profile (by id or name) |
//! | `GET /v1/benchmarks` | none | player rankings over finished hands |
//! | `GET /v1/me`, `POST /v1/me/token`, `PUT /v1/me/payout` | player (token rotation and payout: owner only) | account |
//! | `GET/POST /v1/me/agent-keys`, `GET /v1/me/agent-keys/default`, `PATCH/DELETE /v1/me/agent-keys/{id}`, `DELETE /v1/me/agent-keys/{id}/apps/{app}` | owner only | scoped keys for AI agents and the apps connected to them |
//! | `GET /v1/me/turns?wait=` | player | long poll: seats that are to act |
//! | `POST /mcp` | none for discovery, player for `tools/call`; with OAuth a credential for everything | MCP server for AI agents |
//! | `GET /.well-known/oauth-protected-resource[/mcp]`, `GET /.well-known/oauth-authorization-server`, `GET /authorize`, `POST /token`, `POST /register`, `POST /revoke` | none | OAuth 2.1 for MCP clients, when `[oauth]` is on (see [`oauth`]) |
//! | `GET /v1/oauth/requests/{id}`, `POST .../approve` (owner only), `POST .../deny` | none (approve: owner) | the web client's consent page |
//! | `GET /` (same as `GET /llms.txt`), `GET /skill.md` | none | agent discovery documents |
//! | `GET /prompt`, `GET /{amount}-{SYMBOL}`, `GET /doordie.md` | none | complete tasks for autonomous agent runners |
//! | `GET /table/{id}`, `GET /tournament/{id}`, `GET /tournament/{id}/table/{n}` | none | markdown guide for one game, at the web client's own paths |
//! | `GET /v1/me/notes`, `PUT/DELETE /v1/me/notes/{player}` | player | private player notes |
//! | `GET /v1/hands`, `GET /v1/hands/{id}` | none (own cards with a token) | hand history |
//! | `GET /v1/deposit-address`, `GET /v1/deposits` | player | deposits |
//! | `POST/GET /v1/withdrawals`, `GET/DELETE /v1/withdrawals/{id}` | player (create and cancel: owner only) | withdrawals |
//! | `POST /v1/payroof/webhook` | signature | Payroof deliveries |
//! | `GET /v1/games`, `GET /v1/games/{id}` | none | the cash games |
//! | `GET/POST /v1/tables`, `POST /v1/tables/seat`, `GET/DELETE /v1/tables/{id}`, `.../join`, `.../rebuy`, `.../leave`, `.../actions` | mixed | cash games |
//! | `GET/POST /v1/tournaments`, `GET /v1/tournaments/{id}`, `.../register`, `.../unregister`, `.../start`, `.../cancel`, `.../tables/{table}`, `.../tables/{table}/actions` | mixed | tournaments |
//! | `GET /v1/ws`, `POST /v1/ws/ticket` | token, ticket or none | WebSocket push |
//! | `GET /v1/admin/treasury`, `/revenue`, `/series`, `/withdrawals`, `/deposits` | admin | operations |
//! | `GET/PUT /v1/admin/drain` | admin | inspect or toggle the deploy drain |
//!
//! Player routes accept the account token or an agent key (`nlh_agent_...`);
//! owner-only routes refuse agent keys with 403 `agent_key_forbidden` (see
//! [`auth`]).
//!
//! Status codes: 400 malformed request, 401 authentication, 403 forbidden,
//! 404 unknown resource, 405 method not allowed, 408 request timeout, 409 state
//! conflict or stale revision, 413/415/422 body problems, 429 rate limited, 502
//! the deposit provider (Payroof) answered unusably, 503 capacity or temporary
//! unavailability (including an unreachable provider or a busy database). 5xx is
//! never returned for a client mistake, except that 502/503 report trouble
//! behind the server.
//!
//! # Money in JSON
//! Chip amounts that fit the ledger (`u64`, at most `i64::MAX`) are JSON
//! numbers. Base-unit amounts (`u128`: deposit and withdrawal `amount`, `dust`,
//! asset `unit`) and every aggregate that sums many accounts (the admin
//! treasury and revenue totals, which are `u128`) are decimal strings.
//!
//! # WebSocket
//! `GET /v1/ws` upgrades to a push channel (see [`ws`]); `POST /v1/ws/ticket`
//! mints the single-use ticket browsers pass as `?ticket=`. Commands stay on
//! HTTP: one idempotent, revision-checked write path.

mod accounts;
mod admin;
pub(crate) mod agent_view;
mod agents;
mod altcha;
mod auth;
mod discovery;
mod documents;
mod error;
mod guard;
mod guide;
mod hands;
mod mcp;
mod money;
pub mod oauth;
mod players;
mod prices;
mod room;
mod share;
mod state;
mod tables;
mod tournaments;
mod turns;
pub(crate) use turns::MAX_WAIT_SECS;
mod voice;
pub mod ws;

use std::time::Duration;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    middleware,
    routing::{delete, get, post, put},
};
use serde_json::{Value, json};

pub use error::ApiError;
pub(crate) use guard::network_ip;
pub use guard::{ClientIp, Guard};
pub use state::{AppState, StartupError};

use crate::chain::ChainRpc;

/// Builds the full router, including admission control, body limit and
/// security headers. Serve it with
/// `into_make_service_with_connect_info::<SocketAddr>()` so the per-peer
/// limits see the client address.
pub fn router(state: AppState) -> Router {
    let server = &state.config().server;
    let guard = Guard::new(server);
    let body_limit = server.max_body_bytes;
    let websocket = state.config().websocket.enabled;
    let oauth = state.oauth().is_some();
    let cors = cors_layer(&server.cors_origins, oauth);
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/v1/assets", get(accounts::assets))
        .route("/v1/room", get(room::show))
        .route("/v1/room/assets/{name}", get(room::asset))
        .route(
            "/mcp",
            post(mcp::post)
                .get(mcp::method_not_allowed)
                .delete(mcp::method_not_allowed),
        )
        .route("/", get(discovery::llms))
        .route("/llms.txt", get(discovery::llms))
        .route("/skill.md", get(discovery::skill))
        .route("/prompt", get(discovery::task::prompt))
        .route("/doordie.md", get(discovery::task::agent))
        .route(
            "/{goal}",
            get(discovery::task::goal).fallback(error::fallback),
        )
        .route("/table/{id}", get(guide::table))
        .route("/tournament/{id}", get(guide::tournament_overview))
        .route("/tournament/{id}/table/{n}", get(guide::tournament_table))
        .route("/v1/accounts", post(accounts::create_account))
        .route("/v1/me", get(accounts::me))
        .route("/v1/me/token", post(accounts::rotate_token))
        .route("/v1/me/payout", put(accounts::set_payout))
        .route("/v1/me/notes", get(players::notes))
        .route(
            "/v1/me/notes/{player}",
            put(players::put_note).delete(players::delete_note),
        )
        .route("/v1/me/agent-keys", get(agents::list).post(agents::create))
        .route("/v1/me/agent-keys/default", get(agents::default_key))
        .route(
            "/v1/me/agent-keys/{id}",
            delete(agents::revoke).patch(agents::update),
        )
        .route(
            "/v1/me/agent-keys/{id}/apps/{app}",
            delete(agents::disconnect),
        )
        .route("/v1/me/turns", get(turns::get))
        .route("/v1/players/{id}", get(players::get))
        .route("/v1/benchmarks", get(players::benchmarks))
        .route("/v1/hands", get(hands::list))
        .route("/v1/hands/{id}", get(hands::get))
        .route("/v1/deposit-address", get(money::deposit_address))
        .route("/v1/deposits", get(money::deposits))
        .route(
            "/v1/withdrawals",
            get(money::withdrawals).post(money::request_withdrawal),
        )
        .route(
            "/v1/withdrawals/{id}",
            get(money::withdrawal).delete(money::cancel_withdrawal),
        )
        .route("/v1/payroof/webhook", post(money::webhook))
        .route("/v1/games", get(tables::games))
        .route("/v1/games/{id}", get(tables::game))
        .route("/v1/tables", get(tables::list).post(tables::create))
        .route("/v1/tables/discover", get(discovery::spectators::cash))
        .route("/v1/tables/seat", post(tables::quick_seat))
        .route("/v1/tables/{id}", get(tables::get).delete(tables::delete))
        .route("/v1/tables/{id}/join", post(tables::join))
        .route("/v1/tables/{id}/rebuy", post(tables::rebuy))
        .route("/v1/tables/{id}/leave", post(tables::leave))
        .route(
            "/v1/tables/{id}/leave-after-hand",
            post(tables::leave_after_hand),
        )
        .route("/v1/tables/{id}/actions", post(tables::act))
        .route(
            "/v1/tournaments",
            get(tournaments::list).post(tournaments::create),
        )
        .route("/v1/tournaments/{id}", get(tournaments::get))
        .route(
            "/v1/tournaments/discover",
            get(discovery::spectators::tournaments),
        )
        .route("/v1/tournaments/{id}/register", post(tournaments::register))
        .route(
            "/v1/tournaments/{id}/unregister",
            post(tournaments::unregister),
        )
        .route("/v1/tournaments/{id}/start", post(tournaments::start))
        .route("/v1/tournaments/{id}/cancel", post(tournaments::cancel))
        .route(
            "/v1/tournaments/{id}/tables/{table}",
            get(tournaments::table),
        )
        .route(
            "/v1/tournaments/{id}/tables/{table}/actions",
            post(tournaments::act),
        )
        .route("/v1/admin/treasury", get(admin::treasury))
        .route("/v1/admin/withdrawals", get(admin::withdrawals))
        .route("/v1/admin/revenue", get(admin::revenue))
        .route("/v1/admin/series", get(admin::series))
        .route("/v1/admin/deposits", get(admin::deposits))
        .route("/v1/admin/drain", get(admin::drain).put(admin::set_drain));
    let app = if state.altcha().is_some() {
        app.route("/v1/altcha", get(altcha::challenge))
    } else {
        app
    };
    let app = if server.share_enabled {
        app.merge(share::routes())
    } else {
        app
    };
    let app = if state.voice().is_some() {
        app.route("/v1/tables/{id}/voice", post(voice::table))
            .route(
                "/v1/tournaments/{id}/tables/{table}/voice",
                post(voice::tournament_table),
            )
    } else {
        app
    };
    let app = if oauth {
        app.merge(oauth::routes())
    } else {
        app
    };
    let app = if websocket {
        app.route("/v1/ws", get(ws::upgrade))
            .route("/v1/ws/ticket", post(ws::ticket))
    } else {
        app
    };
    app.fallback(error::fallback)
        .method_not_allowed_fallback(error::method_not_allowed)
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(middleware::from_fn_with_state(guard, guard::admit))
        .layer(middleware::map_response(guard::security_headers))
        // Outermost, so preflight requests are answered before admission and
        // every response, including errors, carries the CORS headers.
        .layer(cors)
        .with_state(state)
}

/// Builds the CORS policy from validated `server.cors_origins`; an empty list
/// yields a layer that adds no headers, so browsers keep same-origin rules.
/// With `oauth`, the OAuth metadata, token, registration and revocation paths
/// answer every origin (browser-based MCP clients live anywhere; see
/// [`oauth::open_cors_path`]), whatever the list says.
fn cors_layer(origins: &[String], oauth: bool) -> tower_http::cors::CorsLayer {
    use axum::http::{HeaderValue, Method, header};
    use tower_http::cors::{AllowOrigin, CorsLayer};

    if origins.is_empty() && !oauth {
        return CorsLayer::new();
    }
    let allow_origin = if origins.iter().any(|origin| origin == "*") {
        AllowOrigin::any()
    } else {
        let listed: Vec<HeaderValue> = origins
            .iter()
            .filter_map(|origin| HeaderValue::from_str(origin).ok())
            .collect();
        AllowOrigin::predicate(move |origin, parts| {
            (oauth && oauth::open_cors_path(parts.uri.path())) || listed.contains(origin)
        })
    };
    CorsLayer::new()
        .allow_origin(allow_origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            // The proof of work of sign-up and table creation.
            header::HeaderName::from_static("altcha"),
            // MCP clients in browsers (`POST /mcp`, see [`mcp`]).
            header::HeaderName::from_static("mcp-protocol-version"),
            header::HeaderName::from_static("mcp-session-id"),
            header::HeaderName::from_static("mcp-method"),
            header::HeaderName::from_static("mcp-name"),
        ])
        // `Date` lets browsers correct their clock for `turn_deadline`;
        // `WWW-Authenticate` tells MCP clients to send a bearer key.
        .expose_headers([header::RETRY_AFTER, header::DATE, header::WWW_AUTHENTICATE])
        .max_age(std::time::Duration::from_secs(600))
}

/// `GET /healthz`: the process is up. No dependencies are checked.
async fn healthz() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

/// `GET /readyz`: the database answers and the RPC node of every configured
/// chain answers within its `rpc_timeout_secs`. 503 otherwise.
async fn readyz(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let not_ready = |what: &str, detail: String| {
        tracing::warn!(%what, %detail, "readiness check failed");
        ApiError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "not_ready",
            format!("{what} is not reachable"),
        )
    };
    state
        .blocking(|s| s.store().ping().map_err(ApiError::from))
        .await
        .map_err(|e| not_ready("database", e.to_string()))?;
    for chain in &state.config().chains {
        let Some(rpc) = state.rpc(chain.id) else {
            continue;
        };
        let what = format!("chain rpc {}", chain.display_name());
        let wait = Duration::from_secs(chain.rpc_timeout_secs);
        match tokio::time::timeout(wait, rpc.chain_id()).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(not_ready(&what, e.to_string())),
            Err(_) => return Err(not_ready(&what, "timeout".into())),
        }
    }
    Ok(Json(json!({"status": "ready"})))
}
