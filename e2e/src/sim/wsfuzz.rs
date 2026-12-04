//! WebSocket fuzzing: malformed frames, unknown ops and topics, oversize and binary frames,
//! anonymous access to the account topic, ticket misuse and the subscription limit. The server
//! must answer with the documented error frames / close codes / HTTP errors and keep serving.
use super::{
    Ctx, Player,
    api::{Body, Resp},
    util::{id_at, list, str_at},
    ws::{self, Auth, ConnectError, Stream},
};
use futures_util::{SinkExt, StreamExt};
use rand::{Rng, RngExt};
use reqwest::Method;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const CASES: u32 = 12;

#[derive(Debug)]
enum Got {
    Json(Value),
    Close(Option<u16>),
    Eof,
    Timeout,
}

async fn recv(s: &mut Stream, timeout: Duration) -> Got {
    let end = tokio::time::Instant::now() + timeout;
    loop {
        match tokio::time::timeout_at(end, s.next()).await {
            Err(_) => return Got::Timeout,
            Ok(None) | Ok(Some(Err(_))) => return Got::Eof,
            Ok(Some(Ok(Message::Close(f)))) => return Got::Close(f.map(|f| u16::from(f.code))),
            Ok(Some(Ok(Message::Text(t)))) => {
                match serde_json::from_str::<Value>(t.as_str()) {
                    // Pushed updates of topics subscribed earlier are not what the cases look at.
                    Ok(v) if v["type"] == "update" => {}
                    Ok(v) => return Got::Json(v),
                    Err(_) => return Got::Eof,
                }
            }
            Ok(Some(Ok(_))) => {}
        }
    }
}

async fn send(s: &mut Stream, text: impl Into<String>) -> bool {
    s.send(Message::text(text.into())).await.is_ok()
}

fn fail(ctx: &Ctx, case: &str, msg: impl AsRef<str>) {
    ctx.stats
        .fail("ws_fuzz", format!("{case}: {}", msg.as_ref()));
}

/// Expects an `error` frame with `code`.
fn want_error(ctx: &Ctx, case: &str, got: &Got, code: &str) -> bool {
    match got {
        Got::Json(v) if v["type"] == "error" && v["code"] == code => true,
        other => {
            fail(ctx, case, format!("expected error `{code}`, got {other:?}"));
            false
        }
    }
}

/// The connection must still answer a ping.
async fn alive(ctx: &Ctx, case: &str, s: &mut Stream) {
    if !send(s, r#"{"op":"ping"}"#).await {
        fail(ctx, case, "connection died before the follow-up ping");
        return;
    }
    match recv(s, Duration::from_secs(5)).await {
        Got::Json(v) if v["type"] == "pong" => {}
        other => fail(ctx, case, format!("no pong after the bad input: {other:?}")),
    }
}

async fn open(ctx: &Ctx, case: &str, auth: Auth<'_>) -> Option<Stream> {
    match ws::connect(&ctx.api.base(), auth).await {
        Ok(s) => Some(s),
        Err(e) => {
            if ctx
                .api
                .restarting
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                ctx.stats.count("ws.fuzz.skipped_restart");
            } else {
                fail(ctx, case, format!("connect failed: {e:?}"));
            }
            None
        }
    }
}

/// The upgrade must be refused with `status` and the JSON error `code`.
async fn refused(ctx: &Ctx, case: &str, auth: Auth<'_>, status: u16, code: &str) {
    match ws::connect(&ctx.api.base(), auth).await {
        Err(ConnectError::Refused(s, body)) => {
            let got = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
            if s != status || (!code.is_empty() && got["error"] != code) {
                fail(
                    ctx,
                    case,
                    format!("upgrade refused with {s} {body}, expected {status} {code}"),
                );
            }
            if s >= 500 {
                ctx.stats
                    .fail("http_5xx", format!("GET /v1/ws ({case}) -> {s}"));
            }
        }
        Ok(_) => fail(ctx, case, "the upgrade succeeded"),
        Err(ConnectError::Transport(m)) => {
            if !ctx
                .api
                .restarting
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                fail(ctx, case, format!("transport error {m}"));
            }
        }
    }
}

fn uuid(rng: &mut impl Rng) -> String {
    let mut b = [0u8; 16];
    rng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

pub async fn round(ctx: &Ctx, p: &Player, rng: &mut impl Rng) {
    let case = rng.random_range(0..CASES);
    ctx.stats.count(&format!("ws.fuzz.case{case}"));
    let max_bytes = ctx.args.ws_max_message_bytes;
    match case {
        0 => {
            // Invalid JSON and JSON of the wrong shape: bad_request, connection stays open.
            let Some(mut s) = open(ctx, "invalid_json", Auth::Bearer(&p.token)).await else {
                return;
            };
            let bad = [
                "not json",
                "{",
                "",
                "[]",
                "null",
                "\"x\"",
                "{\"op\":1}",
                "{\"op\":\"subscribe\",\"topic\":5}",
            ];
            let b = bad[rng.random_range(0..bad.len())];
            send(&mut s, b).await;
            let got = recv(&mut s, Duration::from_secs(5)).await;
            want_error(ctx, &format!("invalid_json {b:?}"), &got, "bad_request");
            alive(ctx, "invalid_json", &mut s).await;
        }
        1 => {
            // Unknown ops / missing fields.
            let Some(mut s) = open(ctx, "unknown_op", Auth::Anonymous).await else {
                return;
            };
            let bad = [
                r#"{"op":"explode"}"#,
                r#"{"op":"subscribe"}"#,
                r#"{"topic":"lobby"}"#,
                r#"{"op":"PING"}"#,
                r#"{"op":"unsubscribe"}"#,
                r#"{"op":null}"#,
            ];
            let b = bad[rng.random_range(0..bad.len())];
            send(&mut s, b).await;
            let got = recv(&mut s, Duration::from_secs(5)).await;
            want_error(ctx, &format!("unknown_op {b}"), &got, "bad_request");
            alive(ctx, "unknown_op", &mut s).await;
        }
        2 => {
            // Unparsable topics: invalid_topic, naming the topic; nothing gets subscribed.
            let Some(mut s) = open(ctx, "bad_topic", Auth::Bearer(&p.token)).await else {
                return;
            };
            let long = "t".repeat((max_bytes / 2).max(10));
            let topics = [
                "nonsense".to_string(),
                "table:xyz".to_string(),
                "table:".to_string(),
                format!("tournament:{}:table:abc", uuid(rng)),
                "lobby:1".to_string(),
                "ACCOUNT".to_string(),
                "account:other".to_string(),
                format!("table:{}:extra", uuid(rng)),
                long,
            ];
            let t = &topics[rng.random_range(0..topics.len())];
            send(&mut s, json!({"op": "subscribe", "topic": t}).to_string()).await;
            let got = recv(&mut s, Duration::from_secs(5)).await;
            if want_error(ctx, "bad_topic", &got, "invalid_topic")
                && let Got::Json(v) = &got
                && v.get("topic").is_none()
            {
                fail(ctx, "bad_topic", "the error frame does not name the topic");
            }
            alive(ctx, "bad_topic", &mut s).await;
        }
        3 => {
            // Well-formed topics of games that do not exist; unsubscribing without subscribing.
            let Some(mut s) = open(ctx, "not_found", Auth::Bearer(&p.token)).await else {
                return;
            };
            let id = uuid(rng);
            let topics = [
                format!("table:{id}"),
                format!("tournament:{id}"),
                format!("tournament:{id}:table:{}", rng.random_range(0..4)),
            ];
            let t = &topics[rng.random_range(0..topics.len())];
            send(&mut s, json!({"op": "subscribe", "topic": t}).to_string()).await;
            let got = recv(&mut s, Duration::from_secs(5)).await;
            want_error(ctx, "not_found", &got, "not_found");
            send(&mut s, json!({"op": "unsubscribe", "topic": t}).to_string()).await;
            let got = recv(&mut s, Duration::from_secs(5)).await;
            want_error(ctx, "not_subscribed", &got, "not_subscribed");
            alive(ctx, "not_found", &mut s).await;
        }
        4 => {
            // Frame size: exactly the limit is served, one more byte closes with 1009.
            let Some(mut s) = open(ctx, "oversize", Auth::Anonymous).await else {
                return;
            };
            let ping = r#"{"op":"ping"}"#;
            let padded = format!("{ping}{}", " ".repeat(max_bytes - ping.len()));
            send(&mut s, padded).await;
            match recv(&mut s, Duration::from_secs(5)).await {
                Got::Json(v) if v["type"] == "pong" => {}
                other => fail(
                    ctx,
                    "at_limit",
                    format!("a frame of {max_bytes} bytes: {other:?}"),
                ),
            }
            let size = max_bytes + 1 + rng.random_range(0..50_000);
            send(&mut s, format!("{ping}{}", " ".repeat(size - ping.len()))).await;
            match recv(&mut s, Duration::from_secs(10)).await {
                Got::Close(Some(1009)) => {}
                other => fail(
                    ctx,
                    "oversize",
                    format!("a frame of {size} bytes: {other:?}"),
                ),
            }
        }
        5 => {
            // Binary frames are not supported: close 1003.
            let Some(mut s) = open(ctx, "binary", Auth::Anonymous).await else {
                return;
            };
            let n = rng.random_range(1..64);
            let _ = s.send(Message::binary(vec![7u8; n])).await;
            match recv(&mut s, Duration::from_secs(10)).await {
                Got::Close(Some(1003)) => {}
                other => fail(ctx, "binary", format!("{other:?}")),
            }
        }
        6 => {
            // Anonymous: the account topic is refused, public topics work.
            let Some(mut s) = open(ctx, "anonymous", Auth::Anonymous).await else {
                return;
            };
            send(&mut s, r#"{"op":"subscribe","topic":"account"}"#).await;
            let got = recv(&mut s, Duration::from_secs(5)).await;
            want_error(ctx, "anonymous_account", &got, "unauthorized");
            send(&mut s, r#"{"op":"subscribe","topic":"lobby"}"#).await;
            let ack = recv(&mut s, Duration::from_secs(5)).await;
            let snap = recv(&mut s, Duration::from_secs(5)).await;
            let ok = matches!(&ack, Got::Json(v) if v["type"] == "subscribed")
                && matches!(&snap, Got::Json(v) if v["type"] == "snapshot"
                    && v["data"]["tables"].is_array() && v["data"]["tournaments"].is_array());
            if !ok {
                fail(ctx, "anonymous_lobby", format!("{ack:?} / {snap:?}"));
            }
            alive(ctx, "anonymous", &mut s).await;
        }
        7 => ticket_misuse(ctx, p, rng).await,
        8 => too_many_subscriptions(ctx, p).await,
        9 => {
            // Not an upgrade request, bad query parameters, wrong methods.
            let a = &ctx.api;
            let r = a
                .raw(Method::GET, "/v1/ws", None, Body::None, "fuzz_ws_plain")
                .await;
            expect(ctx, "plain_get", &r, &[(400, "upgrade_required")]);
            let r = a
                .raw(
                    Method::GET,
                    "/v1/ws?bogus=1",
                    None,
                    Body::None,
                    "fuzz_ws_plain",
                )
                .await;
            if !r.client_err() {
                fail(ctx, "unknown_query", r.brief());
            }
            let r = a
                .raw(Method::POST, "/v1/ws", None, Body::None, "fuzz_ws_plain")
                .await;
            if !r.client_err() {
                fail(ctx, "post_ws", r.brief());
            }
            let r = a
                .raw(
                    Method::POST,
                    "/v1/ws/ticket",
                    None,
                    Body::None,
                    "fuzz_ws_ticket",
                )
                .await;
            expect(ctx, "ticket_anonymous", &r, &[(401, "unauthorized")]);
            let r = a
                .raw(
                    Method::POST,
                    "/v1/ws/ticket",
                    Some("nlh_not_a_token"),
                    Body::None,
                    "fuzz_ws_ticket",
                )
                .await;
            expect(ctx, "ticket_bad_token", &r, &[(401, "unauthorized")]);
        }
        10 => {
            // Many pings in a burst: every one is answered, in order.
            let Some(mut s) = open(ctx, "ping_burst", Auth::Bearer(&p.token)).await else {
                return;
            };
            let n = rng.random_range(20..200);
            for _ in 0..n {
                send(&mut s, r#"{"op":"ping"}"#).await;
            }
            let mut pongs = 0;
            while pongs < n {
                match recv(&mut s, Duration::from_secs(10)).await {
                    Got::Json(v) if v["type"] == "pong" => pongs += 1,
                    other => {
                        fail(
                            ctx,
                            "ping_burst",
                            format!("{pongs}/{n} pongs, then {other:?}"),
                        );
                        break;
                    }
                }
            }
        }
        _ => {
            // Abrupt clients: subscribe and vanish, half-written upgrade, immediate drop.
            let Some(mut s) = open(ctx, "vanish", Auth::Bearer(&p.token)).await else {
                return;
            };
            for t in ["lobby", "account"] {
                send(&mut s, json!({"op": "subscribe", "topic": t}).to_string()).await;
            }
            if rng.random_bool(0.5) {
                tokio::time::sleep(Duration::from_millis(rng.random_range(0..300))).await;
            }
            drop(s);
            let base = ctx.api.base();
            if let Some(addr) = base.strip_prefix("http://")
                && let Ok(mut tcp) = tokio::net::TcpStream::connect(addr).await
            {
                use tokio::io::AsyncWriteExt;
                let _ = tcp
                    .write_all(b"GET /v1/ws HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n")
                    .await;
            }
            // The server must still be healthy afterwards.
            if !ctx.api.healthz().await.ok()
                && !ctx
                    .api
                    .restarting
                    .load(std::sync::atomic::Ordering::Relaxed)
            {
                fail(ctx, "vanish", "healthz failed after abrupt clients");
            }
        }
    }
}

fn expect(ctx: &Ctx, case: &str, r: &Resp, allowed: &[(u16, &str)]) {
    ctx.stats.count(&format!("ws.fuzz.http.{case}"));
    if !allowed
        .iter()
        .any(|(s, c)| *s == r.status && *c == r.code())
    {
        fail(
            ctx,
            case,
            format!("got {} (allowed {allowed:?})", r.brief()),
        );
    }
}

/// Garbage / reused / expired tickets and bad bearer tokens: 401 unauthorized, never a connection.
async fn ticket_misuse(ctx: &Ctx, p: &Player, rng: &mut impl Rng) {
    match rng.random_range(0..5) {
        0 => {
            let t = hex::encode((0..16).map(|_| rng.random::<u8>()).collect::<Vec<_>>());
            refused(ctx, "garbage_ticket", Auth::Ticket(&t), 401, "unauthorized").await;
        }
        1 => {
            refused(
                ctx,
                "bad_bearer",
                Auth::Bearer("nlh_definitely_not_a_token"),
                401,
                "unauthorized",
            )
            .await;
        }
        2 => {
            // Single use.
            let r = ctx.api.ws_ticket(&p.token).await;
            let Some(t) = str_at(&r.body, &["ticket"]).filter(|_| r.ok()) else {
                if r.status != 0 {
                    fail(ctx, "reuse_ticket", format!("no ticket: {}", r.brief()));
                }
                return;
            };
            if let Some(mut s) = open(ctx, "reuse_ticket", Auth::Ticket(t)).await {
                send(&mut s, r#"{"op":"subscribe","topic":"account"}"#).await;
                let ack = recv(&mut s, Duration::from_secs(5)).await;
                if !matches!(&ack, Got::Json(v) if v["type"] == "subscribed") {
                    fail(
                        ctx,
                        "ticket_identity",
                        format!("account via ticket: {ack:?}"),
                    );
                }
            }
            refused(ctx, "reuse_ticket", Auth::Ticket(t), 401, "unauthorized").await;
        }
        3 => {
            // Expiry: wait out the ttl the server reports.
            let r = ctx.api.ws_ticket(&p.token).await;
            let (Some(t), Some(ttl)) = (
                str_at(&r.body, &["ticket"]).filter(|_| r.ok()),
                r.body["ttl_secs"].as_u64(),
            ) else {
                if r.status != 0 {
                    fail(ctx, "expired_ticket", format!("no ticket: {}", r.brief()));
                }
                return;
            };
            tokio::time::sleep(Duration::from_secs(ttl + 1)).await;
            refused(ctx, "expired_ticket", Auth::Ticket(t), 401, "unauthorized").await;
        }
        _ => {
            // Tickets are credentials of one account only: a bearer header wins over a ticket.
            let r = ctx.api.ws_ticket(&p.token).await;
            if let Some(t) = str_at(&r.body, &["ticket"]).filter(|_| r.ok()) {
                refused(
                    ctx,
                    "bearer_and_bad_ticket",
                    Auth::Bearer("nlh_wrong"),
                    401,
                    "unauthorized",
                )
                .await;
                // The unused ticket is still good.
                if let Some(mut s) = open(ctx, "unused_ticket", Auth::Ticket(t)).await {
                    alive(ctx, "unused_ticket", &mut s).await;
                }
            }
        }
    }
}

/// Subscribes past `max_subscriptions` with real topics: the extra one gets
/// `too_many_subscriptions`, re-subscribing to a known topic is still fine.
async fn too_many_subscriptions(ctx: &Ctx, p: &Player) {
    let max = ctx.args.ws_max_subscriptions;
    let mut topics = vec!["lobby".to_string(), "account".to_string()];
    for t in list(&ctx.api.tables(&p.token).await.body) {
        if let Some(id) = id_at(&t, &["id"]) {
            topics.push(format!("table:{id}"));
        }
    }
    for t in list(&ctx.api.tournaments(&p.token).await.body) {
        if let Some(id) = id_at(&t, &["id"]) {
            topics.push(format!("tournament:{id}"));
        }
    }
    if topics.len() <= max {
        ctx.stats.count("ws.fuzz.too_many.skipped");
        return;
    }
    let Some(mut s) = open(ctx, "too_many", Auth::Bearer(&p.token)).await else {
        return;
    };
    let mut accepted = 0;
    let mut refused_at = None;
    for (i, t) in topics.iter().enumerate() {
        send(&mut s, json!({"op": "subscribe", "topic": t}).to_string()).await;
        match recv(&mut s, Duration::from_secs(5)).await {
            Got::Json(v) if v["type"] == "subscribed" => {
                // The snapshot follows.
                match recv(&mut s, Duration::from_secs(5)).await {
                    Got::Json(v) if v["type"] == "snapshot" => accepted += 1,
                    other => fail(ctx, "too_many", format!("no snapshot for {t}: {other:?}")),
                }
            }
            Got::Json(v) if v["type"] == "error" && v["code"] == "not_found" => {
                // The game closed meanwhile; it does not count against the limit.
            }
            Got::Json(v) if v["type"] == "error" && v["code"] == "too_many_subscriptions" => {
                refused_at = Some(i);
                break;
            }
            other => {
                fail(ctx, "too_many", format!("subscribing to {t}: {other:?}"));
                break;
            }
        }
        // Pushed updates for earlier topics may interleave; they are not part of this check.
    }
    match refused_at {
        Some(_) if accepted == max => ctx.stats.count("ws.fuzz.too_many.refused"),
        Some(_) => fail(
            ctx,
            "too_many",
            format!("refused after {accepted} subscriptions, limit is {max}"),
        ),
        None => fail(
            ctx,
            "too_many",
            format!("{accepted} subscriptions accepted, limit is {max}"),
        ),
    }
}
