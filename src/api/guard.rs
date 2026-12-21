//! Admission control and response hardening.
//!
//! * Per client IP, in a fixed one-minute window: `server.requests_per_minute`
//!   for everything, `server.signups_per_minute` (and `signups_per_hour`, in an
//!   hourly window) for sign-ups and `POST /register`, which both create
//!   records on demand, `server.expensive_per_minute` for the endpoints that
//!   allocate resources or take a seat (see [`Kind::of`]), and `POST /token` and
//!   `POST /revoke` a tenth of `requests_per_minute`, since MCP clients of many
//!   people may share one address. Public share endpoints have their own
//!   `server.share_per_minute` budget. A client that keeps sending bad
//!   credentials (401) is cut off after `server.auth_failures_per_minute`
//!   failures: its requests that carry credentials are refused before any
//!   database lookup. Refusals are 429 with `retry-after`. The state is
//!   bounded: at most [`MAX_TRACKED_PEERS`] addresses per window; beyond that
//!   plain requests pass untracked and the limited kinds are refused. The
//!   client is the TCP peer, unless the peer is one of
//!   `server.trusted_proxies`: then it is the right-most `X-Forwarded-For`
//!   entry that is not a trusted proxy itself.
//! * At most `server.max_inflight` requests are handled at once (503 beyond).
//!   A request that only sleeps, a turn long poll, hands its slot back with
//!   [`Admission::release`] and is counted against `server.max_turn_waiters`
//!   instead, so any number of waiting agents leaves the slots to everyone
//!   else.
//! * Each request is cut off after `server.request_timeout_secs` (408); the
//!   endpoints that may wait for a turn (`GET /v1/me/turns`, `POST /mcp`) get
//!   the longest wait they allow on top (see [`super::turns`]).
//! * `GET /healthz` bypasses all of it, so liveness stays answerable under load.
//!   Signed `POST /v1/payroof/webhook` deliveries skip the per-address budget
//!   (the in-flight cap and timeout still apply).
//! * Every response carries `x-content-type-options: nosniff` and defaults
//!   to `cache-control: no-store` unless explicitly marked cacheable.
//!
//! * The client address is stored in the request extensions as [`ClientIp`]
//!   for handlers that need it (`fair_play.one_address_per_table`).
//!
//! IPv6 peers are budgeted per /64; IPv4-mapped IPv6 addresses count as IPv4.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, FromRequestParts, Request, State},
    http::{HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::error::ApiError;
use crate::config::{IpNet, ServerConfig};

/// Length of the rate-limit window.
const WINDOW: Duration = Duration::from_secs(60);
/// Peers tracked per window (bounds memory under an address-spraying flood).
const MAX_TRACKED_PEERS: usize = 16_384;
/// Length of the sign-up window that catches slow mass registration.
const HOUR: Duration = Duration::from_secs(3600);

/// The address of the client that sent the request, as used for rate limits
/// (IPv6 per /64, IPv4-mapped IPv6 as IPv4), set by [`admit`]. `None` when the
/// connection's peer address is unknown (a router driven without
/// `into_make_service_with_connect_info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIp(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<ClientIp>()
            .copied()
            .unwrap_or(Self(None)))
    }
}

/// The general admission slot of the current request, for handlers that go to
/// sleep for long and must not hold it meanwhile (see
/// [`super::turns`]). Clones share the one slot.
#[derive(Clone, Debug, Default)]
pub struct Admission(Arc<Mutex<Option<OwnedSemaphorePermit>>>);

impl Admission {
    fn holding(permit: OwnedSemaphorePermit) -> Self {
        Self(Arc::new(Mutex::new(Some(permit))))
    }

    /// Hands the slot back to the pool (idempotent). The request keeps
    /// running, but no longer counts against `server.max_inflight`.
    pub fn release(&self) {
        drop(self.0.lock().unwrap_or_else(PoisonError::into_inner).take());
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Admission {
    type Rejection = std::convert::Infallible;

    /// Requests that did not pass the guard (a router used without it) hold no
    /// slot, so releasing is a no-op.
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<Admission>()
            .cloned()
            .unwrap_or_default())
    }
}

/// Shared admission state.
pub struct Guard {
    inflight: Arc<Semaphore>,
    timeout: Duration,
    limits: Limits,
    proxies: Vec<IpNet>,
    budget: Mutex<Budget>,
    /// Sign-ups per hour.
    hourly: Mutex<Budget>,
}

#[derive(Clone, Copy)]
struct Limits {
    requests: u32,
    signups: u32,
    signups_per_hour: u32,
    expensive: u32,
    share: u32,
    auth_failures: u32,
    /// OAuth token and revocation requests.
    tokens: u32,
}

/// What a request is counted against besides the general budget.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Signup,
    Token,
    /// Creates tables, tournaments, agent keys, tickets, withdrawals, voice
    /// sessions, or takes a seat (join, rebuy, tournament registration).
    Expensive,
    Share,
    /// Signed Payroof deliveries: authenticated by HMAC and sent from a few
    /// provider addresses, so they skip the per-address budget.
    Webhook,
}

impl Kind {
    fn of(method: &Method, path: &str) -> Self {
        match (method, path) {
            (&Method::GET | &Method::HEAD, p) if super::share::is_share_path(p) => Self::Share,
            (&Method::POST, "/v1/accounts" | "/register") => Self::Signup,
            (&Method::POST, "/token" | "/revoke") => Self::Token,
            (
                &Method::POST,
                "/v1/tables" | "/v1/tournaments" | "/v1/me/agent-keys" | "/v1/ws/ticket"
                | "/v1/withdrawals",
            ) => Self::Expensive,
            (&Method::POST, "/v1/payroof/webhook") => Self::Webhook,
            (&Method::POST, p)
                if p.ends_with("/voice")
                    || p == "/v1/tables/seat"
                    || (p.starts_with("/v1/tables/")
                        && (p.ends_with("/join") || p.ends_with("/rebuy")))
                    || (p.starts_with("/v1/tournaments/") && p.ends_with("/register")) =>
            {
                Self::Expensive
            }
            _ => Self::Plain,
        }
    }
}

struct Budget {
    start: Instant,
    window: Duration,
    peers: HashMap<IpAddr, Counts>,
}

#[derive(Default)]
struct Counts {
    requests: u32,
    signups: u32,
    tokens: u32,
    expensive: u32,
    share: u32,
    auth_failures: u32,
}

impl Guard {
    /// Builds the guard from `[server]`.
    pub fn new(cfg: &ServerConfig) -> Arc<Self> {
        Arc::new(Self {
            inflight: Arc::new(Semaphore::new(cfg.max_inflight)),
            timeout: Duration::from_secs(cfg.request_timeout_secs),
            limits: Limits {
                requests: cfg.requests_per_minute,
                signups: cfg.signups_per_minute,
                tokens: (cfg.requests_per_minute / 10).max(1),
                signups_per_hour: cfg.signups_per_hour,
                expensive: cfg.expensive_per_minute,
                share: cfg.share_per_minute,
                auth_failures: cfg.auth_failures_per_minute,
            },
            // Validated with the configuration.
            proxies: cfg
                .trusted_proxies
                .iter()
                .filter_map(|p| p.parse().ok())
                .collect(),
            budget: Mutex::new(Budget::new(WINDOW, Instant::now())),
            hourly: Mutex::new(Budget::new(HOUR, Instant::now())),
        })
    }
}

impl Budget {
    fn new(window: Duration, start: Instant) -> Self {
        Self {
            start,
            window,
            peers: HashMap::new(),
        }
    }

    /// Rolls the window over when it has ended and returns the time left.
    fn roll(&mut self, now: Instant) -> Duration {
        if now.saturating_duration_since(self.start) >= self.window {
            self.start = now;
            self.peers.clear();
        }
        self.window
            .saturating_sub(now.saturating_duration_since(self.start))
    }

    /// Counts one request; `Err` carries the time until the window resets.
    fn admit(
        &mut self,
        limits: Limits,
        ip: IpAddr,
        kind: Kind,
        credentials: bool,
        now: Instant,
    ) -> Result<(), Duration> {
        let remaining = self.roll(now);
        if kind == Kind::Webhook {
            return Ok(());
        }
        let peer = network_ip(ip);
        let full = self.peers.len() >= MAX_TRACKED_PEERS && !self.peers.contains_key(&peer);
        if full {
            // An address-spraying flood fills the table. Refusing everybody
            // would hand the flood a denial of service, so plain requests pass
            // untracked (the in-flight cap still bounds them) while the
            // limited kinds are refused.
            return if kind == Kind::Plain {
                Ok(())
            } else {
                Err(remaining)
            };
        }
        let counts = self.peers.entry(peer).or_default();
        if counts.requests >= limits.requests
            || (credentials && counts.auth_failures >= limits.auth_failures)
            || (kind == Kind::Signup && counts.signups >= limits.signups)
            || (kind == Kind::Token && counts.tokens >= limits.tokens)
            || (kind == Kind::Expensive && counts.expensive >= limits.expensive)
            || (kind == Kind::Share && counts.share >= limits.share)
        {
            return Err(remaining);
        }
        counts.requests += 1;
        match kind {
            Kind::Plain | Kind::Webhook => {}
            Kind::Signup => counts.signups += 1,
            Kind::Token => counts.tokens += 1,
            Kind::Expensive => counts.expensive += 1,
            Kind::Share => counts.share += 1,
        }
        Ok(())
    }

    /// Counts one sign-up in the hourly window.
    fn admit_signup(&mut self, limit: u32, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        let remaining = self.roll(now);
        let peer = network_ip(ip);
        if self.peers.len() >= MAX_TRACKED_PEERS && !self.peers.contains_key(&peer) {
            return Err(remaining);
        }
        let counts = self.peers.entry(peer).or_default();
        if counts.signups >= limit {
            return Err(remaining);
        }
        counts.signups += 1;
        Ok(())
    }

    /// Records a request refused for its credentials.
    fn failed_auth(&mut self, ip: IpAddr, now: Instant) {
        self.roll(now);
        let peer = network_ip(ip);
        if self.peers.len() < MAX_TRACKED_PEERS || self.peers.contains_key(&peer) {
            let counts = self.peers.entry(peer).or_default();
            counts.auth_failures = counts.auth_failures.saturating_add(1);
        }
    }
}

impl Guard {
    /// The client address of a request that arrived from `peer`.
    fn client_ip(&self, peer: IpAddr, headers: &header::HeaderMap) -> IpAddr {
        let trusted = |ip: IpAddr| self.proxies.iter().any(|n| n.contains(ip));
        if !trusted(peer) {
            return peer;
        }
        // Walk the chain from the right (nearest hop first), without collecting it.
        let mut client = peer;
        for entry in headers
            .get_all("x-forwarded-for")
            .iter()
            .rev()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.rsplit(','))
            .map(str::trim)
        {
            match entry.parse::<IpAddr>() {
                Ok(ip) if trusted(ip) => client = ip,
                Ok(ip) => return ip,
                Err(_) => break,
            }
        }
        client
    }
}

pub(crate) fn network_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(
            || IpAddr::V6((u128::from(v6) & (u128::MAX << 64)).into()),
            IpAddr::V4,
        ),
    }
}

fn seconds_up(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() != 0)
}

/// Whether requests to `path` may block waiting for a turn.
fn may_wait(path: &str) -> bool {
    matches!(path, "/v1/me/turns" | "/mcp")
}

/// Middleware enforcing the limits above.
pub async fn admit(State(guard): State<Arc<Guard>>, mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path == "/healthz" && matches!(*request.method(), Method::GET | Method::HEAD) {
        return next.run(request).await;
    }
    let mut client_seen = None;
    if let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<SocketAddr>>() {
        let kind = Kind::of(request.method(), path);
        let client = guard.client_ip(peer.ip(), request.headers());
        let credentials = request.headers().contains_key(header::AUTHORIZATION);
        let now = Instant::now();
        let mut verdict = guard
            .budget
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admit(guard.limits, client, kind, credentials, now);
        if verdict.is_ok() && kind == Kind::Signup {
            verdict = guard
                .hourly
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .admit_signup(guard.limits.signups_per_hour, client, now);
        }
        client_seen = Some((client, credentials));
        request
            .extensions_mut()
            .insert(ClientIp(Some(network_ip(client))));
        if let Err(wait) = verdict {
            return ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many requests from this address, slow down",
            )
            .retry_after(seconds_up(wait))
            .into_response();
        }
    }
    let Ok(permit) = Arc::clone(&guard.inflight).try_acquire_owned() else {
        return ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "overloaded",
            "the server is handling too many requests, retry shortly",
        )
        .retry_after(1)
        .into_response();
    };
    let admission = Admission::holding(permit);
    request.extensions_mut().insert(admission.clone());
    // Kept for the log line: `Uri` is reference counted, so this does not copy.
    let (method, uri) = (request.method().clone(), request.uri().clone());
    let started = Instant::now();
    let budget = if may_wait(uri.path()) {
        guard.timeout + Duration::from_secs(super::turns::MAX_WAIT_SECS)
    } else {
        guard.timeout
    };
    let response = match tokio::time::timeout(budget, next.run(request)).await {
        Ok(response) => response,
        Err(_) => ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "the request took too long",
        )
        .into_response(),
    };
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED
        && let Some((client, true)) = client_seen
    {
        guard
            .budget
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failed_auth(client, Instant::now());
    }
    if status.is_server_error() {
        tracing::warn!(%method, path = uri.path(), status = status.as_u16(), "request failed");
    } else {
        tracing::debug!(%method, path = uri.path(), status = status.as_u16(), elapsed_ms = started.elapsed().as_millis() as u64, "request");
    }
    response
}

/// Adds the hardening headers to every response.
pub async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        middleware,
        routing::{get, post},
    };
    use tower::ServiceExt;

    fn cfg(inflight: usize, timeout_secs: u64, rpm: u32, signups: u32) -> ServerConfig {
        ServerConfig {
            max_inflight: inflight,
            request_timeout_secs: timeout_secs,
            requests_per_minute: rpm,
            signups_per_minute: signups,
            ..ServerConfig::default()
        }
    }

    fn peer(port: u16) -> ConnectInfo<SocketAddr> {
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], port)))
    }

    #[tokio::test]
    async fn stalled_handlers_time_out_and_release_the_permit() {
        let mut guard = Guard::new(&cfg(1, 1, 100, 100));
        Arc::get_mut(&mut guard).expect("unique").timeout = Duration::from_millis(20);
        let app = Router::new()
            .route("/held", get(std::future::pending::<()>))
            .layer(middleware::from_fn_with_state(guard.clone(), admit));
        let response = app
            .oneshot(Request::get("/held").body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(guard.inflight.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_released_slot_is_free_while_the_request_keeps_running() {
        let guard = Guard::new(&cfg(1, 5, 100, 100));
        let parked = Arc::new(tokio::sync::Notify::new());
        let (sleeping, wake) = (Arc::clone(&parked), Arc::clone(&parked));
        let app = Router::new()
            .route(
                "/sleep",
                get(move |admission: Admission| {
                    let sleeping = Arc::clone(&sleeping);
                    async move {
                        admission.release();
                        admission.release();
                        sleeping.notified().await;
                        StatusCode::OK
                    }
                }),
            )
            .route("/other", get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn_with_state(guard.clone(), admit));
        let sleeper = tokio::spawn(
            app.clone()
                .oneshot(Request::get("/sleep").body(Body::empty()).expect("request")),
        );
        while guard.inflight.available_permits() == 0 {
            tokio::task::yield_now().await;
        }
        let other = app
            .oneshot(Request::get("/other").body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(other.status(), StatusCode::OK, "the only slot is free");
        wake.notify_one();
        let done = sleeper.await.expect("task").expect("response");
        assert_eq!(done.status(), StatusCode::OK);
        assert_eq!(
            guard.inflight.available_permits(),
            1,
            "no slot is freed twice"
        );
    }

    #[tokio::test]
    async fn overload_answers_503_but_keeps_liveness() {
        let guard = Guard::new(&cfg(1, 5, 100, 100));
        let app = Router::new()
            .route("/healthz", get(|| async { StatusCode::OK }))
            .route("/other", get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn_with_state(guard.clone(), admit));
        let held = guard.inflight.try_acquire().expect("permit");
        let other = app
            .clone()
            .oneshot(Request::get("/other").body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(other.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(other.headers()[header::RETRY_AFTER], "1");
        let health = app
            .oneshot(
                Request::get("/healthz")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(health.status(), StatusCode::OK);
        drop(held);
    }

    #[tokio::test]
    async fn bad_credentials_are_counted_and_then_refused_before_the_handler() {
        let guard = Guard::new(&ServerConfig {
            auth_failures_per_minute: 2,
            ..ServerConfig::default()
        });
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = Arc::clone(&calls);
        let app = Router::new()
            .route(
                "/secret",
                get(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    async { StatusCode::UNAUTHORIZED }
                }),
            )
            .layer(middleware::from_fn_with_state(guard, admit));
        let ask = |token: bool| {
            let app = app.clone();
            async move {
                let mut request = Request::get("/secret").extension(peer(40000));
                if token {
                    request = request.header(header::AUTHORIZATION, "Bearer nope");
                }
                app.oneshot(request.body(Body::empty()).expect("request"))
                    .await
                    .expect("response")
                    .status()
            }
        };
        assert_eq!(ask(true).await, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(true).await, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(true).await, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(
            ask(false).await,
            StatusCode::UNAUTHORIZED,
            "anonymous requests still reach the handler"
        );
    }

    #[tokio::test]
    async fn signup_and_request_budgets_use_the_tcp_peer() {
        let guard = Guard::new(&cfg(8, 5, 100, 3));
        let app = Router::new()
            .route("/v1/accounts", post(|| async { StatusCode::OK }))
            .layer(middleware::from_fn_with_state(guard, admit));
        for count in 0..=3u16 {
            let response = app
                .clone()
                .oneshot(
                    Request::post("/v1/accounts")
                        .header("x-forwarded-for", format!("192.0.2.{}", count + 1))
                        .extension(peer(40000 + count))
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            if count == 3 {
                assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
                assert!(response.headers().contains_key(header::RETRY_AFTER));
            } else {
                assert_eq!(response.status(), StatusCode::OK);
            }
        }
    }

    #[test]
    fn forwarded_client_only_from_trusted_proxies() {
        let guard = Guard::new(&ServerConfig {
            trusted_proxies: vec!["172.30.53.2".into(), "10.0.0.0/8".into()],
            ..ServerConfig::default()
        });
        let ip = |s: &str| s.parse::<IpAddr>().expect("ip");
        let headers = |v: &str| {
            let mut h = header::HeaderMap::new();
            h.insert("x-forwarded-for", HeaderValue::from_str(v).expect("value"));
            h
        };
        let proxy = ip("172.30.53.2");
        // From the proxy: the right-most address that is not a trusted proxy.
        assert_eq!(
            guard.client_ip(proxy, &headers("198.51.100.7, 203.0.113.9")),
            ip("203.0.113.9")
        );
        assert_eq!(
            guard.client_ip(proxy, &headers("203.0.113.9, 10.1.2.3")),
            ip("203.0.113.9")
        );
        // Garbage or nothing: the last trusted hop.
        assert_eq!(guard.client_ip(proxy, &headers("not-an-ip")), proxy);
        assert_eq!(guard.client_ip(proxy, &header::HeaderMap::new()), proxy);
        // From anyone else the header is ignored.
        let stranger = ip("192.0.2.1");
        assert_eq!(guard.client_ip(stranger, &headers("203.0.113.9")), stranger);
    }

    #[tokio::test]
    async fn handlers_see_the_client_address() {
        let guard = Guard::new(&ServerConfig {
            trusted_proxies: vec!["127.0.0.1".into()],
            ..ServerConfig::default()
        });
        let app = Router::new()
            .route(
                "/ip",
                get(|ClientIp(ip): ClientIp| async move { format!("{ip:?}") }),
            )
            .layer(middleware::from_fn_with_state(guard, admit));
        let ask = |forwarded: Option<&'static str>, connect: bool| {
            let app = app.clone();
            async move {
                let mut request = Request::get("/ip");
                if let Some(f) = forwarded {
                    request = request.header("x-forwarded-for", f);
                }
                if connect {
                    request = request.extension(peer(40000));
                }
                let response = app
                    .oneshot(request.body(Body::empty()).expect("request"))
                    .await
                    .expect("response");
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .expect("body");
                String::from_utf8(bytes.to_vec()).expect("utf8")
            }
        };
        assert_eq!(ask(None, true).await, "Some(127.0.0.1)");
        assert_eq!(ask(Some("203.0.113.9"), true).await, "Some(203.0.113.9)");
        // IPv6 clients are identified by their /64.
        assert_eq!(
            ask(Some("2001:db8::1:2:3:4"), true).await,
            "Some(2001:db8::)"
        );
        assert_eq!(ask(Some("203.0.113.9"), false).await, "None");
    }

    #[test]
    fn ip_networks() {
        let net = |s: &str| s.parse::<IpNet>().expect("net");
        assert!(net("10.0.0.0/8").contains("10.200.0.1".parse().expect("ip")));
        assert!(!net("10.0.0.0/8").contains("11.0.0.1".parse().expect("ip")));
        assert!(net("172.30.53.2").contains("::ffff:172.30.53.2".parse().expect("ip")));
        assert!(net("2001:db8::/32").contains("2001:db8:1::5".parse().expect("ip")));
        assert!(net("0.0.0.0/0").contains("8.8.8.8".parse().expect("ip")));
        for bad in ["10.0.0.0/33", "10.0.0.0/", "x", "10.0.0.0/+8"] {
            assert!(bad.parse::<IpNet>().is_err(), "{bad}");
        }
    }

    fn limits() -> Limits {
        Limits {
            requests: 2,
            signups: 1,
            tokens: 1,
            signups_per_hour: 2,
            expensive: 1,
            share: 1,
            auth_failures: 2,
        }
    }

    #[test]
    fn share_get_and_head_use_their_own_peer_budget() {
        let now = Instant::now();
        let mut budget = Budget::new(WINDOW, now);
        let limits = Limits {
            requests: 10,
            ..limits()
        };
        let ip = IpAddr::from([127, 0, 0, 1]);
        let png = Kind::of(&Method::GET, "/benchmarks.png");
        let hand = Kind::of(&Method::HEAD, "/hand/id%2Esvg");
        assert!(budget.admit(limits, ip, png, false, now).is_ok());
        assert_eq!(budget.admit(limits, ip, hand, false, now), Err(WINDOW));
        assert!(
            budget
                .admit(limits, ip, Kind::Expensive, false, now)
                .is_ok()
        );
        assert!(budget.admit(limits, ip, Kind::Plain, false, now).is_ok());
    }

    #[test]
    fn window_rollover_and_ipv6_normalization() {
        let now = Instant::now();
        let mut budget = Budget::new(WINDOW, now);
        let a: IpAddr = "10.0.0.1".parse().expect("ip");
        let plain = |b: &mut Budget, t| b.admit(limits(), a, Kind::Plain, false, t);
        assert!(plain(&mut budget, now).is_ok());
        assert!(plain(&mut budget, now).is_ok());
        assert_eq!(plain(&mut budget, now), Err(WINDOW));
        assert!(plain(&mut budget, now + WINDOW).is_ok());
        assert_eq!(
            network_ip("2001:db8::1".parse().expect("ip")),
            network_ip("2001:db8::4242".parse().expect("ip"))
        );
        assert_eq!(
            network_ip("::ffff:127.0.0.1".parse().expect("ip")),
            IpAddr::from([127, 0, 0, 1])
        );
    }

    #[test]
    fn a_full_table_lets_plain_requests_pass_and_refuses_the_limited_kinds() {
        let now = Instant::now();
        let mut budget = Budget::new(WINDOW, now);
        for i in 0..MAX_TRACKED_PEERS {
            let ip = IpAddr::from((i as u32).to_be_bytes());
            assert!(budget.admit(limits(), ip, Kind::Plain, false, now).is_ok());
        }
        let fresh: IpAddr = "2001:db8::1".parse().expect("ip");
        assert!(
            budget
                .admit(limits(), fresh, Kind::Plain, false, now)
                .is_ok()
        );
        assert_eq!(
            budget.peers.len(),
            MAX_TRACKED_PEERS,
            "memory stays bounded"
        );
        for kind in [Kind::Signup, Kind::Token, Kind::Expensive] {
            assert_eq!(budget.admit(limits(), fresh, kind, false, now), Err(WINDOW));
        }
        assert!(
            budget
                .admit(limits(), fresh, Kind::Signup, false, now + WINDOW)
                .is_ok()
        );
    }

    #[test]
    fn expensive_requests_and_bad_credentials_have_their_own_budgets() {
        let now = Instant::now();
        let mut budget = Budget::new(WINDOW, now);
        let a: IpAddr = "10.0.0.1".parse().expect("ip");
        assert!(
            budget
                .admit(limits(), a, Kind::Expensive, false, now)
                .is_ok()
        );
        assert_eq!(
            budget.admit(limits(), a, Kind::Expensive, false, now),
            Err(WINDOW)
        );
        let b: IpAddr = "10.0.0.2".parse().expect("ip");
        budget.failed_auth(b, now);
        budget.failed_auth(b, now);
        assert_eq!(
            budget.admit(limits(), b, Kind::Plain, true, now),
            Err(WINDOW),
            "credentials are refused after repeated failures"
        );
        assert!(
            budget.admit(limits(), b, Kind::Plain, false, now).is_ok(),
            "anonymous requests are not affected"
        );
    }

    #[test]
    fn signups_are_also_limited_per_hour() {
        let now = Instant::now();
        let mut hourly = Budget::new(HOUR, now);
        let a: IpAddr = "10.0.0.1".parse().expect("ip");
        assert!(hourly.admit_signup(2, a, now).is_ok());
        assert!(hourly.admit_signup(2, a, now + WINDOW * 30).is_ok());
        assert_eq!(
            hourly.admit_signup(2, a, now + WINDOW * 31),
            Err(WINDOW * 29)
        );
        assert!(hourly.admit_signup(2, a, now + HOUR).is_ok());
    }
}
