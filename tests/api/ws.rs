//! The WebSocket API on a real listener: auth (header and tickets), snapshots
//! equal to the REST views, pushed updates, coalescing, private cards, limits,
//! liveness and shutdown.

use std::{net::SocketAddr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use nlh::{Clock, app, config::Config, games::CreateTable, store::Store};
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::oneshot, task::JoinHandle};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{
        Error as WsError, Message, client::IntoClientRequest, protocol::frame::coding::CloseCode,
    },
};
use uuid::Uuid;

use crate::{
    agents::{agent_key, edit_key, live_seat},
    common::*,
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The app on a real socket. HTTP calls still go through `app` (same state).
struct Live {
    app: App,
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    server: JoinHandle<Result<(), app::AppError>>,
}

async fn live_with(edit: impl FnOnce(&mut Config)) -> Live {
    let mut cfg = Config::from_toml_str(&play_config("")).expect("config");
    // The driver is not needed; tests tick the manual clock themselves.
    cfg.games.tick_ms = 3_600_000;
    edit(&mut cfg);
    let store = Store::open(&cfg.database).expect("store");
    let app = App::with_store(cfg, &secrets(false), store, Clock::manual(START));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(app::serve_on(
        app.state.clone(),
        listener,
        Vec::new(),
        async move {
            let _ = stopped.await;
        },
    ));
    // The driver's first tick opens the lobby table; let it finish so that it
    // cannot interleave with what the tests observe.
    for _ in 0..200 {
        if app.state.games().counts().0 >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Live {
        app,
        addr,
        stop: Some(stop),
        server,
    }
}

async fn live() -> Live {
    live_with(|_| {}).await
}

impl Live {
    async fn connect(&self, token: Option<&str>, query: &str) -> Result<Socket, WsError> {
        let mut request = format!("ws://{}/v1/ws{query}", self.addr)
            .into_client_request()
            .expect("request");
        if let Some(token) = token {
            request.headers_mut().insert(
                "authorization",
                format!("Bearer {token}").parse().expect("header"),
            );
        }
        connect_async(request).await.map(|(socket, _)| socket)
    }

    async fn open(&self, token: Option<&str>) -> Socket {
        self.connect(token, "").await.expect("upgrade")
    }

    async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        tokio::time::timeout(Duration::from_secs(10), self.server)
            .await
            .expect("server stops in time")
            .expect("join")
            .expect("clean exit");
    }
}

async fn send(socket: &mut Socket, value: Value) {
    socket
        .send(Message::text(value.to_string()))
        .await
        .expect("send");
}

/// The next JSON frame; fails the test on close, silence or non-JSON.
async fn next(socket: &mut Socket) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("a frame within 5s")
            .expect("the stream is open")
            .expect("a frame");
        match message {
            Message::Text(text) => return serde_json::from_str(text.as_str()).expect("json"),
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

/// Asserts that nothing arrives for a short while.
async fn quiet(socket: &mut Socket) {
    let got = tokio::time::timeout(Duration::from_millis(300), async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                other => return other,
            }
        }
    })
    .await;
    assert!(got.is_err(), "unexpected frame: {got:?}");
}

/// Waits for the close frame and returns its code.
async fn close_code(socket: &mut Socket) -> u16 {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .expect("close within 10s");
        match message {
            Some(Ok(Message::Close(Some(frame)))) => return u16::from(frame.code),
            Some(Ok(Message::Close(None))) | None => panic!("closed without a code"),
            Some(Ok(_)) => {}
            Some(Err(e)) => panic!("error instead of a close frame: {e}"),
        }
    }
}

/// Subscribes and returns the `snapshot` frame (after the `subscribed` ack).
async fn subscribe(socket: &mut Socket, topic: &str) -> Value {
    send(socket, json!({"op": "subscribe", "topic": topic})).await;
    let ack = next(socket).await;
    assert_eq!(ack, json!({"type": "subscribed", "topic": topic}));
    let snapshot = next(socket).await;
    assert_eq!(snapshot["type"], "snapshot", "{snapshot}");
    assert_eq!(snapshot["topic"], topic);
    snapshot
}

fn upgrade_status(error: WsError) -> u16 {
    match error {
        WsError::Http(response) => response.status().as_u16(),
        other => panic!("expected an HTTP refusal, got {other}"),
    }
}

async fn rest(app: &App, path: &str, token: Option<&str>) -> Value {
    let (s, v) = app.get(path, token).await;
    assert_eq!(s, axum::http::StatusCode::OK, "{v}");
    v
}

/// A table with two seated players; returns its id.
async fn two_player_table(app: &App, a: &Player, b: &Player) -> String {
    let (_, v) = app
        .post(
            "/v1/tables",
            &a.token,
            json!({"name": "ws", "asset": "play", "seats": 6, "small_blind": 5,
                   "big_blind": 10, "min_buy_in": 100, "max_buy_in": 1000}),
        )
        .await;
    let id = v["id"].as_str().expect("id").to_owned();
    for p in [a, b] {
        let (s, v) = app
            .post(
                &format!("/v1/tables/{id}/join"),
                &p.token,
                json!({"buy_in": 500}),
            )
            .await;
        assert_eq!(s, axum::http::StatusCode::OK, "{v}");
    }
    id
}

#[tokio::test]
async fn live_tournament_alias_updates_on_consent_and_revocation_without_an_action() {
    let live = live().await;
    let app = &live.app;
    let (a, b) = (app.signup("Alice").await, app.signup("Bob").await);
    let (status, tournament) = app
        .post(
            "/v1/tournaments",
            &a.token,
            json!({
                "name":"Live Alias Cup", "asset":"play", "entry_fee":0, "min_entrants":2,
                "max_entrants":2, "starting_stack":1500, "level_secs":60,
                "blinds":[[10,20]], "payouts_bps":[10000]
            }),
        )
        .await;
    assert_eq!(status.as_u16(), 201, "{tournament}");
    let id = tournament["id"].as_str().unwrap();
    for player in [&a, &b] {
        let (status, body) = app
            .post_empty(&format!("/v1/tournaments/{id}/register"), &player.token)
            .await;
        assert_eq!(status.as_u16(), 200, "{body}");
    }
    app.tick(1_000);
    let path = format!("/v1/tournaments/{id}/tables/0");
    let topic = format!("tournament:{id}:table:0");
    let detail = rest(app, &path, None).await;
    let actor_seat = detail["table"]["hand"]["actor"].as_u64().unwrap() as usize;
    let actor = [&a, &b]
        .into_iter()
        .find(|p| detail["table"]["seats"][actor_seat]["player"] == p.id.to_string())
        .unwrap();
    let (key_id, key) = agent_key(app, actor, "Private tournament agent").await;
    edit_key(
        app,
        actor,
        &key_id,
        json!({
            "benchmark_label":"Public Tournament Model", "benchmark_profile":true
        }),
    )
    .await;
    let (status, body) = app
        .post(
            &format!("{path}/actions"),
            &key,
            json!({
                "revision":detail["revision"], "action":{"type":"call"}
            }),
        )
        .await;
    assert_eq!(status.as_u16(), 200, "{body}");

    let mut ws = live.open(None).await;
    let initial = subscribe(&mut ws, &topic).await;
    let revision = &initial["revision"];
    let seat = live_seat(&initial["data"]["table"]["seats"], actor);
    assert_eq!(seat["agent_alias"], "Public Tournament Model");
    assert!(!initial.to_string().contains(&key_id));
    assert!(!initial.to_string().contains("Private tournament agent"));

    for (edit, alias) in [
        (json!({"benchmark_profile":false}), None),
        (
            json!({"benchmark_profile":true}),
            Some("Public Tournament Model"),
        ),
        (json!({"benchmark_label":"New Model"}), Some("New Model")),
        (json!({"benchmark_label":null}), None),
        (
            json!({"benchmark_label":"Final Model","benchmark_profile":true}),
            Some("Final Model"),
        ),
        (Value::Null, None),
    ] {
        if edit.is_null() {
            let (status, body) = app
                .call(
                    "DELETE",
                    &format!("/v1/me/agent-keys/{key_id}"),
                    Some(&actor.token),
                    None,
                )
                .await;
            assert_eq!(status.as_u16(), 204, "{body}");
        } else {
            edit_key(app, actor, &key_id, edit).await;
        }
        let update = next(&mut ws).await;
        assert_eq!(update["type"], "update");
        assert_eq!(update["topic"], topic);
        assert_eq!(&update["revision"], revision);
        let seat = live_seat(&update["data"]["table"]["seats"], actor);
        assert_eq!(seat["agent"], true, "the accepted action did not change");
        assert_eq!(seat.get("agent_alias").and_then(Value::as_str), alias);
        assert_eq!(update["data"], rest(app, &path, None).await);
        let compact = rest(app, &format!("{path}?format=compact"), None).await;
        assert_eq!(
            live_seat(&compact["seats"], actor)
                .get("agent_alias")
                .and_then(Value::as_str),
            alias
        );
    }
    let mut spectator = live.open(None).await;
    let current = subscribe(&mut spectator, &topic).await;
    assert!(
        live_seat(&current["data"]["table"]["seats"], actor)
            .get("agent_alias")
            .is_none()
    );
    drop(spectator);
    drop(ws);
    live.shutdown().await;
}

#[tokio::test]
async fn anonymous_clients_get_public_snapshots_equal_to_rest() {
    let live = live().await;
    let app = &live.app;
    app.tick(0);
    let mut ws = live.open(None).await;

    let snapshot = subscribe(&mut ws, "lobby").await;
    let games = rest(app, "/v1/games?limit=200", None).await;
    let tables = rest(app, "/v1/tables", None).await;
    let tournaments = rest(app, "/v1/tournaments", None).await;
    assert_eq!(
        snapshot["data"],
        json!({"games": games, "tables": tables, "tournaments": tournaments})
    );
    assert!(snapshot["revision"].is_u64());

    send(&mut ws, json!({"op": "ping"})).await;
    assert_eq!(next(&mut ws).await, json!({"type": "pong"}));

    // The account topic needs credentials; nothing is subscribed by the attempt.
    send(&mut ws, json!({"op": "subscribe", "topic": "account"})).await;
    let e = next(&mut ws).await;
    assert_eq!(
        (e["type"].as_str(), e["code"].as_str()),
        (Some("error"), Some("unauthorized"))
    );
    assert_eq!(e["topic"], "account");
    assert!(e["message"].as_str().is_some_and(|m| !m.is_empty()));

    // Garbage is answered with an error frame and the connection stays usable.
    for (frame, code) in [
        (
            json!({"op": "subscribe", "topic": "nonsense"}),
            "invalid_topic",
        ),
        (
            json!({"op": "subscribe", "topic": "table:x"}),
            "invalid_topic",
        ),
        (json!({"op": "dance"}), "bad_request"),
        (json!({"op": "subscribe"}), "bad_request"),
        (
            json!({"op": "subscribe", "topic": format!("table:{}", Uuid::new_v4())}),
            "not_found",
        ),
        (
            json!({"op": "unsubscribe", "topic": format!("table:{}", Uuid::new_v4())}),
            "not_subscribed",
        ),
    ] {
        send(&mut ws, frame.clone()).await;
        let e = next(&mut ws).await;
        assert_eq!(e["code"], code, "{frame} -> {e}");
    }
    ws.send(Message::text("not json")).await.expect("send");
    assert_eq!(next(&mut ws).await["code"], "bad_request");
    send(&mut ws, json!({"op": "unsubscribe", "topic": "lobby"})).await;
    assert_eq!(
        next(&mut ws).await,
        json!({"type": "unsubscribed", "topic": "lobby"})
    );
    send(&mut ws, json!({"op": "ping"})).await;
    assert_eq!(next(&mut ws).await, json!({"type": "pong"}));
    live.shutdown().await;
}

#[tokio::test]
async fn table_updates_are_pushed_and_hole_cards_reach_only_their_owner() {
    let live = live().await;
    let app = &live.app;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = two_player_table(app, &a, &b).await;
    app.tick(0); // deals the first hand
    let path = format!("/v1/tables/{table}");
    let topic = format!("table:{table}");

    let mut wa = live.open(Some(&a.token)).await;
    let mut wb = live.open(Some(&b.token)).await;
    let mut wspec = live.open(None).await;
    let (sa, sb, ss) = (
        subscribe(&mut wa, &topic).await,
        subscribe(&mut wb, &topic).await,
        subscribe(&mut wspec, &topic).await,
    );
    // Exactly what REST shows each of them.
    let (ra, rb, rs) = (
        rest(app, &path, Some(&a.token)).await,
        rest(app, &path, Some(&b.token)).await,
        rest(app, &path, None).await,
    );
    assert_eq!(sa["data"], ra);
    assert_eq!(sb["data"], rb);
    assert_eq!(ss["data"], rs);
    assert_eq!(sa["revision"], ra["revision"]);

    // Private cards: each player sees only their own, the spectator none.
    let cards = |frame: &Value| -> Vec<usize> {
        frame["data"]["table"]["hand"]["players"]
            .as_array()
            .expect("players")
            .iter()
            .filter(|p| !p["hole_cards"].is_null())
            .map(|p| p["seat"].as_u64().expect("seat") as usize)
            .collect()
    };
    let seat_a = sa["data"]["table"]["you"].as_u64().expect("seat a") as usize;
    let seat_b = sb["data"]["table"]["you"].as_u64().expect("seat b") as usize;
    assert_ne!(seat_a, seat_b);
    assert_eq!(cards(&sa), [seat_a]);
    assert_eq!(cards(&sb), [seat_b]);
    assert!(cards(&ss).is_empty());

    // An action over HTTP is pushed to everybody, and nothing leaks into it.
    let actor = ra["table"]["hand"]["actor"].as_u64().expect("actor") as usize;
    let mover = if actor == seat_a { &a } else { &b };
    let (s, _) = app
        .post(
            &format!("{path}/actions"),
            &mover.token,
            json!({"revision": ra["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(s, axum::http::StatusCode::OK);
    for (ws, token, own) in [
        (&mut wa, Some(&a.token), seat_a),
        (&mut wb, Some(&b.token), seat_b),
        (&mut wspec, None, usize::MAX),
    ] {
        let update = next(ws).await;
        assert_eq!(update["type"], "update");
        assert_eq!(update["topic"], topic);
        let now = rest(app, &path, token.map(String::as_str)).await;
        assert_eq!(update["data"], now);
        assert_eq!(update["revision"], now["revision"]);
        assert!(update["revision"].as_u64() > ra["revision"].as_u64());
        assert_eq!(
            cards(&update),
            if own == usize::MAX { vec![] } else { vec![own] }
        );
        quiet(ws).await;
    }

    // Unsubscribed topics stay silent.
    send(&mut wspec, json!({"op": "unsubscribe", "topic": topic})).await;
    assert_eq!(next(&mut wspec).await["type"], "unsubscribed");
    let (_, now) = app.get(&path, None).await;
    let actor = now["table"]["hand"]["actor"].as_u64().expect("actor") as usize;
    let mover = if actor == seat_a { &a } else { &b };
    app.post(
        &format!("{path}/actions"),
        &mover.token,
        json!({"revision": now["revision"], "action": {"type": "fold"}}),
    )
    .await;
    assert_eq!(next(&mut wa).await["type"], "update");
    quiet(&mut wspec).await;
    live.shutdown().await;
}

#[tokio::test]
async fn watchers_of_a_table_share_one_rendering_per_change() {
    const WATCHERS: u64 = 12;
    let live = live().await;
    let app = &live.app;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = two_player_table(app, &a, &b).await;
    app.tick(0);
    let path = format!("/v1/tables/{table}");
    let topic = format!("table:{table}");
    let mut watchers = Vec::new();
    for _ in 0..WATCHERS {
        let mut ws = live.open(None).await;
        subscribe(&mut ws, &topic).await;
        watchers.push(ws);
    }

    let before = app.state.websocket_stats();
    let now = rest(app, &path, None).await;
    let actor = now["table"]["hand"]["actor"].as_u64().expect("actor");
    let seat_a = rest(app, &path, Some(&a.token)).await["table"]["you"]
        .as_u64()
        .expect("seat");
    let mover = if actor == seat_a { &a } else { &b };
    let (s, _) = app
        .post(
            &format!("{path}/actions"),
            &mover.token,
            json!({"revision": now["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(s, axum::http::StatusCode::OK);
    let current = rest(app, &path, None).await;
    for ws in &mut watchers {
        let update = next(ws).await;
        assert_eq!(update["type"], "update");
        assert_eq!(update["data"], current);
    }
    let after = app.state.websocket_stats();
    assert_eq!(
        after.renders - before.renders,
        1,
        "rendered once, not per watcher"
    );
    assert_eq!(after.shared - before.shared, WATCHERS - 1);
    live.shutdown().await;
}

#[tokio::test]
async fn buy_in_ranges_are_rendered_per_viewer_and_follow_cash_outs() {
    let live = live_with(|cfg| cfg.lobby.cash[0].min_open = 2).await;
    let app = &live.app;
    app.tick(0);
    let (p, spectator) = (app.signup("p").await, app.signup("s").await);
    let (_, lobby) = app.get("/v1/tables", None).await;
    let ids: Vec<String> = lobby
        .as_array()
        .expect("list")
        .iter()
        .map(|t| t["id"].as_str().expect("id").to_owned())
        .collect();
    assert_eq!(ids.len(), 2);
    let (s, seated) = app
        .post(
            "/v1/tables/seat",
            &p.token,
            json!({"preset": "PLAY 1/2", "buy_in": 150}),
        )
        .await;
    assert_eq!(s, axum::http::StatusCode::OK, "{seated}");
    let (mine, other) = {
        let id = seated["id"].as_str().expect("id");
        let other = ids.iter().find(|i| *i != id).expect("other table");
        (id.to_owned(), other.clone())
    };

    let mut wp = live.open(Some(&p.token)).await;
    let mut wspec = live.open(Some(&spectator.token)).await;
    let mut wanon = live.open(None).await;
    let normal = json!({"min": 40, "max": 200});
    let snap = subscribe(&mut wp, &format!("table:{mine}")).await;
    assert_eq!(snap["data"]["buy_in"], Value::Null, "seated: no range");
    let snap = subscribe(&mut wp, &format!("table:{other}")).await;
    assert_eq!(snap["data"]["buy_in"], normal);
    let snap = subscribe(&mut wspec, &format!("table:{mine}")).await;
    assert_eq!(snap["data"]["buy_in"], normal);
    let snap = subscribe(&mut wanon, &format!("table:{mine}")).await;
    assert_eq!(snap["data"]["buy_in"], Value::Null);

    // Leaving cashes out 150: every table of the game now shows the raised
    // minimum to p, while others still see the normal range.
    let (s, left) = app
        .post_empty(&format!("/v1/tables/{mine}/leave"), &p.token)
        .await;
    assert_eq!(s, axum::http::StatusCode::OK, "{left}");
    let raised = json!({"min": 150, "max": 200});
    assert_eq!(left["buy_in"], raised);
    let mut seen = std::collections::BTreeMap::new();
    for _ in 0..2 {
        let frame = next(&mut wp).await;
        assert_eq!(frame["type"], "update", "{frame}");
        seen.insert(
            frame["topic"].as_str().expect("topic").to_owned(),
            frame["data"]["buy_in"].clone(),
        );
    }
    assert_eq!(seen[&format!("table:{mine}")], raised);
    assert_eq!(seen[&format!("table:{other}")], raised);
    // The spectator's rendering of the table changed (a seat was freed) but
    // keeps the normal range.
    let frame = next(&mut wspec).await;
    assert_eq!(frame["data"]["buy_in"], normal);
    live.shutdown().await;
}

#[tokio::test]
async fn updates_are_coalesced_to_the_latest_state() {
    let live = live().await;
    let app = &live.app;
    let mut owners = Vec::new();
    for i in 0..7 {
        owners.push(app.signup(&format!("o{i}")).await);
    }
    let mut ws = live.open(None).await;
    subscribe(&mut ws, "lobby").await;

    // 21 table creations in one go. The test runtime never yields while the
    // loop runs, so the connection cannot interleave: it must find the topic
    // dirty once and render the final state, not replay 21 changes.
    let now = app.clock.now();
    for owner in &owners {
        for n in 0..3 {
            live.app
                .state
                .games()
                .create_table(
                    owner.id,
                    &CreateTable {
                        name: format!("t{n}"),
                        asset: "play".into(),
                        seats: 6,
                        small_blind: 1,
                        big_blind: 2,
                        min_buy_in: 40,
                        max_buy_in: 200,
                    },
                    now,
                )
                .expect("table");
        }
    }
    let update = next(&mut ws).await;
    assert_eq!(update["type"], "update");
    let tables = rest(app, "/v1/tables?limit=200", None).await;
    assert_eq!(
        tables.as_array().expect("tables").len(),
        22,
        "21 new ones and the lobby table"
    );
    assert_eq!(
        update["data"]["tables"], tables,
        "the final state, in a single update"
    );
    quiet(&mut ws).await;

    // A slow client never delays others: an idle, never-reading subscriber
    // does not hold up a second one.
    let mut idle = live.open(None).await;
    subscribe(&mut idle, "lobby").await;
    let mut fast = live.open(None).await;
    subscribe(&mut fast, "lobby").await;
    for i in 0..5 {
        let owner = app.signup(&format!("n{i}")).await;
        let (s, _) = app
            .post(
                "/v1/tables",
                &owner.token,
                json!({"name": "x", "asset": "play", "seats": 2,
                "small_blind": 1, "big_blind": 2, "min_buy_in": 4, "max_buy_in": 40}),
            )
            .await;
        assert_eq!(s, axum::http::StatusCode::CREATED);
        let seen = next(&mut fast).await;
        assert_eq!(seen["type"], "update");
    }
    live.shutdown().await;
}

#[tokio::test]
async fn tickets_are_single_use_expire_and_need_authentication() {
    let live = live().await;
    let app = &live.app;
    let p = app.signup("p").await;

    let (s, v) = app.call("POST", "/v1/ws/ticket", None, None).await;
    assert_error(s, &v, axum::http::StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, t) = app.post_empty("/v1/ws/ticket", &p.token).await;
    assert_eq!(s, axum::http::StatusCode::OK, "{t}");
    assert_eq!(t["ttl_secs"], 30);
    assert_eq!(t["expires_at"], app.clock.now() + 30_000);
    let ticket = t["ticket"].as_str().expect("ticket").to_owned();
    assert!(!ticket.contains("nlh_"), "a ticket is not the token");

    // Redeemed once: it authenticates as its owner.
    let mut ws = live
        .connect(None, &format!("?ticket={ticket}"))
        .await
        .expect("ticket works");
    let snapshot = subscribe(&mut ws, "account").await;
    assert_eq!(snapshot["data"]["me"]["id"], p.id.to_string());
    assert_eq!(
        snapshot["data"]["me"],
        rest(app, "/v1/me", Some(&p.token)).await
    );
    // The second use, and made-up tickets, are refused.
    let err = live
        .connect(None, &format!("?ticket={ticket}"))
        .await
        .expect_err("single use");
    assert_eq!(upgrade_status(err), 401);
    let err = live
        .connect(None, "?ticket=bogus")
        .await
        .expect_err("unknown");
    assert_eq!(upgrade_status(err), 401);

    // Expiry: the manual clock moves past `ticket_ttl_secs`.
    let (_, t) = app.post_empty("/v1/ws/ticket", &p.token).await;
    let late = t["ticket"].as_str().expect("ticket").to_owned();
    app.clock.advance(30_001);
    let err = live
        .connect(None, &format!("?ticket={late}"))
        .await
        .expect_err("expired");
    assert_eq!(upgrade_status(err), 401);
    // An expired ticket is gone for good, and a fresh one works.
    let (_, t) = app.post_empty("/v1/ws/ticket", &p.token).await;
    let fresh = t["ticket"].as_str().expect("ticket").to_owned();
    live.connect(None, &format!("?ticket={fresh}"))
        .await
        .expect("fresh ticket");

    // A bearer header wins and leaves the ticket unspent.
    let (_, t) = app.post_empty("/v1/ws/ticket", &p.token).await;
    let spare = t["ticket"].as_str().expect("ticket").to_owned();
    live.connect(Some(&p.token), &format!("?ticket={spare}"))
        .await
        .expect("header");
    live.connect(None, &format!("?ticket={spare}"))
        .await
        .expect("still valid");

    // Bad credentials are rejected at the upgrade, not accepted as anonymous.
    let bad = format!("nlh_{}", "A".repeat(43));
    let err = live.connect(Some(&bad), "").await.expect_err("bad token");
    assert_eq!(upgrade_status(err), 401);
    let err = live
        .connect(None, "?ticket=")
        .await
        .expect_err("empty ticket");
    assert_eq!(upgrade_status(err), 401);
    live.shutdown().await;
}

#[tokio::test]
async fn the_account_topic_pushes_balance_changes() {
    let live = live().await;
    let app = &live.app;
    app.tick(0);
    let p = app.signup("p").await;
    let mut ws = live.open(Some(&p.token)).await;
    let snapshot = subscribe(&mut ws, "account").await;
    assert_eq!(snapshot["data"]["me"]["balances"]["play"], 10_000);
    assert_eq!(snapshot["data"]["deposits"], json!([]));
    assert_eq!(snapshot["data"]["withdrawals"], json!([]));
    assert_eq!(
        snapshot["data"]["me"],
        rest(app, "/v1/me", Some(&p.token)).await
    );

    let (s, _) = app
        .post(
            "/v1/tables/seat",
            &p.token,
            json!({"preset": "PLAY 1/2", "buy_in": 100}),
        )
        .await;
    assert_eq!(s, axum::http::StatusCode::OK);
    let update = next(&mut ws).await;
    assert_eq!(
        (update["type"].as_str(), update["topic"].as_str()),
        (Some("update"), Some("account"))
    );
    assert_eq!(update["data"]["me"]["balances"]["play"], 9_900);
    assert_eq!(
        update["data"]["me"],
        rest(app, "/v1/me", Some(&p.token)).await
    );
    // Other people's money does not wake this client.
    let q = app.signup("q").await;
    app.post(
        "/v1/tables/seat",
        &q.token,
        json!({"preset": "PLAY 1/2", "buy_in": 100}),
    )
    .await;
    quiet(&mut ws).await;
    live.shutdown().await;
}

#[tokio::test]
async fn tournament_topics_follow_registration_and_play() {
    let live = live().await;
    let app = &live.app;
    let (owner, a, b) = (
        app.signup("o").await,
        app.signup("a").await,
        app.signup("b").await,
    );
    let (_, t) = app
        .post(
            "/v1/tournaments",
            &owner.token,
            json!({"name": "ws", "asset": "play", "entry_fee": 10, "min_entrants": 2,
                   "max_entrants": 2, "starting_stack": 500, "level_secs": 60,
                   "blinds": [[10,20],[20,40]], "payouts_bps": [10000]}),
        )
        .await;
    let id = t["id"].as_str().expect("id").to_owned();
    let topic = format!("tournament:{id}");
    let mut wa = live.open(Some(&a.token)).await;
    let snapshot = subscribe(&mut wa, &topic).await;
    assert_eq!(
        snapshot["data"],
        rest(app, &format!("/v1/tournaments/{id}"), Some(&a.token)).await
    );

    app.post_empty(&format!("/v1/tournaments/{id}/register"), &a.token)
        .await;
    let update = next(&mut wa).await;
    assert_eq!(
        update["data"]["tournament"]["entrants"]
            .as_array()
            .expect("entrants")
            .len(),
        1
    );
    app.post_empty(&format!("/v1/tournaments/{id}/register"), &b.token)
        .await;
    let update = next(&mut wa).await;
    assert_eq!(update["data"]["tournament"]["phase"], "running");
    assert_eq!(
        update["data"],
        rest(app, &format!("/v1/tournaments/{id}"), Some(&a.token)).await
    );

    // A table of the running tournament, with this viewer's cards only.
    app.tick(1_100);
    let table_topic = format!("{topic}:table:0");
    let mut wb = live.open(Some(&b.token)).await;
    let first = subscribe(&mut wb, &table_topic).await;
    assert_eq!(
        first["data"],
        rest(
            app,
            &format!("/v1/tournaments/{id}/tables/0"),
            Some(&b.token)
        )
        .await
    );
    let own: Vec<_> = first["data"]["table"]["hand"]["players"]
        .as_array()
        .expect("players")
        .iter()
        .filter(|p| !p["hole_cards"].is_null())
        .collect();
    assert_eq!(own.len(), 1, "only the viewer's own cards");
    // Play at the table is pushed on the table topic.
    let view = &first["data"];
    let actor = view["table"]["hand"]["actor"].as_u64().expect("actor") as usize;
    let who = view["table"]["seats"][actor]["player"]
        .as_str()
        .expect("player")
        .to_owned();
    let token = if who == a.id.to_string() {
        &a.token
    } else {
        &b.token
    };
    let (s, v) = app
        .post(
            &format!("/v1/tournaments/{id}/tables/0/actions"),
            token,
            json!({"revision": view["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(s, axum::http::StatusCode::OK, "{v}");
    let update = next(&mut wb).await;
    assert_eq!(update["topic"], table_topic);
    assert_eq!(
        update["data"],
        rest(
            app,
            &format!("/v1/tournaments/{id}/tables/0"),
            Some(&b.token)
        )
        .await
    );
    // A table that does not exist is an error, not a subscription.
    send(
        &mut wb,
        json!({"op": "subscribe", "topic": format!("{topic}:table:99")}),
    )
    .await;
    assert_eq!(next(&mut wb).await["code"], "unknown_table");
    live.shutdown().await;
}

#[tokio::test]
async fn closed_games_are_reported_and_dropped() {
    let live = live().await;
    let app = &live.app;
    let a = app.signup("a").await;
    let (_, v) = app
        .post(
            "/v1/tables",
            &a.token,
            json!({"name": "gone", "asset": "play", "seats": 2, "small_blind": 1,
                   "big_blind": 2, "min_buy_in": 4, "max_buy_in": 40}),
        )
        .await;
    let id = v["id"].as_str().expect("id").to_owned();
    let mut ws = live.open(None).await;
    subscribe(&mut ws, &format!("table:{id}")).await;
    let (s, _) = app
        .call("DELETE", &format!("/v1/tables/{id}"), Some(&a.token), None)
        .await;
    assert_eq!(s, axum::http::StatusCode::NO_CONTENT);
    let e = next(&mut ws).await;
    assert_eq!(
        (e["type"].as_str(), e["code"].as_str()),
        (Some("error"), Some("not_found"))
    );
    assert_eq!(e["topic"], format!("table:{id}"));
    // It was dropped from the subscriptions.
    send(
        &mut ws,
        json!({"op": "unsubscribe", "topic": format!("table:{id}")}),
    )
    .await;
    assert_eq!(next(&mut ws).await["code"], "not_subscribed");
    live.shutdown().await;
}

#[tokio::test]
async fn operation_budget_sends_one_error_then_closes() {
    let live = live_with(|cfg| cfg.websocket.max_ops_per_minute = 2).await;
    let mut socket = live.open(None).await;
    for _ in 0..2 {
        send(&mut socket, json!({"op":"ping"})).await;
        assert_eq!(next(&mut socket).await["type"], "pong");
    }
    send(&mut socket, json!({"op":"ping"})).await;
    assert_eq!(next(&mut socket).await["code"], "rate_limited");
    assert_eq!(close_code(&mut socket).await, 1008);
    live.shutdown().await;
}

#[tokio::test]
async fn limits_are_enforced() {
    let live = live_with(|cfg| {
        cfg.websocket.max_subscriptions = 2;
        cfg.websocket.max_connections = 2;
        cfg.websocket.max_message_bytes = 256;
    })
    .await;
    let app = &live.app;
    let a = app.signup("a").await;
    let (_, v) = app
        .post(
            "/v1/tables",
            &a.token,
            json!({"name": "t", "asset": "play", "seats": 2, "small_blind": 1,
                   "big_blind": 2, "min_buy_in": 4, "max_buy_in": 40}),
        )
        .await;
    let table = v["id"].as_str().expect("id").to_owned();

    // Subscriptions per connection.
    let mut ws = live.open(None).await;
    subscribe(&mut ws, "lobby").await;
    subscribe(&mut ws, &format!("table:{table}")).await;
    send(
        &mut ws,
        json!({"op": "subscribe", "topic": format!("tournament:{}", Uuid::new_v4())}),
    )
    .await;
    assert_eq!(next(&mut ws).await["code"], "too_many_subscriptions");
    // Re-subscribing to an existing topic is not a new subscription.
    let again = subscribe(&mut ws, "lobby").await;
    assert_eq!(again["type"], "snapshot");

    // Connections.
    let second = live.open(None).await;
    let err = live.connect(None, "").await.expect_err("full");
    assert_eq!(upgrade_status(err), 503);
    drop(second);
    // Slots free up when a client leaves.
    let mut again = None;
    for _ in 0..50 {
        match live.connect(None, "").await {
            Ok(socket) => {
                again = Some(socket);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    assert!(again.is_some(), "the slot was released");
    drop(again);
    drop(ws);

    // Message size and frame type.
    let mut big = live.connect(None, "").await.expect("connect");
    big.send(Message::text("x".repeat(1_000)))
        .await
        .expect("send");
    assert_eq!(close_code(&mut big).await, u16::from(CloseCode::Size));
    let mut bin = live.connect(None, "").await.expect("connect");
    bin.send(Message::binary(vec![1, 2, 3]))
        .await
        .expect("send");
    assert_eq!(
        close_code(&mut bin).await,
        u16::from(CloseCode::Unsupported)
    );

    // Not an upgrade request, and a disabled feature.
    let (s, v) = app.get("/v1/ws", None).await;
    assert_error(
        s,
        &v,
        axum::http::StatusCode::BAD_REQUEST,
        "upgrade_required",
    );
    live.shutdown().await;

    let off = App::new(
        &format!("{}\n[websocket]\nenabled = false\n", play_config("")),
        &secrets(false),
    );
    let (s, v) = off.get("/v1/ws", None).await;
    assert_error(s, &v, axum::http::StatusCode::NOT_FOUND, "not_found");
    let p = off.signup("p").await;
    let (s, v) = off.post_empty("/v1/ws/ticket", &p.token).await;
    assert_error(s, &v, axum::http::StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn silent_clients_are_closed_and_responsive_ones_are_kept() {
    let live = live_with(|cfg| {
        cfg.websocket.ping_interval_secs = 1;
        cfg.websocket.max_missed_pongs = 1;
    })
    .await;
    let mut silent = live.open(None).await;
    let mut lively = live.open(None).await;
    send(&mut lively, json!({"op": "ping"})).await;
    assert_eq!(next(&mut lively).await["type"], "pong");

    let silent_side = async {
        // Not reading means the server's pings go unanswered.
        tokio::time::sleep(Duration::from_millis(2_600)).await;
        close_code(&mut silent).await
    };
    let lively_side = async {
        // Reading answers pings automatically; the connection survives several intervals.
        let deadline = tokio::time::Instant::now() + Duration::from_millis(3_300);
        while tokio::time::timeout_at(deadline, lively.next())
            .await
            .is_ok()
        {}
        send(&mut lively, json!({"op": "ping"})).await;
        next(&mut lively).await
    };
    let (code, pong) = tokio::join!(silent_side, lively_side);
    assert_eq!(code, 4000, "ping timeout");
    assert_eq!(pong, json!({"type": "pong"}));
    live.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_connections_gracefully() {
    let live = live().await;
    let mut ws = live.open(None).await;
    subscribe(&mut ws, "lobby").await;
    let closing = async { close_code(&mut ws).await };
    let stop = live.shutdown();
    let (code, ()) = tokio::join!(closing, stop);
    assert_eq!(code, 1001, "going away");
}

/// The next frame must be an `account` update.
async fn next_account(ws: &mut Socket) -> Value {
    let update = next(ws).await;
    assert_eq!(
        (update["type"].as_str(), update["topic"].as_str()),
        (Some("update"), Some("account")),
        "{update}"
    );
    update
}

#[tokio::test]
async fn the_account_topic_pushes_membership_changes_without_a_ledger_move() {
    let live = live().await;
    let app = &live.app;
    app.tick(0);
    let (owner, b) = (app.signup("o").await, app.signup("b").await);
    let (s, t) = app
        .post(
            "/v1/tournaments",
            &owner.token,
            json!({
                "name": "WS Turbo", "asset": "play", "entry_fee": 50, "min_entrants": 2,
                "max_entrants": 4, "starting_stack": 1500, "level_secs": 5,
                "blinds": [[10,20],[20,40]], "payouts_bps": [10000],
            }),
        )
        .await;
    assert_eq!(s, axum::http::StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().expect("id").to_owned();
    let path = |action: &str| format!("/v1/tournaments/{id}/{action}");

    let mut ws = live.open(Some(&b.token)).await;
    let snapshot = subscribe(&mut ws, "account").await;
    assert_eq!(
        snapshot["data"]["me"]["games"],
        json!({"tables": [], "tournaments": []})
    );
    app.post_empty(&path("register"), &b.token).await;
    let update = next_account(&mut ws).await;
    assert_eq!(
        update["data"]["me"]["games"]["tournaments"][0]["phase"],
        "registering"
    );
    assert!(update["data"]["me"]["games"]["tournaments"][0]["table"].is_null());
    quiet(&mut ws).await;

    // The owner registers and starts it: nothing moves on b's ledger.
    app.post_empty(&path("register"), &owner.token).await;
    let (s, v) = app.post_empty(&path("start"), &owner.token).await;
    assert_eq!(s, axum::http::StatusCode::OK, "{v}");
    let mut update = next_account(&mut ws).await;
    let running = |u: &Value| u["data"]["me"]["games"]["tournaments"][0]["phase"] == "running";
    while !running(&update) {
        update = next_account(&mut ws).await;
    }
    assert!(update["data"]["me"]["games"]["tournaments"][0]["table"].is_u64());
    assert_eq!(
        update["data"]["me"],
        rest(app, "/v1/me", Some(&b.token)).await
    );

    // Cash: a seat marked leaving mid-hand is pushed, plays that change
    // nothing about membership are not.
    let (c, d, e) = (
        app.signup("c").await,
        app.signup("d").await,
        app.signup("e").await,
    );
    let mut ws = live.open(Some(&c.token)).await;
    subscribe(&mut ws, "account").await;
    let seat = json!({"preset": "PLAY 1/2", "buy_in": 100});
    let (_, v) = app.post("/v1/tables/seat", &c.token, seat.clone()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    let joined = next_account(&mut ws).await;
    assert_eq!(joined["data"]["me"]["games"]["tables"][0]["leaving"], false);
    for p in [&d, &e] {
        app.post(
            &format!("/v1/tables/{table}/join"),
            &p.token,
            json!({"buy_in": 100}),
        )
        .await;
    }
    quiet(&mut ws).await;
    app.tick(0);
    quiet(&mut ws).await;
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &c.token)
        .await;
    assert_eq!(s, axum::http::StatusCode::OK, "{v}");
    let update = next_account(&mut ws).await;
    assert_eq!(update["data"]["me"]["games"]["tables"][0]["leaving"], true);
    assert_eq!(
        update["data"]["me"],
        rest(app, "/v1/me", Some(&c.token)).await
    );
    live.shutdown().await;
}

/// Resident set size of this process in KiB (`ps`), 0 when unavailable.
fn rss_kib() -> u64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Fan-out benchmark: `NLH_BENCH_CLIENTS` (default 400) anonymous sockets
/// watch the lobby and one busy table; every move at the table is delivered
/// to all of them. Prints memory per connection and the time for a burst of
/// moves to reach everybody. Run with
/// `cargo test --release --test api fanout_benchmark -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "benchmark; run explicitly"]
async fn fanout_benchmark() {
    let clients: usize = std::env::var("NLH_BENCH_CLIENTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(400);
    // All watchers originate from the same loopback address in this benchmark.
    // Keep the production per-address policy covered by the dedicated tests.
    let live = live_with(|cfg| {
        cfg.websocket.max_connections = 5_000;
        cfg.websocket.max_connections_per_ip = clients;
        cfg.server.max_tcp_connections_per_ip = clients + 1;
    })
    .await;
    let app = &live.app;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = two_player_table(app, &a, &b).await;
    app.tick(0);
    let topic = format!("table:{table}");
    let path = format!("/v1/tables/{table}");

    let before = rss_kib();
    let mut sockets = Vec::with_capacity(clients);
    for _ in 0..clients {
        let mut ws = live.open(None).await;
        for t in ["lobby", topic.as_str()] {
            send(&mut ws, json!({"op": "subscribe", "topic": t})).await;
            for _ in 0..2 {
                ws.next().await.expect("frame").expect("ok");
            }
        }
        sockets.push(ws);
    }
    let after = rss_kib();
    println!(
        "connections={clients} rss_per_connection={} KiB (server and client side of one process)",
        after.saturating_sub(before) / clients as u64
    );

    // Play a hand, measuring actual table deliveries, not unrelated lobby
    // frames or a sequential timeout per watcher.
    let moves = 20;
    let mut delivered = 0;
    let started = std::time::Instant::now();
    for _ in 0..moves {
        let (_, now) = app.get(&path, None).await;
        let actor = now["table"]["hand"]["actor"].as_u64();
        let Some(actor) = actor else { break };
        let seat_a = {
            let (_, v) = app.get(&path, Some(&a.token)).await;
            v["table"]["you"].as_u64().expect("seat")
        };
        let mover = if actor == seat_a { &a } else { &b };
        let action = if now["table"]["hand"]["legal"]["can_check"] == true {
            "check"
        } else {
            "call"
        };
        let (s, result) = app
            .post(
                &format!("{path}/actions"),
                &mover.token,
                json!({"revision": now["revision"], "action": {"type": action}}),
            )
            .await;
        assert_eq!(s, axum::http::StatusCode::OK, "{result}");
        for ws in &mut sockets {
            loop {
                let frame = next(ws).await;
                if frame["topic"] == "lobby" {
                    continue;
                }
                assert_eq!(frame["topic"], topic);
                assert_eq!(frame["type"], "update");
                assert_eq!(frame["revision"], result["revision"]);
                break;
            }
        }
        delivered += 1;
    }
    assert!(delivered > 0);
    println!(
        "delivered {delivered} moves to {clients} watchers in {:?}",
        started.elapsed()
    );
    let stats = app.state.websocket_stats();
    println!(
        "renderings built: {}, shared between connections: {}",
        stats.renders, stats.shared
    );
    drop(sockets);
    live.shutdown().await;
}

#[tokio::test]
async fn lobby_updates_are_spaced_and_the_held_back_one_is_the_latest() {
    let live = live_with(|cfg| cfg.websocket.lobby_min_interval_ms = 600).await;
    let app = &live.app;
    let owner = app.signup("o").await;
    let mut ws = live.open(None).await;
    subscribe(&mut ws, "lobby").await;
    let create = |name: &'static str| {
        let games = live.app.state.games();
        let now = live.app.clock.now();
        games
            .create_table(
                owner.id,
                &CreateTable {
                    name: name.into(),
                    asset: "play".into(),
                    seats: 6,
                    small_blind: 1,
                    big_blind: 2,
                    min_buy_in: 40,
                    max_buy_in: 200,
                },
                now,
            )
            .expect("table")
    };
    create("one");
    let first = next(&mut ws).await;
    assert_eq!(first["topic"], "lobby");
    // Within the interval the next change is held back ...
    create("two");
    quiet(&mut ws).await;
    // ... and then arrives once, showing everything.
    let held = next(&mut ws).await;
    assert_eq!(held["topic"], "lobby");
    let names: Vec<&str> = held["data"]["tables"]
        .as_array()
        .expect("tables")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"one") && names.contains(&"two"),
        "{names:?}"
    );
}

#[tokio::test]
async fn one_address_cannot_use_every_websocket_connection() {
    let live = live_with(|cfg| cfg.websocket.max_connections_per_ip = 2).await;
    let first = live.open(None).await;
    let _second = live.open(None).await;
    let err = live.connect(None, "").await.expect_err("over the cap");
    assert_eq!(upgrade_status(err), 429);
    drop(first);
    let mut again = None;
    for _ in 0..50 {
        match live.connect(None, "").await {
            Ok(socket) => {
                again = Some(socket);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    assert!(again.is_some(), "the place was released");
}
