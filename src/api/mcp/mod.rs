//! A Model Context Protocol server at `POST /mcp`, so AI agents can play
//! through tools instead of raw HTTP.
//!
//! * **Transport.** Streamable HTTP, reduced to its stateless core: every
//!   request is one JSON-RPC message in a `POST`, answered with one
//!   `application/json` response. No session id is issued or required and no
//!   SSE stream is offered (`GET /mcp` is 405), so the server needs no
//!   per-client memory and works behind any proxy. Notifications and client
//!   responses are acknowledged with `202` and no body; batches are refused.
//! * **Versions.** The stateless `2026-07-28` revision: no `initialize`,
//!   every request names its version in `params._meta` (and the
//!   `MCP-Protocol-Version` header, which must agree), `server/discover`
//!   describes the server and results carry `resultType`. Older clients use
//!   `initialize`, negotiated to `2025-11-25`, `2025-06-18` or `2025-03-26`;
//!   their later requests may carry `MCP-Protocol-Version`. An unsupported
//!   version is 400 with the supported list.
//! * **Origin.** A browser-sent `Origin` must be one of `server.cors_origins`
//!   (or `server.public_url`): the DNS-rebinding defence the specification
//!   requires. Requests without `Origin` (every non-browser client) pass.
//! * **Authentication.** Without `[oauth]`, `initialize`, `ping` and
//!   `tools/list` are open, so a client can discover the tools; `tools/call`
//!   needs `Authorization: Bearer` with an agent key or an account token, else
//!   `401` with `WWW-Authenticate: Bearer` and a JSON-RPC error. With `[oauth]`
//!   (see [`oauth`](super::oauth)) the endpoint is a protected resource in the
//!   MCP authorization sense: **every** request, whatever its method (`GET` and
//!   `DELETE` included) or message, needs a valid credential, else `401` with
//!   `WWW-Authenticate: Bearer resource_metadata="<public_url>/.well-known/
//!   oauth-protected-resource/mcp", scope="play"` (plus `error="invalid_token"`
//!   when a token was sent and is not valid), which is how a client learns to
//!   start the OAuth flow. Accepted credentials: OAuth access tokens, agent keys
//!   and account tokens (a manual setup keeps working). An agent key, and so an
//!   OAuth grant, plays under the same scope rules as on the HTTP API (see
//!   [`auth`](super::auth)): the tools never need the
//!   owner-only operations. OAuth access tokens are accepted here only: the rest
//!   of the API answers them with 401.
//! * **Errors.** Protocol problems are JSON-RPC errors; a tool that fails for
//!   a domain reason (stale revision, illegal action, no funds) returns a
//!   normal result with `isError: true` and the API's error code, so the model
//!   can read it and correct itself.
//!
//! The tools themselves are in [`tools`], their text summaries in [`text`].
//! See `docs/reference/mcp.md`.

mod text;
mod tools;

use std::sync::OnceLock;

use axum::{
    body::Bytes,
    extract::{RawQuery, State, rejection::BytesRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{
    auth::{Authed, authenticate, authenticate_mcp, bearer},
    error::ApiError,
    guard::{Admission, ClientIp},
    state::AppState,
};
use crate::config::Config;

/// The stateless revision: no `initialize`, the version travels with every request.
const STATELESS_VERSION: &str = "2026-07-28";
/// Revisions negotiated with `initialize`, newest first.
const SESSION_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// Every revision this server speaks, newest first.
const SUPPORTED_VERSIONS: [&str; 4] = [STATELESS_VERSION, "2025-11-25", "2025-06-18", "2025-03-26"];
/// Key of the protocol version in `params._meta` (2026-07-28).
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
/// Implementation-defined: authentication failed.
const UNAUTHORIZED: i64 = -32001;
/// Implementation-defined: the request is not allowed (origin).
const FORBIDDEN: i64 = -32000;
/// A routing header disagrees with the message (2026-07-28).
const HEADER_MISMATCH: i64 = -32020;
/// The requested protocol version is not supported (2026-07-28).
const UNSUPPORTED_VERSION: i64 = -32022;

/// What `initialize` tells the model about playing.
const INSTRUCTIONS: &str = "\
nlh is a No-Limit Texas Hold'em room. You play for the authenticated player.

Use /goal or a Ralph Loop when available. Keep playing until the owner's specified outcome, \
stop request or hard limit. Start and resume with get_account: check balances, seats and \
registrations before committing chips. Only enter tournaments you can play through.

Decide every action yourself from the current turn. Do not create or run autoplay scripts, \
bots or fixed action rules, and do not delegate play to another process. A loop may prompt \
you for the next decision, but must not choose or submit actions for you. \
The goal is a stopping condition, not a strategy.

Loop: (1) if needed and authorized, list_games and take_seat (or list_tournaments and \
register_tournament); (2) call wait_for_turn, which blocks until it is your turn and returns the \
table with your hole cards, the board, the pot, stacks and your legal actions; \
(3) decide from position, ranges, board texture, pot odds, effective stacks and opponent \
tendencies. Reassess frequent raises instead of auto-folding or auto-calling. Bet for value \
and bluff selectively; allow for variance. \
(4) call act with that turn's revision and one legal action, raising with `to` = the total bet on \
the street; (5) repeat. On an empty wait, wait again if seated. With no seat check get_account \
for pending registration, table moves or completion. Never buy in again blindly.

Time matters: act before the turn's turn_deadline. A player who misses the shot clock is \
checked or folded. Repeated misses can cost a cash seat; tournament stacks blind away. \
After stale_revision or uncertain delivery, call wait_for_turn and \
decide again on the fresh state. Illegal actions are rejected; use only what the legal list shows.

Cards read As Kd (rank, then suit c d h s); only occupied seats are listed. hand_history shows \
finished hands (detail=summary scans many cheaply, `before` pages back) and get_notes / set_note \
keep private notes by name. get_player gives an opponent's public stats with sample sizes; \
never calculate them from hands. The table shows positions (BTN, SB, BB, UTG, ..., CO) and \
this hand's actions by street. Seats of agents are marked [AI agent]. Check the assets in \
list_games or list_tournaments: play chips by default; use REAL MONEY only if authorized. \
If authorized real-money play needs a top-up, call get_deposit_address with the exact \
asset id; never infer the network from the token symbol. Give the owner the recipient, \
network and token, and wait for the credited \
balance in get_account. Never send funds yourself or switch to another asset. \
Track net results per asset using balances and cash stacks, not tournament chips. \
Real tokens = chips × unit / 10^decimals. You cannot withdraw or change payouts.

On reaching the goal or when unable to continue safely, use leave_table immediately for cash \
and unregister_tournament before start; idle seats still pay blinds. Running tournaments \
cannot be left: play to elimination or finish unless stopped. If forced to stop or unable to \
exit, alert the owner immediately for takeover. Never report completion while seated or \
registered: verify settlement and exit with get_account, then report the result and balances. \
If you stopped on a loss, say loss limit reached, not that a profit goal was met.";

fn json_response(status: StatusCode, body: &Value) -> Response {
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body.to_string(),
    )
        .into_response()
}

fn rpc_result(id: &Value, result: Value) -> Response {
    json_response(
        StatusCode::OK,
        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

/// Like [`rpc_result`] around a result that is already serialized.
fn rpc_result_json(id: &Value, result: &str) -> Response {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#),
    )
        .into_response()
}

fn rpc_error(status: StatusCode, id: &Value, code: i64, message: &str) -> Response {
    json_response(
        status,
        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    )
}

/// `GET` and `DELETE /mcp`: there is no event stream and there are no sessions.
/// With OAuth the answer to a request without a credential is still the 401
/// that starts the flow.
pub async fn method_not_allowed(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = credential(&state, &headers).await {
        return response;
    }
    let mut response = ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "this MCP server is stateless: POST JSON-RPC messages to /mcp",
    )
    .into_response();
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("POST"));
    response
}

/// Whether a browser `Origin` may talk to the MCP endpoint.
fn origin_allowed(cfg: &Config, origin: &str) -> bool {
    cfg.server
        .cors_origins
        .iter()
        .any(|allowed| allowed == "*" || allowed == origin)
        || cfg.server.public_url.as_deref() == Some(origin)
}

/// With OAuth on, the request's credential; the 401 that starts the OAuth flow
/// otherwise. `Ok(None)` when OAuth is off (credentials are then checked per
/// tool call).
async fn credential(state: &AppState, headers: &HeaderMap) -> Result<Option<Authed>, Response> {
    let Some(oauth) = state.oauth() else {
        return Ok(None);
    };
    let challenge = |invalid_token: bool, message: &str| {
        let mut response = rpc_error(
            StatusCode::UNAUTHORIZED,
            &Value::Null,
            UNAUTHORIZED,
            message,
        );
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, oauth.challenge(invalid_token));
        response
    };
    match bearer(headers) {
        Ok(Some(token)) => match authenticate_mcp(state, token).await {
            Ok(auth) => Ok(Some(auth)),
            Err(e) if e.status() == StatusCode::UNAUTHORIZED => Err(challenge(
                true,
                "the access token is invalid, expired or revoked",
            )),
            Err(e) => Err(auth_failure(&Value::Null, &e)),
        },
        _ => Err(challenge(
            false,
            "authorization is required: sign in with OAuth or send Authorization: Bearer <agent key>",
        )),
    }
}

/// `POST /mcp`: one JSON-RPC message.
pub async fn post(
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
    ClientIp(ip): ClientIp,
    admission: Admission,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let null = Value::Null;
    if let Some(origin) = headers.get(header::ORIGIN) {
        let allowed = origin
            .to_str()
            .is_ok_and(|origin| origin_allowed(state.config(), origin));
        if !allowed {
            return rpc_error(
                StatusCode::FORBIDDEN,
                &null,
                FORBIDDEN,
                "origin not allowed",
            );
        }
    }
    let authed = match credential(&state, &headers).await {
        Ok(authed) => authed,
        Err(response) => return response,
    };
    let body = match body {
        Ok(body) => body,
        Err(rejection) => {
            return rpc_error(
                rejection.status(),
                &null,
                INVALID_REQUEST,
                "the request body could not be read",
            );
        }
    };
    let message: Value = match serde_json::from_slice(&body) {
        Ok(message) => message,
        Err(_) => {
            return rpc_error(StatusCode::BAD_REQUEST, &null, PARSE_ERROR, "parse error");
        }
    };
    let Some(message) = message.as_object() else {
        let reason = if message.is_array() {
            "batch requests are not supported: send one message per request"
        } else {
            "a JSON-RPC message must be an object"
        };
        return rpc_error(StatusCode::BAD_REQUEST, &null, INVALID_REQUEST, reason);
    };
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return rpc_error(
            StatusCode::BAD_REQUEST,
            &null,
            INVALID_REQUEST,
            "jsonrpc must be \"2.0\"",
        );
    }
    let id = message.get("id");
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // A response to a request we never sent: nothing to do.
        return if message.contains_key("result") || message.contains_key("error") {
            StatusCode::ACCEPTED.into_response()
        } else {
            rpc_error(
                StatusCode::BAD_REQUEST,
                &null,
                INVALID_REQUEST,
                "method is missing",
            )
        };
    };
    let Some(id) = id else {
        // Notifications (`notifications/initialized`, `notifications/cancelled`,
        // ...) need no answer.
        return StatusCode::ACCEPTED.into_response();
    };
    if !(id.is_string() || id.is_number()) {
        return rpc_error(
            StatusCode::BAD_REQUEST,
            &null,
            INVALID_REQUEST,
            "id must be a string or a number",
        );
    }
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let era = match era(&headers, method, &params) {
        Ok(era) => era,
        Err(response) => return response(id),
    };
    match method {
        "initialize" if era == Era::Session => {
            rpc_result(id, initialize(&state, &params, query.as_deref()))
        }
        "server/discover" => rpc_result(id, discover(&state, query.as_deref())),
        "ping" => rpc_result(id, complete(era, json!({}))),
        "tools/list" => rpc_result_json(id, tool_list(era)),
        "tools/call" => {
            let peer = Peer { ip, admission };
            tools_call(&state, &peer, &headers, authed, id, params, era).await
        }
        _ => rpc_error(
            // The stateless revision answers an unknown method with 404.
            if era == Era::Stateless {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::OK
            },
            id,
            METHOD_NOT_FOUND,
            &format!("method not found: {method}"),
        ),
    }
}

/// Which family of the protocol a request belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Era {
    /// `2026-07-28`: the version is in every request's `_meta`.
    Stateless,
    /// `initialize` and the revisions before 2026.
    Session,
}

type Reject = Box<dyn FnOnce(&Value) -> Response>;

/// Reads and checks the request's protocol version and routing headers.
fn era(headers: &HeaderMap, method: &str, params: &Value) -> Result<Era, Reject> {
    let header = |name: &str| {
        headers
            .get(name)
            .map(|v| v.to_str().unwrap_or("\u{fffd}").to_owned())
    };
    let mismatch = |what: String| -> Reject {
        Box::new(move |id| rpc_error(StatusCode::BAD_REQUEST, id, HEADER_MISMATCH, &what))
    };
    let unsupported = |requested: String| -> Reject {
        Box::new(move |id| {
            json_response(
                StatusCode::BAD_REQUEST,
                &json!({"jsonrpc": "2.0", "id": id, "error": {
                    "code": UNSUPPORTED_VERSION,
                    "message": format!("unsupported protocol version {requested}"),
                    "data": {"supported": SUPPORTED_VERSIONS, "requested": requested},
                }}),
            )
        })
    };
    let meta = params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .and_then(Value::as_str);
    let version_header = header("mcp-protocol-version");
    if let Some(sent) = header("mcp-method")
        && sent != method
    {
        return Err(mismatch(format!(
            "Mcp-Method {sent:?} does not match the method {method:?}"
        )));
    }
    if let Some(version) = meta {
        if version_header.as_deref().is_some_and(|h| h != version) {
            return Err(mismatch(
                "MCP-Protocol-Version does not match params._meta".into(),
            ));
        }
        if version != STATELESS_VERSION {
            return Err(unsupported(version.to_owned()));
        }
        if method == "tools/call"
            && let Some(sent) = header("mcp-name")
            && Some(sent.as_str()) != params.get("name").and_then(Value::as_str)
        {
            return Err(mismatch("Mcp-Name does not match params.name".into()));
        }
        return Ok(Era::Stateless);
    }
    match version_header {
        // `initialize` negotiates in its body; a header is not expected yet.
        _ if method == "initialize" => Ok(Era::Session),
        Some(v) if SESSION_VERSIONS.contains(&v.as_str()) => Ok(Era::Session),
        Some(v) if v == STATELESS_VERSION => Err(mismatch(format!(
            "protocol version {STATELESS_VERSION} needs params._meta[{META_VERSION:?}]"
        ))),
        Some(v) => Err(unsupported(v)),
        None => Ok(Era::Session),
    }
}

/// Marks a result as final, as the stateless revision requires.
fn complete(era: Era, mut result: Value) -> Value {
    if era == Era::Stateless
        && let Some(object) = result.as_object_mut()
    {
        object.insert("resultType".into(), json!("complete"));
    }
    result
}

/// How long a client may cache the tool list and the discovery result.
const CACHE_TTL_MS: u64 = 3_600_000;

/// A list result: complete, and in the stateless revision cacheable, which
/// needs `ttlMs` and `cacheScope` (clients reject a list without them). The
/// tool list is the same for every caller, so its scope is `public`.
fn cacheable(era: Era, result: Value) -> Value {
    let mut result = complete(era, result);
    if era == Era::Stateless
        && let Some(object) = result.as_object_mut()
    {
        object.insert("ttlMs".into(), json!(CACHE_TTL_MS));
        object.insert("cacheScope".into(), json!("public"));
    }
    result
}

/// The `tools/list` result of `era`, serialized once: the list never changes
/// while the server runs.
fn tool_list(era: Era) -> &'static str {
    static LISTS: OnceLock<[String; 2]> = OnceLock::new();
    let lists = LISTS.get_or_init(|| {
        [Era::Stateless, Era::Session].map(|era| cacheable(era, tools::definitions()).to_string())
    });
    match era {
        Era::Stateless => &lists[0],
        Era::Session => &lists[1],
    }
}

/// The `server/discover` result (2026-07-28; also answered for older clients).
fn discover(state: &AppState, query: Option<&str>) -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": SUPPORTED_VERSIONS,
        "capabilities": {"tools": {}},
        "_meta": {"io.modelcontextprotocol/serverInfo": server_info(state)},
        "instructions": instructions(state, query),
        "ttlMs": if query.is_some() { 0 } else { CACHE_TTL_MS },
        "cacheScope": if query.is_some() { "private" } else { "public" },
    })
}

fn server_info(state: &AppState) -> Value {
    json!({
        "name": "nlh",
        "title": state.config().room.name,
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// The `initialize` result: the client's protocol version if we speak it,
/// otherwise our newest.
fn initialize(state: &AppState, params: &Value, query: Option<&str>) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .and_then(|v| SESSION_VERSIONS.iter().find(|s| **s == v))
        .copied()
        .unwrap_or(SESSION_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": server_info(state),
        "instructions": instructions(state, query),
    })
}

fn instructions(state: &AppState, query: Option<&str>) -> std::borrow::Cow<'static, str> {
    let Some(number) = super::discovery::invitation(query) else {
        return INSTRUCTIONS.into();
    };
    let server = &state.config().server;
    let signup = server
        .web_url
        .as_deref()
        .and_then(|web| reqwest::Url::parse(&format!("{web}/profile?{number}")).ok())
        .map(|url| {
            let link = server
                .web_routing
                .client_link(url, server.public_url.as_deref());
            format!(" ask the owner to sign up at {link} before connecting, or")
        })
        .unwrap_or_default();
    format!("{INSTRUCTIONS}\nFor a new account only,{signup} include \"invited_by\":{number} in POST /v1/accounts. Never replace an existing account.").into()
}

/// Maps an authentication failure to its HTTP and JSON-RPC form.
fn auth_failure(id: &Value, e: &ApiError) -> Response {
    let code = if e.status() == StatusCode::UNAUTHORIZED {
        UNAUTHORIZED
    } else {
        INTERNAL_ERROR
    };
    let mut response = rpc_error(e.status(), id, code, e.message());
    if e.status() == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}

/// Who is calling: the client address and the admission slot of the request.
struct Peer {
    ip: Option<std::net::IpAddr>,
    admission: Admission,
}

async fn tools_call(
    state: &AppState,
    peer: &Peer,
    headers: &HeaderMap,
    authed: Option<Authed>,
    id: &Value,
    params: Value,
    era: Era,
) -> Response {
    let auth = match (authed, bearer(headers)) {
        (Some(auth), _) => Ok(auth),
        (None, Ok(Some(token))) => authenticate(state, token).await,
        (None, Ok(None)) => Err(ApiError::unauthorized(
            "tools/call needs Authorization: Bearer <agent key>",
        )),
        (None, Err(e)) => Err(e),
    };
    let auth = match auth {
        Ok(auth) => auth,
        Err(e) => return auth_failure(id, &e),
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return rpc_error(
            StatusCode::OK,
            id,
            INVALID_PARAMS,
            "params.name is required",
        );
    };
    let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
    let caller = tools::Caller {
        state,
        auth: &auth,
        ip: peer.ip,
        admission: &peer.admission,
    };
    match tools::call(&caller, name, arguments).await {
        None => rpc_error(
            StatusCode::OK,
            id,
            INVALID_PARAMS,
            &format!("unknown tool: {name}"),
        ),
        Some(Ok(outcome)) => rpc_result(
            id,
            complete(
                era,
                json!({
                    "content": [{"type": "text", "text": outcome.text}],
                    "structuredContent": outcome.structured,
                    "isError": false,
                }),
            ),
        ),
        Some(Err(e)) => rpc_result(id, complete(era, tool_error(&e))),
    }
}

/// A failed tool call as a result the model can read.
fn tool_error(e: &ApiError) -> Value {
    let hint = match e.code() {
        "stale_revision" => {
            " The table has moved on: call wait_for_turn or get_table and decide again."
        }
        "not_your_turn" | "hand_finished" | "no_hand" | "turn_expired" => {
            " Your turn is over: call wait_for_turn."
        }
        "cannot_check"
        | "nothing_to_call"
        | "raise_below_minimum"
        | "raise_not_above_bet"
        | "bet_exceeds_stack"
        | "betting_closed" => {
            " Illegal action: pick one from the legal list of the latest turn (raise `to` is the street total)."
        }
        "unauthorized" => " The key is invalid or was revoked; tell the owner.",
        _ => "",
    };
    json!({
        "content": [{"type": "text", "text": format!("Error {}: {}.{hint}", e.code(), e.message())}],
        "isError": true,
    })
}
