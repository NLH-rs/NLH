//! Server configuration (`nlh.toml`) and secrets.
//!
//! The schema is documented key by key in `nlh.example.toml`. Parsing is strict
//! (`deny_unknown_fields` everywhere); [`Config::validate`] performs semantic and
//! cross-section checks and reports every problem with the offending key, e.g.
//! `assets[1].unit: must be a positive integer`.
//!
//! Secrets never live in the file: [`Secrets::load`] reads them from the
//! environment (`NAME`) or from a file named by `NAME_FILE` (Docker secrets).

use std::{
    collections::HashSet,
    fmt, fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{
    chain::address,
    games::ids,
    payroof::WebhookKey,
    poker::{
        RuleError,
        engine::{BASIS_POINTS, Rake},
        tournament::{DEFAULT_INACTIVITY_TIMEOUT_SECS, check_blind_schedule},
    },
};

mod oauth;
mod prices;
mod room;
mod voice;

pub use oauth::OauthConfig;
pub use prices::{PriceSource, PricesConfig};
pub(crate) use room::FELTS;
pub use room::{RoomConfig, RoomLink, RoomTheme};
pub use voice::VoiceConfig;

/// Largest table size supported by the poker engine.
pub const MAX_SEATS: u8 = 9;
/// Largest value stored in a SQLite `INTEGER` column; every chip amount obeys it.
pub const MAX_CHIPS: u64 = i64::MAX as u64;
/// SLIP-44 coin type of ETH, the default of a native asset.
pub const DEFAULT_SLIP44: u32 = 60;
/// Upper bound for tournament entrants.
pub const MAX_ENTRANTS_LIMIT: u32 = 10_000;
/// Default config file name used when no path is given and the file exists.
pub const DEFAULT_CONFIG_FILE: &str = "nlh.toml";

/// Smallest `altcha.max_number`: below it the proof of work costs nothing.
pub const ALTCHA_MIN_NUMBER: u32 = 1_000;
/// Largest `altcha.max_number`: above it a browser takes minutes to solve.
pub const ALTCHA_MAX_NUMBER: u32 = 10_000_000;
/// Shortest and longest `altcha.expires_secs`.
pub const ALTCHA_EXPIRES_SECS: std::ops::RangeInclusive<u64> = 10..=86_400;
/// Largest `altcha.max_pending` (each entry costs about 100 bytes).
pub const ALTCHA_MAX_PENDING_LIMIT: usize = 1_000_000;
/// Smallest `history.reveal_after_secs`.
pub const MIN_REVEAL_AFTER_SECS: u64 = 60;
/// Fewest bytes of `NLH_ALTCHA_HMAC_KEY`.
pub const ALTCHA_KEY_MIN_BYTES: usize = 32;
/// Minimum length of `NLH_ADMIN_TOKEN`: it guards the whole room.
pub const ADMIN_TOKEN_MIN_BYTES: usize = 32;

/// Environment variable naming the config file.
pub const ENV_CONFIG: &str = "NLH_CONFIG";
/// Environment variable overriding `server.bind`.
pub const ENV_BIND: &str = "NLH_BIND";
/// Environment variable overriding `voice.public_addr` (which turns voice on).
pub const ENV_VOICE_PUBLIC_ADDR: &str = "NLH_VOICE_PUBLIC_ADDR";
/// Secret: bearer token enabling `/v1/admin`.
pub const ENV_ADMIN_TOKEN: &str = "NLH_ADMIN_TOKEN";
/// Secret: Payroof API token.
pub const ENV_PAYROOF_TOKEN: &str = "NLH_PAYROOF_TOKEN";
/// Secret: Payroof webhook signing secret (`whsec_...`).
pub const ENV_PAYROOF_WEBHOOK_SECRET: &str = "NLH_PAYROOF_WEBHOOK_SECRET";
/// Secret: hot wallet private key (0x hex).
pub const ENV_PAYOUT_PRIVATE_KEY: &str = "NLH_PAYOUT_PRIVATE_KEY";
/// Secret: key signing Altcha challenges (at least 32 bytes).
pub const ENV_ALTCHA_HMAC_KEY: &str = "NLH_ALTCHA_HMAC_KEY";

/// One validation problem, naming the offending key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// Dotted key path such as `assets[1].unit`.
    pub key: String,
    /// Human readable problem description.
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.message)
    }
}

/// All problems found by [`Config::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigErrors(pub Vec<ConfigError>);

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigErrors {}

/// Failure while loading configuration or secrets.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// The file could not be read.
    #[error("cannot read config {path}: {source}")]
    Read {
        /// File path.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// TOML syntax or schema error (unknown key, wrong type, ...).
    #[error("invalid config: {0}")]
    Parse(String),
    /// Semantic validation failed.
    #[error("invalid config: {0}")]
    Invalid(#[from] ConfigErrors),
    /// A secret is missing, ambiguous or malformed.
    #[error("secret {name}: {message}")]
    Secret {
        /// Environment variable name.
        name: &'static str,
        /// Problem description (never contains the secret).
        message: String,
    },
}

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

/// `[accounts]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AccountsConfig {
    /// Hard cap on registered accounts.
    pub max_accounts: u64,
    /// Maximum account name length in bytes.
    pub max_name_bytes: usize,
    /// Most player notes one account may keep.
    pub max_notes: u64,
    /// Longest player note in bytes.
    pub max_note_bytes: usize,
    /// Most agent keys (`POST /v1/me/agent-keys`) one account may hold.
    pub max_agent_keys: u64,
}

impl Default for AccountsConfig {
    fn default() -> Self {
        Self {
            max_accounts: 100_000,
            max_name_bytes: 32,
            max_notes: 5000,
            max_note_bytes: 2000,
            max_agent_keys: 5,
        }
    }
}

/// `[altcha]` section: proof of work required to sign up and to open tables
/// and tournaments (see [`crate::altcha`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AltchaConfig {
    /// Require the proof and serve `GET /v1/altcha`.
    pub enabled: bool,
    /// The secret number of a challenge is uniform in `0..=max_number`;
    /// solving takes half that many SHA-256 hashes on average.
    pub max_number: u32,
    /// Seconds a challenge stays valid.
    pub expires_secs: u64,
    /// Most solved challenges remembered to refuse replays; beyond that the
    /// protected endpoints answer 503 until entries expire.
    pub max_pending: usize,
    /// Challenges one client address may fetch per `escalation_window_secs`
    /// at the base difficulty; every further block of this many doubles
    /// `max_number` for that address (0 disables the escalation).
    pub escalate_after: u32,
    /// Most doublings of `max_number` (the result never exceeds the
    /// [`ALTCHA_MAX_NUMBER`] cap).
    pub max_escalation: u32,
    /// Length of the window in which challenges per address are counted.
    pub escalation_window_secs: u64,
}

impl Default for AltchaConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_number: 100_000,
            expires_secs: 300,
            max_pending: 100_000,
            escalate_after: 10,
            max_escalation: 6,
            escalation_window_secs: 3600,
        }
    }
}

/// `[history]` section: who may see the hole cards of finished hands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    /// Seconds after a hand (a tournament hand: after its tournament
    /// finished) before its folded and mucked cards become public.
    pub reveal_after_secs: u64,
    /// `false` keeps folded and mucked cards private for good: only the
    /// player and cards shown at showdown are ever visible.
    pub reveal_hole_cards: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            reveal_after_secs: 86_400,
            reveal_hole_cards: true,
        }
    }
}

/// `[games]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GamesConfig {
    /// Maximum cash tables (user created and lobby).
    pub max_tables: usize,
    /// Maximum tournaments.
    pub max_tournaments: usize,
    /// Seconds a player has to act.
    pub turn_timeout_secs: u64,
    /// Pause between hands when the finished hand had no showdown (everybody
    /// else folded). The result stays on show for this long.
    pub hand_delay_ms: u64,
    /// The same pause after a hand that went to a showdown, so the players can
    /// see who won with what. Not shorter than `hand_delay_ms`.
    pub showdown_delay_ms: u64,
    /// Added to `showdown_delay_ms` for every awarded pot beyond the first.
    pub showdown_pot_delay_ms: u64,
    /// Consecutive timeouts before a cash seat is removed.
    pub max_missed_turns: u32,
    /// Background driver period.
    pub tick_ms: u64,
    /// Seconds an empty user-created or surplus lobby table lingers before it is removed.
    pub idle_table_secs: u64,
    /// Seconds a finished or cancelled tournament stays visible before it is closed.
    pub finished_retention_secs: u64,
    /// Most tables plus active tournaments one account may own at a time.
    pub max_games_per_account: usize,
}

impl Default for GamesConfig {
    fn default() -> Self {
        Self {
            max_tables: 1000,
            max_tournaments: 200,
            turn_timeout_secs: 30,
            hand_delay_ms: 1500,
            showdown_delay_ms: 5000,
            showdown_pot_delay_ms: 1000,
            max_missed_turns: 2,
            tick_ms: 250,
            idle_table_secs: 600,
            finished_retention_secs: 3600,
            max_games_per_account: 5,
        }
    }
}

/// `[fair_play]` section: server-side measures against collusion and abuse.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FairPlayConfig {
    /// Most cash tables one account may be seated at concurrently.
    pub max_cash_tables: u32,
    /// Seconds after cashing out of a game during which rejoining it requires
    /// at least the chips left with (anti-ratholing); 0 disables.
    pub rathole_secs: u64,
    /// Refuse two accounts from the same client address at one cash table or
    /// tournament.
    pub one_address_per_table: bool,
}

impl Default for FairPlayConfig {
    fn default() -> Self {
        Self {
            max_cash_tables: 4,
            rathole_secs: 3600,
            one_address_per_table: false,
        }
    }
}

/// `[referrals]`: shares of real-money game revenue, in basis points.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReferralsConfig {
    /// Paid to the account that invited the player.
    pub inviter_bps: u16,
    /// Returned to the referred player.
    pub friend_bps: u16,
}

impl Default for ReferralsConfig {
    fn default() -> Self {
        Self {
            inviter_bps: 500,
            friend_bps: 1000,
        }
    }
}

/// `[rake]` section: the house policy for cash games. Lobby presets may
/// override `bps` and the cap; user-created tables always get these values.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RakeConfig {
    /// Share of the pot taken, in basis points (500 = 5%); 0 disables the rake.
    pub bps: u16,
    /// Most the house takes from one hand, in big blinds (cap = this times the
    /// table's big blind); 0 means no cap.
    pub cap_big_blinds: u64,
    /// Take nothing from hands that end before the flop.
    pub no_flop_no_drop: bool,
}

impl Default for RakeConfig {
    fn default() -> Self {
        Self {
            bps: 500,
            cap_big_blinds: 3,
            no_flop_no_drop: true,
        }
    }
}

impl RakeConfig {
    /// The engine policy for a table with `big_blind`; `bps` and
    /// `cap_big_blinds` replace the defaults when given (lobby presets).
    pub fn policy(
        &self,
        big_blind: u64,
        bps: Option<u16>,
        cap_big_blinds: Option<u64>,
    ) -> Result<Rake, RuleError> {
        let cap = cap_big_blinds
            .unwrap_or(self.cap_big_blinds)
            .checked_mul(big_blind)
            .ok_or(RuleError::InvalidConfig(
                "rake cap (cap_big_blinds * big_blind) must fit i64",
            ))?;
        let rake = Rake {
            bps: bps.unwrap_or(self.bps),
            cap,
            no_flop_no_drop: self.no_flop_no_drop,
        };
        rake.validate()?;
        Ok(rake)
    }
}

/// `[tournaments]` section: house policy. Lobby templates state their own fee.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TournamentsConfig {
    /// House fee as basis points of the entry fee (1000 = "100+10"); the fee is
    /// rounded down and charged on top of the entry fee.
    pub fee_bps: u32,
    /// Seconds without an accepted player action before new deals pause and
    /// the remaining prizes are split once there are no live hands.
    pub inactivity_timeout_secs: u64,
}

impl Default for TournamentsConfig {
    fn default() -> Self {
        Self {
            fee_bps: 1000,
            inactivity_timeout_secs: DEFAULT_INACTIVITY_TIMEOUT_SECS,
        }
    }
}

impl TournamentsConfig {
    /// House fee for an API-created tournament: `floor(entry_fee * fee_bps / 10000)`.
    pub fn fee_for(&self, entry_fee: u64) -> u64 {
        let fee = u128::from(entry_fee) * u128::from(self.fee_bps) / u128::from(BASIS_POINTS);
        // fee_bps is validated to be at most 10000, so the fee never exceeds the entry fee.
        u64::try_from(fee).unwrap_or(u64::MAX)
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

/// A gas price written in gwei: a TOML integer (`2`), float (`0.05`) or
/// decimal string (`"0.001"`), with at most 9 decimals. Stored in wei.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Gwei(pub u128);

impl Gwei {
    /// Wei per gwei.
    pub const WEI: u128 = 1_000_000_000;

    /// Whole gwei.
    pub const fn whole(gwei: u64) -> Self {
        Self(gwei as u128 * Self::WEI)
    }

    /// The value in wei.
    pub const fn wei(self) -> u128 {
        self.0
    }

    /// Parses a non-negative decimal number of gwei (at most 9 decimals).
    pub fn parse_decimal(s: &str) -> Option<Self> {
        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
        let digits = |d: &str| d.bytes().all(|b| b.is_ascii_digit());
        if int.is_empty() || !digits(int) || !digits(frac) || frac.len() > 9 {
            return None;
        }
        let int: u128 = int.parse().ok()?;
        let frac_wei: u128 = if frac.is_empty() {
            0
        } else {
            format!("{frac:0<9}").parse().ok()?
        };
        int.checked_mul(Self::WEI)?.checked_add(frac_wei).map(Self)
    }
}

impl fmt::Display for Gwei {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (int, frac) = (self.0 / Self::WEI, self.0 % Self::WEI);
        if frac == 0 {
            write!(f, "{int}")
        } else {
            let frac = format!("{frac:09}");
            write!(f, "{int}.{}", frac.trim_end_matches('0'))
        }
    }
}

impl<'de> Deserialize<'de> for Gwei {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Int(u64),
            Float(f64),
            Str(String),
        }
        let text = match Raw::deserialize(d)? {
            Raw::Int(n) => return Ok(Self::whole(n)),
            Raw::Float(f) if f.is_finite() && f >= 0.0 => format!("{f}"),
            Raw::Float(_) => String::new(),
            Raw::Str(s) => s,
        };
        Self::parse_decimal(&text).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid gwei amount {text:?}: expected a non-negative number with at most 9 decimals"
            ))
        })
    }
}

/// One `[[chains]]` entry: an EVM chain with its RPC node and payout fees.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChainConfig {
    /// EIP-155 chain id.
    pub id: u64,
    /// Display name (defaults to `eip155:<id>`).
    pub name: Option<String>,
    /// JSON-RPC endpoint.
    pub rpc_url: String,
    /// Confirmations (blocks including the one containing the tx) before payout is final.
    pub confirmations: u64,
    /// Timeout for RPC calls.
    pub rpc_timeout_secs: u64,
    /// Fee cap of payouts on this chain instead of `payout.max_fee_per_gas_gwei`.
    pub max_fee_per_gas_gwei: Option<Gwei>,
    /// Priority fee of payouts on this chain instead of `payout.priority_fee_gwei`.
    pub priority_fee_gwei: Option<Gwei>,
    /// Block explorer origin (`https://etherscan.io`), exposed to clients to
    /// link transactions as `<explorer_url>/tx/<hash>`.
    pub explorer_url: Option<String>,
}

impl Default for ChainConfig {
    fn default() -> Self {
        Self {
            id: 31337,
            name: None,
            rpc_url: "http://127.0.0.1:8545".into(),
            confirmations: 2,
            rpc_timeout_secs: 10,
            max_fee_per_gas_gwei: None,
            priority_fee_gwei: None,
            explorer_url: None,
        }
    }
}

impl ChainConfig {
    /// CAIP-2 identifier, `eip155:<id>`.
    pub fn caip2(&self) -> String {
        format!("eip155:{}", self.id)
    }

    /// Display name.
    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.caip2())
    }

    /// Payout fee cap in wei on this chain.
    pub fn max_fee_per_gas(&self, payout: &PayoutConfig) -> u128 {
        self.max_fee_per_gas_gwei
            .unwrap_or(payout.max_fee_per_gas_gwei)
            .wei()
    }

    /// Payout priority fee in wei on this chain.
    pub fn priority_fee(&self, payout: &PayoutConfig) -> u128 {
        self.priority_fee_gwei
            .unwrap_or(payout.priority_fee_gwei)
            .wei()
    }
}

/// `[payroof]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PayroofConfig {
    /// API origin, no trailing slash.
    pub origin: String,
    /// Payroof project name.
    pub project: String,
    /// HTTP timeout.
    pub timeout_secs: u64,
    /// Allowed clock skew for webhook timestamps.
    pub webhook_tolerance_secs: u64,
}

impl Default for PayroofConfig {
    fn default() -> Self {
        Self {
            origin: "https://api.payroof.top".into(),
            project: "my-poker".into(),
            timeout_secs: 10,
            webhook_tolerance_secs: 300,
        }
    }
}

/// `[payout]` section (hot wallet worker).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PayoutConfig {
    /// Run the worker when a key is present.
    pub enabled: bool,
    /// Worker poll period.
    pub poll_interval_ms: u64,
    /// Fee cap in gwei; payouts wait when the network is pricier.
    pub max_fee_per_gas_gwei: Gwei,
    /// Priority fee in gwei.
    pub priority_fee_gwei: Gwei,
    /// Smallest gas limit of a native transfer; a higher `eth_estimateGas`
    /// result (plus 25%) is used instead, as on Arbitrum.
    pub native_gas_limit: u64,
    /// Smallest gas limit of an ERC-20 transfer (see `native_gas_limit`).
    pub erc20_gas_limit: u64,
    /// Broadcast-but-unconfirmed transactions allowed at once.
    pub max_pending: u32,
}

impl Default for PayoutConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_ms: 2000,
            max_fee_per_gas_gwei: Gwei::whole(500),
            priority_fee_gwei: Gwei::whole(1),
            native_gas_limit: 21_000,
            erc20_gas_limit: 100_000,
            max_pending: 16,
        }
    }
}

/// Longest delay `[withdrawals]` accepts: 30 days.
pub const MAX_WITHDRAWAL_DELAY_SECS: u64 = 30 * 24 * 3600;

/// `[withdrawals]` section: safeguards between a deposit and its withdrawal.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WithdrawalsConfig {
    /// Share of the deposited chips an account must put into real-money pots
    /// before they become withdrawable, in basis points (10000 = 100%, the
    /// deposit must be played through once); 0 disables the lock.
    pub playthrough_bps: u16,
    /// Seconds a new withdrawal stays cancellable before the payout worker may
    /// take it; 0 pays out as soon as the worker runs.
    pub delay_secs: u64,
    /// Seconds a payout address has to be known to the account before it is
    /// trusted: the first withdrawal to an address (or saving it as payout
    /// address) starts the clock, and withdrawals to it wait until it ran out
    /// (never less than `delay_secs`). 0 disables the extra wait.
    pub new_address_delay_secs: u64,
}

impl Default for WithdrawalsConfig {
    fn default() -> Self {
        Self {
            playthrough_bps: 10_000,
            delay_secs: 600,
            new_address_delay_secs: 86_400,
        }
    }
}

impl WithdrawalsConfig {
    /// Both safeguards off: withdrawals are free and paid out at once.
    pub fn off() -> Self {
        Self {
            playthrough_bps: 0,
            delay_secs: 0,
            new_address_delay_secs: 0,
        }
    }
}

/// Money mode for public game and hand statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Money {
    /// Play-money assets.
    Play,
    /// Real-money (on-chain) assets.
    Real,
}

impl Money {
    pub(crate) fn assets(self, config: &Config) -> Vec<String> {
        config
            .assets
            .iter()
            .filter(|a| (a.kind == AssetKind::Play) == (self == Self::Play))
            .map(|a| a.id.clone())
            .collect()
    }
}

/// Asset kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    /// Virtual chips, no chain.
    Play,
    /// Chain native coin (`slip44:<AssetConfig::slip44>`, 60 unless set).
    Native,
    /// ERC-20 token.
    Erc20,
}

impl AssetKind {
    /// Lowercase name as used in the config and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Native => "native",
            Self::Erc20 => "erc20",
        }
    }
}

/// `unit` may be written as a TOML integer or a decimal string (u128 range).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum UnitValue {
    /// TOML integer.
    Int(u64),
    /// Decimal string.
    Str(String),
}

impl UnitValue {
    /// Parses to a positive u128, or `None`.
    pub fn parse(&self) -> Option<u128> {
        let v = match self {
            Self::Int(n) => Some(u128::from(*n)),
            Self::Str(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
                s.parse::<u128>().ok()
            }
            Self::Str(_) => None,
        };
        v.filter(|v| *v > 0)
    }
}

/// One `[[assets]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetConfig {
    /// `[a-z0-9-]{1,16}`, unique.
    pub id: String,
    /// Asset kind.
    pub kind: AssetKind,
    /// Display symbol.
    pub symbol: String,
    /// Token decimals (native/erc20, informational for clients).
    #[serde(default)]
    pub decimals: Option<u8>,
    /// Base units per chip (native/erc20).
    #[serde(default)]
    pub unit: Option<UnitValue>,
    /// ERC-20 contract address.
    #[serde(default)]
    pub contract: Option<String>,
    /// EIP-155 id of the chain the asset lives on (required for native/erc20).
    #[serde(default)]
    pub chain: Option<u64>,
    /// SLIP-44 coin type of a native asset, used in its Payroof/CAIP-19 id
    /// (`eip155:<chain>/slip44:<n>`): 60 for ETH (the default), 966 for POL,
    /// 714 for BNB. Native assets only.
    #[serde(default)]
    pub slip44: Option<u32>,
    /// Chips credited once at account creation (play only).
    #[serde(default)]
    pub starting_balance: u64,
    /// Minimum chips per withdrawal.
    #[serde(default = "default_min_withdrawal")]
    pub min_withdrawal: u64,
    /// Maximum chips per withdrawal.
    #[serde(default = "default_max_withdrawal")]
    pub max_withdrawal: u64,
    /// Chips kept by the house per withdrawal.
    #[serde(default)]
    pub withdrawal_fee: u64,
}

fn default_min_withdrawal() -> u64 {
    1
}
fn default_max_withdrawal() -> u64 {
    MAX_CHIPS / 4
}

impl AssetConfig {
    /// Base units per chip; `0` for play assets or an invalid value.
    pub fn unit_value(&self) -> u128 {
        self.unit.as_ref().and_then(UnitValue::parse).unwrap_or(0)
    }

    /// Whether the asset lives on chain (can be deposited and withdrawn).
    pub fn is_onchain(&self) -> bool {
        matches!(self.kind, AssetKind::Native | AssetKind::Erc20)
    }

    /// Lowercase `0x` contract address for ERC-20 assets.
    pub fn contract_address(&self) -> Option<alloy_primitives::Address> {
        self.contract
            .as_deref()
            .and_then(|c| address::parse_address(c).ok())
    }

    /// SLIP-44 coin type of a native asset ([`DEFAULT_SLIP44`] unless set).
    pub fn slip44_code(&self) -> u32 {
        self.slip44.unwrap_or(DEFAULT_SLIP44)
    }

    /// Payroof/CAIP-19 asset identifier on the asset's chain.
    pub fn caip19(&self) -> Option<String> {
        let chain_id = self.chain?;
        match self.kind {
            AssetKind::Play => None,
            AssetKind::Native => Some(format!("eip155:{chain_id}/slip44:{}", self.slip44_code())),
            AssetKind::Erc20 => self
                .contract_address()
                .map(|a| format!("eip155:{chain_id}/erc20:{}", address::to_lower_hex(&a))),
        }
    }
}

/// `start` mode of a tournament template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartMode {
    /// Start when `max_entrants` are registered.
    #[default]
    Full,
}

/// One `[[lobby.cash]]` preset.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CashPreset {
    /// Unique display name.
    pub name: String,
    /// Asset id.
    pub asset: String,
    /// Seats per table.
    pub seats: u8,
    /// Small blind in chips.
    pub small_blind: u64,
    /// Big blind in chips.
    pub big_blind: u64,
    /// Minimum buy-in.
    pub min_buy_in: u64,
    /// Maximum buy-in.
    pub max_buy_in: u64,
    /// Keep at least this many tables with a free seat.
    #[serde(default = "default_min_open")]
    pub min_open: u32,
    /// Rake in basis points for this preset instead of `rake.bps`.
    #[serde(default)]
    pub rake_bps: Option<u16>,
    /// Rake cap in big blinds for this preset instead of `rake.cap_big_blinds`
    /// (0 = no cap).
    #[serde(default)]
    pub rake_cap_big_blinds: Option<u64>,
}

fn default_min_open() -> u32 {
    1
}

/// One `[[lobby.tournaments]]` template.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TournamentTemplate {
    /// Unique display name.
    pub name: String,
    /// Asset id.
    pub asset: String,
    /// Entry fee in chips (the whole fee goes to the prize pool).
    pub entry_fee: u64,
    /// House fee in chips, charged on top of `entry_fee` ("100+10"); it
    /// becomes house revenue when the tournament starts.
    #[serde(default)]
    pub fee: u64,
    /// Fewest entrants the tournament needs (at least 2, at most
    /// `max_entrants`). Lobby tournaments have no owner and start only when
    /// full, so it does not change when they start; it is the lower bound that
    /// the engine configuration is validated against.
    pub min_entrants: u32,
    /// Maximum entrants; above 9 the tournament is multi-table.
    pub max_entrants: u32,
    /// Starting stack in chips.
    pub starting_stack: u64,
    /// Seconds per blind level.
    pub level_secs: u64,
    /// `[small, big]` pairs, one per level.
    pub blinds: Vec<[u64; 2]>,
    /// Prize shares in basis points, first place first; must sum to 10000.
    pub payouts_bps: Vec<u32>,
    /// Start rule.
    #[serde(default)]
    pub start: StartMode,
}

/// `[lobby]` section.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LobbyConfig {
    /// Cash table presets.
    pub cash: Vec<CashPreset>,
    /// Recurring tournament templates.
    pub tournaments: Vec<TournamentTemplate>,
}

impl LobbyConfig {
    /// The lobby of a config without `[lobby]`: one rake-free 6-max play-chip
    /// table when the room has the `play` asset, otherwise nothing.
    pub fn starter(assets: &[AssetConfig]) -> Self {
        let play = assets
            .iter()
            .any(|a| a.id == "play" && a.kind == AssetKind::Play);
        let cash = play.then(|| CashPreset {
            name: "Play 6-max 5/10".into(),
            asset: "play".into(),
            seats: 6,
            small_blind: 5,
            big_blind: 10,
            min_buy_in: 200,
            max_buy_in: 1000,
            min_open: default_min_open(),
            rake_bps: Some(0),
            rake_cap_big_blinds: Some(0),
        });
        Self {
            cash: cash.into_iter().collect(),
            tournaments: Vec::new(),
        }
    }
}

fn default_assets() -> Vec<AssetConfig> {
    vec![AssetConfig {
        id: "play".into(),
        kind: AssetKind::Play,
        symbol: "PLAY".into(),
        decimals: None,
        unit: None,
        contract: None,
        chain: None,
        slip44: None,
        starting_balance: 10_000,
        min_withdrawal: default_min_withdrawal(),
        max_withdrawal: default_max_withdrawal(),
        withdrawal_fee: 0,
    }]
}

/// Whole `nlh.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// `[server]`.
    pub server: ServerConfig,
    /// `[database]`.
    pub database: DatabaseConfig,
    /// `[accounts]`.
    pub accounts: AccountsConfig,
    /// `[referrals]`.
    pub referrals: ReferralsConfig,
    /// `[games]`.
    pub games: GamesConfig,
    /// `[fair_play]`.
    pub fair_play: FairPlayConfig,
    /// `[rake]`.
    pub rake: RakeConfig,
    /// `[tournaments]`.
    pub tournaments: TournamentsConfig,
    /// `[websocket]`.
    pub websocket: WebsocketConfig,
    /// `[altcha]`.
    pub altcha: AltchaConfig,
    /// `[history]`.
    pub history: HistoryConfig,
    /// `[[chains]]`, at least one with native/erc20 assets.
    pub chains: Vec<ChainConfig>,
    /// `[payroof]`, required with native/erc20 assets.
    pub payroof: Option<PayroofConfig>,
    /// `[payout]`.
    pub payout: PayoutConfig,
    /// `[withdrawals]`.
    pub withdrawals: WithdrawalsConfig,
    /// `[[assets]]`; defaults to a single `play` asset when absent.
    #[serde(default = "default_assets")]
    pub assets: Vec<AssetConfig>,
    /// `[prices]`: optional display-only USD quotes.
    pub prices: PricesConfig,
    /// `[lobby]`.
    pub lobby: LobbyConfig,
    /// `[room]`: the room's name, logo and look in the web client.
    pub room: RoomConfig,
    /// `[voice]`: table voice and video chat through the SFU.
    pub voice: VoiceConfig,
    /// `[oauth]`: OAuth 2.1 for MCP clients.
    pub oauth: OauthConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            database: DatabaseConfig::default(),
            accounts: AccountsConfig::default(),
            referrals: ReferralsConfig::default(),
            games: GamesConfig::default(),
            fair_play: FairPlayConfig::default(),
            rake: RakeConfig::default(),
            tournaments: TournamentsConfig::default(),
            websocket: WebsocketConfig::default(),
            altcha: AltchaConfig::default(),
            history: HistoryConfig::default(),
            chains: Vec::new(),
            payroof: None,
            payout: PayoutConfig::default(),
            withdrawals: WithdrawalsConfig::default(),
            assets: default_assets(),
            prices: PricesConfig::default(),
            lobby: LobbyConfig::starter(&default_assets()),
            room: RoomConfig::default(),
            voice: VoiceConfig::default(),
            oauth: OauthConfig::default(),
        }
    }
}

struct Errs(Vec<ConfigError>);

impl Errs {
    fn push(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.0.push(ConfigError {
            key: key.into(),
            message: message.into(),
        });
    }
    /// Requires `value >= 1` (key names the field).
    fn positive(&mut self, key: &str, value: u64) {
        if value == 0 {
            self.push(key, "must be greater than 0");
        }
    }
    fn chips(&mut self, key: &str, value: u64) {
        if value > MAX_CHIPS {
            self.push(key, format!("must not exceed {MAX_CHIPS}"));
        }
    }
}

pub(crate) fn valid_asset_id(id: &str) -> bool {
    (1..=16).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_http_url(s: &str) -> bool {
    (s.starts_with("http://") || s.starts_with("https://"))
        && s.len() > 8
        && !s.contains(char::is_whitespace)
}

impl Config {
    /// Parses TOML (strict) and normalizes contract addresses to lowercase.
    /// Does not validate; call [`Config::validate`].
    ///
    /// Without a `[lobby]` table the room gets [`LobbyConfig::starter`], so a
    /// fresh server has a table to sit at; any `[lobby]` (even empty) opts out.
    pub fn from_toml_str(text: &str) -> Result<Self, LoadError> {
        let parse = |e: toml::de::Error| LoadError::Parse(e.to_string());
        let table: toml::Table = toml::from_str(text).map_err(parse)?;
        let has_lobby = table.contains_key("lobby");
        let mut cfg: Self = toml::from_str(text).map_err(parse)?;
        if !has_lobby {
            cfg.lobby = LobbyConfig::starter(&cfg.assets);
        }
        cfg.normalize();
        Ok(cfg)
    }

    fn normalize(&mut self) {
        for a in &mut self.assets {
            if let Some(c) = a.contract.as_mut()
                && let Ok(addr) = address::parse_address(c)
            {
                *c = address::to_lower_hex(&addr);
            }
        }
    }

    /// Resolves and loads the configuration.
    ///
    /// Precedence for the file: `cli_path`, env `NLH_CONFIG`, `nlh.toml` if it
    /// exists, else built-in defaults. `NLH_BIND` overrides `server.bind` and
    /// `NLH_VOICE_PUBLIC_ADDR` overrides `voice.public_addr`.
    /// The result is validated.
    pub fn load(
        cli_path: Option<&Path>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, LoadError> {
        let path = cli_path
            .map(Path::to_path_buf)
            .or_else(|| env(ENV_CONFIG).filter(|s| !s.is_empty()).map(PathBuf::from))
            .or_else(|| {
                let p = PathBuf::from(DEFAULT_CONFIG_FILE);
                p.exists().then_some(p)
            });
        let mut cfg = match path {
            Some(p) => {
                let text = fs::read_to_string(&p).map_err(|source| LoadError::Read {
                    path: p.clone(),
                    source,
                })?;
                Self::from_toml_str(&text)?
            }
            None => Self::default(),
        };
        if let Some(bind) = env(ENV_BIND).filter(|s| !s.is_empty()) {
            cfg.server.bind = bind;
        }
        if let Some(addr) = env(ENV_VOICE_PUBLIC_ADDR).filter(|s| !s.trim().is_empty()) {
            cfg.voice.public_addr = Some(addr.trim().parse().map_err(|_| {
                LoadError::Parse(format!(
                    "{ENV_VOICE_PUBLIC_ADDR} must be an IP address and UDP port such as 203.0.113.7:3478"
                ))
            })?);
        }
        cfg.validate()?;
        Ok(cfg)
    }

    /// Looks an asset up by id.
    pub fn asset(&self, id: &str) -> Option<&AssetConfig> {
        self.assets.iter().find(|a| a.id == id)
    }

    /// A configured chain by EIP-155 id.
    pub fn chain(&self, id: u64) -> Option<&ChainConfig> {
        self.chains.iter().find(|c| c.id == id)
    }

    /// A configured chain by CAIP-2 id (`eip155:<id>`).
    pub fn chain_by_caip2(&self, caip2: &str) -> Option<&ChainConfig> {
        self.chains.iter().find(|c| c.caip2() == caip2)
    }

    /// The chain of an on-chain asset.
    pub fn asset_chain(&self, asset: &AssetConfig) -> Option<&ChainConfig> {
        asset.chain.and_then(|id| self.chain(id))
    }

    /// Whether any native/erc20 asset is configured.
    pub fn has_onchain_assets(&self) -> bool {
        self.assets.iter().any(AssetConfig::is_onchain)
    }

    /// Checks every key and cross-section constraint; collects all problems.
    pub fn validate(&self) -> Result<(), ConfigErrors> {
        let mut e = Errs(Vec::new());
        self.validate_sections(&mut e);
        self.validate_assets(&mut e);
        self.prices.validate(self, &mut e);
        self.validate_lobby(&mut e);
        self.room.validate(&mut e);
        self.voice.validate(&mut e);
        self.oauth.validate(&self.server, &mut e);
        if e.0.is_empty() {
            Ok(())
        } else {
            Err(ConfigErrors(e.0))
        }
    }

    fn validate_sections(&self, e: &mut Errs) {
        let s = &self.server;
        if s.bind.parse::<SocketAddr>().is_err() {
            e.push(
                "server.bind",
                "must be a socket address such as 127.0.0.1:8080",
            );
        }
        e.positive("server.request_timeout_secs", s.request_timeout_secs);
        e.positive("server.max_body_bytes", s.max_body_bytes as u64);
        e.positive("server.max_inflight", s.max_inflight as u64);
        if !(1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&s.max_tcp_connections) {
            e.push("server.max_tcp_connections", "outside semaphore capacity");
        }
        e.positive("server.max_turn_waiters", s.max_turn_waiters as u64);
        e.positive(
            "server.max_tcp_connections_per_ip",
            s.max_tcp_connections_per_ip as u64,
        );
        e.positive("server.requests_per_minute", s.requests_per_minute.into());
        e.positive("server.signups_per_minute", s.signups_per_minute.into());
        e.positive("server.signups_per_hour", s.signups_per_hour.into());
        e.positive("server.expensive_per_minute", s.expensive_per_minute.into());
        e.positive("server.share_per_minute", s.share_per_minute.into());
        if !(1..=32).contains(&s.max_share_jobs) {
            e.push("server.max_share_jobs", "must be between 1 and 32");
        }
        e.positive(
            "server.auth_failures_per_minute",
            s.auth_failures_per_minute.into(),
        );
        validate_cors_origins(&s.cors_origins, e);
        if let Some(url) = &s.public_url
            && !is_origin(url)
        {
            e.push(
                "server.public_url",
                "must be an origin such as https://api.example.com (no path or trailing slash)",
            );
        }
        if let Some(url) = &s.web_url
            && !is_origin(url)
        {
            e.push(
                "server.web_url",
                "must be an origin such as https://play.example.com (no path or trailing slash)",
            );
        }
        for (i, p) in s.trusted_proxies.iter().enumerate() {
            if p.parse::<IpNet>().is_err() {
                e.push(
                    format!("server.trusted_proxies[{i}]"),
                    "must be an IP address or CIDR block such as 172.30.53.2/32",
                );
            }
        }
        if self.database.path.trim().is_empty() {
            e.push("database.path", "must not be empty");
        }
        e.positive("database.busy_timeout_ms", self.database.busy_timeout_ms);
        e.positive("accounts.max_accounts", self.accounts.max_accounts);
        if !(1..=256).contains(&self.accounts.max_name_bytes) {
            e.push("accounts.max_name_bytes", "must be between 1 and 256");
        }
        let g = &self.games;
        e.positive("games.max_tables", g.max_tables as u64);
        e.positive("games.max_tournaments", g.max_tournaments as u64);
        e.positive("games.turn_timeout_secs", g.turn_timeout_secs);
        if g.showdown_delay_ms < g.hand_delay_ms {
            e.push(
                "games.showdown_delay_ms",
                "must not be shorter than games.hand_delay_ms",
            );
        }
        e.positive("games.max_missed_turns", g.max_missed_turns.into());
        e.positive("games.tick_ms", g.tick_ms);
        e.positive("games.idle_table_secs", g.idle_table_secs);
        e.positive("games.finished_retention_secs", g.finished_retention_secs);
        e.positive(
            "games.max_games_per_account",
            g.max_games_per_account as u64,
        );
        e.positive(
            "fair_play.max_cash_tables",
            self.fair_play.max_cash_tables.into(),
        );

        if u64::from(self.referrals.inviter_bps) + u64::from(self.referrals.friend_bps)
            > BASIS_POINTS
        {
            e.push(
                "referrals",
                "inviter_bps + friend_bps must be at most 10000",
            );
        }
        if u64::from(self.rake.bps) > BASIS_POINTS {
            e.push("rake.bps", "must be at most 10000");
        }
        if u64::from(self.tournaments.fee_bps) > BASIS_POINTS {
            e.push("tournaments.fee_bps", "must be at most 10000");
        }
        e.positive(
            "tournaments.inactivity_timeout_secs",
            self.tournaments.inactivity_timeout_secs,
        );
        e.positive("accounts.max_notes", self.accounts.max_notes);
        e.positive("accounts.max_agent_keys", self.accounts.max_agent_keys);
        if !(1..=65_536).contains(&self.accounts.max_note_bytes) {
            e.push("accounts.max_note_bytes", "must be between 1 and 65536");
        }
        let a = &self.altcha;
        if !(ALTCHA_MIN_NUMBER..=ALTCHA_MAX_NUMBER).contains(&a.max_number) {
            e.push(
                "altcha.max_number",
                format!("must be between {ALTCHA_MIN_NUMBER} and {ALTCHA_MAX_NUMBER}"),
            );
        }
        if !ALTCHA_EXPIRES_SECS.contains(&a.expires_secs) {
            e.push(
                "altcha.expires_secs",
                format!(
                    "must be between {} and {}",
                    ALTCHA_EXPIRES_SECS.start(),
                    ALTCHA_EXPIRES_SECS.end()
                ),
            );
        }
        if !(1..=ALTCHA_MAX_PENDING_LIMIT).contains(&a.max_pending) {
            e.push(
                "altcha.max_pending",
                format!("must be between 1 and {ALTCHA_MAX_PENDING_LIMIT}"),
            );
        }
        if a.max_escalation > 16 {
            e.push("altcha.max_escalation", "must be at most 16".to_owned());
        }
        e.positive("altcha.escalation_window_secs", a.escalation_window_secs);
        if self.history.reveal_after_secs < MIN_REVEAL_AFTER_SECS {
            e.push(
                "history.reveal_after_secs",
                format!("must be at least {MIN_REVEAL_AFTER_SECS}"),
            );
        }
        let w = &self.websocket;
        e.positive("websocket.max_connections", w.max_connections as u64);
        e.positive("websocket.max_subscriptions", w.max_subscriptions as u64);
        e.positive(
            "websocket.max_connections_per_ip",
            w.max_connections_per_ip as u64,
        );
        e.positive("websocket.max_ops_per_minute", w.max_ops_per_minute.into());
        e.positive(
            "websocket.max_tickets_per_account",
            w.max_tickets_per_account as u64,
        );
        e.positive("websocket.ping_interval_secs", w.ping_interval_secs);
        e.positive("websocket.max_missed_pongs", w.max_missed_pongs.into());
        e.positive("websocket.ticket_ttl_secs", w.ticket_ttl_secs);
        e.positive("websocket.max_message_bytes", w.max_message_bytes as u64);

        let mut chain_ids = HashSet::new();
        for (i, c) in self.chains.iter().enumerate() {
            let k = |f: &str| format!("chains[{i}].{f}");
            e.positive(&k("id"), c.id);
            if !chain_ids.insert(c.id) {
                e.push(k("id"), format!("duplicate chain id {}", c.id));
            }
            if c.name.as_deref().is_some_and(|n| {
                n.trim().is_empty() || n.len() > 32 || n.chars().any(char::is_control)
            }) {
                e.push(k("name"), "must be 1 to 32 printable characters");
            }
            if !valid_http_url(&c.rpc_url) {
                e.push(k("rpc_url"), "must be an http:// or https:// URL");
            }
            if let Some(url) = &c.explorer_url
                && !is_https_origin(url)
            {
                e.push(
                    k("explorer_url"),
                    "must be an https origin such as https://etherscan.io (no path or trailing slash)",
                );
            }
            e.positive(&k("confirmations"), c.confirmations);
            e.positive(&k("rpc_timeout_secs"), c.rpc_timeout_secs);
            let (cap, tip) = (
                c.max_fee_per_gas(&self.payout),
                c.priority_fee(&self.payout),
            );
            if cap == 0 {
                e.push(k("max_fee_per_gas_gwei"), "must be greater than 0");
            }
            if tip > cap {
                e.push(
                    k("priority_fee_gwei"),
                    "must not exceed max_fee_per_gas_gwei",
                );
            }
        }
        if let Some(p) = &self.payroof {
            if !valid_http_url(&p.origin) || p.origin.ends_with('/') {
                e.push(
                    "payroof.origin",
                    "must be an http(s) URL without trailing slash",
                );
            }
            let ok = !p.project.is_empty()
                && p.project
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
            if !ok || p.project == "." || p.project == ".." {
                e.push(
                    "payroof.project",
                    "must be non-empty and contain only [A-Za-z0-9._~-]",
                );
            }
            e.positive("payroof.timeout_secs", p.timeout_secs);
            e.positive("payroof.webhook_tolerance_secs", p.webhook_tolerance_secs);
        }
        let p = &self.payout;
        e.positive("payout.poll_interval_ms", p.poll_interval_ms);
        if p.max_fee_per_gas_gwei.wei() == 0 {
            e.push("payout.max_fee_per_gas_gwei", "must be greater than 0");
        }
        if p.priority_fee_gwei > p.max_fee_per_gas_gwei {
            e.push(
                "payout.priority_fee_gwei",
                "must not exceed max_fee_per_gas_gwei",
            );
        }
        if p.native_gas_limit < 21_000 {
            e.push("payout.native_gas_limit", "must be at least 21000");
        }
        if p.erc20_gas_limit < 21_000 {
            e.push("payout.erc20_gas_limit", "must be at least 21000");
        }
        e.positive("payout.max_pending", p.max_pending.into());
        let w = &self.withdrawals;
        if u64::from(w.playthrough_bps) > BASIS_POINTS {
            e.push("withdrawals.playthrough_bps", "must be at most 10000");
        }
        for (key, secs) in [
            ("withdrawals.delay_secs", w.delay_secs),
            (
                "withdrawals.new_address_delay_secs",
                w.new_address_delay_secs,
            ),
        ] {
            if secs > MAX_WITHDRAWAL_DELAY_SECS {
                e.push(key, "must be at most 2592000 (30 days)");
            }
        }
    }

    fn validate_assets(&self, e: &mut Errs) {
        if self.assets.is_empty() {
            e.push("assets", "at least one asset is required");
        }
        let mut ids = HashSet::new();
        let mut contracts = HashSet::new();
        let mut natives = HashSet::new();
        for (i, a) in self.assets.iter().enumerate() {
            let k = |f: &str| format!("assets[{i}].{f}");
            if !valid_asset_id(&a.id) {
                e.push(k("id"), "must match [a-z0-9-]{1,16}");
            } else if !ids.insert(a.id.as_str()) {
                e.push(k("id"), format!("duplicate asset id \"{}\"", a.id));
            }
            if a.symbol.is_empty() || a.symbol.len() > 12 || a.symbol.chars().any(char::is_control)
            {
                e.push(k("symbol"), "must be 1 to 12 printable characters");
            }
            match a.kind {
                AssetKind::Play => {
                    e.chips(&k("starting_balance"), a.starting_balance);
                    for (set, field) in [
                        (a.unit.is_some(), "unit"),
                        (a.contract.is_some(), "contract"),
                        (a.decimals.is_some(), "decimals"),
                        (a.chain.is_some(), "chain"),
                        (a.slip44.is_some(), "slip44"),
                    ] {
                        if set {
                            e.push(k(field), "not allowed for kind \"play\"");
                        }
                    }
                }
                AssetKind::Native | AssetKind::Erc20 => {
                    if a.starting_balance != 0 {
                        e.push(k("starting_balance"), "only allowed for kind \"play\"");
                    }
                    let unit = match &a.unit {
                        None => {
                            e.push(k("unit"), "is required (base units per chip)");
                            0
                        }
                        Some(u) => u.parse().unwrap_or_else(|| {
                            e.push(k("unit"), "must be a positive integer");
                            0
                        }),
                    };
                    match a.decimals {
                        None => e.push(k("decimals"), "is required"),
                        Some(d) if d > 36 => e.push(k("decimals"), "must be at most 36"),
                        Some(_) => {}
                    }
                    if a.min_withdrawal == 0 {
                        e.push(k("min_withdrawal"), "must be greater than 0");
                    }
                    e.chips(&k("max_withdrawal"), a.max_withdrawal);
                    if a.min_withdrawal > a.max_withdrawal {
                        e.push(k("min_withdrawal"), "must not exceed max_withdrawal");
                    }
                    e.chips(&k("withdrawal_fee"), a.withdrawal_fee);
                    if a.max_withdrawal
                        .checked_add(a.withdrawal_fee)
                        .is_none_or(|t| t > MAX_CHIPS)
                    {
                        e.push(
                            k("withdrawal_fee"),
                            "max_withdrawal + withdrawal_fee must not exceed i64::MAX",
                        );
                    }
                    if unit > 0 && u128::from(a.max_withdrawal).checked_mul(unit).is_none() {
                        e.push(k("unit"), "max_withdrawal * unit overflows 128 bits");
                    }
                    match a.chain {
                        None => e.push(k("chain"), "is required for kind \"native\" and \"erc20\""),
                        Some(id) if self.chain(id).is_none() => {
                            e.push(k("chain"), format!("unknown chain {id}"));
                        }
                        Some(_) => {}
                    }
                    if a.kind == AssetKind::Native {
                        if !natives.insert(a.chain) {
                            e.push(k("kind"), "only one native asset per chain is allowed");
                        }
                        if a.contract.is_some() {
                            e.push(k("contract"), "not allowed for kind \"native\"");
                        }
                    } else {
                        if a.slip44.is_some() {
                            e.push(k("slip44"), "only allowed for kind \"native\"");
                        }
                        match a.contract.as_deref().map(address::parse_address) {
                            None => e.push(k("contract"), "is required for kind \"erc20\""),
                            Some(Err(err)) => e.push(k("contract"), err.to_string()),
                            Some(Ok(addr)) => {
                                if !contracts.insert((a.chain, addr)) {
                                    e.push(k("contract"), "duplicate contract address");
                                }
                            }
                        }
                    }
                }
            }
        }
        if self.has_onchain_assets() {
            if self.chains.is_empty() {
                e.push(
                    "chains",
                    "at least one [[chains]] entry is required when a native or erc20 asset is configured",
                );
            }
            if self.payroof.is_none() {
                e.push(
                    "payroof",
                    "section is required when a native or erc20 asset is configured",
                );
            }
        }
    }

    fn validate_lobby(&self, e: &mut Errs) {
        let mut names = HashSet::new();
        let mut game_ids = HashSet::new();
        for (i, c) in self.lobby.cash.iter().enumerate() {
            let before = e.0.len();
            let k = |f: &str| format!("lobby.cash[{i}].{f}");
            if c.name.trim().is_empty() {
                e.push(k("name"), "must not be empty");
            } else if !names.insert(c.name.as_str()) {
                e.push(k("name"), "duplicate name");
            } else {
                // The name doubles as the game's URL id (GET /v1/games/{id}).
                let id = ids::slug(&c.name);
                if id.is_empty() {
                    e.push(k("name"), "must contain a letter or digit");
                } else if ids::is_table_game_id(&id) {
                    e.push(
                        k("name"),
                        format!(
                            "its game id \"{id}\" looks like the id of a user-created game \
                             (…-N-N-Nmax-N-N); rename the preset"
                        ),
                    );
                } else if !game_ids.insert(id.clone()) {
                    e.push(
                        k("name"),
                        format!("its game id \"{id}\" is already taken by another preset"),
                    );
                }
            }
            if self.asset(&c.asset).is_none() {
                e.push(k("asset"), format!("unknown asset \"{}\"", c.asset));
            }
            if !(2..=MAX_SEATS).contains(&c.seats) {
                e.push(k("seats"), format!("must be between 2 and {MAX_SEATS}"));
            }
            e.positive(&k("small_blind"), c.small_blind);
            if c.big_blind <= c.small_blind {
                e.push(k("big_blind"), "must be greater than small_blind");
            }
            e.chips(&k("big_blind"), c.big_blind);
            if c.min_buy_in < c.big_blind {
                e.push(k("min_buy_in"), "must be at least big_blind");
            }
            if c.min_buy_in > c.max_buy_in {
                e.push(k("min_buy_in"), "must not exceed max_buy_in");
            }
            e.chips(&k("max_buy_in"), c.max_buy_in);
            if let Some(bps) = c.rake_bps
                && u64::from(bps) > BASIS_POINTS
            {
                e.push(k("rake_bps"), "must be at most 10000");
            }
            if e.0.len() == before
                && let Err(err) = crate::games::cash_config(c, &self.rake)
            {
                e.push(format!("lobby.cash[{i}]"), err.to_string());
            }
        }
        let open: u64 = self.lobby.cash.iter().map(|c| u64::from(c.min_open)).sum();
        if open > self.games.max_tables as u64 {
            e.push(
                "lobby.cash",
                "the sum of min_open must not exceed games.max_tables",
            );
        }
        if self.lobby.tournaments.len() > self.games.max_tournaments {
            e.push(
                "lobby.tournaments",
                "the number of templates must not exceed games.max_tournaments",
            );
        }
        let mut names = HashSet::new();
        for (i, t) in self.lobby.tournaments.iter().enumerate() {
            let before = e.0.len();
            let k = |f: &str| format!("lobby.tournaments[{i}].{f}");
            if t.name.trim().is_empty() {
                e.push(k("name"), "must not be empty");
            } else if !names.insert(t.name.as_str()) {
                e.push(k("name"), "duplicate name");
            }
            if self.asset(&t.asset).is_none() {
                e.push(k("asset"), format!("unknown asset \"{}\"", t.asset));
            }
            if t.min_entrants < 2 {
                e.push(k("min_entrants"), "must be at least 2");
            }
            if t.min_entrants > t.max_entrants {
                e.push(k("min_entrants"), "must not exceed max_entrants");
            }
            if t.max_entrants > MAX_ENTRANTS_LIMIT {
                e.push(
                    k("max_entrants"),
                    format!("must not exceed {MAX_ENTRANTS_LIMIT}"),
                );
            }
            e.positive(&k("starting_stack"), t.starting_stack);
            e.chips(&k("starting_stack"), t.starting_stack);
            e.positive(&k("level_secs"), t.level_secs);
            let pool = u128::from(t.entry_fee) * u128::from(t.max_entrants);
            if pool > u128::from(MAX_CHIPS) {
                e.push(
                    k("entry_fee"),
                    "entry_fee * max_entrants must not exceed i64::MAX",
                );
            }
            let buy_ins =
                (u128::from(t.entry_fee) + u128::from(t.fee)) * u128::from(t.max_entrants);
            if buy_ins > u128::from(MAX_CHIPS) {
                e.push(
                    k("fee"),
                    "(entry_fee + fee) * max_entrants must not exceed i64::MAX",
                );
            }
            let stacks = u128::from(t.starting_stack) * u128::from(t.max_entrants);
            if stacks > u128::from(MAX_CHIPS) {
                e.push(
                    k("starting_stack"),
                    "starting_stack * max_entrants must not exceed i64::MAX",
                );
            }
            // One validator for templates and API-created tournaments.
            if t.blinds.is_empty() {
                e.push(k("blinds"), "must contain at least one level");
            } else if let Err((level, reason)) = check_blind_schedule(&t.blinds) {
                e.push(format!("lobby.tournaments[{i}].blinds[{level}]"), reason);
            }
            if t.payouts_bps.is_empty() {
                e.push(k("payouts_bps"), "must contain at least one place");
            }
            if t.payouts_bps.contains(&0) {
                e.push(k("payouts_bps"), "every share must be greater than 0");
            }
            let sum: u64 = t.payouts_bps.iter().map(|b| u64::from(*b)).sum();
            if sum != 10_000 {
                e.push(k("payouts_bps"), format!("must sum to 10000 (got {sum})"));
            }
            if t.payouts_bps.len() as u64 > u64::from(t.max_entrants) {
                e.push(
                    k("payouts_bps"),
                    "must not have more places than max_entrants",
                );
            }
            if e.0.len() == before
                && let Err(err) = crate::games::tournament_config(t)
            {
                e.push(format!("lobby.tournaments[{i}]"), err.to_string());
            }
        }
    }
}

/// A secret string. `Debug` is redacted and there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The raw value; handle with care and never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Constant-time (digest based) comparison with a candidate.
    pub fn matches(&self, candidate: &str) -> bool {
        let a = Sha256::digest(self.0.as_bytes());
        let b = Sha256::digest(candidate.as_bytes());
        a.iter()
            .zip(b.iter())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// All secrets loaded from the environment; each is optional.
#[derive(Debug, Clone, Default)]
pub struct Secrets {
    /// `NLH_ADMIN_TOKEN`.
    pub admin_token: Option<Secret>,
    /// `NLH_PAYROOF_TOKEN`.
    pub payroof_token: Option<Secret>,
    /// `NLH_PAYROOF_WEBHOOK_SECRET` (validated `whsec_...`).
    pub payroof_webhook_secret: Option<Secret>,
    /// `NLH_PAYOUT_PRIVATE_KEY` (validated 0x hex).
    pub payout_private_key: Option<Secret>,
    /// `NLH_ALTCHA_HMAC_KEY` (at least [`ALTCHA_KEY_MIN_BYTES`] bytes); without
    /// it every process signs challenges with a random key of its own.
    pub altcha_hmac_key: Option<Secret>,
}

/// Reads one secret: `name` directly or the file named by `name_FILE`.
/// Setting both is an error; surrounding whitespace is trimmed; empty is an error.
pub fn read_secret(
    name: &'static str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Secret>, LoadError> {
    let err = |message: String| LoadError::Secret { name, message };
    let direct = env(name);
    let file = env(&format!("{name}_FILE"));
    let raw = match (direct, file) {
        (None, None) => return Ok(None),
        (Some(_), Some(_)) => {
            return Err(err(format!("set either {name} or {name}_FILE, not both")));
        }
        (Some(v), None) => v,
        (None, Some(path)) => fs::read_to_string(&path)
            .map_err(|e| err(format!("cannot read {name}_FILE ({path}): {}", e.kind())))?,
    };
    let v = raw.trim();
    if v.is_empty() {
        return Err(err("is empty".into()));
    }
    Ok(Some(Secret::new(v)))
}

impl Secrets {
    /// Loads and format-checks all secrets.
    pub fn load(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, LoadError> {
        let webhook = read_secret(ENV_PAYROOF_WEBHOOK_SECRET, env)?;
        if let Some(w) = &webhook {
            WebhookKey::parse(w).map_err(|e| LoadError::Secret {
                name: ENV_PAYROOF_WEBHOOK_SECRET,
                message: e.to_string(),
            })?;
        }
        let key = read_secret(ENV_PAYOUT_PRIVATE_KEY, env)?;
        if let Some(k) = &key {
            crate::chain::tx::parse_private_key(k.expose()).map_err(|e| LoadError::Secret {
                name: ENV_PAYOUT_PRIVATE_KEY,
                message: e.to_string(),
            })?;
        }
        let altcha = read_secret(ENV_ALTCHA_HMAC_KEY, env)?;
        if altcha
            .as_ref()
            .is_some_and(|k| k.expose().len() < ALTCHA_KEY_MIN_BYTES)
        {
            return Err(LoadError::Secret {
                name: ENV_ALTCHA_HMAC_KEY,
                message: format!("must be at least {ALTCHA_KEY_MIN_BYTES} bytes"),
            });
        }
        let admin = read_secret(ENV_ADMIN_TOKEN, env)?;
        if admin
            .as_ref()
            .is_some_and(|k| k.expose().len() < ADMIN_TOKEN_MIN_BYTES)
        {
            return Err(LoadError::Secret {
                name: ENV_ADMIN_TOKEN,
                message: format!("must be at least {ADMIN_TOKEN_MIN_BYTES} bytes"),
            });
        }
        Ok(Self {
            altcha_hmac_key: altcha,
            admin_token: admin,
            payroof_token: read_secret(ENV_PAYROOF_TOKEN, env)?,
            payroof_webhook_secret: webhook,
            payout_private_key: key,
        })
    }

    /// Cross-checks secrets against the configuration: with on-chain assets the
    /// Payroof token and webhook secret are mandatory. A missing payout key only
    /// disables the payout worker (see [`Secrets::payout_active`]).
    pub fn check(&self, cfg: &Config) -> Result<(), ConfigErrors> {
        let mut e = Errs(Vec::new());
        if cfg.has_onchain_assets() {
            if self.payroof_token.is_none() {
                e.push(
                    ENV_PAYROOF_TOKEN,
                    "is required when a native or erc20 asset is configured",
                );
            }
            if self.payroof_webhook_secret.is_none() {
                e.push(
                    ENV_PAYROOF_WEBHOOK_SECRET,
                    "is required when a native or erc20 asset is configured",
                );
            }
        }
        if e.0.is_empty() {
            Ok(())
        } else {
            Err(ConfigErrors(e.0))
        }
    }

    /// Whether the payout worker should run.
    pub fn payout_active(&self, cfg: &Config) -> bool {
        cfg.payout.enabled && !cfg.chains.is_empty() && self.payout_private_key.is_some()
    }
}

/// Whether `origin` is a serialized origin (`scheme://host[:port]`, http or
/// https, lowercase host, no path), as browsers send it in `Origin`.
fn is_https_origin(origin: &str) -> bool {
    origin.starts_with("https://") && is_origin(origin)
}

fn is_origin(origin: &str) -> bool {
    origin
        .split_once("://")
        .filter(|(scheme, _)| matches!(*scheme, "http" | "https"))
        .is_some_and(|(_, authority)| {
            !authority.is_empty()
                && !authority.ends_with(':')
                && authority.bytes().all(|b| {
                    b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
                })
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../nlh.example.toml");
    const KEY: &str = "0x4c0883a69102937d6231471b5dbb6204fe5129617082792ae468d01a3f362318";

    fn example() -> Config {
        Config::from_toml_str(EXAMPLE).expect("example parses")
    }

    #[test]
    fn client_links_keep_path_and_hash_referrals_distinct() {
        let web = "https://play.example.com/profile?123";
        let api = Some("https://api.example.com");
        let link = |routing: WebRouting, api| {
            routing
                .client_link(reqwest::Url::parse(web).unwrap(), api)
                .to_string()
        };
        assert_eq!(
            link(WebRouting::Path, api),
            "https://play.example.com/profile?123&server=https%3A%2F%2Fapi.example.com"
        );
        assert_eq!(
            link(WebRouting::Path, Some("https://play.example.com")),
            web
        );
        assert_eq!(
            link(WebRouting::Hash, api),
            "https://play.example.com/?server=https%3A%2F%2Fapi.example.com#/profile?123"
        );
    }

    fn keys(cfg: &Config) -> Vec<String> {
        cfg.validate()
            .err()
            .map(|e| e.0.into_iter().map(|c| format!("{c}")).collect())
            .unwrap_or_default()
    }

    fn has(cfg: &Config, needle: &str) -> bool {
        keys(cfg).iter().any(|k| k.contains(needle))
    }

    #[test]
    fn example_parses_and_validates() {
        let cfg = example();
        cfg.validate().expect("example is valid");
        let kinds: Vec<_> = cfg.assets.iter().map(|a| a.kind).collect();
        assert!(kinds.contains(&AssetKind::Play));
        assert!(kinds.contains(&AssetKind::Native));
        assert!(kinds.contains(&AssetKind::Erc20));
        assert!(!cfg.lobby.cash.is_empty() && !cfg.lobby.tournaments.is_empty());
        assert!(!cfg.chains.is_empty() && cfg.payroof.is_some());
    }

    #[test]
    fn example_offers_every_format_for_every_asset_and_network() {
        let cfg = example();
        // Network of a preset: its asset's chain id, `None` for play chips.
        let network = |asset: &str| cfg.asset(asset).and_then(|a| a.chain);
        let mut networks: Vec<Option<u64>> = cfg.chains.iter().map(|c| Some(c.id)).collect();
        networks.insert(0, None);
        assert_eq!(
            cfg.chains.iter().map(|c| c.id).collect::<Vec<_>>(),
            [1, 8453, 137, 42161, 56]
        );
        for net in networks {
            for seats in [2u8, 6, 9] {
                assert!(
                    cfg.lobby
                        .cash
                        .iter()
                        .any(|c| c.seats == seats && network(&c.asset) == net),
                    "no {seats}-seat cash preset on network {net:?}"
                );
            }
        }
        // A network having some table of each size is not enough: every listed
        // coin/token needs its own heads-up, 6-max, and full-ring quick-seat game.
        for asset in &cfg.assets {
            for seats in [2u8, 6, 9] {
                assert!(
                    cfg.lobby
                        .cash
                        .iter()
                        .any(|c| c.asset == asset.id && c.seats == seats),
                    "no {seats}-seat cash preset for {} ({})",
                    asset.symbol,
                    asset.id,
                );
            }
        }
        let stakes: HashSet<_> = cfg
            .lobby
            .cash
            .iter()
            .map(|c| (c.small_blind, c.big_blind))
            .collect();
        assert!(stakes.len() >= 6, "stakes should vary");

        let ts = &cfg.lobby.tournaments;
        for entrants in [2u32, 6, 9] {
            assert!(ts.iter().any(|t| t.max_entrants == entrants), "{entrants}");
        }
        for entrants in [18u32, 27, 45] {
            assert!(ts.iter().any(|t| t.max_entrants == entrants), "{entrants}");
        }
        assert!(ts.iter().any(|t| {
            cfg.asset(&t.asset)
                .is_some_and(|a| a.kind == AssetKind::Play)
        }));
        let onchain_networks: HashSet<_> = ts.iter().filter_map(|t| network(&t.asset)).collect();
        assert!(onchain_networks.len() >= 4, "{onchain_networks:?}");
        let speeds: HashSet<_> = ts.iter().map(|t| t.level_secs).collect();
        assert!(speeds.len() >= 3);
    }

    #[test]
    fn example_native_assets_use_their_slip44_coin_type() {
        let cfg = example();
        let caip = |id: &str| cfg.asset(id).and_then(AssetConfig::caip19);
        assert_eq!(caip("eth").as_deref(), Some("eip155:1/slip44:60"));
        assert_eq!(caip("eth-base").as_deref(), Some("eip155:8453/slip44:60"));
        assert_eq!(caip("pol").as_deref(), Some("eip155:137/slip44:966"));
        assert_eq!(caip("bnb").as_deref(), Some("eip155:56/slip44:714"));
        assert_eq!(
            caip("usdt").as_deref(),
            Some("eip155:1/erc20:0xdac17f958d2ee523a2206206994597c13d831ec7")
        );
        assert_eq!(
            caip("usdc-pol").as_deref(),
            Some("eip155:137/erc20:0x3c499c542cef5e3811e1192ce70d8cc03d5c3359")
        );
        for c in &cfg.chains {
            assert!(c.explorer_url.is_some(), "{} has an explorer", c.id);
        }
    }

    #[test]
    fn slip44_is_only_for_native_assets() {
        let mut cfg = example();
        let erc20 = cfg
            .assets
            .iter()
            .position(|a| a.kind == AssetKind::Erc20)
            .expect("erc20");
        cfg.assets[erc20].slip44 = Some(60);
        assert!(has(
            &cfg,
            &format!("assets[{erc20}].slip44: only allowed for kind \"native\"")
        ));

        let mut cfg = example();
        cfg.assets[0].slip44 = Some(60);
        assert!(has(&cfg, "assets[0].slip44: not allowed for kind \"play\""));

        let cfg = Config::from_toml_str(
            "payroof={}\n[[chains]]\nid=137\nrpc_url=\"http://node\"\n\
             [[assets]]\nid=\"pol\"\nkind=\"native\"\nchain=137\nsymbol=\"POL\"\ndecimals=18\nunit=1\nslip44=966\n",
        )
        .expect("parse");
        cfg.validate().expect("valid");
        assert_eq!(
            cfg.assets[0].caip19().as_deref(),
            Some("eip155:137/slip44:966")
        );
        let eth = Config::from_toml_str(
            "payroof={}\n[[chains]]\nid=1\nrpc_url=\"http://node\"\n\
             [[assets]]\nid=\"eth\"\nkind=\"native\"\nchain=1\nsymbol=\"ETH\"\ndecimals=18\nunit=1\n",
        )
        .expect("parse");
        assert_eq!(
            eth.assets[0].caip19().as_deref(),
            Some("eip155:1/slip44:60")
        );
    }

    #[test]
    fn explorer_url_is_a_plain_https_origin() {
        for good in ["https://etherscan.io", "https://explorer.example.com:8443"] {
            let mut cfg = example();
            cfg.chains[0].explorer_url = Some(good.into());
            cfg.validate().unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        for bad in [
            "https://etherscan.io/",
            "https://etherscan.io/tx",
            "http://etherscan.io",
            "etherscan.io",
            "https://",
            "",
        ] {
            let mut cfg = example();
            cfg.chains[0].explorer_url = Some(bad.into());
            assert!(has(&cfg, "chains[0].explorer_url"), "{bad:?}");
        }
    }

    #[test]
    fn lobby_is_validated_against_the_engine_and_capacity() {
        let mut cfg = example();
        cfg.lobby.cash[0].big_blind = cfg.lobby.cash[0].small_blind;
        assert!(has(&cfg, "lobby.cash[0].big_blind"), "{:?}", keys(&cfg));

        let mut cfg = example();
        cfg.lobby.cash[0].max_buy_in = MAX_CHIPS;
        assert!(has(&cfg, "lobby.cash[0]: "), "{:?}", keys(&cfg));

        let mut cfg = example();
        cfg.lobby.cash[0].min_open = u32::try_from(cfg.games.max_tables).unwrap_or(0) + 1;
        assert!(has(&cfg, "lobby.cash: the sum of min_open"));

        let mut cfg = example();
        cfg.lobby.tournaments[0].blinds = vec![[10, 10]];
        assert!(has(&cfg, "lobby.tournaments[0]"), "{:?}", keys(&cfg));

        let mut cfg = example();
        cfg.games.idle_table_secs = 0;
        cfg.games.finished_retention_secs = 0;
        cfg.games.max_games_per_account = 0;
        cfg.fair_play.max_cash_tables = 0;
        for key in [
            "games.idle_table_secs",
            "games.finished_retention_secs",
            "games.max_games_per_account",
            "fair_play.max_cash_tables",
        ] {
            assert!(has(&cfg, key), "{key}");
        }
    }

    #[test]
    fn example_documents_every_key() {
        // Every key of the default (fully populated) serialization must appear
        // in the example file, commented or not.
        for key in [
            "bind",
            "request_timeout_secs",
            "max_body_bytes",
            "max_inflight",
            "max_turn_waiters",
            "max_tcp_connections_per_ip",
            "requests_per_minute",
            "signups_per_minute",
            "signups_per_hour",
            "expensive_per_minute",
            "share_enabled",
            "share_per_minute",
            "max_share_jobs",
            "auth_failures_per_minute",
            "escalate_after",
            "max_escalation",
            "escalation_window_secs",
            "max_connections_per_ip",
            "max_tickets_per_account",
            "max_ops_per_minute",
            "lobby_min_interval_ms",
            "log_format",
            "path",
            "busy_timeout_ms",
            "max_accounts",
            "inviter_bps",
            "friend_bps",
            "max_name_bytes",
            "max_tables",
            "max_tournaments",
            "turn_timeout_secs",
            "hand_delay_ms",
            "showdown_delay_ms",
            "showdown_pot_delay_ms",
            "max_missed_turns",
            "tick_ms",
            "idle_table_secs",
            "finished_retention_secs",
            "max_games_per_account",
            "max_cash_tables",
            "rathole_secs",
            "one_address_per_table",
            "rpc_url",
            "confirmations",
            "rpc_timeout_secs",
            "explorer_url",
            "slip44",
            "origin",
            "project",
            "timeout_secs",
            "webhook_tolerance_secs",
            "enabled",
            "poll_interval_ms",
            "max_fee_per_gas_gwei",
            "priority_fee_gwei",
            "native_gas_limit",
            "erc20_gas_limit",
            "max_pending",
            "playthrough_bps",
            "new_address_delay_secs",
            "starting_balance",
            "symbol",
            "decimals",
            "unit",
            "contract",
            "min_withdrawal",
            "max_withdrawal",
            "withdrawal_fee",
            "small_blind",
            "big_blind",
            "min_buy_in",
            "max_buy_in",
            "min_open",
            "seats",
            "entry_fee",
            "min_entrants",
            "max_entrants",
            "starting_stack",
            "level_secs",
            "blinds",
            "payouts_bps",
            "start",
            "bps",
            "cap_big_blinds",
            "no_flop_no_drop",
            "rake_bps",
            "rake_cap_big_blinds",
            "fee_bps",
            "inactivity_timeout_secs",
            "fee",
            "max_connections",
            "max_subscriptions",
            "ping_interval_secs",
            "max_missed_pongs",
            "ticket_ttl_secs",
            "max_message_bytes",
            "max_notes",
            "max_note_bytes",
            "udp_bind",
            "tcp",
            "public_addr",
            "real_money",
            "max_agent_keys",
            "public_url",
            "web_url",
            "access_token_secs",
            "refresh_token_days",
            "request_secs",
            "max_clients",
            "registration",
            "max_number",
            "expires_secs",
            "reveal_after_secs",
            "reveal_hole_cards",
        ] {
            assert!(EXAMPLE.contains(key), "example misses {key}");
        }
    }

    #[test]
    fn withdrawals_section_defaults_and_validation() {
        let cfg = example();
        assert_eq!(cfg.withdrawals, WithdrawalsConfig::default());
        assert_eq!(cfg.withdrawals.playthrough_bps, 10_000);
        assert_eq!(cfg.withdrawals.delay_secs, 600);
        assert_eq!(cfg.withdrawals.new_address_delay_secs, 86_400);

        let mut cfg = example();
        cfg.withdrawals = WithdrawalsConfig::off();
        assert!(!has(&cfg, "withdrawals"), "zeros disable every safeguard");
        cfg.withdrawals.playthrough_bps = 10_000;
        cfg.withdrawals.delay_secs = MAX_WITHDRAWAL_DELAY_SECS;
        cfg.withdrawals.new_address_delay_secs = MAX_WITHDRAWAL_DELAY_SECS;
        assert!(!has(&cfg, "withdrawals"), "the limits themselves are fine");
        cfg.withdrawals.playthrough_bps = 10_001;
        cfg.withdrawals.delay_secs += 1;
        cfg.withdrawals.new_address_delay_secs += 1;
        for key in [
            "withdrawals.playthrough_bps",
            "withdrawals.delay_secs",
            "withdrawals.new_address_delay_secs",
        ] {
            assert!(has(&cfg, key), "{key}");
        }
        let parsed = Config::from_toml_str("[withdrawals]\nplaythrough_bps = 2500\n")
            .expect("partial section parses");
        assert_eq!(
            parsed.withdrawals,
            WithdrawalsConfig {
                playthrough_bps: 2500,
                ..WithdrawalsConfig::default()
            }
        );
        assert!(Config::from_toml_str("[withdrawals]\nplaythrough = 1\n").is_err());
    }

    #[test]
    fn revenue_and_websocket_sections_are_validated() {
        let cfg = example();
        assert_eq!(cfg.rake, RakeConfig::default());
        assert_eq!(cfg.referrals, ReferralsConfig::default());
        assert_eq!(cfg.tournaments, TournamentsConfig::default());
        assert_eq!(cfg.websocket, WebsocketConfig::default());

        let mut cfg = example();
        cfg.referrals.friend_bps = 9500;
        assert!(!has(&cfg, "referrals"));
        cfg.referrals.friend_bps += 1;
        assert!(has(&cfg, "referrals"));
        cfg.rake.bps = 10_001;
        cfg.tournaments.fee_bps = 10_001;
        cfg.lobby.cash[0].rake_bps = Some(10_001);
        for key in ["rake.bps", "tournaments.fee_bps", "lobby.cash[0].rake_bps"] {
            assert!(has(&cfg, key), "{key}: {:?}", keys(&cfg));
        }

        let mut cfg = example();
        cfg.lobby.cash[0].rake_cap_big_blinds = Some(u64::MAX);
        assert!(has(&cfg, "lobby.cash[0]"), "{:?}", keys(&cfg));

        let mut cfg = example();
        cfg.websocket.max_connections = 0;
        cfg.websocket.max_subscriptions = 0;
        cfg.websocket.ping_interval_secs = 0;
        cfg.websocket.max_missed_pongs = 0;
        cfg.websocket.ticket_ttl_secs = 0;
        cfg.websocket.max_message_bytes = 0;
        for key in [
            "websocket.max_connections",
            "websocket.max_subscriptions",
            "websocket.ping_interval_secs",
            "websocket.max_missed_pongs",
            "websocket.ticket_ttl_secs",
            "websocket.max_message_bytes",
        ] {
            assert!(has(&cfg, key), "{key}");
        }

        let mut cfg = example();
        cfg.lobby.tournaments[0].fee = MAX_CHIPS;
        assert!(has(&cfg, "lobby.tournaments[0].fee"), "{:?}", keys(&cfg));
    }

    #[test]
    fn rake_policy_applies_defaults_and_overrides() {
        let rake = RakeConfig {
            bps: 500,
            cap_big_blinds: 3,
            no_flop_no_drop: true,
        };
        let default = rake.policy(10, None, None).expect("policy");
        assert_eq!(
            (default.bps, default.cap, default.no_flop_no_drop),
            (500, 30, true)
        );
        let custom = rake.policy(10, Some(250), Some(0)).expect("policy");
        assert_eq!((custom.bps, custom.cap), (250, 0), "0 means uncapped");
        assert!(rake.policy(u64::MAX, None, None).is_err(), "cap overflows");
        assert!(rake.policy(10, Some(10_001), None).is_err());
    }

    #[test]
    fn the_tournament_fee_is_a_rounded_down_share_of_the_entry_fee() {
        let t = TournamentsConfig::default();
        assert_eq!(
            (t.fee_for(100), t.fee_for(55), t.fee_for(9), t.fee_for(0)),
            (10, 5, 0, 0)
        );
        assert_eq!(t.fee_for(u64::MAX), u64::MAX / 10);
        let with_fee = |fee_bps| TournamentsConfig {
            fee_bps,
            ..TournamentsConfig::default()
        };
        assert_eq!(with_fee(0).fee_for(100), 0);
        assert_eq!(with_fee(10_000).fee_for(77), 77);
    }

    #[test]
    fn blind_schedules_of_templates_use_the_engine_validator() {
        for blinds in [
            vec![[10, 20], [10, 20]],
            vec![[10, 20], [5, 40]],
            vec![[10, 10]],
            vec![[0, 10]],
        ] {
            let mut cfg = example();
            cfg.lobby.tournaments[0].blinds = blinds.clone();
            assert!(
                has(&cfg, "lobby.tournaments[0].blinds["),
                "{blinds:?}: {:?}",
                keys(&cfg)
            );
        }
        let mut cfg = example();
        cfg.lobby.tournaments[0].blinds = vec![];
        assert!(has(&cfg, "lobby.tournaments[0].blinds"), "{:?}", keys(&cfg));
    }

    #[test]
    fn defaults_are_valid() {
        Config::default().validate().expect("default config valid");
        assert_eq!(Config::from_toml_str("").expect("empty"), Config::default());
    }

    #[test]
    fn a_room_without_lobby_opens_one_play_table() {
        let cfg = Config::default();
        assert_eq!(cfg.lobby.cash.len(), 1);
        assert_eq!(
            crate::games::ids::slug(&cfg.lobby.cash[0].name),
            "play-6-max-5-10"
        );
        assert_eq!(cfg.server.cors_origins, OFFICIAL_CLIENT_ORIGINS);
        // Any [lobby] table, even an empty one, opts out.
        let empty = Config::from_toml_str("[lobby]").expect("parse");
        assert!(empty.lobby.cash.is_empty());
        empty.validate().expect("valid");
    }

    #[test]
    fn unknown_keys_rejected() {
        assert!(Config::from_toml_str("[server]\nbogus = 1").is_err());
        assert!(Config::from_toml_str("bogus = 1").is_err());
        assert!(
            Config::from_toml_str("[[assets]]\nid=\"a\"\nkind=\"play\"\nsymbol=\"A\"\nx=1")
                .is_err()
        );
    }

    #[test]
    fn errors_name_the_key() {
        let mut cfg = example();
        let i = cfg
            .assets
            .iter()
            .position(|a| a.kind == AssetKind::Native)
            .expect("native");
        cfg.assets[i].unit = Some(UnitValue::Str("0".into()));
        assert!(keys(&cfg).contains(&format!("assets[{i}].unit: must be a positive integer")));
        cfg.assets[i].unit = Some(UnitValue::Str("1e12".into()));
        assert!(has(&cfg, &format!("assets[{i}].unit")));
    }

    #[test]
    fn unit_accepts_int_and_big_string() {
        let cfg = Config::from_toml_str(
            "payroof={}\n[[chains]]\nid=1\nrpc_url=\"http://node\"\n\
             [[assets]]\nid=\"eth\"\nkind=\"native\"\nchain=1\nsymbol=\"ETH\"\ndecimals=18\nunit=\"1000000000000\"\n\
             [[assets]]\nid=\"b\"\nkind=\"native\"\nchain=1\nsymbol=\"B\"\ndecimals=0\nunit=5\n",
        )
        .expect("parse");
        assert_eq!(cfg.assets[0].unit_value(), 1_000_000_000_000);
        assert_eq!(cfg.assets[1].unit_value(), 5);
        assert!(has(&cfg, "only one native asset"));
    }

    #[test]
    fn onchain_assets_need_chain_and_payroof() {
        let mut cfg = example();
        cfg.chains.clear();
        cfg.payroof = None;
        assert!(has(&cfg, "chains: at least one"));
        assert!(has(&cfg, "chain: unknown chain 1"));
        assert!(has(&cfg, "payroof: section is required"));
    }

    #[test]
    fn chains_are_explicit_and_unique() {
        let mut cfg = example();
        let i = cfg
            .assets
            .iter()
            .position(AssetConfig::is_onchain)
            .expect("onchain");
        cfg.assets[i].chain = None;
        assert!(has(&cfg, &format!("assets[{i}].chain: is required")));

        let mut cfg = example();
        let dup = cfg.chains[0].clone();
        cfg.chains.push(dup);
        assert!(has(&cfg, "chains[5].id: duplicate chain id"));

        let mut cfg = example();
        let mut optimism = cfg.chains[0].clone();
        optimism.id = 10;
        optimism.priority_fee_gwei = Some(Gwei::parse_decimal("0.001").expect("gwei"));
        cfg.chains.push(optimism);
        let last = cfg.chains.len() - 1;
        // The same token and a second native coin are fine on another chain.
        for id in ["eth", "usdt"] {
            let mut a = cfg.asset(id).expect("asset").clone();
            a.id = format!("{id}-op");
            a.chain = Some(10);
            cfg.assets.push(a);
        }
        cfg.validate().expect("another chain is valid");
        assert_eq!(cfg.chains[last].priority_fee(&cfg.payout), 1_000_000);
        assert_eq!(cfg.chains[0].priority_fee(&cfg.payout), 1_000_000_000);

        let mut cfg = example();
        cfg.chains[0].priority_fee_gwei = Some(Gwei::whole(600));
        assert!(has(&cfg, "chains[0].priority_fee_gwei"));
    }

    #[test]
    fn gwei_amounts() {
        let parse = |t: &str| {
            toml::from_str::<std::collections::HashMap<String, Gwei>>(&format!("g = {t}"))
                .map(|m| m["g"].wei())
        };
        assert_eq!(parse("2").expect("int"), 2_000_000_000);
        assert_eq!(parse("0.05").expect("float"), 50_000_000);
        assert_eq!(parse("\"0.000000001\"").expect("string"), 1);
        assert!(parse("\"0.0000000001\"").is_err(), "more than 9 decimals");
        assert!(parse("-1.0").is_err());
        assert!(parse("\"1e3\"").is_err());
        assert_eq!(Gwei(1_500_000).to_string(), "0.0015");
        assert_eq!(Gwei::whole(3).to_string(), "3");
    }

    #[test]
    fn asset_rules() {
        let mut cfg = example();
        cfg.assets[0].id = "Bad_Id".into();
        assert!(has(&cfg, "assets[0].id"));
        let mut cfg = example();
        let dup = cfg.assets[0].clone();
        cfg.assets.push(dup);
        assert!(has(&cfg, "duplicate asset id"));
        let mut cfg = example();
        let u = cfg
            .assets
            .iter()
            .position(|a| a.kind == AssetKind::Erc20)
            .expect("erc20");
        cfg.assets[u].contract = Some("0x123".into());
        assert!(has(&cfg, &format!("assets[{u}].contract")));
        cfg.assets[u].min_withdrawal = cfg.assets[u].max_withdrawal + 1;
        assert!(has(
            &cfg,
            &format!("assets[{u}].min_withdrawal: must not exceed")
        ));
    }

    #[test]
    fn contracts_are_lowercased() {
        let cfg = example();
        let a = cfg
            .assets
            .iter()
            .find(|a| a.kind == AssetKind::Erc20)
            .expect("erc20");
        let c = a.contract.as_deref().expect("contract");
        assert_eq!(c, c.to_lowercase());
        assert!(a.caip19().expect("caip").contains("/erc20:0x"));
    }

    #[test]
    fn lobby_rules() {
        let mut cfg = example();
        cfg.lobby.cash[0].asset = "nope".into();
        assert!(has(&cfg, "lobby.cash[0].asset: unknown asset"));
        let mut cfg = example();
        cfg.lobby.cash[0].min_buy_in = cfg.lobby.cash[0].max_buy_in + 1;
        assert!(has(&cfg, "lobby.cash[0].min_buy_in"));
        let mut cfg = example();
        cfg.lobby.tournaments[0].payouts_bps = vec![5000, 4000];
        assert!(has(&cfg, "payouts_bps: must sum to 10000"));
        let mut cfg = example();
        cfg.lobby.tournaments[0].blinds = vec![[10, 20], [10, 20]];
        assert!(has(&cfg, "lobby.tournaments[0].blinds[1]"));
        let mut cfg = example();
        cfg.lobby.tournaments[0].min_entrants = cfg.lobby.tournaments[0].max_entrants + 1;
        assert!(has(&cfg, "min_entrants"));
    }

    #[test]
    fn preset_names_must_give_distinct_game_ids() {
        let mut cfg = example();
        let mut dup = cfg.lobby.cash[0].clone();
        dup.name = cfg.lobby.cash[0].name.to_uppercase().replace(' ', "  ");
        cfg.lobby.cash.push(dup);
        assert!(
            has(&cfg, "already taken by another preset"),
            "{:?}",
            keys(&cfg)
        );
        let mut cfg = example();
        cfg.lobby.cash[0].name = "!!!".into();
        assert!(has(&cfg, "must contain a letter or digit"));
        let mut cfg = example();
        cfg.lobby.cash[0].name = "Play 1/2 6max 40-200".into();
        assert!(has(&cfg, "looks like the id of a user-created game"));
        let cfg = example();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn altcha_and_history_sections_are_validated() {
        let cfg = example();
        assert_eq!(cfg.altcha, AltchaConfig::default());
        assert_eq!(cfg.history, HistoryConfig::default());
        assert!(cfg.altcha.enabled && cfg.history.reveal_hole_cards);
        let mut cfg = example();
        cfg.altcha.max_number = ALTCHA_MIN_NUMBER - 1;
        cfg.altcha.expires_secs = 0;
        cfg.altcha.max_pending = 0;
        cfg.history.reveal_after_secs = MIN_REVEAL_AFTER_SECS - 1;
        cfg.accounts.max_notes = 0;
        cfg.accounts.max_note_bytes = 0;
        for key in [
            "altcha.max_number",
            "altcha.expires_secs",
            "altcha.max_pending",
            "history.reveal_after_secs",
            "accounts.max_notes",
            "accounts.max_note_bytes",
        ] {
            assert!(has(&cfg, key), "{key}");
        }
        cfg.altcha.max_number = ALTCHA_MAX_NUMBER + 1;
        assert!(has(&cfg, "altcha.max_number"));
        assert!(Config::from_toml_str("[altcha]\nbogus = 1").is_err());
        assert!(Config::from_toml_str("[history]\nbogus = 1").is_err());
        assert!(Config::from_toml_str("[voice]\nbogus = 1").is_err());
    }

    #[test]
    fn the_altcha_key_needs_enough_bytes() {
        let env = |value: &'static str| {
            move |k: &str| (k == ENV_ALTCHA_HMAC_KEY).then(|| value.to_string())
        };
        let err = Secrets::load(&env("short")).expect_err("short key");
        assert!(err.to_string().contains("NLH_ALTCHA_HMAC_KEY"));
        let long = "k".repeat(ALTCHA_KEY_MIN_BYTES);
        let s = Secrets::load(&|k: &str| (k == ENV_ALTCHA_HMAC_KEY).then(|| long.clone()))
            .expect("long key");
        assert_eq!(
            s.altcha_hmac_key.as_ref().map(Secret::expose),
            Some(long.as_str())
        );
        assert!(
            Secrets::load(&|_: &str| None)
                .expect("none")
                .altcha_hmac_key
                .is_none()
        );
    }

    #[test]
    fn load_applies_env_bind_and_file() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("c.toml");
        fs::write(&p, "[server]\nbind = \"127.0.0.1:9\"\n").expect("write");
        let env = |k: &str| (k == ENV_BIND).then(|| "0.0.0.0:80".to_string());
        let cfg = Config::load(Some(&p), &env).expect("load");
        assert_eq!(cfg.server.bind, "0.0.0.0:80");
        let bad = |k: &str| (k == ENV_BIND).then(|| "nonsense".to_string());
        let err = Config::load(Some(&p), &bad).expect_err("invalid");
        assert!(err.to_string().contains("server.bind"));
    }

    #[test]
    fn load_applies_env_voice_public_addr() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("c.toml");
        fs::write(&p, "").expect("write");
        assert!(
            !Config::load(Some(&p), &|_| None)
                .expect("load")
                .voice
                .is_on()
        );
        let env = |k: &str| (k == ENV_VOICE_PUBLIC_ADDR).then(|| "203.0.113.7:3478".to_string());
        let cfg = Config::load(Some(&p), &env).expect("load");
        assert!(cfg.voice.is_on());
        assert_eq!(
            cfg.voice.public_addr,
            Some("203.0.113.7:3478".parse().expect("addr"))
        );
        fs::write(&p, "[voice]\nenabled = false\n").expect("write");
        assert!(!Config::load(Some(&p), &env).expect("load").voice.is_on());
        let bad = |k: &str| (k == ENV_VOICE_PUBLIC_ADDR).then(|| "voice.example.com".to_string());
        let err = Config::load(Some(&p), &bad).expect_err("invalid");
        assert!(err.to_string().contains(ENV_VOICE_PUBLIC_ADDR));
    }

    #[test]
    fn secret_debug_is_redacted() {
        let s = Secret::new("hunter2");
        assert!(!format!("{s:?}").contains("hunter2"));
        assert!(s.matches("hunter2") && !s.matches("hunter3"));
        let all = Secrets {
            admin_token: Some(s),
            ..Secrets::default()
        };
        assert!(!format!("{all:?}").contains("hunter2"));
    }

    #[test]
    fn secrets_from_env_and_file() {
        const ADMIN: &str = "admin-token-that-is-long-enough-32b";
        let dir = tempfile::tempdir().expect("dir");
        let f = dir.path().join("key");
        fs::write(&f, format!("{KEY}\n")).expect("write");
        let fpath = f.to_string_lossy().to_string();
        let whsec = format!("whsec_{}", "A".repeat(43));
        let env = |k: &str| match k {
            "NLH_PAYOUT_PRIVATE_KEY_FILE" => Some(fpath.clone()),
            "NLH_PAYROOF_WEBHOOK_SECRET" => Some(whsec.clone()),
            "NLH_ADMIN_TOKEN" => Some(format!("  {ADMIN} \n")),
            _ => None,
        };
        let s = Secrets::load(&env).expect("load");
        assert_eq!(s.payout_private_key.as_ref().map(Secret::expose), Some(KEY));
        assert_eq!(s.admin_token.as_ref().map(Secret::expose), Some(ADMIN));
        let short = |k: &str| (k == "NLH_ADMIN_TOKEN").then(|| "tok".to_string());
        assert!(Secrets::load(&short).is_err(), "short admin token");
        assert!(s.payroof_token.is_none());
        let cfg = example();
        let errs = s.check(&cfg).expect_err("token missing");
        assert!(errs.to_string().contains("NLH_PAYROOF_TOKEN"));
        assert!(s.payout_active(&cfg));
    }

    #[test]
    fn secret_errors() {
        let both = |k: &str| {
            matches!(k, "NLH_ADMIN_TOKEN" | "NLH_ADMIN_TOKEN_FILE").then(|| "x".to_string())
        };
        assert!(Secrets::load(&both).is_err());
        let empty = |k: &str| (k == "NLH_ADMIN_TOKEN").then(|| "  ".to_string());
        assert!(Secrets::load(&empty).is_err());
        let badhook =
            |k: &str| (k == "NLH_PAYROOF_WEBHOOK_SECRET").then(|| "whsec_short".to_string());
        let e = Secrets::load(&badhook).expect_err("bad webhook secret");
        assert!(!e.to_string().contains("whsec_short"));
        let badkey = |k: &str| (k == "NLH_PAYOUT_PRIVATE_KEY").then(|| "0x12".to_string());
        assert!(Secrets::load(&badkey).is_err());
        let missing = |k: &str| (k == "NLH_ADMIN_TOKEN_FILE").then(|| "/nonexistent/x".to_string());
        assert!(Secrets::load(&missing).is_err());
    }
}
