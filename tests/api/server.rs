//! The assembled server on a real socket: routing, per-peer limits through
//! `ConnectInfo`, the driver, the healthcheck probe and graceful shutdown.

use std::time::Duration;

use nlh::{Clock, api::AppState, app, config::Config, healthcheck, store::Store};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::common::*;

async fn http(addr: std::net::SocketAddr, request: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read");
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .expect("status");
    let body = text.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned();
    (status, body)
}

fn post(path: &str, body: &str, proof: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nAltcha: {proof}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A solved challenge fetched over the socket.
async fn proof(addr: std::net::SocketAddr) -> String {
    let request = "GET /v1/altcha HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
    let (status, body) = http(addr, request).await;
    assert_eq!(status, 200, "{body}");
    solve_altcha(&serde_json::from_str(&body).expect("challenge json"))
}

#[tokio::test]
async fn serves_limits_peers_drives_games_and_shuts_down_cleanly() {
    let mut cfg = Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.server.signups_per_minute = 2;
    cfg.games.tick_ms = 20;
    let store = Store::open(&cfg.database).expect("store");
    let state = AppState::new(cfg, &secrets(false), store, Clock::system()).expect("state");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(app::serve_on(
        state.clone(),
        listener,
        Vec::new(),
        async move {
            let _ = stopped.await;
        },
    ));

    // The std-only probe used by the container HEALTHCHECK.
    let url = format!("http://{addr}/healthz");
    tokio::task::spawn_blocking(move || healthcheck::probe(&url))
        .await
        .expect("join")
        .expect("healthy");

    // The background driver opens the lobby table by itself.
    let mut opened = false;
    for _ in 0..100 {
        if state.games().counts().0 == 1 {
            opened = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(opened, "the driver maintains the lobby");

    let (status, body) = http(
        addr,
        &post("/v1/accounts", r#"{"name":"alice"}"#, &proof(addr).await),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    assert!(body.contains("\"token\":\"nlh_"));
    let (status, _) = http(
        addr,
        &post("/v1/accounts", r#"{"name":"bob"}"#, &proof(addr).await),
    )
    .await;
    assert_eq!(status, 201);
    // The third sign-up from the same peer is over budget: ConnectInfo reaches the guard.
    let (status, body) = http(
        addr,
        &post("/v1/accounts", r#"{"name":"carol"}"#, &proof(addr).await),
    )
    .await;
    assert_eq!(status, 429, "{body}");
    assert!(body.contains("rate_limited"));

    stop.send(()).expect("signal");
    let result = tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("shutdown in time")
        .expect("join");
    result.expect("clean exit");
    assert!(
        TcpStream::connect(addr).await.is_err(),
        "the listener is closed"
    );
}
