//! Admission control and response hardening.
//!
//! * Per peer IP (the TCP peer, never forwarding headers; a reverse proxy
//!   owns trusted client-IP limits): `server.requests_per_minute` and
//!   `server.signups_per_minute` in a fixed one-minute window, answered with
//!   429 and `retry-after`.
//! * At most `server.max_inflight` requests are handled at once (503 beyond).
//! * Each request is cut off after `server.request_timeout_secs` (408).
//! * `GET /healthz` bypasses all of it, so liveness stays answerable under load.
//! * Every response carries `cache-control: no-store` and
//!   `x-content-type-options: nosniff`.
//!
//! IPv6 peers are budgeted per /64; IPv4-mapped IPv6 addresses count as IPv4.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use tokio::sync::Semaphore;

use super::error::ApiError;
use crate::config::ServerConfig;

/// Length of the rate-limit window.
const WINDOW: Duration = Duration::from_secs(60);
/// Peers tracked per window; once reached, unknown peers are refused until the
/// window rolls over (bounds memory under an address-spraying flood).
const MAX_TRACKED_PEERS: usize = 8192;

/// Shared admission state.
pub struct Guard {
    inflight: Semaphore,
    timeout: Duration,
    limits: Limits,
    budget: Mutex<Budget>,
}

#[derive(Clone, Copy)]
struct Limits {
    requests: u32,
    signups: u32,
}

struct Budget {
    start: Instant,
    peers: HashMap<IpAddr, Counts>,
}

#[derive(Default)]
struct Counts {
    requests: u32,
    signups: u32,
}

impl Guard {
    /// Builds the guard from `[server]`.
    pub fn new(cfg: &ServerConfig) -> Arc<Self> {
        Arc::new(Self {
            inflight: Semaphore::new(cfg.max_inflight),
            timeout: Duration::from_secs(cfg.request_timeout_secs),
            limits: Limits {
                requests: cfg.requests_per_minute,
                signups: cfg.signups_per_minute,
            },
            budget: Mutex::new(Budget {
                start: Instant::now(),
                peers: HashMap::new(),
            }),
        })
    }
}

impl Budget {
    /// Counts one request; `Err` carries the time until the window resets.
    fn admit(
        &mut self,
        limits: Limits,
        ip: IpAddr,
        signup: bool,
        now: Instant,
    ) -> Result<(), Duration> {
        if now.saturating_duration_since(self.start) >= WINDOW {
            self.start = now;
            self.peers.clear();
        }
        let remaining = WINDOW.saturating_sub(now.saturating_duration_since(self.start));
        let peer = network_ip(ip);
        if self.peers.len() >= MAX_TRACKED_PEERS && !self.peers.contains_key(&peer) {
            return Err(remaining);
        }
        let counts = self.peers.entry(peer).or_default();
        if counts.requests >= limits.requests || (signup && counts.signups >= limits.signups) {
            return Err(remaining);
        }
        counts.requests += 1;
        if signup {
            counts.signups += 1;
        }
        Ok(())
    }
}

fn network_ip(ip: IpAddr) -> IpAddr {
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

/// Middleware enforcing the limits above.
pub async fn admit(State(guard): State<Arc<Guard>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path == "/healthz" && matches!(*request.method(), Method::GET | Method::HEAD) {
        return next.run(request).await;
    }
    if let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<SocketAddr>>() {
        let signup = request.method() == Method::POST && path == "/v1/accounts";
        let verdict = guard
            .budget
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admit(guard.limits, peer.ip(), signup, Instant::now());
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
    let Ok(_permit) = guard.inflight.try_acquire() else {
        return ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "overloaded",
            "the server is handling too many requests, retry shortly",
        )
        .retry_after(1)
        .into_response();
    };
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let started = Instant::now();
    let response = match tokio::time::timeout(guard.timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_) => ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "the request took too long",
        )
        .into_response(),
    };
    let status = response.status();
    if status.is_server_error() {
        tracing::warn!(%method, %path, status = status.as_u16(), "request failed");
    } else {
        tracing::debug!(%method, %path, status = status.as_u16(), elapsed_ms = started.elapsed().as_millis() as u64, "request");
    }
    response
}

/// Adds the hardening headers to every response.
pub async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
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
    fn window_rollover_peer_cap_and_ipv6_normalization() {
        let limits = Limits {
            requests: 2,
            signups: 1,
        };
        let now = Instant::now();
        let mut budget = Budget {
            start: now,
            peers: HashMap::new(),
        };
        let a: IpAddr = "10.0.0.1".parse().expect("ip");
        assert!(budget.admit(limits, a, false, now).is_ok());
        assert!(budget.admit(limits, a, false, now).is_ok());
        assert_eq!(budget.admit(limits, a, false, now), Err(WINDOW));
        assert!(budget.admit(limits, a, false, now + WINDOW).is_ok());

        let mut budget = Budget {
            start: now,
            peers: HashMap::new(),
        };
        for i in 0..MAX_TRACKED_PEERS {
            let ip = IpAddr::from((i as u32).to_be_bytes());
            assert!(budget.admit(limits, ip, false, now).is_ok());
        }
        let fresh: IpAddr = "2001:db8::1".parse().expect("ip");
        assert_eq!(budget.admit(limits, fresh, false, now), Err(WINDOW));
        assert!(budget.admit(limits, fresh, false, now + WINDOW).is_ok());
        assert_eq!(
            network_ip(fresh),
            network_ip("2001:db8::4242".parse().expect("ip"))
        );
        assert_eq!(
            network_ip("::ffff:127.0.0.1".parse().expect("ip")),
            IpAddr::from([127, 0, 0, 1])
        );
    }
}
