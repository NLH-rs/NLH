//! `[server]`, `[database]` and `[websocket]`: listeners, limits and origins.

use std::net::{IpAddr, SocketAddr};

use serde::Deserialize;

use super::{Errs, validation::is_origin};

/// Log output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    /// Human readable lines.
    #[default]
    Text,
    /// One JSON object per line.
    Json,
}

/// `[server]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// Listen address.
    pub bind: String,
    /// Per-request timeout.
    pub request_timeout_secs: u64,
    /// Maximum request body.
    pub max_body_bytes: usize,
    /// Maximum concurrently handled requests.
    pub max_inflight: usize,
    /// Open TCP sockets, including idle keep-alive, WebSocket and waiting clients.
    pub max_tcp_connections: usize,
    /// Open TCP connections one client address (IPv6 per /64) may hold,
    /// keep-alive and WebSockets included; a connection beyond it is closed
    /// at once. Connections from `trusted_proxies` are exempt.
    pub max_tcp_connections_per_ip: usize,
    /// Maximum clients waiting for a turn at once (`GET /v1/me/turns?wait=`
    /// and MCP `wait_for_turn`). They do not count against `max_inflight`
    /// while they sleep; beyond this number a wait is answered `503 capacity`.
    pub max_turn_waiters: usize,
    /// Per peer IP request budget.
    pub requests_per_minute: u32,
    /// Per peer IP sign-up budget per minute.
    pub signups_per_minute: u32,
    /// Per peer IP sign-up budget per hour (mass registration from one machine).
    pub signups_per_hour: u32,
    /// Per peer IP budget per minute for the endpoints that allocate server
    /// resources: creating tables, tournaments, agent keys, WebSocket tickets,
    /// withdrawals and voice sessions.
    pub expensive_per_minute: u32,
    /// Enables public hand exports, benchmark images and share metadata.
    pub share_enabled: bool,
    /// Per peer IP budget per minute for public share endpoints.
    pub share_per_minute: u32,
    /// Concurrent share jobs, including work detached by a request timeout.
    pub max_share_jobs: usize,
    /// Per peer IP budget per minute of requests that were refused for bad
    /// credentials (401); beyond it requests carrying credentials get 429
    /// without being checked against the database.
    pub auth_failures_per_minute: u32,
    /// `text` or `json` logs.
    pub log_format: LogFormat,
    /// Browser origins allowed to call the API cross-origin (CORS), such as
    /// `https://play.example.com`; `["*"]` allows any origin. Defaults to
    /// [`OFFICIAL_CLIENT_ORIGINS`]. Empty disables CORS, which is right when
    /// the front end is served from the same origin.
    /// Credentials travel in the `Authorization` header, never in cookies, so
    /// a wildcard does not expose sessions to other sites.
    pub cors_origins: Vec<String>,
    /// Reverse proxies (IP addresses or CIDR blocks) whose `X-Forwarded-For`
    /// is trusted for the client address of rate limits. Empty: the TCP peer
    /// is the client.
    pub trusted_proxies: Vec<String>,
    /// The URL clients reach this server at, as an origin such as
    /// `https://api.example.com` (no path). `GET /llms.txt` and
    /// `GET /skill.md` use it for absolute links; unset, they link relatively.
    pub public_url: Option<String>,
    /// The origin of the web client, such as `https://play.example.com` (no
    /// path). It hosts the OAuth consent page; see [`OauthConfig`].
    pub web_url: Option<String>,
    /// Route style for links the server generates to the web client.
    pub web_routing: WebRouting,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebRouting {
    #[default]
    Path,
    Hash,
}

impl WebRouting {
    /// Converts a client path URL to the deployed route style and selects
    /// this API on cross-origin clients. A hash route retains its own query.
    pub(crate) fn client_link(self, mut url: reqwest::Url, api: Option<&str>) -> reqwest::Url {
        if self == Self::Hash {
            let mut route = url.path().to_owned();
            if let Some(query) = url.query() {
                route.push('?');
                route.push_str(query);
            }
            url.set_path("/");
            url.set_query(None);
            url.set_fragment(Some(&route));
        }
        if let Some(api) = api.filter(|api| *api != url.origin().ascii_serialization()) {
            // Preserve the bare `?123` referral spelling rather than
            // round-tripping it through key/value pairs (`?123=`).
            url.query_pairs_mut().append_pair("server", api);
        }
        url
    }
}

/// The official web client and its native shells; the default
/// `server.cors_origins`, so any room opens in them without configuration.
/// Safe because credentials travel in the `Authorization` header, not cookies.
pub const OFFICIAL_CLIENT_ORIGINS: [&str; 3] = [
    "https://nlh-rs.github.io",
    "tauri://localhost",
    "http://tauri.localhost",
];

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8080".into(),
            request_timeout_secs: 15,
            max_body_bytes: 65536,
            max_inflight: 512,
            max_tcp_connections: 4096,
            max_tcp_connections_per_ip: 256,
            max_turn_waiters: 2048,
            requests_per_minute: 6000,
            signups_per_minute: 10,
            signups_per_hour: 30,
            expensive_per_minute: 60,
            share_enabled: true,
            share_per_minute: 30,
            max_share_jobs: 2,
            auth_failures_per_minute: 30,
            log_format: LogFormat::Text,
            cors_origins: OFFICIAL_CLIENT_ORIGINS.map(String::from).to_vec(),
            trusted_proxies: Vec::new(),
            public_url: None,
            web_url: None,
            web_routing: WebRouting::Path,
        }
    }
}

/// `[database]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatabaseConfig {
    /// SQLite file path (`:memory:` is allowed for tests).
    pub path: String,
    /// SQLite busy timeout.
    pub busy_timeout_ms: u64,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            path: "nlh.sqlite".into(),
            busy_timeout_ms: 5000,
        }
    }
}

/// `[websocket]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebsocketConfig {
    /// Serve `GET /v1/ws` and `POST /v1/ws/ticket`.
    pub enabled: bool,
    /// Most simultaneous WebSocket connections; further upgrades get 503. It
    /// also bounds the number of unredeemed tickets.
    pub max_connections: usize,
    /// Most topics one connection may subscribe to.
    pub max_subscriptions: usize,
    /// Seconds between server pings.
    pub ping_interval_secs: u64,
    /// Pings in a row that may go unanswered before the connection is closed.
    pub max_missed_pongs: u32,
    /// Seconds a ticket from `POST /v1/ws/ticket` stays valid.
    pub ticket_ttl_secs: u64,
    /// Largest accepted client message in bytes.
    pub max_message_bytes: usize,
    /// Most simultaneous connections per client address (IPv6 per /64); one
    /// address cannot use up `max_connections` alone.
    pub max_connections_per_ip: usize,
    /// Most unredeemed tickets one account may hold at once.
    pub max_tickets_per_account: usize,
    /// Fewest milliseconds between two `lobby` updates on one connection. The
    /// lobby changes with every action at every table; this keeps its
    /// rendering from being rebuilt at that rate. `0` sends every change.
    pub lobby_min_interval_ms: u64,
    /// Most client operations (subscribe, unsubscribe, ping) one connection
    /// may send per minute; each subscribe costs a rendering.
    pub max_ops_per_minute: u32,
}

impl Default for WebsocketConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_connections: 1000,
            max_subscriptions: 32,
            ping_interval_secs: 20,
            max_missed_pongs: 2,
            ticket_ttl_secs: 30,
            max_message_bytes: 4096,
            max_connections_per_ip: 32,
            max_tickets_per_account: 8,
            lobby_min_interval_ms: 500,
            max_ops_per_minute: 120,
        }
    }
}

/// An IP network, `addr/prefix` or a single address (full-length prefix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    /// Whether `ip` lies in the network; IPv4-mapped IPv6 addresses count as IPv4.
    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
            v4 => v4,
        };
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

impl std::str::FromStr for IpNet {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let (addr, prefix) = match s.split_once('/') {
            Some((a, p)) => (a.parse::<IpAddr>().map_err(drop)?, Some(p)),
            None => (s.parse::<IpAddr>().map_err(drop)?, None),
        };
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            None => max,
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                p.parse::<u8>().map_err(drop)?
            }
            Some(_) => return Err(()),
        };
        if prefix > max {
            return Err(());
        }
        Ok(Self { addr, prefix })
    }
}

/// Checks `server.cors_origins`: either exactly `["*"]` or distinct
/// serialized origins (`scheme://host[:port]`, no path, lowercase host) as
/// browsers send them in the `Origin` header.
fn validate_cors_origins(origins: &[String], e: &mut Errs) {
    if origins.iter().any(|o| o == "*") {
        if origins.len() != 1 {
            e.push("server.cors_origins", "\"*\" must be the only entry");
        }
        return;
    }
    for (i, origin) in origins.iter().enumerate() {
        let key = format!("server.cors_origins[{i}]");
        // Apple and Linux system webviews serialize Tauri's bundled origin
        // with its own scheme. Do not relax OAuth or public URL validation.
        let valid = is_origin(origin) || origin == "tauri://localhost";
        if !valid {
            e.push(
                &key,
                "must be an origin such as https://play.example.com (no path or trailing slash)",
            );
        } else if origins[..i].contains(origin) {
            e.push(&key, "duplicate origin");
        }
    }
}

impl ServerConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if self.bind.parse::<SocketAddr>().is_err() {
            e.push(
                "server.bind",
                "must be a socket address such as 127.0.0.1:8080",
            );
        }
        e.positive("server.request_timeout_secs", self.request_timeout_secs);
        e.positive("server.max_body_bytes", self.max_body_bytes as u64);
        e.positive("server.max_inflight", self.max_inflight as u64);
        if !(1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&self.max_tcp_connections) {
            e.push("server.max_tcp_connections", "outside semaphore capacity");
        }
        e.positive("server.max_turn_waiters", self.max_turn_waiters as u64);
        e.positive(
            "server.max_tcp_connections_per_ip",
            self.max_tcp_connections_per_ip as u64,
        );
        e.positive(
            "server.requests_per_minute",
            self.requests_per_minute.into(),
        );
        e.positive("server.signups_per_minute", self.signups_per_minute.into());
        e.positive("server.signups_per_hour", self.signups_per_hour.into());
        e.positive(
            "server.expensive_per_minute",
            self.expensive_per_minute.into(),
        );
        e.positive("server.share_per_minute", self.share_per_minute.into());
        if !(1..=32).contains(&self.max_share_jobs) {
            e.push("server.max_share_jobs", "must be between 1 and 32");
        }
        e.positive(
            "server.auth_failures_per_minute",
            self.auth_failures_per_minute.into(),
        );
        validate_cors_origins(&self.cors_origins, e);
        if let Some(url) = &self.public_url
            && !is_origin(url)
        {
            e.push(
                "server.public_url",
                "must be an origin such as https://api.example.com (no path or trailing slash)",
            );
        }
        if let Some(url) = &self.web_url
            && !is_origin(url)
        {
            e.push(
                "server.web_url",
                "must be an origin such as https://play.example.com (no path or trailing slash)",
            );
        }
        for (i, p) in self.trusted_proxies.iter().enumerate() {
            if p.parse::<IpNet>().is_err() {
                e.push(
                    format!("server.trusted_proxies[{i}]"),
                    "must be an IP address or CIDR block such as 172.30.53.2/32",
                );
            }
        }
    }
}

impl DatabaseConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if self.path.trim().is_empty() {
            e.push("database.path", "must not be empty");
        }
        e.positive("database.busy_timeout_ms", self.busy_timeout_ms);
    }
}

impl WebsocketConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        e.positive("websocket.max_connections", self.max_connections as u64);
        e.positive("websocket.max_subscriptions", self.max_subscriptions as u64);
        e.positive(
            "websocket.max_connections_per_ip",
            self.max_connections_per_ip as u64,
        );
        e.positive(
            "websocket.max_ops_per_minute",
            self.max_ops_per_minute.into(),
        );
        e.positive(
            "websocket.max_tickets_per_account",
            self.max_tickets_per_account as u64,
        );
        e.positive("websocket.ping_interval_secs", self.ping_interval_secs);
        e.positive("websocket.max_missed_pongs", self.max_missed_pongs.into());
        e.positive("websocket.ticket_ttl_secs", self.ticket_ttl_secs);
        e.positive("websocket.max_message_bytes", self.max_message_bytes as u64);
    }
}
