//! WebSocket client side of the simulator: connections, a background reader that validates every
//! frame, and `WsBot`, the per-player connection manager (reconnects, resubscribes, topic cache).
//!
//! Protocol (src/api/ws.rs): subscribe/unsubscribe/ping ops; subscribed/snapshot/update/
//! unsubscribed/pong/error frames; `data` is the JSON of the REST endpoint for the same viewer.
use super::{
    Ctx,
    api::Body,
    rake::RakeBook,
    stats::Stats,
    util::{list, str_at},
    view,
};
use futures_util::{SinkExt, StreamExt};
use rand::{Rng, RngExt};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    sync::{Mutex as AsyncMutex, Notify, mpsc},
    task::JoinHandle,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error as WsError, Message, client::IntoClientRequest, http::HeaderValue},
};

pub type Stream = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub enum Auth<'a> {
    Anonymous,
    Bearer(&'a str),
    Ticket(&'a str),
}

#[derive(Debug)]
pub enum ConnectError {
    /// The upgrade was answered with an HTTP status instead of 101.
    Refused(u16, String),
    Transport(String),
}

pub fn ws_url(base: &str, ticket: Option<&str>) -> String {
    let base = base
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    match ticket {
        Some(t) => format!("{base}/v1/ws?ticket={t}"),
        None => format!("{base}/v1/ws"),
    }
}

pub async fn connect(base: &str, auth: Auth<'_>) -> Result<Stream, ConnectError> {
    let ticket = match auth {
        Auth::Ticket(t) => Some(t),
        _ => None,
    };
    let mut req = ws_url(base, ticket)
        .into_client_request()
        .map_err(|e| ConnectError::Transport(e.to_string()))?;
    if let Auth::Bearer(t) = auth {
        let v = HeaderValue::from_str(&format!("Bearer {t}"))
            .map_err(|e| ConnectError::Transport(e.to_string()))?;
        req.headers_mut().insert("authorization", v);
    }
    match tokio::time::timeout(Duration::from_secs(15), connect_async(req)).await {
        Ok(Ok((s, _))) => Ok(s),
        Ok(Err(WsError::Http(resp))) => {
            let body = resp
                .body()
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).chars().take(160).collect())
                .unwrap_or_default();
            Err(ConnectError::Refused(resp.status().as_u16(), body))
        }
        Ok(Err(e)) => Err(ConnectError::Transport(e.to_string())),
        Err(_) => Err(ConnectError::Transport("upgrade timed out".into())),
    }
}

/// Withdrawal status order; statuses of one withdrawal must never move backwards.
fn status_rank(s: &str) -> u8 {
    match s {
        "pending" => 0,
        "signed" => 1,
        "broadcast" => 2,
        _ => 3, // confirmed | failed | cancelled
    }
}

// ---------------------------------------------------------------- shared state

#[derive(Default)]
pub struct AccountSeen {
    pub updates: u64,
    pub last: Option<Value>,
    /// Lowercase transaction hashes of every deposit receipt pushed so far.
    pub deposit_txs: HashSet<String>,
    /// Withdrawal id -> statuses in the order they were pushed (consecutive duplicates collapsed).
    pub withdrawals: HashMap<String, Vec<String>>,
}

pub struct Hooks {
    pub stats: Arc<Stats>,
    pub rake: Arc<RakeBook>,
    pub name: String,
    pub anonymous: bool,
    pub account: Mutex<AccountSeen>,
}

#[derive(Default, Clone)]
pub struct TopicState {
    pub subscribed: bool,
    pub seq: u64,
    pub revision: u64,
    pub data: Option<Value>,
    /// The server said `not_found`: the game is closed.
    pub gone: bool,
}

#[derive(Clone, Debug)]
pub struct Closed {
    pub code: Option<u16>,
    pub by_us: bool,
}

#[derive(Default)]
pub struct Inner {
    epoch: u64,
    seq: u64,
    pub topics: HashMap<String, TopicState>,
    pub closed: Option<Closed>,
}

#[derive(Default)]
pub struct Shared {
    pub inner: Mutex<Inner>,
    notify: Notify,
}

enum Out {
    Text(String),
    Close,
}

struct Conn {
    out: mpsc::UnboundedSender<Out>,
    task: JoinHandle<()>,
}

#[derive(PartialEq, Eq, Debug)]
pub enum Wait {
    Updated,
    Timeout,
    Closed,
}

pub struct WsBot {
    pub hooks: Arc<Hooks>,
    pub shared: Arc<Shared>,
    conn: AsyncMutex<Option<Conn>>,
    desired: Mutex<BTreeSet<String>>,
}

impl std::fmt::Debug for WsBot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WsBot({})", self.hooks.name)
    }
}

impl WsBot {
    pub fn new(name: &str, anonymous: bool, stats: Arc<Stats>, rake: Arc<RakeBook>) -> Arc<Self> {
        Arc::new(Self {
            hooks: Arc::new(Hooks {
                stats,
                rake,
                name: name.to_string(),
                anonymous,
                account: Mutex::new(AccountSeen::default()),
            }),
            shared: Arc::new(Shared::default()),
            conn: AsyncMutex::new(None),
            desired: Mutex::new(BTreeSet::new()),
        })
    }

    /// Connected and not closed by anybody.
    pub fn alive(&self) -> bool {
        self.shared.inner.lock().unwrap().closed.is_none()
            && self.conn.try_lock().map_or(true, |c| c.is_some())
    }

    pub fn epoch(&self) -> u64 {
        self.shared.inner.lock().unwrap().epoch
    }

    /// Opens a connection (header or ticket auth, at random) and re-subscribes to every wanted
    /// topic. Waits out restarts; returns false when no connection could be made.
    pub async fn connect(&self, ctx: &Ctx, token: Option<&str>, rng: &mut impl Rng) -> bool {
        let mut guard = self.conn.lock().await;
        if let Some(old) = guard.take() {
            old.task.abort();
        }
        let epoch = {
            let mut i = self.shared.inner.lock().unwrap();
            i.epoch += 1;
            i.closed = None;
            i.topics.clear();
            i.epoch
        };
        let began = Instant::now();
        let mut failures = 0;
        loop {
            if ctx.aborted() && began.elapsed() > Duration::from_secs(5) {
                return false;
            }
            let mut ticket = None;
            let method = match token {
                None => "anonymous",
                Some(_) if rng.random_bool(0.5) => "ticket",
                Some(_) => "bearer",
            };
            if method == "ticket" {
                let r = ctx
                    .api
                    .raw(
                        reqwest::Method::POST,
                        "/v1/ws/ticket",
                        token,
                        Body::None,
                        "ws_ticket",
                    )
                    .await;
                match (r.ok(), str_at(&r.body, &["ticket"])) {
                    (true, Some(t)) => ticket = Some(t.to_string()),
                    _ => {
                        if r.status != 0 && r.status != 503 {
                            ctx.stats
                                .fail("ws_ticket", format!("{}: {}", self.hooks.name, r.brief()));
                        }
                        failures += 1;
                        if !self.retry_wait(ctx, began, failures).await {
                            return false;
                        }
                        continue;
                    }
                }
            }
            let auth = match (method, token, &ticket) {
                ("ticket", _, Some(t)) => Auth::Ticket(t),
                ("bearer", Some(t), _) => Auth::Bearer(t),
                _ => Auth::Anonymous,
            };
            match connect(&ctx.api.base(), auth).await {
                Ok(stream) => {
                    ctx.stats.count(&format!("ws.connect.{method}"));
                    let (tx, rx) = mpsc::unbounded_channel();
                    let task = tokio::spawn(pump(
                        stream,
                        rx,
                        self.shared.clone(),
                        epoch,
                        self.hooks.clone(),
                    ));
                    for t in self.desired.lock().unwrap().iter() {
                        let _ = tx.send(Out::Text(
                            json!({"op": "subscribe", "topic": t}).to_string(),
                        ));
                    }
                    *guard = Some(Conn { out: tx, task });
                    return true;
                }
                Err(e) => {
                    ctx.stats.count("ws.connect_failed");
                    let ok_to_retry = match &e {
                        ConnectError::Refused(503, _) => true,
                        ConnectError::Refused(s, body) => {
                            ctx.stats.fail(
                                "ws_connect",
                                format!("{} {method}: upgrade refused {s} {body}", self.hooks.name),
                            );
                            false
                        }
                        ConnectError::Transport(m) => {
                            if !ctx
                                .api
                                .restarting
                                .load(std::sync::atomic::Ordering::Relaxed)
                                && failures >= 4
                            {
                                ctx.stats.fail(
                                    "ws_connect",
                                    format!("{} {method}: {m}", self.hooks.name),
                                );
                            }
                            true
                        }
                    };
                    failures += 1;
                    if !ok_to_retry || !self.retry_wait(ctx, began, failures).await {
                        return false;
                    }
                }
            }
        }
    }

    async fn retry_wait(&self, ctx: &Ctx, began: Instant, failures: u32) -> bool {
        let restarting = ctx
            .api
            .restarting
            .load(std::sync::atomic::Ordering::Relaxed);
        let limit = if restarting {
            Duration::from_secs(180)
        } else {
            Duration::from_secs(20)
        };
        if began.elapsed() > limit || failures > 60 {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        true
    }

    /// Reconnects when the connection is gone.
    pub async fn ensure(&self, ctx: &Ctx, token: Option<&str>, rng: &mut impl Rng) -> bool {
        if self.alive() {
            return true;
        }
        ctx.stats.count("ws.reconnect");
        self.connect(ctx, token, rng).await
    }

    /// Drops the connection: a close handshake, or an abrupt TCP drop.
    pub async fn disconnect(&self, clean: bool) {
        let mut guard = self.conn.lock().await;
        let Some(conn) = guard.take() else { return };
        if clean {
            let _ = conn.out.send(Out::Close);
            let _ = tokio::time::timeout(Duration::from_secs(3), conn.task).await;
        } else {
            conn.task.abort();
        }
        {
            let mut i = self.shared.inner.lock().unwrap();
            i.closed.get_or_insert(Closed {
                code: None,
                by_us: true,
            });
        }
        self.shared.notify.notify_waiters();
    }

    async fn send_op(&self, op: Value) {
        if let Some(c) = self.conn.lock().await.as_ref() {
            let _ = c.out.send(Out::Text(op.to_string()));
        }
    }

    pub async fn send_text(&self, text: String) {
        if let Some(c) = self.conn.lock().await.as_ref() {
            let _ = c.out.send(Out::Text(text));
        }
    }

    pub async fn sub(&self, topic: &str) {
        self.desired.lock().unwrap().insert(topic.to_string());
        self.send_op(json!({"op": "subscribe", "topic": topic}))
            .await;
    }

    pub async fn unsub(&self, topic: &str) {
        self.desired.lock().unwrap().remove(topic);
        self.shared.inner.lock().unwrap().topics.remove(topic);
        self.send_op(json!({"op": "unsubscribe", "topic": topic}))
            .await;
    }

    pub fn latest(&self, topic: &str) -> Option<TopicState> {
        self.shared
            .inner
            .lock()
            .unwrap()
            .topics
            .get(topic)
            .filter(|t| t.data.is_some() || t.gone)
            .cloned()
    }

    /// Waits until one of `topics` has a frame newer than `seen` (which is then brought up to date),
    /// the connection closes, or `timeout` passes.
    pub async fn wait_new(
        &self,
        topics: &[String],
        seen: &mut HashMap<String, u64>,
        timeout: Duration,
    ) -> Wait {
        let end = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.shared.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let i = self.shared.inner.lock().unwrap();
                let mut fresh = false;
                for t in topics {
                    if let Some(s) = i.topics.get(t).filter(|s| s.data.is_some() || s.gone)
                        && s.seq > seen.get(t).copied().unwrap_or(0)
                    {
                        seen.insert(t.clone(), s.seq);
                        fresh = true;
                    }
                }
                if fresh {
                    return Wait::Updated;
                }
                if i.closed.is_some() {
                    return Wait::Closed;
                }
            }
            if tokio::time::timeout_at(end, notified).await.is_err() {
                return Wait::Timeout;
            }
        }
    }
}

// ---------------------------------------------------------------- reader task

fn set_closed(shared: &Shared, epoch: u64, hooks: &Hooks, code: Option<u16>, detail: &str) {
    {
        let mut i = shared.inner.lock().unwrap();
        if i.epoch != epoch {
            return;
        }
        if i.closed.is_none() {
            i.closed = Some(Closed { code, by_us: false });
        }
    }
    let label = code.map_or("none".to_string(), |c| c.to_string());
    hooks.stats.count(&format!("ws.closed_by_server.{label}"));
    match code {
        // 1001: shutdown for the restart; None: the peer vanished (restart or kill).
        Some(1001) | None => {}
        Some(c) => hooks.stats.fail(
            "ws_unexpected_close",
            format!("{}: server closed with {c} ({detail})", hooks.name),
        ),
    }
    shared.notify.notify_waiters();
}

async fn pump(
    mut stream: Stream,
    mut rx: mpsc::UnboundedReceiver<Out>,
    shared: Arc<Shared>,
    epoch: u64,
    hooks: Arc<Hooks>,
) {
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(Out::Text(t)) => {
                    if stream.send(Message::text(t)).await.is_err() {
                        set_closed(&shared, epoch, &hooks, None, "send failed");
                        return;
                    }
                }
                Some(Out::Close) => {
                    let _ = stream.close(None).await;
                    return;
                }
                None => return,
            },
            msg = stream.next() => match msg {
                None => {
                    set_closed(&shared, epoch, &hooks, None, "eof");
                    return;
                }
                Some(Err(e)) => {
                    set_closed(&shared, epoch, &hooks, None, &e.to_string());
                    return;
                }
                Some(Ok(Message::Close(frame))) => {
                    let code = frame.map(|f| u16::from(f.code));
                    set_closed(&shared, epoch, &hooks, code, "close frame");
                    return;
                }
                Some(Ok(Message::Text(t))) => on_text(&shared, epoch, &hooks, t.as_str()),
                Some(Ok(_)) => {}
            }
        }
    }
}

fn on_text(shared: &Shared, epoch: u64, hooks: &Hooks, text: &str) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        hooks.stats.fail(
            "ws_frame",
            format!("{}: non-JSON frame {:.120}", hooks.name, text),
        );
        return;
    };
    let kind = str_at(&v, &["type"]).unwrap_or("");
    hooks.stats.count(&format!("ws.frames.{kind}"));
    let topic = str_at(&v, &["topic"]).unwrap_or("").to_string();
    let mut inner = shared.inner.lock().unwrap();
    if inner.epoch != epoch {
        return;
    }
    match kind {
        "subscribed" => {
            inner.topics.entry(topic).or_default().subscribed = true;
        }
        "unsubscribed" => {
            inner.topics.remove(&topic);
        }
        "pong" => {}
        "snapshot" | "update" => {
            let revision = v["revision"].as_u64();
            let (Some(revision), Some(data)) = (revision, v.get("data").filter(|d| !d.is_null()))
            else {
                hooks.stats.fail(
                    "ws_frame",
                    format!("{}: bad {kind} {:.160}", hooks.name, text),
                );
                return;
            };
            // A frame for a topic we gave up on can still be in flight.
            let Some(prev) = inner.topics.get(&topic).cloned() else {
                return;
            };
            if kind == "update" {
                if prev.data.is_none() {
                    hooks.stats.fail(
                        "ws_frame",
                        format!("{}: update for {topic} before its snapshot", hooks.name),
                    );
                }
                // Tournament table revisions are opaque hashes; all others count up.
                let opaque = topic.starts_with("tournament:") && topic.contains(":table:");
                if !opaque && revision < prev.revision {
                    hooks.stats.fail(
                        "ws_revision_regress",
                        format!(
                            "{}: {topic} revision {} -> {revision}",
                            hooks.name, prev.revision
                        ),
                    );
                }
                if prev.data.as_ref() == Some(data) {
                    hooks.stats.fail(
                        "ws_duplicate_update",
                        format!(
                            "{}: update for {topic} identical to the previous state (rev {revision})",
                            hooks.name
                        ),
                    );
                }
            }
            check_data(hooks, &topic, data);
            inner.seq += 1;
            let seq = inner.seq;
            let e = inner.topics.entry(topic).or_default();
            e.seq = seq;
            e.revision = revision;
            e.data = Some(data.clone());
            e.gone = false;
        }
        "error" => {
            let code = str_at(&v, &["code"]).unwrap_or("");
            match (code, topic.as_str()) {
                // `unknown_table`: a tournament table that was merged away.
                ("not_found" | "unknown_table", t) if !t.is_empty() => {
                    hooks.stats.count("ws.game_closed_pushed");
                    inner.seq += 1;
                    let seq = inner.seq;
                    let e = inner.topics.entry(topic).or_default();
                    e.gone = true;
                    e.seq = seq;
                }
                // The game closed (not_found) and the server dropped the topic before we unsubscribed.
                ("not_subscribed", _) => hooks.stats.count("ws.not_subscribed_after_close"),
                _ => hooks.stats.fail(
                    "ws_error_frame",
                    format!("{}: unexpected error frame {:.200}", hooks.name, text),
                ),
            }
        }
        other => hooks.stats.fail(
            "ws_frame",
            format!(
                "{}: unknown frame type `{other}`: {:.120}",
                hooks.name, text
            ),
        ),
    }
    drop(inner);
    shared.notify.notify_waiters();
}

/// Content checks of a pushed state (hole cards, rake, shapes) and bookkeeping of account pushes.
fn check_data(hooks: &Hooks, topic: &str, data: &Value) {
    let who = &hooks.name;
    if topic.starts_with("table:")
        || (topic.starts_with("tournament:") && topic.contains(":table:"))
    {
        let hand = data
            .get("table")
            .and_then(|t| t.get("hand"))
            .filter(|h| h.is_object());
        // An authenticated viewer sees at most their own pair (a player who left may still see
        // the pair they were dealt); an anonymous one sees none before a showdown.
        let n = view::hidden_cards_visible(hand, !hooks.anonymous);
        if n > 0 {
            hooks.stats.fail(
                "hole_card_leak",
                format!("{who}: {n} foreign hole card(s) pushed on {topic}"),
            );
        }
        if topic.starts_with("table:") {
            hooks.rake.observe_cash(&hooks.stats, topic, data);
        } else {
            hooks
                .rake
                .observe_tournament_table(&hooks.stats, topic, data);
        }
    } else if topic == "account" {
        let mut a = hooks.account.lock().unwrap();
        if data.get("me").is_none()
            || !data["deposits"].is_array()
            || !data["withdrawals"].is_array()
        {
            hooks.stats.fail(
                "ws_frame",
                format!("{who}: malformed account data {:.160}", data.to_string()),
            );
            return;
        }
        a.updates += 1;
        for d in list(&data["deposits"]) {
            if let Some(tx) = str_at(&d, &["tx"]) {
                a.deposit_txs.insert(tx.to_lowercase());
            }
        }
        for w in list(&data["withdrawals"]) {
            let (Some(id), Some(st)) = (str_at(&w, &["id"]), str_at(&w, &["status"])) else {
                continue;
            };
            let seen = a.withdrawals.entry(id.to_string()).or_default();
            if seen.last().map(String::as_str) != Some(st) {
                seen.push(st.to_string());
            }
        }
        a.last = Some(data.clone());
    } else if topic == "lobby" {
        if !data["tables"].is_array() || !data["tournaments"].is_array() {
            hooks.stats.fail(
                "ws_frame",
                format!("{who}: malformed lobby data {:.160}", data.to_string()),
            );
        }
    } else if topic.starts_with("tournament:") && !data["tournament"].is_object() {
        hooks.stats.fail(
            "ws_frame",
            format!("{who}: malformed tournament data on {topic}"),
        );
    }
}

/// Withdrawal statuses must only move forward (pending -> signed -> broadcast -> terminal).
pub fn check_withdrawal_history(hooks: &Hooks) {
    let a = hooks.account.lock().unwrap();
    for (id, seq) in &a.withdrawals {
        let ranks: Vec<u8> = seq.iter().map(|s| status_rank(s)).collect();
        let terminal = seq.iter().filter(|s| status_rank(s) == 3).count();
        if ranks.windows(2).any(|w| w[0] > w[1]) || terminal > 1 {
            hooks.stats.fail(
                "ws_withdrawal_history",
                format!("{}: withdrawal {id} pushed statuses {seq:?}", hooks.name),
            );
        }
    }
}
