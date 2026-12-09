//! The WebSocket push API: `GET /v1/ws` and `POST /v1/ws/ticket`.
//!
//! # Why commands stay on HTTP
//! Joining, acting and every other write goes through the HTTP endpoints only.
//! They are idempotent-by-revision (`409 stale_revision`), rate limited,
//! authenticated per request and answered with the resulting state; one write
//! path keeps those guarantees in one place. The socket is read-only push.
//!
//! # Authentication
//! * Bots send `Authorization: Bearer nlh_...` with the upgrade request.
//! * Browsers cannot set headers on a WebSocket, so they call
//!   `POST /v1/ws/ticket` (authenticated) and connect to
//!   `/v1/ws?ticket=<ticket>`. A ticket is random, valid for
//!   `websocket.ticket_ttl_secs`, usable once, and only its SHA-256 is kept
//!   in memory, so tokens never appear in URLs or logs.
//! * Without either the connection is anonymous and may only subscribe to
//!   public topics.
//!
//! # Protocol
//! JSON text frames. Client to server:
//!
//! ```text
//! {"op":"subscribe","topic":"table:<uuid>"}
//! {"op":"unsubscribe","topic":"table:<uuid>"}
//! {"op":"ping"}
//! ```
//!
//! Topics: `lobby` (`{"tables": GET /v1/tables, "tournaments": GET
//! /v1/tournaments}`), `table:<uuid>` (`GET /v1/tables/{id}`),
//! `tournament:<uuid>` (`GET /v1/tournaments/{id}`),
//! `tournament:<uuid>:table:<n>` (`GET /v1/tournaments/{id}/tables/{n}`) and
//! `account` (authenticated only: `{"me": GET /v1/me, "deposits": GET
//! /v1/deposits, "withdrawals": GET /v1/withdrawals}`). `data` is exactly the
//! JSON the REST endpoint returns for the same viewer, so hole cards only
//! reach their owner.
//!
//! Server to client:
//!
//! ```text
//! {"type":"subscribed","topic":T}
//! {"type":"snapshot","topic":T,"revision":R,"data":{...}}   // right after subscribing
//! {"type":"update","topic":T,"revision":R,"data":{...}}     // the latest state
//! {"type":"unsubscribed","topic":T}
//! {"type":"pong"}
//! {"type":"error","code":C,"message":M}                     // plus "topic" when it concerns one
//! ```
//!
//! `revision` is the game's revision for table and tournament topics (the
//! value to send with an action) and a server-wide change counter for the
//! lobby and account topics. Updates are coalesced: a connection keeps one
//! "dirty" mark per topic ([`crate::notify`]) and, when it gets to it, renders
//! the *current* state, so a slow client skips intermediate states instead of
//! queueing them, and can never block the game driver or other clients. An
//! update identical to the last one sent is not sent. Error codes:
//! `bad_request`, `invalid_topic`, `unauthorized` (account topic without
//! credentials), `not_found` (unknown or closed game), `too_many_subscriptions`,
//! `rate_limited`, `internal`.
//!
//! # Limits and close codes
//! `websocket.max_connections` caps connections (503 `capacity` on upgrade),
//! `max_subscriptions` the topics per connection, `max_message_bytes` the size
//! of a client frame, and `server.requests_per_minute` how many client
//! operations one connection may send per minute. The server pings every
//! `ping_interval_secs`; a connection that sent nothing (not even a pong)
//! after `max_missed_pongs` pings is closed at the next interval. Close codes: `1000` the client closed,
//! `1001` the server is shutting down, `1003` a binary frame arrived (only
//! text is supported), `1009` a frame exceeded `max_message_bytes`, `4000` ping timeout, `4001` the client reads too slowly (a
//! write did not complete within `ping_interval_secs * (max_missed_pongs + 1)`).

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use axum::{
    Json,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code, rejection::WebSocketUpgradeRejection},
    },
    http::StatusCode,
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::{Instant, MissedTickBehavior},
};
use uuid::Uuid;

use super::{
    accounts::Me,
    auth::{Authed, MaybeAuthed},
    error::{ApiError, ApiQuery},
    money::{DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT},
    state::AppState,
};
use crate::{
    config::WebsocketConfig,
    notify::{Subscriber, Topic},
    store::StoreError,
};

/// Close code: the client reads too slowly.
const CLOSE_SLOW_CLIENT: u16 = 4001;
/// Close code: the client stopped answering pings.
const CLOSE_PING_TIMEOUT: u16 = 4000;

/// A single-use ticket's server-side record.
struct Ticket {
    account: Uuid,
    expires_at: u64,
}

/// State shared by all connections: limits, tickets and the shutdown signal.
pub(super) struct WsShared {
    permits: Arc<Semaphore>,
    max_connections: usize,
    ticket_ttl_ms: u64,
    shutdown: watch::Sender<bool>,
    /// SHA-256 of the ticket -> owner. Only hashes are kept.
    tickets: Mutex<HashMap<[u8; 32], Ticket>>,
}

/// A connection slot; frees the slot when dropped.
struct ConnSlot {
    _permit: OwnedSemaphorePermit,
}

impl WsShared {
    pub(super) fn new(cfg: &WebsocketConfig) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(cfg.max_connections)),
            max_connections: cfg.max_connections,
            ticket_ttl_ms: cfg.ticket_ttl_secs.saturating_mul(1000),
            shutdown: watch::channel(false).0,
            tickets: Mutex::new(HashMap::new()),
        }
    }

    fn tickets(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 32], Ticket>> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Claims a connection slot unless the server is full or shutting down.
    fn try_connect(&self) -> Option<ConnSlot> {
        if *self.shutdown.borrow() {
            return None;
        }
        Arc::clone(&self.permits)
            .try_acquire_owned()
            .ok()
            .map(|_permit| ConnSlot { _permit })
    }

    /// Mints a ticket for `account`. At most `max_connections` unexpired
    /// tickets exist at once, so the table cannot grow without bound.
    fn mint(&self, account: Uuid, now: u64) -> Result<(String, u64), ApiError> {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|e| ApiError::internal(format!("random: {e}")))?;
        let ticket = URL_SAFE_NO_PAD.encode(raw);
        let expires_at = now.saturating_add(self.ticket_ttl_ms);
        let mut tickets = self.tickets();
        tickets.retain(|_, t| t.expires_at > now);
        if tickets.len() >= self.max_connections {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "capacity",
                "too many unredeemed websocket tickets, retry shortly",
            )
            .retry_after(1));
        }
        tickets.insert(
            Sha256::digest(ticket.as_bytes()).into(),
            Ticket {
                account,
                expires_at,
            },
        );
        Ok((ticket, expires_at))
    }

    /// Consumes a ticket: it works once and only before it expires.
    fn redeem(&self, ticket: &str, now: u64) -> Option<Uuid> {
        let found = self
            .tickets()
            .remove::<[u8; 32]>(&Sha256::digest(ticket.as_bytes()).into())?;
        (found.expires_at > now).then_some(found.account)
    }

    /// A receiver of the shutdown flag set by [`WsShared::close_all`].
    pub(super) fn stop_signal(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    pub(super) fn close_all(&self) {
        // `send_replace` stores the flag even while nobody listens, so later
        // upgrades see it too.
        self.shutdown.send_replace(true);
    }

    pub(super) async fn drain(&self, grace: Duration) -> bool {
        let deadline = Instant::now() + grace;
        while self.permits.available_permits() < self.max_connections {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        true
    }
}

/// Response of `POST /v1/ws/ticket`.
#[derive(Debug, Serialize)]
pub struct TicketResponse {
    /// Pass as `GET /v1/ws?ticket=<ticket>`; usable once.
    pub ticket: String,
    /// Expiry, Unix ms.
    pub expires_at: u64,
    /// Seconds the ticket is valid (`websocket.ticket_ttl_secs`).
    pub ttl_secs: u64,
}

/// `POST /v1/ws/ticket`: a single-use credential for the WebSocket upgrade, for
/// clients (browsers) that cannot send an `Authorization` header.
pub async fn ticket(
    State(state): State<AppState>,
    auth: Authed,
) -> Result<Json<TicketResponse>, ApiError> {
    let (ticket, expires_at) = state.ws().mint(auth.id, state.clock().now())?;
    Ok(Json(TicketResponse {
        ticket,
        expires_at,
        ttl_secs: state.config().websocket.ticket_ttl_secs,
    }))
}

/// Query of `GET /v1/ws`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpgradeQuery {
    /// A ticket from `POST /v1/ws/ticket`.
    #[serde(default)]
    pub ticket: Option<String>,
}

/// `GET /v1/ws`: upgrades to a WebSocket (see the [module docs](self)).
pub async fn upgrade(
    State(state): State<AppState>,
    auth: MaybeAuthed,
    ApiQuery(query): ApiQuery<UpgradeQuery>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let upgrade = upgrade.map_err(|e| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "upgrade_required",
            format!("expected a WebSocket upgrade request: {e}"),
        )
    })?;
    let shared = state.ws();
    let slot = shared.try_connect().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "capacity",
            "too many websocket connections",
        )
        .retry_after(1)
    })?;
    // A bearer header wins; a ticket is only consumed when there is none.
    let viewer = match (auth.viewer(), query.ticket) {
        (Some(id), _) => Some(id),
        (None, Some(ticket)) => {
            Some(shared.redeem(&ticket, state.clock().now()).ok_or_else(|| {
                ApiError::unauthorized("the ticket is invalid, expired or already used")
            })?)
        }
        (None, None) => None,
    };
    let max = state.config().websocket.max_message_bytes;
    Ok(upgrade
        .max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |socket| async move {
            Connection::new(state, viewer).run(socket).await;
            drop(slot);
        }))
}

/// Client operations.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ClientOp {
    Subscribe { topic: String },
    Unsubscribe { topic: String },
    Ping,
}

/// The rendered state of one topic.
struct Rendered {
    revision: u64,
    /// The JSON of the REST representation.
    data: String,
}

#[derive(Serialize)]
struct LobbyData<'a, G, T, U> {
    games: &'a G,
    tables: &'a T,
    tournaments: &'a U,
}

#[derive(Serialize)]
struct AccountData<'a, D, W> {
    me: &'a Me,
    deposits: &'a D,
    withdrawals: &'a W,
}

fn to_json<T: Serialize>(value: &T) -> Result<String, ApiError> {
    serde_json::to_string(value).map_err(|e| ApiError::internal(format!("serialize: {e}")))
}

/// Renders `topic` for `viewer` with the same builders the REST endpoints use.
async fn render(
    state: &AppState,
    viewer: Option<Uuid>,
    topic: &Topic,
) -> Result<Rendered, ApiError> {
    let topic = topic.clone();
    state
        .blocking(move |s| {
            let games = s.games();
            let hub_seq = s.store().hub().seq();
            let limit = DEFAULT_LIST_LIMIT as usize;
            let (revision, data) = match topic {
                Topic::Lobby => {
                    let cash_games = games.list_games(None, MAX_LIST_LIMIT as usize);
                    let tables = games.list_tables(None, limit);
                    let tournaments = games.list_tournaments(None, limit);
                    (
                        hub_seq,
                        to_json(&LobbyData {
                            games: &cash_games,
                            tables: &tables,
                            tournaments: &tournaments,
                        })?,
                    )
                }
                Topic::Table(id) => {
                    let detail = games.table(id, viewer, s.clock().now())?;
                    (detail.revision, to_json(&detail)?)
                }
                Topic::Tournament(id) => {
                    let detail = games.tournament(id, viewer, s.clock().now())?;
                    (detail.revision, to_json(&detail)?)
                }
                Topic::TournamentTable(id, table) => {
                    let detail = games.tournament_table(id, table, viewer)?;
                    (detail.revision, to_json(&detail)?)
                }
                Topic::Account(id) => {
                    let account = id.to_string();
                    let (acct, balances, deposits, withdrawals) = s
                        .store()
                        .with_read(|tx| {
                            let acct = tx.account(&account)?.ok_or(StoreError::NotFound)?;
                            Ok((
                                acct,
                                tx.balances(&account)?,
                                tx.list_receipts(&account, DEFAULT_LIST_LIMIT)?,
                                tx.list_withdrawals(&account, DEFAULT_LIST_LIMIT)?,
                            ))
                        })
                        .map_err(ApiError::from)?;
                    let player_games = games.player_games(id);
                    let me = Me::build(acct, balances, &s.config().assets, player_games);
                    (
                        hub_seq,
                        to_json(&AccountData {
                            me: &me,
                            deposits: &deposits,
                            withdrawals: &withdrawals,
                        })?,
                    )
                }
            };
            Ok(Rendered { revision, data })
        })
        .await
}

fn error_frame(code: &str, message: &str, topic: Option<&str>) -> String {
    #[derive(Serialize)]
    struct Frame<'a> {
        r#type: &'static str,
        code: &'a str,
        message: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        topic: Option<&'a str>,
    }
    serialized(&Frame {
        r#type: "error",
        code,
        message,
        topic,
    })
}

fn topic_frame(kind: &'static str, topic: &str) -> String {
    #[derive(Serialize)]
    struct Frame<'a> {
        r#type: &'static str,
        topic: &'a str,
    }
    serialized(&Frame {
        r#type: kind,
        topic,
    })
}

/// A state frame; `data` is already JSON and is embedded verbatim.
fn data_frame(kind: &str, topic: &str, revision: u64, data: &str) -> String {
    let topic = serialized(&topic);
    format!(r#"{{"type":"{kind}","topic":{topic},"revision":{revision},"data":{data}}}"#)
}

/// Serialization of the small frame types cannot fail; the fallback keeps
/// the code free of panics regardless.
fn serialized<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
}

/// Resolves once the server asks connections to close.
async fn stopped(shutdown: &mut watch::Receiver<bool>) {
    // The guard returned by `wait_for` must not live across an await point of
    // the caller, hence this wrapper; a dropped sender also means "stop".
    let _ = shutdown.wait_for(|stop| *stop).await;
}

/// Why a connection ended.
enum Exit {
    /// Close with this code and reason.
    Close(u16, &'static str),
    /// The peer is gone; nothing to say.
    Gone,
}

struct Connection {
    state: AppState,
    viewer: Option<Uuid>,
    subscriber: Arc<Subscriber>,
    /// Subscribed topics with the data last sent (to skip identical updates).
    topics: BTreeMap<Topic, Option<String>>,
    write_timeout: Duration,
    /// Client operations in the current one-minute window.
    ops: u32,
    window_ends: Instant,
}

impl Connection {
    fn new(state: AppState, viewer: Option<Uuid>) -> Self {
        let ws = &state.config().websocket;
        let write_timeout = Duration::from_secs(
            ws.ping_interval_secs
                .saturating_mul(u64::from(ws.max_missed_pongs).saturating_add(1)),
        );
        Self {
            state,
            viewer,
            subscriber: Subscriber::new(),
            topics: BTreeMap::new(),
            write_timeout,
            ops: 0,
            window_ends: Instant::now() + Duration::from_secs(60),
        }
    }

    async fn run(mut self, mut socket: WebSocket) {
        let exit = self.serve(&mut socket).await;
        self.state.store().hub().remove(&self.subscriber);
        if let Exit::Close(code, reason) = exit {
            let frame = CloseFrame {
                code,
                reason: reason.into(),
            };
            // Best effort: the peer may already be gone.
            let _ =
                tokio::time::timeout(self.write_timeout, socket.send(Message::Close(Some(frame))))
                    .await;
        }
    }

    async fn serve(&mut self, socket: &mut WebSocket) -> Exit {
        let cfg = &self.state.config().websocket;
        let period = Duration::from_secs(cfg.ping_interval_secs);
        let max_missed = cfg.max_missed_pongs;
        let mut shutdown = self.state.ws().shutdown.subscribe();
        let mut pings = tokio::time::interval_at(Instant::now() + period, period);
        pings.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Pings sent since the client last sent anything (a pong included).
        let (mut unanswered, mut heard) = (0u32, false);
        loop {
            tokio::select! {
                biased;
                () = stopped(&mut shutdown) => {
                    return Exit::Close(close_code::AWAY, "server shutting down");
                }
                incoming = socket.recv() => {
                    heard = true;
                    match incoming {
                        None => return Exit::Gone,
                        Some(Err(e)) => {
                            tracing::debug!(error = %e, "websocket receive failed");
                            // Oversized frames are the one failure worth naming.
                            let reason = e.to_string().to_ascii_lowercase();
                            return if reason.contains("too long") || reason.contains("too big") {
                                Exit::Close(close_code::SIZE, "message too big")
                            } else {
                                Exit::Gone
                            };
                        }
                        Some(Ok(message)) => {
                            if let Err(exit) = self.on_message(socket, message).await {
                                return exit;
                            }
                        }
                    }
                }
                () = self.subscriber.woken() => {
                    if let Err(exit) = self.flush(socket).await {
                        return exit;
                    }
                }
                _ = pings.tick() => {
                    // Any frame from the client, a pong included, counts as alive.
                    if heard {
                        unanswered = 0;
                    }
                    heard = false;
                    if unanswered >= max_missed {
                        return Exit::Close(CLOSE_PING_TIMEOUT, "ping timeout");
                    }
                    if let Err(exit) = self.send(socket, Message::Ping(Vec::new().into())).await {
                        return exit;
                    }
                    unanswered += 1;
                }
            }
        }
    }

    /// Sends a frame, giving up on a client that does not take it in time.
    async fn send(&self, socket: &mut WebSocket, message: Message) -> Result<(), Exit> {
        match tokio::time::timeout(self.write_timeout, socket.send(message)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(Exit::Gone),
            Err(_) => Err(Exit::Close(CLOSE_SLOW_CLIENT, "client too slow")),
        }
    }

    async fn text(&self, socket: &mut WebSocket, frame: String) -> Result<(), Exit> {
        self.send(socket, Message::Text(frame.into())).await
    }

    /// Whether the connection exceeded its operation budget.
    fn over_budget(&mut self) -> bool {
        let now = Instant::now();
        if now >= self.window_ends {
            self.ops = 0;
            self.window_ends = now + Duration::from_secs(60);
        }
        self.ops = self.ops.saturating_add(1);
        self.ops > self.state.config().server.requests_per_minute
    }

    async fn on_message(&mut self, socket: &mut WebSocket, message: Message) -> Result<(), Exit> {
        let text = match message {
            Message::Text(text) => text,
            Message::Binary(_) => {
                return Err(Exit::Close(close_code::UNSUPPORTED, "text frames only"));
            }
            Message::Close(_) => return Err(Exit::Gone),
            // Pongs and pings only show the peer is alive; tungstenite answers pings itself.
            Message::Ping(_) | Message::Pong(_) => return Ok(()),
        };
        if self.over_budget() {
            return self
                .text(
                    socket,
                    error_frame("rate_limited", "too many operations, slow down", None),
                )
                .await;
        }
        let op = match serde_json::from_str::<ClientOp>(text.as_str()) {
            Ok(op) => op,
            Err(e) => {
                let frame = error_frame("bad_request", &format!("invalid message: {e}"), None);
                return self.text(socket, frame).await;
            }
        };
        match op {
            ClientOp::Ping => self.text(socket, r#"{"type":"pong"}"#.to_owned()).await,
            ClientOp::Subscribe { topic } => self.subscribe(socket, &topic).await,
            ClientOp::Unsubscribe { topic } => self.unsubscribe(socket, &topic).await,
        }
    }

    /// Resolves a topic string; `account` means the caller's own account.
    fn resolve(&self, raw: &str) -> Result<Topic, (&'static str, String)> {
        if raw == "account" {
            return self.viewer.map(Topic::Account).ok_or((
                "unauthorized",
                "the account topic needs an Authorization header or a ticket".to_owned(),
            ));
        }
        raw.parse::<Topic>()
            .map_err(|e| ("invalid_topic", e.to_string()))
    }

    async fn subscribe(&mut self, socket: &mut WebSocket, raw: &str) -> Result<(), Exit> {
        let topic = match self.resolve(raw) {
            Ok(topic) => topic,
            Err((code, message)) => {
                return self
                    .text(socket, error_frame(code, &message, Some(raw)))
                    .await;
            }
        };
        let limit = self.state.config().websocket.max_subscriptions;
        if !self.topics.contains_key(&topic) && self.topics.len() >= limit {
            let message = format!("at most {limit} subscriptions per connection");
            return self
                .text(
                    socket,
                    error_frame("too_many_subscriptions", &message, Some(raw)),
                )
                .await;
        }
        // Register before rendering: a change that lands while the snapshot is
        // being built marks the topic dirty and is delivered right after it.
        let hub = Arc::clone(self.state.store().hub());
        let known = self.topics.contains_key(&topic);
        hub.subscribe(&self.subscriber, topic.clone());
        let rendered = match render(&self.state, self.viewer, &topic).await {
            Ok(rendered) => rendered,
            Err(e) => {
                if !known {
                    hub.unsubscribe(&self.subscriber, &topic);
                }
                return self
                    .text(socket, error_frame(e.code(), e.message(), Some(raw)))
                    .await;
            }
        };
        self.text(socket, topic_frame("subscribed", raw)).await?;
        self.text(
            socket,
            data_frame("snapshot", raw, rendered.revision, &rendered.data),
        )
        .await?;
        self.topics.insert(topic, Some(rendered.data));
        Ok(())
    }

    async fn unsubscribe(&mut self, socket: &mut WebSocket, raw: &str) -> Result<(), Exit> {
        let topic = match self.resolve(raw) {
            Ok(topic) => topic,
            Err((code, message)) => {
                return self
                    .text(socket, error_frame(code, &message, Some(raw)))
                    .await;
            }
        };
        if self.topics.remove(&topic).is_some() {
            self.state
                .store()
                .hub()
                .unsubscribe(&self.subscriber, &topic);
            self.text(socket, topic_frame("unsubscribed", raw)).await
        } else {
            self.text(
                socket,
                error_frame("not_subscribed", "not subscribed to this topic", Some(raw)),
            )
            .await
        }
    }

    /// Sends the latest state of every topic that changed since the last look.
    async fn flush(&mut self, socket: &mut WebSocket) -> Result<(), Exit> {
        for topic in self.subscriber.take_dirty() {
            let Some(last) = self.topics.get(&topic) else {
                continue;
            };
            let name = topic.to_string();
            match render(&self.state, self.viewer, &topic).await {
                Ok(rendered) => {
                    if last.as_deref() == Some(rendered.data.as_str()) {
                        continue;
                    }
                    let frame = data_frame("update", &name, rendered.revision, &rendered.data);
                    self.topics.insert(topic, Some(rendered.data));
                    self.text(socket, frame).await?;
                }
                Err(e) if e.status() == StatusCode::NOT_FOUND => {
                    // The game was closed: tell the client and stop listening.
                    self.topics.remove(&topic);
                    self.state
                        .store()
                        .hub()
                        .unsubscribe(&self.subscriber, &topic);
                    self.text(socket, error_frame(e.code(), e.message(), Some(&name)))
                        .await?;
                }
                Err(e) => {
                    self.text(socket, error_frame(e.code(), e.message(), Some(&name)))
                        .await?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn shared(max_connections: usize, ticket_ttl_secs: u64) -> WsShared {
        WsShared::new(&WebsocketConfig {
            max_connections,
            ticket_ttl_secs,
            ..WebsocketConfig::default()
        })
    }

    #[test]
    fn tickets_work_once_before_they_expire() {
        let ws = shared(10, 30);
        let who = Uuid::from_u128(5);
        let (ticket, expires_at) = ws.mint(who, 1_000).expect("mint");
        assert_eq!(expires_at, 31_000);
        // Only a hash is stored, never the ticket itself.
        assert!(
            ws.tickets()
                .keys()
                .all(|h| h.as_slice() != ticket.as_bytes())
        );
        assert_eq!(ws.redeem(&ticket, 2_000), Some(who));
        assert_eq!(ws.redeem(&ticket, 2_000), None, "single use");
        let (late, _) = ws.mint(who, 1_000).expect("mint");
        assert_eq!(ws.redeem(&late, 31_000), None, "expired at the deadline");
        assert_eq!(
            ws.redeem(&late, 1_500),
            None,
            "an expired ticket is spent too"
        );
        assert_eq!(ws.redeem("nonsense", 1_500), None);
        let (a, _) = ws.mint(who, 0).expect("mint");
        let (b, _) = ws.mint(who, 0).expect("mint");
        assert_ne!(a, b, "tickets are random");
    }

    #[test]
    fn unredeemed_tickets_are_bounded_and_expired_ones_make_room() {
        let ws = shared(2, 10);
        let who = Uuid::from_u128(1);
        ws.mint(who, 0).expect("first");
        ws.mint(who, 0).expect("second");
        let full = ws.mint(who, 5_000).expect_err("full");
        assert_eq!(full.status(), StatusCode::SERVICE_UNAVAILABLE);
        ws.mint(who, 10_000).expect("the earlier ones expired");
        assert_eq!(ws.tickets().len(), 1);
    }

    #[test]
    fn connection_slots_are_limited_and_freed() {
        let ws = shared(1, 10);
        let slot = ws.try_connect().expect("first");
        assert!(ws.try_connect().is_none());
        drop(slot);
        assert!(ws.try_connect().is_some());
        ws.close_all();
        assert!(
            ws.try_connect().is_none(),
            "no new connections while shutting down"
        );
    }

    #[test]
    fn frames_are_well_formed_json() {
        let v: Value = serde_json::from_str(&data_frame("update", "table:x", 7, r#"{"a":[1]}"#))
            .expect("json");
        assert_eq!(
            v,
            json!({"type": "update", "topic": "table:x", "revision": 7, "data": {"a": [1]}})
        );
        let e: Value = serde_json::from_str(&error_frame("bad_request", "no \"way\"", Some("t")))
            .expect("json");
        assert_eq!(
            e,
            json!({"type": "error", "code": "bad_request", "message": "no \"way\"", "topic": "t"})
        );
        let e: Value = serde_json::from_str(&error_frame("x", "y", None)).expect("json");
        assert!(e.get("topic").is_none());
    }
}
