//! Shared test harness.

#![allow(dead_code)]

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, Method, Request, StatusCode, header},
    routing::{post, put},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use nlh::{
    Clock,
    api::{self, AppState},
    config::{Config, Secret, Secrets},
    games::TickReport,
    payroof::WebhookKey,
    store::Store,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

/// Deterministic test clock origin (Unix ms).
pub const START: u64 = 1_700_000_000_000;
pub const ADMIN_TOKEN: &str = "admin-secret-token";
pub const PAYROOF_TOKEN: &str = "payroof-api-token";
pub const HOT_KEY: &str = "0x4c0883a69102937d6231471b5dbb6204fe5129617082792ae468d01a3f362318";

pub fn webhook_secret() -> String {
    format!("whsec_{}", URL_SAFE_NO_PAD.encode([7u8; 32]))
}

/// Play-chip configuration with a short pace so tests can step the clock.
pub fn play_config(extra: &str) -> String {
    format!(
        r#"
[server]
bind = "127.0.0.1:0"
trusted_proxies = ["127.0.0.1"]
[database]
path = ":memory:"
[altcha]
max_number = 1000
[games]
hand_delay_ms = 1000
showdown_delay_ms = 1000
showdown_pot_delay_ms = 0
turn_timeout_secs = 10
max_missed_turns = 2
idle_table_secs = 60
finished_retention_secs = 100
max_games_per_account = 3
[[assets]]
id = "play"
kind = "play"
symbol = "PLAY"
starting_balance = 10000
[[lobby.cash]]
name = "PLAY 1/2"
asset = "play"
seats = 6
small_blind = 1
big_blind = 2
min_buy_in = 40
max_buy_in = 200
min_open = 1
{extra}
"#
    )
}

/// `[withdrawals]` with every safeguard off: money tests that are not about
/// them can withdraw at once.
pub const NO_SAFEGUARDS: &str =
    "[withdrawals]\nplaythrough_bps = 0\ndelay_secs = 0\nnew_address_delay_secs = 0\n";

/// Configuration with an on-chain asset wired to the mock servers and no
/// withdrawal safeguards.
pub fn money_config(payroof_origin: &str, rpc_url: &str) -> String {
    money_config_with(payroof_origin, rpc_url, NO_SAFEGUARDS)
}

/// [`money_config`] with the given `[withdrawals]` section.
pub fn money_config_with(payroof_origin: &str, rpc_url: &str, withdrawals: &str) -> String {
    format!(
        r#"
[server]
bind = "127.0.0.1:0"
[database]
path = ":memory:"
[altcha]
max_number = 1000
[games]
hand_delay_ms = 1000
showdown_delay_ms = 1000
showdown_pot_delay_ms = 0
turn_timeout_secs = 10
idle_table_secs = 60
{withdrawals}
[[chains]]
id = 31337
name = "Anvil"
rpc_url = "{rpc_url}"
explorer_url = "https://explorer.example"
confirmations = 1
rpc_timeout_secs = 2
[payroof]
origin = "{payroof_origin}"
project = "my-poker"
timeout_secs = 5
webhook_tolerance_secs = 300
[[assets]]
id = "play"
kind = "play"
symbol = "PLAY"
starting_balance = 1000
[[assets]]
id = "eth"
kind = "native"
chain = 31337
symbol = "ETH"
decimals = 18
unit = "1000000000000"
min_withdrawal = 10
max_withdrawal = 1000000
withdrawal_fee = 1
[[lobby.cash]]
name = "ETH 1/2"
asset = "eth"
seats = 6
small_blind = 1
big_blind = 2
min_buy_in = 40
max_buy_in = 200
min_open = 1
"#
    )
}

pub fn secrets(onchain: bool) -> Secrets {
    Secrets {
        admin_token: Some(Secret::new(ADMIN_TOKEN)),
        payroof_token: onchain.then(|| Secret::new(PAYROOF_TOKEN)),
        payroof_webhook_secret: onchain.then(|| Secret::new(webhook_secret())),
        payout_private_key: onchain.then(|| Secret::new(HOT_KEY)),
        altcha_hmac_key: None,
    }
}

/// A signed-up player.
#[derive(Debug, Clone)]
pub struct Player {
    pub id: Uuid,
    pub name: String,
    pub token: String,
}

/// The application under test.
pub struct App {
    pub router: Router,
    pub state: AppState,
    pub clock: Clock,
}

impl App {
    pub fn new(toml: &str, secrets: &Secrets) -> App {
        let cfg = Config::from_toml_str(toml).expect("config parses");
        let store = Store::open(&cfg.database).expect("store");
        App::with_store(cfg, secrets, store, Clock::manual(START))
    }

    pub fn with_store(cfg: Config, secrets: &Secrets, store: Store, clock: Clock) -> App {
        let state = AppState::new(cfg, secrets, store, clock.clone()).expect("state");
        App {
            router: api::router(state.clone()),
            state,
            clock,
        }
    }

    pub fn play(extra: &str) -> App {
        App::new(&play_config(extra), &secrets(false))
    }

    pub async fn send(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Value) {
        let resp = self.router.clone().oneshot(req).await.expect("response");
        let (parts, body) = resp.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.expect("body");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        (parts.status, parts.headers, value)
    }

    /// A solved challenge from `GET /v1/altcha`, as the value of the `Altcha`
    /// header; `None` when the app has the proof of work switched off.
    pub async fn proof(&self) -> Option<String> {
        let (status, challenge) = self.call_unproven("GET", "/v1/altcha", None, None).await;
        match status {
            StatusCode::OK => Some(solve_altcha(&challenge)),
            StatusCode::NOT_FOUND => None,
            other => panic!("unexpected {other} from /v1/altcha: {challenge}"),
        }
    }

    /// Sends a JSON request; returns status and parsed body. Requests to the
    /// endpoints guarded by the proof of work carry a freshly solved
    /// `Altcha` header (see [`App::call_unproven`] to leave it out).
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let proof = if needs_proof(method, path) {
            self.proof().await
        } else {
            None
        };
        self.call_with_proof(method, path, token, body, proof.as_deref())
            .await
    }

    /// [`App::call`] without any proof of work.
    pub async fn call_unproven(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        self.call_with_proof(method, path, token, body, None).await
    }

    /// [`App::call`] with exactly this `Altcha` header (or none).
    pub async fn call_with_proof(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
        proof: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(Method::from_bytes(method.as_bytes()).expect("method"))
            .uri(path);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        if let Some(proof) = proof {
            req = req.header("altcha", proof);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .expect("request");
        let (s, _, v) = self.send(req).await;
        (s, v)
    }

    /// Like `post`/`post_empty`, as if the request came from client address
    /// `ip`: it arrives from the trusted proxy 127.0.0.1 with that
    /// `X-Forwarded-For` (use `play_config`, which trusts the proxy).
    pub async fn post_from(
        &self,
        ip: &str,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header("x-forwarded-for", ip)
            .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
        if needs_proof("POST", path)
            && let Some(proof) = self.proof().await
        {
            req = req.header("altcha", proof);
        }
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let (s, _, v) = self.send(req.body(body).expect("request")).await;
        (s, v)
    }

    pub async fn get(&self, path: &str, token: Option<&str>) -> (StatusCode, Value) {
        self.call("GET", path, token, None).await
    }

    pub async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.call("POST", path, Some(token), Some(body)).await
    }

    /// Like `post` with no body.
    pub async fn post_empty(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.call("POST", path, Some(token), None).await
    }

    pub async fn signup(&self, name: &str) -> Player {
        let (status, body) = self
            .call("POST", "/v1/accounts", None, Some(json!({"name": name})))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Player {
            id: body["id"].as_str().expect("id").parse().expect("uuid"),
            name: name.to_owned(),
            token: body["token"].as_str().expect("token").to_owned(),
        }
    }

    pub async fn balance(&self, p: &Player, asset: &str) -> u64 {
        let (s, me) = self.get("/v1/me", Some(&p.token)).await;
        assert_eq!(s, StatusCode::OK, "{me}");
        me["balances"][asset].as_u64().expect("balance")
    }

    /// House revenue of `kind` (`rake`, `tournament_fee`, `withdrawal_fee` or
    /// `total`) for `asset`, as reported by the admin API.
    pub async fn revenue(&self, asset: &str, kind: &str) -> u128 {
        let (s, v) = self
            .get(
                &format!("/v1/admin/revenue?asset={asset}"),
                Some(ADMIN_TOKEN),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["assets"][0][kind]
            .as_str()
            .unwrap_or_else(|| panic!("revenue {kind} must be a decimal string: {v}"))
            .parse()
            .expect("decimal")
    }

    /// Advances the manual clock and runs one driver tick.
    pub fn tick(&self, advance_ms: u64) -> TickReport {
        self.clock.advance(advance_ms);
        let report = self.state.games().tick(self.clock.now());
        self.state
            .games()
            .verify_seat_index()
            .expect("the seat index follows every change");
        report
    }

    /// Asserts the global accounting invariant and that the persisted escrow
    /// of every game matches what the games hold (a full restore does both).
    pub fn assert_books(&self) {
        let ids: Vec<String> = self
            .state
            .config()
            .assets
            .iter()
            .map(|a| a.id.clone())
            .collect();
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        self.state
            .store()
            .with_read(|tx| tx.check_treasury(&refs))
            .expect("treasury invariant");
        self.state
            .games()
            .verify_seat_index()
            .expect("the seat index matches the games");
        nlh::games::Games::load(
            self.state.store().clone(),
            Arc::new(self.state.config().clone()),
            self.clock.now(),
        )
        .expect("snapshots restore and escrow matches the games");
    }
}

/// The endpoints guarded by the Altcha proof of work.
pub fn needs_proof(method: &str, path: &str) -> bool {
    method == "POST" && matches!(path, "/v1/accounts" | "/v1/tables" | "/v1/tournaments")
}

/// Solves an Altcha v1 challenge the way a client does, independently of the
/// server's own code: find `number` with `sha256(salt + number) == challenge`
/// and build the header value (base64 of the JSON payload).
pub fn solve_altcha(challenge: &Value) -> String {
    let text = |k: &str| {
        challenge[k]
            .as_str()
            .unwrap_or_else(|| panic!("{k}: {challenge}"))
    };
    let (salt, wanted) = (text("salt"), text("challenge"));
    let max = challenge["maxnumber"].as_u64().expect("maxnumber");
    let number = (0..=max)
        .find(|n| hex::encode(Sha256::digest(format!("{salt}{n}"))) == wanted)
        .expect("the challenge has a solution");
    let payload = json!({
        "algorithm": text("algorithm"),
        "challenge": wanted,
        "number": number,
        "salt": salt,
        "signature": text("signature"),
    });
    STANDARD.encode(payload.to_string())
}

/// Asserts a uniform error body and returns its code.
pub fn assert_error(status: StatusCode, body: &Value, want: StatusCode, code: &str) {
    assert_eq!(status, want, "unexpected status, body: {body}");
    assert_eq!(body["error"], code, "unexpected code, body: {body}");
    assert!(
        body["message"].as_str().is_some_and(|m| !m.is_empty()),
        "message missing: {body}"
    );
}

/// Tiny deterministic generator.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 11) % n as u64) as usize
    }
}

/// A random legal action for a `legal` object from a table view.
pub fn random_action(rng: &mut Rng, legal: &Value) -> Value {
    let can = |k: &str| legal[k].as_bool().unwrap_or(false);
    let min = legal["min_raise_to"].as_u64();
    let max = legal["max_raise_to"].as_u64();
    let all_in = legal["all_in_to"].as_u64();
    match (rng.below(10), min, max) {
        (0, _, _) if can("can_fold") => json!({"type": "fold"}),
        (1, _, _) if all_in.is_some() => json!({"type": "all_in"}),
        (2, Some(to), _) | (3, _, Some(to)) => json!({"type": "raise", "to": to}),
        _ if can("can_check") => json!({"type": "check"}),
        _ => json!({"type": "call"}),
    }
}

// ---- mock servers -----------------------------------------------------------

/// Deterministic address handed out by the Payroof mock for a reference.
pub fn mock_address(reference: &str) -> String {
    mock_address_at(reference, 0)
}

/// The mock's address of `reference` at an address index.
pub fn mock_address_at(reference: &str, index: u32) -> String {
    let digest = Sha256::digest(format!("{reference}/{index}"));
    format!("0x{}", hex::encode(&digest[..20]))
}

/// Until when the mock watches an address that was never paid.
pub const MOCK_WATCH_UNTIL: &str = "2100-01-01T00:00:00Z";
/// [`MOCK_WATCH_UNTIL`] in Unix ms.
pub const MOCK_WATCH_UNTIL_MS: u64 = 4_102_444_800_000;

/// A mock Payroof whose addresses can change like the real ones.
pub struct PayroofMock {
    pub url: String,
    pub calls: Arc<AtomicUsize>,
    /// The address index it answers with; raise it to forget the former addresses.
    pub index: Arc<AtomicU32>,
    /// Whether the addresses were paid and are kept for good.
    pub paid: Arc<AtomicBool>,
}

pub struct Mock {
    pub url: String,
    pub calls: Arc<AtomicUsize>,
}

async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

/// Payroof mock: `PUT /v1/projects/{project}/references/{reference}`.
pub async fn payroof_mock(delay: Duration) -> PayroofMock {
    let calls = Arc::new(AtomicUsize::new(0));
    let index = Arc::new(AtomicU32::new(0));
    let paid = Arc::new(AtomicBool::new(false));
    let allocate = {
        let (calls, index, paid) = (calls.clone(), index.clone(), paid.clone());
        move |Path((project, reference)): Path<(String, String)>, headers: HeaderMap| async move {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(delay).await;
            let ok = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                == Some(&format!("Bearer {PAYROOF_TOKEN}"));
            if !ok {
                return (
                    StatusCode::UNAUTHORIZED,
                    axum::Json(json!({"error": "unauthorized"})),
                );
            }
            let index = index.load(Ordering::SeqCst);
            let watch_until = (!paid.load(Ordering::SeqCst)).then_some(MOCK_WATCH_UNTIL);
            (
                StatusCode::OK,
                axum::Json(json!({
                    "project": project,
                    "reference": reference,
                    "index": index,
                    "watch_until": watch_until,
                    "destinations": [{
                        "chain": "eip155:31337",
                        "address": mock_address_at(&reference, index),
                    }],
                })),
            )
        }
    };
    let router = Router::new().route(
        "/v1/projects/{project}/references/{reference}",
        put(allocate),
    );
    PayroofMock {
        url: spawn(router).await,
        calls,
        index,
        paid,
    }
}

/// JSON-RPC mock: chain id 31337 and a fixed 5 ETH balance.
pub async fn rpc_mock() -> Mock {
    let calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new()
        .route(
            "/",
            post(
                |State(calls): State<Arc<AtomicUsize>>, axum::Json(req): axum::Json<Value>| async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let result = match req["method"].as_str().unwrap_or("") {
                        "eth_chainId" => json!("0x7a69"),
                        "eth_getBalance" => json!("0x4563918244f40000"),
                        "eth_getTransactionCount" => json!("0x0"),
                        "eth_call" => json!(format!("0x{:064x}", 12_345u64)),
                        "eth_blockNumber" => json!("0x10"),
                        _ => {
                            return axum::Json(json!({
                                "jsonrpc": "2.0", "id": req["id"],
                                "error": {"code": -32601, "message": "method not found"}
                            }));
                        }
                    };
                    axum::Json(json!({"jsonrpc": "2.0", "id": req["id"], "result": result}))
                },
            ),
        )
        .with_state(calls.clone());
    Mock {
        url: spawn(router).await,
        calls,
    }
}

/// The app wired to mock servers.
pub struct MoneyApp {
    pub app: App,
    pub payroof: PayroofMock,
    pub rpc: Mock,
}

pub async fn money_app() -> MoneyApp {
    money_app_with(NO_SAFEGUARDS).await
}

/// A [`money_app`] with the given `[withdrawals]` section.
pub async fn money_app_with(withdrawals: &str) -> MoneyApp {
    let payroof = payroof_mock(Duration::from_millis(30)).await;
    let rpc = rpc_mock().await;
    let cfg = money_config_with(&payroof.url, &rpc.url, withdrawals);
    let app = App::new(&cfg, &secrets(true));
    MoneyApp { app, payroof, rpc }
}

/// A signed webhook request for `body`.
pub fn webhook_request(body: &str, timestamp_secs: u64, id: &str, sign: bool) -> Request<Body> {
    let key = WebhookKey::parse(&Secret::new(webhook_secret())).expect("key");
    let ts = timestamp_secs.to_string();
    let sig = if sign {
        key.sign(&ts, body.as_bytes())
    } else {
        "0".repeat(64)
    };
    Request::builder()
        .method("POST")
        .uri("/v1/payroof/webhook")
        .header("payroof-id", id)
        .header("payroof-timestamp", ts)
        .header("payroof-signature", format!("v1={sig}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .expect("request")
}

/// A confirmed-deposit event body.
pub fn deposit_event(
    id: &str,
    transfer: &str,
    reference: &str,
    address: &str,
    amount: &str,
) -> String {
    json!({
        "id": id, "event": "confirmed", "transfer": transfer, "project": "my-poker",
        "reference": reference, "chain": "eip155:31337", "asset": "eip155:31337/slip44:60",
        "address": address, "transaction": format!("0x{}", "ab".repeat(32)), "amount": amount,
        "block": {"height": "12", "hash": format!("0x{}", "cd".repeat(32))},
    })
    .to_string()
}

impl App {
    /// Wall-clock seconds as the webhook verifier sees them.
    pub fn now_secs(&self) -> u64 {
        self.clock.now() / 1000
    }

    /// Requests with a fake TCP peer so the per-peer limits apply.
    pub async fn call_from(
        &self,
        peer: SocketAddr,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, axum::http::HeaderMap, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .extension(ConnectInfo(peer));
        if needs_proof(method, path)
            && let Some(proof) = self.proof().await
        {
            req = req.header("altcha", proof);
        }
        let req = req
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .expect("request");
        self.send(req).await
    }

    /// Credits `amount` (base units) to `p` through a signed webhook.
    pub async fn deposit(&self, p: &Player, transfer: &str, amount: &str) -> StatusCode {
        let (s, addr) = self.get("/v1/deposit-address", Some(&p.token)).await;
        assert_eq!(s, StatusCode::OK, "{addr}");
        let body = deposit_event(
            &format!("evt-{transfer}"),
            transfer,
            addr["reference"].as_str().expect("reference"),
            addr["address"].as_str().expect("address"),
            amount,
        );
        let (status, _, _) = self
            .send(webhook_request(
                &body,
                self.now_secs(),
                &format!("evt-{transfer}"),
                true,
            ))
            .await;
        status
    }
}

/// How [`play_hand`] answers every turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Shove, or call when shoving is not an option.
    AllIn,
    /// Fold at the first chance.
    Fold,
}

/// Deals (one driver tick) and plays the current hand at cash table `table`
/// to its end, answering each turn according to `style`.
pub async fn play_hand(app: &App, table: &str, players: &[&Player], style: Style) -> Value {
    app.tick(0);
    for _ in 0..100 {
        let (s, v) = app.get(&format!("/v1/tables/{table}"), None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        if !v["table"]["hand_live"].as_bool().expect("hand_live") {
            return v;
        }
        let hand = &v["table"]["hand"];
        let seat = hand["actor"].as_u64().expect("a live hand has an actor") as usize;
        let who = v["table"]["seats"][seat]["player"].as_str().expect("actor");
        let player = players
            .iter()
            .find(|p| p.id.to_string() == who)
            .expect("the actor is one of ours");
        let action = match style {
            Style::Fold => json!({"type": "fold"}),
            Style::AllIn if hand["legal"]["all_in_to"].is_u64() => json!({"type": "all_in"}),
            Style::AllIn => json!({"type": "call"}),
        };
        let (s, r) = app
            .post(
                &format!("/v1/tables/{table}/actions"),
                &player.token,
                json!({"revision": v["revision"], "action": action}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{action} failed: {r}");
    }
    panic!("hand did not finish");
}
