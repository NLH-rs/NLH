//! The MCP server, `/llms.txt` and `/skill.md`.

use axum::{
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
};
use serde_json::{Value, json};

use crate::{
    agents::{agent_key, heads_up},
    common::*,
};

const PUBLIC: &str = "https://api.example";

fn app_with(server_extra: &str) -> App {
    let config = play_config("").replace(
        "trusted_proxies = [\"127.0.0.1\"]",
        &format!("trusted_proxies = [\"127.0.0.1\"]\n{server_extra}"),
    );
    App::new(&config, &secrets(false))
}

/// POSTs one JSON-RPC message to `/mcp`.
async fn rpc(
    app: &App,
    token: Option<&str>,
    extra: &[(&str, &str)],
    body: &Value,
) -> (StatusCode, HeaderMap, Value) {
    raw(app, token, extra, body.to_string()).await
}

async fn raw(
    app: &App,
    token: Option<&str>,
    extra: &[(&str, &str)],
    body: String,
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::post("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    if let Some(token) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    for (name, value) in extra {
        req = req.header(*name, *value);
    }
    app.send(req.body(Body::from(body)).expect("request")).await
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// A `tools/call` that must reach the tool: the JSON-RPC result.
async fn call(app: &App, token: &str, tool: &str, arguments: Value) -> Value {
    let (status, _, body) = rpc(
        app,
        Some(token),
        &[],
        &request(
            1,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["id"], 1);
    body["result"].clone()
}

fn text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .expect("text")
        .to_owned()
}

#[tokio::test]
async fn initialize_negotiates_the_protocol_version() {
    let app = App::play("");
    for version in ["2025-11-25", "2025-06-18", "2025-03-26"] {
        let (s, h, v) = rpc(
            &app,
            None,
            &[],
            &request(
                7,
                "initialize",
                json!({"protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(h[header::CONTENT_TYPE], "application/json");
        assert!(h.get("mcp-session-id").is_none(), "stateless: no session");
        assert_eq!(v["id"], 7);
        assert_eq!(v["result"]["protocolVersion"], version);
    }
    // An unknown revision gets the server's newest.
    let (_, _, v) = rpc(
        &app,
        None,
        &[],
        &request(1, "initialize", json!({"protocolVersion": "2031-01-01"})),
    )
    .await;
    let result = &v["result"];
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert!(result["capabilities"]["tools"].is_object());
    assert_eq!(result["serverInfo"]["name"], "nlh");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    let instructions = result["instructions"].as_str().expect("instructions");
    for word in ["wait_for_turn", "act", "revision", "turn_deadline"] {
        assert!(instructions.contains(word), "{word}");
    }
    // ping works without authentication and answers an empty result.
    let (s, _, v) = rpc(&app, None, &[], &request(2, "ping", json!({}))).await;
    assert_eq!((s, &v["result"]), (StatusCode::OK, &json!({})));
}

#[tokio::test]
async fn tools_are_listed_without_authentication() {
    let app = App::play("");
    let (s, _, v) = rpc(
        &app,
        None,
        &[("mcp-protocol-version", "2025-11-25")],
        &request(1, "tools/list", json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let tools = v["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("name"))
        .collect();
    assert_eq!(
        names,
        [
            "get_account",
            "list_games",
            "take_seat",
            "list_tournaments",
            "register_tournament",
            "unregister_tournament",
            "get_table",
            "wait_for_turn",
            "act",
            "leave_table",
            "hand_history",
            "get_notes",
            "set_note"
        ]
    );
    for t in tools {
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()));
        assert!(t["annotations"]["openWorldHint"] == false);
        assert!(
            t["annotations"]["readOnlyHint"].is_boolean(),
            "{} has a readOnlyHint",
            t["name"]
        );
    }
    let act = tools.iter().find(|t| t["name"] == "act").expect("act");
    assert_eq!(
        act["inputSchema"]["required"],
        json!(["revision", "action"])
    );
    assert_eq!(act["annotations"]["readOnlyHint"], false);
    let wait = tools
        .iter()
        .find(|t| t["name"] == "wait_for_turn")
        .expect("wait");
    assert_eq!(wait["annotations"]["readOnlyHint"], true);
    assert_eq!(
        wait["inputSchema"]["properties"]["timeout_secs"]["maximum"],
        50
    );
}

#[tokio::test]
async fn transport_rules() {
    let app = App::play("");
    // Notifications and client responses are acknowledged without a body.
    for message in [
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}),
        json!({"jsonrpc": "2.0", "id": 5, "result": {}}),
    ] {
        let req = Request::post("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(message.to_string()))
            .expect("request");
        let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::ACCEPTED, "{message}");
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("body");
        assert!(bytes.is_empty());
    }
    // There is no event stream and no session to delete.
    for method in ["GET", "DELETE"] {
        let req = Request::builder()
            .method(method)
            .uri("/mcp")
            .body(Body::empty())
            .expect("request");
        let (s, h, v) = app.send(req).await;
        assert_error(s, &v, StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
        assert_eq!(h[header::ALLOW], "POST");
    }
    // Batches, broken JSON and wrong shapes are refused.
    let (s, _, v) = rpc(&app, None, &[], &json!([request(1, "ping", json!({}))])).await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32600)),
        "{v}"
    );
    let (s, _, v) = raw(&app, None, &[], "{not json".into()).await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32700))
    );
    let (s, _, v) = rpc(&app, None, &[], &json!({"id": 1, "method": "ping"})).await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32600))
    );
    let (s, _, v) = rpc(
        &app,
        None,
        &[],
        &json!({"jsonrpc": "2.0", "id": null, "method": "ping"}),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32600))
    );
    // Unknown methods are JSON-RPC errors, not HTTP errors.
    let (s, _, v) = rpc(&app, None, &[], &request(3, "resources/list", json!({}))).await;
    assert_eq!(
        (s, &v["error"]["code"], &v["id"]),
        (StatusCode::OK, &json!(-32601), &json!(3))
    );
    // An unsupported protocol header is a client error that lists the supported versions.
    let (s, _, v) = rpc(
        &app,
        None,
        &[("mcp-protocol-version", "1999-01-01")],
        &request(1, "tools/list", json!({})),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32022))
    );
    assert_eq!(v["error"]["data"]["requested"], "1999-01-01");
    assert_eq!(v["error"]["data"]["supported"][0], "2026-07-28");
}

/// The stateless 2026-07-28 revision: the version in `_meta`, no `initialize`.
fn modern(id: u64, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    request(id, method, params)
}

#[tokio::test]
async fn the_stateless_revision_is_supported() {
    let app = App::play("");
    let v2026 = ("mcp-protocol-version", "2026-07-28");
    let (s, _, v) = rpc(
        &app,
        None,
        &[v2026, ("mcp-method", "server/discover")],
        &modern(1, "server/discover", json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let r = &v["result"];
    assert_eq!(r["resultType"], "complete");
    assert_eq!(r["supportedVersions"][0], "2026-07-28");
    assert_eq!(
        r["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "nlh"
    );
    assert!(
        r["instructions"]
            .as_str()
            .expect("instructions")
            .contains("wait_for_turn")
    );

    let (s, _, v) = rpc(
        &app,
        None,
        &[v2026, ("mcp-method", "tools/list")],
        &modern(2, "tools/list", json!({})),
    )
    .await;
    assert_eq!(
        (s, &v["result"]["resultType"]),
        (StatusCode::OK, &json!("complete"))
    );
    assert!(v["result"]["tools"].as_array().expect("tools").len() > 5);
    // A list result is cacheable in this revision: clients (opencode) refuse
    // it without a lifetime and a scope.
    assert!(
        v["result"]["ttlMs"].as_u64().is_some_and(|ttl| ttl > 0),
        "{v}"
    );
    assert_eq!(v["result"]["cacheScope"], "public");

    // Tool calls are authenticated as before and their results are final.
    let alice = app.signup("alice").await;
    let (_, key) = agent_key(&app, &alice, "a").await;
    let headers = [
        v2026,
        ("mcp-method", "tools/call"),
        ("mcp-name", "get_account"),
    ];
    let (s, _, v) = rpc(
        &app,
        Some(&key),
        &headers,
        &modern(
            3,
            "tools/call",
            json!({"name": "get_account", "arguments": {}}),
        ),
    )
    .await;
    assert_eq!(
        (s, &v["result"]["resultType"], &v["result"]["isError"]),
        (StatusCode::OK, &json!("complete"), &json!(false)),
        "{v}"
    );

    // Routing headers must agree with the message.
    let (s, _, v) = rpc(
        &app,
        Some(&key),
        &[v2026, ("mcp-method", "tools/call"), ("mcp-name", "act")],
        &modern(
            4,
            "tools/call",
            json!({"name": "get_account", "arguments": {}}),
        ),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32020))
    );
    let (s, _, v) = rpc(
        &app,
        None,
        &[("mcp-protocol-version", "2025-11-25")],
        &modern(5, "tools/list", json!({})),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32020))
    );
    // An unknown version in `_meta` lists the supported ones; an unknown method is 404.
    let mut old = modern(6, "tools/list", json!({}));
    old["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2030-01-01");
    let (s, _, v) = rpc(&app, None, &[], &old).await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!(-32022))
    );
    let (s, _, v) = rpc(&app, None, &[v2026], &modern(7, "initialize", json!({}))).await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::NOT_FOUND, &json!(-32601))
    );
}

#[tokio::test]
async fn origin_is_checked_against_the_configured_origins() {
    let app = app_with(&format!(
        "cors_origins = [\"https://app.example\"]\npublic_url = \"{PUBLIC}\""
    ));
    let ping = request(1, "ping", json!({}));
    let (s, _, v) = rpc(&app, None, &[("origin", "https://evil.example")], &ping).await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!(-32000)),
        "{v}"
    );
    for ok in ["https://app.example", PUBLIC] {
        let (s, _, v) = rpc(&app, None, &[("origin", ok)], &ping).await;
        assert_eq!(s, StatusCode::OK, "{ok}: {v}");
    }
    // Clients that are not browsers send no Origin.
    let (s, _, _) = rpc(&app, None, &[], &ping).await;
    assert_eq!(s, StatusCode::OK);
    // With no allowed origins at all, every browser origin is refused.
    let closed = App::play("");
    let (s, _, _) = rpc(&closed, None, &[("origin", "https://app.example")], &ping).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // A wildcard allows any.
    let open = app_with("cors_origins = [\"*\"]");
    let (s, _, _) = rpc(
        &open,
        None,
        &[("origin", "https://anything.example")],
        &ping,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn the_cors_preflight_allows_the_mcp_headers() {
    let app = app_with("cors_origins = [\"https://app.example\"]");
    let req = Request::builder()
        .method("OPTIONS")
        .uri("/mcp")
        .header(header::ORIGIN, "https://app.example")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .header(
            header::ACCESS_CONTROL_REQUEST_HEADERS,
            "authorization,content-type,mcp-protocol-version,mcp-session-id",
        )
        .body(Body::empty())
        .expect("request");
    let (s, h, _) = app.send(req).await;
    assert!(s.is_success(), "{s}");
    let allowed = h[header::ACCESS_CONTROL_ALLOW_HEADERS]
        .to_str()
        .expect("header")
        .to_ascii_lowercase();
    assert!(
        allowed.contains("mcp-protocol-version") && allowed.contains("mcp-session-id"),
        "{allowed}"
    );
}

#[tokio::test]
async fn tool_calls_need_a_valid_key() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let body = request(
        9,
        "tools/call",
        json!({"name": "get_account", "arguments": {}}),
    );
    for token in [
        None,
        Some("nlh_agent_".to_owned() + &"x".repeat(43)),
        Some("junk".to_owned()),
    ] {
        let (s, h, v) = rpc(&app, token.as_deref(), &[], &body).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{token:?}: {v}");
        assert_eq!(h[header::WWW_AUTHENTICATE], "Bearer");
        assert_eq!(
            (v["jsonrpc"].clone(), v["id"].clone()),
            (json!("2.0"), json!(9))
        );
        assert_eq!(v["error"]["code"], -32001);
    }
    // A revoked key is refused like an unknown one.
    let (id, key) = agent_key(&app, &alice, "bot").await;
    let (s, _, _) = rpc(&app, Some(&key), &[], &body).await;
    assert_eq!(s, StatusCode::OK);
    app.call(
        "DELETE",
        &format!("/v1/me/agent-keys/{id}"),
        Some(&alice.token),
        None,
    )
    .await;
    let (s, _, _) = rpc(&app, Some(&key), &[], &body).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // The account token works too.
    let result = call(&app, &alice.token, "get_account", json!({})).await;
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["name"], "alice");
    assert!(text(&result).contains("alice") && text(&result).contains("play 10000"));
}

#[tokio::test]
async fn tool_failures_are_results_not_protocol_errors() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (_, key) = agent_key(&app, &alice, "bot").await;
    // Unknown tool: a protocol error.
    let (s, _, v) = rpc(
        &app,
        Some(&key),
        &[],
        &request(
            1,
            "tools/call",
            json!({"name": "withdraw", "arguments": {}}),
        ),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::OK, &json!(-32602)),
        "{v}"
    );
    for (tool, arguments, code) in [
        ("take_seat", json!({"game": "nope"}), "game_not_found"),
        (
            "take_seat",
            json!({"game": "play-1-2", "buy_in": 5}),
            "buy_in_out_of_range",
        ),
        ("take_seat", json!({}), "invalid_request"),
        (
            "act",
            json!({"table": uuid(), "action": "fold"}),
            "invalid_request",
        ),
        (
            "act",
            json!({"table": uuid(), "revision": 1, "action": "raise"}),
            "invalid_request",
        ),
        (
            "act",
            json!({"table": uuid(), "revision": 1, "action": "fold"}),
            "not_found",
        ),
        ("get_table", json!({}), "invalid_request"),
        ("get_table", json!({"table": uuid()}), "not_found"),
        (
            "wait_for_turn",
            json!({"timeout_secs": 51}),
            "invalid_request",
        ),
        ("get_account", json!({"extra": 1}), "invalid_request"),
        (
            "set_note",
            json!({"player": uuid(), "text": "x"}),
            "player_not_found",
        ),
    ] {
        let result = call(&app, &key, tool, arguments.clone()).await;
        assert_eq!(result["isError"], true, "{tool} {arguments}: {result}");
        assert!(
            text(&result).contains(code),
            "{tool} {arguments}: expected {code} in {}",
            text(&result)
        );
        assert!(result.get("structuredContent").is_none());
    }
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[tokio::test]
async fn two_agents_play_a_hand_through_mcp() {
    let app = App::play("");
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let (_, ka) = agent_key(&app, &alice, "a").await;
    let (_, kb) = agent_key(&app, &bob, "b").await;
    // The driver opens the lobby's tables.
    app.tick(0);

    let games = call(&app, &ka, "list_games", json!({})).await;
    assert!(text(&games).contains("play-1-2"), "{}", text(&games));
    let game = games["structuredContent"]["games"][0]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    assert_eq!(game, "play-1-2");

    // Quick seat with the default (minimum) buy-in, and an explicit one.
    let seated = call(&app, &ka, "take_seat", json!({"game": game})).await;
    assert_eq!(seated["isError"], false, "{seated}");
    let table_id = seated["structuredContent"]["id"]
        .as_str()
        .expect("table")
        .to_owned();
    assert_eq!(
        seated["structuredContent"]["table"]["seats"]
            .as_array()
            .expect("seats")
            .iter()
            .filter(|s| s.is_object())
            .count(),
        1
    );
    assert!(text(&seated).contains("Cash table") && text(&seated).contains("alice (you)"));
    let seated = call(&app, &kb, "take_seat", json!({"game": game, "buy_in": 150})).await;
    assert_eq!(seated["structuredContent"]["id"], table_id.as_str());
    let (_, me) = app.get("/v1/me", Some(&bob.token)).await;
    assert_eq!(me["balances"]["play"], 10_000 - 150);

    // Nothing to do before the deal: a short wait comes back empty.
    let idle = call(&app, &ka, "wait_for_turn", json!({"timeout_secs": 0})).await;
    assert_eq!(idle["structuredContent"], json!({"turns": [], "seats": 1}));
    assert!(text(&idle).contains("No turn pending"));
    app.tick(0);

    // Play the hand: whoever is to act decides from the text and plays a legal action.
    let mut acted = 0;
    for _ in 0..60 {
        let mut any = false;
        for key in [&ka, &kb] {
            let waited = call(&app, key, "wait_for_turn", json!({"timeout_secs": 0})).await;
            assert_eq!(waited["isError"], false, "{waited}");
            let Some(turn) = waited["structuredContent"]["turns"].get(0).cloned() else {
                continue;
            };
            any = true;
            let t = text(&waited);
            assert!(
                t.contains("YOUR TURN") && t.contains("Legal:") && t.contains("To call:"),
                "{t}"
            );
            assert!(
                t.contains("(you)") && t.contains("Pot:") && t.contains("Seats:"),
                "{t}"
            );
            assert!(
                t.contains('♣') || t.contains('♦') || t.contains('♥') || t.contains('♠'),
                "cards are shown: {t}"
            );
            assert_eq!(turn["kind"], "cash");
            let legal = &turn["view"]["table"]["hand"]["legal"];
            let action = if legal["can_check"] == true {
                "check"
            } else {
                "call"
            };
            // A stale revision is a tool error that says what to do.
            if acted == 0 {
                let stale = call(
                    &app,
                    key,
                    "act",
                    json!({"table": table_id, "revision": turn["revision"].as_u64().expect("rev") + 1, "action": action}),
                )
                .await;
                assert_eq!(stale["isError"], true);
                assert!(
                    text(&stale).contains("stale_revision")
                        && text(&stale).contains("wait_for_turn")
                );
            }
            let done = call(
                &app,
                key,
                "act",
                json!({"table": table_id, "revision": turn["revision"], "action": action}),
            )
            .await;
            assert_eq!(done["isError"], false, "{done}");
            assert!(text(&done).starts_with(&format!("Action accepted: {action}.")));
            acted += 1;
        }
        let hand_over = {
            let (_, v) = app.get(&format!("/v1/tables/{table_id}"), None).await;
            v["table"]["hand_live"] == false
        };
        if hand_over {
            break;
        }
        assert!(any, "a live hand always has someone to act");
    }
    assert!(acted >= 2);

    // Both agents acted: both seats are marked, and the owner can see that.
    let (_, v) = app.get(&format!("/v1/tables/{table_id}"), None).await;
    assert!(
        v["table"]["seats"]
            .as_array()
            .expect("seats")
            .iter()
            .filter(|s| s.is_object())
            .all(|s| s["agent"] == true)
    );
    let seen = call(&app, &ka, "get_table", json!({"table": table_id})).await;
    assert!(text(&seen).contains("[AI agent]"), "{}", text(&seen));

    // History, notes, leaving.
    let hist = call(
        &app,
        &ka,
        "hand_history",
        json!({"table": table_id, "limit": 1}),
    )
    .await;
    assert_eq!(hist["isError"], false, "{hist}");
    let hands = hist["structuredContent"]["hands"]
        .as_array()
        .expect("hands");
    assert_eq!(hands.len(), 1);
    assert!(
        text(&hist).contains("Hand #1") && text(&hist).contains("won"),
        "{}",
        text(&hist)
    );
    let mine = call(&app, &ka, "hand_history", json!({})).await;
    assert_eq!(
        mine["structuredContent"]["hands"]
            .as_array()
            .expect("hands")
            .len(),
        1
    );

    let saved = call(
        &app,
        &ka,
        "set_note",
        json!({"player": bob.id, "text": "plays every hand", "label": "orange"}),
    )
    .await;
    assert_eq!(saved["isError"], false, "{saved}");
    let notes = call(&app, &ka, "get_notes", json!({})).await;
    assert_eq!(
        notes["structuredContent"]["notes"][0]["text"],
        "plays every hand"
    );
    assert!(text(&notes).contains("bob") && text(&notes).contains("orange"));
    let cleared = call(&app, &ka, "set_note", json!({"player": bob.id})).await;
    assert_eq!(cleared["structuredContent"], json!({"deleted": true}));

    for key in [&ka, &kb] {
        let left = call(&app, key, "leave_table", json!({"table": table_id})).await;
        assert_eq!(left["isError"], false, "{left}");
    }
    app.tick(1_100);
    let (a, b) = (
        app.balance(&alice, "play").await,
        app.balance(&bob, "play").await,
    );
    assert_eq!(a + b, 20_000, "chips are conserved");
    app.assert_books();
}

#[tokio::test]
async fn agents_wait_and_act_on_tournament_tables() {
    let extra = r#"
[[lobby.tournaments]]
name = "HU Sit&Go"
asset = "play"
entry_fee = 10
min_entrants = 2
max_entrants = 2
starting_stack = 200
level_secs = 5
blinds = [[10,20],[20,40],[40,80],[80,160],[160,320]]
payouts_bps = [10000]
start = "full"
"#;
    let app = App::play(extra);
    app.tick(0);
    let listed = {
        let (a, b) = (app.signup("a").await, app.signup("b").await);
        let (_, ka) = agent_key(&app, &a, "bot").await;
        let (_, kb) = agent_key(&app, &b, "bot").await;
        let tournaments = call(&app, &ka, "list_tournaments", json!({})).await;
        let id = tournaments["structuredContent"]["tournaments"][0]["id"]
            .as_str()
            .expect("id")
            .to_owned();
        assert!(text(&tournaments).contains("HU Sit&Go"));
        for key in [&ka, &kb] {
            let r = call(&app, key, "register_tournament", json!({"tournament": id})).await;
            assert_eq!(r["isError"], false, "{r}");
            assert!(text(&r).starts_with("Registered."));
        }
        (id, ka, kb)
    };
    let (id, ka, kb) = listed;
    app.tick(1_100);
    let mut played = false;
    for key in [&ka, &kb] {
        let waited = call(&app, key, "wait_for_turn", json!({"timeout_secs": 0})).await;
        let Some(turn) = waited["structuredContent"]["turns"].get(0).cloned() else {
            continue;
        };
        assert_eq!(turn["kind"], "tournament");
        // The table number defaults to the one the player sits at.
        let table = call(&app, key, "get_table", json!({"tournament": id})).await;
        assert_eq!(table["structuredContent"]["revision"], turn["revision"]);
        assert!(text(&table).contains("YOUR TURN"));
        let done = call(
            &app,
            key,
            "act",
            json!({"tournament": id, "table_no": turn["table_no"], "revision": turn["revision"], "action": "call"}),
        )
        .await;
        assert_eq!(done["isError"], false, "{done}");
        // The pre-flop opener could call; one action proves the path.
        played = true;
        break;
    }
    assert!(played);
}

#[tokio::test]
async fn a_wait_ends_with_the_turn() {
    let app = std::sync::Arc::new(App::play(""));
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let (_, ka) = agent_key(&app, &alice, "a").await;
    let (_, kb) = agent_key(&app, &bob, "b").await;
    let table_id = heads_up(&app, &alice, &bob).await;
    let (_, v) = app.get(&format!("/v1/tables/{table_id}"), None).await;
    let seat = v["table"]["hand"]["actor"].as_u64().expect("actor") as usize;
    let actor_is_alice = v["table"]["seats"][seat]["player"] == alice.id.to_string();
    let (waiter_key, actor_key) = if actor_is_alice { (kb, ka) } else { (ka, kb) };
    let task = {
        let app = std::sync::Arc::clone(&app);
        tokio::spawn(async move {
            call(
                &app,
                &waiter_key,
                "wait_for_turn",
                json!({"timeout_secs": 20}),
            )
            .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!task.is_finished());
    let done = call(
        &app,
        &actor_key,
        "act",
        json!({"table": table_id, "revision": v["revision"], "action": "call"}),
    )
    .await;
    assert_eq!(done["isError"], false, "{done}");
    let woken = tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .expect("the action wakes the waiting tool call")
        .expect("task");
    assert_eq!(
        woken["structuredContent"]["turns"]
            .as_array()
            .expect("turns")
            .len(),
        1
    );
}

#[tokio::test]
async fn llms_txt_and_skill_md_are_served_as_markdown() {
    let app = app_with(&format!("public_url = \"{PUBLIC}\""));
    let get = |path: &'static str| {
        let app = &app;
        async move {
            let req = Request::get(path).body(Body::empty()).expect("request");
            let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
                .await
                .expect("response");
            let status = resp.status();
            let headers = resp.headers().clone();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .expect("body");
            (
                status,
                headers,
                String::from_utf8(bytes.to_vec()).expect("utf8"),
            )
        }
    };
    let (s, h, llms) = get("/llms.txt").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "text/markdown; charset=utf-8");
    assert!(llms.starts_with("# NLH\n\n> "), "{llms}");
    for link in [
        "(https://api.example/mcp)",
        "(https://api.example/skill.md)",
        "(https://api.example/v1/games)",
    ] {
        assert!(llms.contains(link), "{link}");
    }
    assert!(llms.contains("\n## Optional\n") && !llms.contains("{{"));

    let (s, h, skill) = get("/skill.md").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "text/markdown; charset=utf-8");
    assert!(
        skill.starts_with("---\nname: nlh-poker\ndescription: "),
        "{skill}"
    );
    assert!(skill.contains("https://api.example/v1/me/turns?wait=25"));
    assert!(!skill.contains("$NLH_BASE"));

    // Without a public URL the links are relative and the skill keeps its variable.
    let app = App::play("");
    let req = Request::get("/llms.txt")
        .body(Body::empty())
        .expect("request");
    let (_, _, v) = app.send(req).await;
    let llms = v.as_str().expect("text");
    assert!(
        llms.contains("(/mcp)") && llms.contains("(/skill.md)") && !llms.contains("(https://api")
    );
    let req = Request::get("/skill.md")
        .body(Body::empty())
        .expect("request");
    let (_, _, v) = app.send(req).await;
    assert!(
        v.as_str()
            .expect("text")
            .contains("$NLH_BASE/v1/me/turns?wait=25")
    );
}
