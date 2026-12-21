//! One unattended play-chip cash seat, with push updates and revision-guarded actions.

mod account;
mod api;
mod llm;
mod notes;
mod policy;
#[cfg(test)]
mod tests;

use std::{collections::VecDeque, path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use clap::{Args, ValueEnum};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::{
    clock::unix_millis,
    poker::{
        engine::{HandView, LegalActions},
        rng,
    },
};

use self::{
    account::Game,
    api::{Api, Frame, Socket, Table},
    llm::{Llm, Usage},
};

type Result<T, E = Box<dyn std::error::Error + Send + Sync>> = std::result::Result<T, E>;

pub(crate) const ENV_HELP: &str = "\
Environment:
  NLH_TOKEN          Account token or, preferably, a scoped agent key.
  NLH_BASE           Server URL when --base is not supplied.
  OPENAI_BASE_URL    Chat Completions base URL (e.g. https://api.openai.com/v1).
  OPENAI_API_KEY     API key for the model provider.
  OPENAI_MODEL       Model name.
  OPENAI_MAX_TOKENS  Optional output token limit (default: 800).

Use HTTPS for remote services. The llm policy sends your game view to the model provider.
Use --policy rules to play without a model provider.";

#[derive(Args, Debug)]
pub struct Options {
    /// Play-chip cash game ID from GET /v1/games (e.g. play-6-max-5-10).
    #[arg(long, value_parser = account::game_id)]
    game: String,
    /// Room URL (default: NLH_BASE or http://127.0.0.1:8080).
    #[arg(long, value_name = "URL")]
    base: Option<String>,
    /// Buy-in in play chips (default: 100 big blinds within the allowed range).
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    buy_in: Option<u64>,
    /// Account name for new registration (default: generated).
    #[arg(long)]
    name: Option<String>,
    /// Read or save a private JSON token bound to this room URL.
    #[arg(long, value_name = "FILE")]
    token_file: Option<PathBuf>,
    /// Decision policy.
    #[arg(long, value_enum, default_value = "llm")]
    policy: Policy,
    /// What to play when the model cannot provide a timely, legal move.
    #[arg(long, value_enum, default_value = "safe")]
    fallback: Fallback,
    /// Reserve this many milliseconds before the room's turn deadline.
    #[arg(long, default_value_t = 4_000)]
    margin_ms: u64,
    /// Total time cap for one model decision, including provider retries.
    #[arg(long, default_value_t = 20_000, value_parser = clap::value_parser!(u64).range(1..=300_000))]
    llm_timeout_ms: u64,
    /// Disable loading and updating opponent notes with the LLM policy.
    #[arg(long)]
    no_notes: bool,
    /// Leave after this many completed hands (default: play until interrupted).
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    hands: Option<u64>,
    /// Label to include in the final summary (default: account name).
    #[arg(long)]
    label: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Policy {
    Llm,
    Rules,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Fallback {
    Safe,
    Rules,
}

pub(crate) fn run(options: Options) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run_until(options, crate::app::shutdown_signal()))
}

async fn run_until(options: Options, shutdown: impl Future<Output = ()>) -> Result<()> {
    // Poll the signal during startup as well as play, but do not cancel a
    // seating POST mid-flight: its response is needed for graceful cleanup.
    tokio::pin!(shutdown);
    let setup = setup(&options);
    tokio::pin!(setup);
    let (api, game, me, llm) = tokio::select! {
        biased;
        () = &mut shutdown => return Ok(()),
        result = &mut setup => result?,
    };
    run_session(&options, api, &game, me, llm, shutdown).await
}

async fn run_session(
    options: &Options,
    api: Api,
    game: &Game,
    mut me: account::Account,
    llm: Option<Llm>,
    mut shutdown: Pin<&mut impl Future<Output = ()>>,
) -> Result<()> {
    let api = Arc::new(api);
    let mut runner = Runner {
        api: &api,
        tls: Arc::new(crate::http::tls_config()?),
        game,
        options,
        llm,
        stats: Stats::default(),
        notes: None,
        jobs: None,
    };
    let mut worker = None;
    if let Some(llm) = runner.llm.as_ref().filter(|_| !options.no_notes) {
        let cache = tokio::select! {
            biased;
            () = &mut shutdown => return Ok(()),
            cache = notes::load(&api) => cache,
        };
        let (update, read) = watch::channel(notes::Snapshot {
            notes: cache,
            ..notes::Snapshot::default()
        });
        let (send, receive) = mpsc::channel(4);
        worker = Some(tokio::spawn(notes::run(
            api.clone(),
            llm.clone(),
            me.id,
            game.asset.clone(),
            receive,
            update,
        )));
        runner.notes = Some(read);
        runner.jobs = Some(send);
    }

    let result = loop {
        let mut stopping = false;
        let first = {
            let seating = account::seat(&api, game, options, &me);
            tokio::pin!(seating);
            tokio::select! {
                biased;
                () = &mut shutdown => {
                    stopping = true;
                    seating.await
                }
                result = &mut seating => result,
            }
        };
        let first = match first {
            Ok(table) => table,
            Err(e) if stopping => {
                eprintln!("agent: could not confirm seat during shutdown: {e}");
                break Ok(End::Stopped);
            }
            Err(e) => break Err(e),
        };
        let id = first.id;
        println!("agent: seated at {id} ({})", game.id);
        let outcome = if stopping {
            Ok(End::Stopped)
        } else {
            tokio::select! {
                biased;
                () = &mut shutdown => Ok(End::Stopped),
                result = runner.play(first, me.id) => result,
            }
        };
        if matches!(outcome, Ok(End::Leaving)) {
            break outcome;
        } else if matches!(outcome, Ok(End::Lost)) {
            let updated = tokio::select! {
                biased;
                () = &mut shutdown => break Ok(End::Stopped),
                reply = async {
                    sleep(Duration::from_millis(1500)).await;
                    api.get("v1/me").await
                } => reply,
            };
            match updated {
                Ok(account) => me = account,
                Err(e) => break Err(e.into()),
            }
        } else {
            // Leaving mid-hand marks the seat to fold and leave under room rules.
            let left: Result<Table, _> =
                api::json(api.request(Method::POST, &format!("v1/tables/{id}/leave"))).await;
            if let Err(e) = left
                && !e.is("not_seated")
                && !e.status(StatusCode::NOT_FOUND)
            {
                eprintln!("agent: leave failed: {e}");
                break outcome.and(Err(e.into()));
            }
            break outcome;
        }
    };

    drop(runner.jobs.take());
    if let Some(mut worker) = worker {
        if matches!(result, Ok(End::HandLimit)) {
            // Give the final completed hand a chance to persist its notes,
            // without holding the seat or waiting indefinitely at exit.
            tokio::select! {
                biased;
                () = &mut shutdown => {}
                _ = timeout(Duration::from_secs(5), &mut worker) => {}
            }
        }
        if !worker.is_finished() {
            worker.abort();
            let _ = worker.await;
        }
    }
    if let Some(notes) = &runner.notes {
        let snapshot = notes.borrow();
        runner.stats.notes_written = snapshot.written;
        runner.stats.tokens.add(&snapshot.usage);
    }
    runner
        .stats
        .print(options.label.as_deref().unwrap_or(&me.name));
    result.map(|_| ())
}

async fn setup(options: &Options) -> Result<(Api, Game, account::Account, Option<Llm>)> {
    let base = options
        .base
        .clone()
        .or_else(|| std::env::var("NLH_BASE").ok());
    let mut api = Api::new(api::base_url(
        base.as_deref().unwrap_or("http://127.0.0.1:8080"),
    )?)?;
    let llm = match options.policy {
        Policy::Llm => Some(Llm::new(Duration::from_millis(options.llm_timeout_ms))?),
        Policy::Rules => None,
    };
    // Reject a token-file room mismatch before any HTTP request. Validate the
    // game with unauthenticated requests before using or establishing an account.
    let credentials = account::credentials(&api.base, options.token_file.as_deref())?;
    let game = Game::play_game(&api, &options.game).await?;
    api.token = credentials;
    let me = account::bootstrap(&mut api, options).await?;
    Ok((api, game, me, llm))
}

enum End {
    HandLimit,
    Leaving,
    Lost,
    Stopped,
}

struct Runner<'a> {
    api: &'a Api,
    tls: Arc<rustls::ClientConfig>,
    game: &'a Game,
    options: &'a Options,
    llm: Option<Llm>,
    stats: Stats,
    notes: Option<watch::Receiver<notes::Snapshot>>,
    jobs: Option<mpsc::Sender<notes::Job>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TurnKey {
    hand: u64,
    since: u64,
}

struct Turn<'a> {
    key: TurnKey,
    deadline: u64,
    you: usize,
    hand: &'a HandView,
    legal: &'a LegalActions,
}

impl<'a> Turn<'a> {
    fn of(view: &'a Table, you: usize) -> Option<Self> {
        let table = &view.table;
        let hand = table
            .hand
            .as_ref()
            .filter(|h| !h.finished && h.actor == Some(you))?;
        Some(Self {
            key: TurnKey {
                hand: table.hand_number,
                since: table.turn_started_at?,
            },
            deadline: view.turn_deadline?,
            you,
            hand,
            legal: hand.legal.as_ref()?,
        })
    }
}

fn own_seat(view: &Table, player: Uuid) -> Option<usize> {
    let you = view.table.you?;
    let seat = view.table.seats.get(you)?.as_ref()?;
    (seat.player == player).then_some(you)
}

impl Runner<'_> {
    async fn play(&mut self, first: Table, player: Uuid) -> Result<End> {
        let id = first.id;
        let topic = format!("table:{id}");
        let mut history = History::default();
        let mut revision = first.revision;
        let mut last_hand = first.last_hand;
        let mut played = None;
        let mut acted = None;
        let mut pending = Some(first);
        let mut socket = None;
        let mut retry = Instant::now();
        let mut poll_at = Instant::now() + Duration::from_secs(1);
        let mut backoff = 500;
        loop {
            if let Some(view) = pending.take()
                && view.revision >= revision
            {
                if view.id != id || !self.game.accepts(&view) {
                    return Err("received a table update for a different game".into());
                }
                let you = own_seat(&view, player);
                revision = view.revision;
                if let Some(hand) = view.table.hand.as_ref() {
                    history.observe(view.table.hand_number, hand);
                }
                let dealt = you.is_some_and(|you| {
                    view.table
                        .hand
                        .as_ref()
                        .and_then(|h| h.players.get(you))
                        .is_some_and(|p| p.hole_cards.is_some())
                });
                let finished_number = view
                    .table
                    .hand_number
                    .saturating_sub(u64::from(view.table.hand_live));
                if view.last_hand != last_hand {
                    last_hand = view.last_hand;
                    if let Some(hand) = last_hand
                        && (played == Some(finished_number) || (dealt && !view.table.hand_live))
                    {
                        self.stats.hands += 1;
                        println!("agent: completed hand {hand} ({})", self.stats.hands);
                        if let Some(jobs) = &self.jobs {
                            let _ = jobs.try_send(notes::Job { hand, table: id });
                        }
                        if self
                            .options
                            .hands
                            .is_some_and(|limit| self.stats.hands >= limit)
                        {
                            return Ok(End::HandLimit);
                        }
                    }
                }
                let Some(you) = you else { return Ok(End::Lost) };
                if view.table.seats[you].as_ref().is_some_and(|s| s.leaving) {
                    return Ok(End::Leaving);
                }
                if dealt && view.table.hand_live {
                    played = Some(view.table.hand_number);
                }
                if let Some(turn) = Turn::of(&view, you)
                    && acted != Some(turn.key)
                    && turn.deadline > unix_millis()
                {
                    acted = Some(turn.key);
                    pending = self.act(&view, &turn, &history, player).await?;
                    if pending.is_some() {
                        continue;
                    }
                }
            }

            tokio::select! {
                biased;
                () = sleep_until(poll_at) => {
                    match self.api.table(id).await {
                        Ok(view) => pending = Some(view),
                        Err(e) if e.status(StatusCode::NOT_FOUND) => return Ok(End::Lost),
                        Err(e) if e.transient() => {
                            self.stats.http_errors += 1;
                        }
                        Err(e) => return Err(e.into()),
                    }
                    self.stats.polls += 1;
                    poll_at = Instant::now() + Duration::from_secs(1);
                }
                () = sleep_until(retry), if socket.is_none() => {
                    let subscription = json!({"op": "subscribe", "topic": topic}).to_string();
                    let opened = async {
                        let mut ws = self.api.connect(&self.tls).await?;
                        timeout(api::TIMEOUT, ws.send(Message::Text(subscription.into()))).await??;
                        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(ws)
                    }.await;
                    match opened {
                        Ok(ws) => {
                            self.stats.ws_connects += 1;
                            socket = Some(ws);
                        }
                        Err(_) => {
                            self.stats.ws_errors += 1;
                            retry = retry_after(backoff);
                            backoff = (backoff * 2).min(15_000);
                        }
                    }
                }
                frame = next_message(&mut socket) => {
                    match frame {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(Frame::Snapshot { topic: received, data } | Frame::Update { topic: received, data }) =
                                serde_json::from_str::<Frame>(&text)
                                && received == topic
                            {
                                pending = Some(*data);
                                poll_at = Instant::now() + Duration::from_secs(8);
                                backoff = 500;
                            }
                        }
                        Some(Ok(Message::Ping(_))) => {
                            // Tungstenite queues pong on read; flush it even if
                            // no more events are arriving on this idle table.
                            if let Some(ws) = socket.as_mut()
                                && !matches!(timeout(api::TIMEOUT, ws.flush()).await, Ok(Ok(())))
                            {
                                socket = None;
                            }
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => socket = None,
                        _ => {}
                    }
                    if socket.is_none() {
                        self.stats.ws_errors += 1;
                        retry = retry_after(backoff);
                        backoff = (backoff * 2).min(15_000);
                        poll_at = Instant::now();
                    }
                }
            }
        }
    }

    async fn act(
        &mut self,
        view: &Table,
        turn: &Turn<'_>,
        history: &History,
        player: Uuid,
    ) -> Result<Option<Table>> {
        let began = Instant::now();
        let mut source = "rules";
        let mut decision = if let Some(llm) = &mut self.llm {
            let budget = turn
                .deadline
                .saturating_sub(unix_millis())
                .saturating_sub(self.options.margin_ms)
                .min(self.options.llm_timeout_ms);
            let choose = if budget == 0 {
                Err("no_time")
            } else {
                let prompt = prompt(view, turn, history, self.notes.as_ref());
                match timeout(Duration::from_millis(budget), llm.decide(&prompt)).await {
                    Err(_) => Err("timeout"),
                    Ok(Err(_)) => Err("provider_error"),
                    Ok(Ok((decision, usage))) => {
                        self.stats.tokens.add(&usage);
                        decision
                            .and_then(|d| d.legalize(turn.legal))
                            .ok_or("invalid_decision")
                    }
                }
            };
            match choose {
                Ok(action) => {
                    source = "llm";
                    Some(action)
                }
                Err(reason) => {
                    source = "fallback";
                    self.stats.fallback(reason);
                    match self.options.fallback {
                        Fallback::Safe => policy::safe(turn.legal),
                        Fallback::Rules => policy::rules(turn.hand, turn.you, turn.legal),
                    }
                }
            }
        } else {
            policy::rules(turn.hand, turn.you, turn.legal)
        };
        let mut fresh = None;
        let mut revision = view.revision;
        for _ in 0..4 {
            let Some(action) = decision.take() else { break };
            let path = format!("v1/tables/{}/actions", view.id);
            let body = json!({"revision": revision, "action": action});
            let remaining = turn.deadline.saturating_sub(unix_millis());
            if remaining == 0 {
                break;
            }
            match timeout(
                Duration::from_millis(remaining).min(api::TIMEOUT),
                self.api.post::<Table>(&path, &body),
            )
            .await
            {
                Ok(Ok(updated)) => {
                    self.stats.acted(began.elapsed());
                    println!(
                        "agent: hand {} {:?}: {:?} ({source})",
                        turn.key.hand, turn.hand.street, action
                    );
                    return Ok(Some(updated));
                }
                Ok(Err(e)) => {
                    self.stats.http_errors += 1;
                    if e.is("stale_revision") {
                        self.stats.stale_revisions += 1;
                    } else if e.status(StatusCode::UNPROCESSABLE_ENTITY) {
                        let safe = fresh
                            .as_ref()
                            .and_then(|v| Turn::of(v, turn.you))
                            .map_or(turn.legal, |t| t.legal);
                        decision = policy::safe(safe).filter(|next| *next != action);
                        source = "fallback";
                        self.stats.fallback("server_rejected");
                        continue;
                    } else if !e.transient() {
                        if e.status(StatusCode::UNAUTHORIZED) || e.status(StatusCode::FORBIDDEN) {
                            return Err(e.into());
                        }
                        break;
                    }
                }
                Err(_) => self.stats.http_errors += 1,
            }
            // Re-read on stale or ambiguous submissions. Only retry the same
            // logical turn; the first POST may already have succeeded.
            let remaining = turn.deadline.saturating_sub(unix_millis());
            if remaining == 0 {
                break;
            }
            match timeout(Duration::from_millis(remaining), self.api.table(view.id)).await {
                Ok(Ok(updated)) if updated.id == view.id && self.game.accepts(&updated) => {
                    let current = own_seat(&updated, player)
                        .filter(|&you| {
                            updated.table.seats[you]
                                .as_ref()
                                .is_some_and(|s| !s.leaving)
                        })
                        .and_then(|you| Turn::of(&updated, you));
                    if let Some(current) = current.filter(|t| t.key == turn.key)
                        && updated.revision >= revision
                    {
                        revision = updated.revision;
                        decision = policy::revalidate(action, current.legal)
                            .or_else(|| policy::safe(current.legal));
                    }
                    fresh = Some(updated);
                }
                _ => break,
            }
        }
        Ok(fresh)
    }
}

async fn next_message(
    socket: &mut Option<Socket>,
) -> Option<Result<Message, tokio_tungstenite::tungstenite::Error>> {
    match socket {
        Some(socket) => socket.next().await,
        None => std::future::pending().await,
    }
}

fn retry_after(backoff: usize) -> Instant {
    Instant::now() + Duration::from_millis((backoff / 2 + rng::below(backoff)) as u64)
}

#[derive(Default)]
struct Stats {
    hands: u64,
    decisions: u64,
    latency: VecDeque<u64>,
    fallbacks: std::collections::BTreeMap<&'static str, u64>,
    ws_connects: u64,
    ws_errors: u64,
    polls: u64,
    stale_revisions: u64,
    http_errors: u64,
    notes_written: u64,
    tokens: Usage,
}

impl Stats {
    fn acted(&mut self, took: Duration) {
        self.decisions += 1;
        if self.latency.len() == 4096 {
            self.latency.pop_front();
        }
        self.latency.push_back(took.as_millis() as u64);
    }

    fn fallback(&mut self, reason: &'static str) {
        *self.fallbacks.entry(reason).or_default() += 1;
        eprintln!("agent: fallback ({reason})");
    }

    fn print(&mut self, label: &str) {
        let latency = self.latency.make_contiguous();
        latency.sort_unstable();
        let percentile =
            |q: usize| latency.get((latency.len() * q).div_ceil(100).saturating_sub(1));
        println!(
            "SUMMARY {}",
            json!({
                "agent": label, "hands": self.hands, "decisions": self.decisions,
                "decision_ms_p50": percentile(50), "decision_ms_p95": percentile(95),
                "fallbacks": self.fallbacks, "tokens": self.tokens, "notes_written": self.notes_written,
                "ws_connects": self.ws_connects, "ws_errors": self.ws_errors, "polls": self.polls,
                "http_errors": self.http_errors, "stale_revisions": self.stale_revisions,
            })
        );
    }
}

#[derive(Default)]
struct History {
    previous: Option<(u64, HandView)>,
    changes: VecDeque<Value>,
}

impl History {
    fn observe(&mut self, number: u64, hand: &HandView) {
        if let Some((prev_number, previous)) = &self.previous
            && *prev_number == number
        {
            // Pushes can coalesce. Include only public changes we can
            // confirm, not guessed action types or their order.
            for (before, after) in previous.players.iter().zip(&hand.players) {
                let folded = after.folded && !before.folded;
                let committed = after.committed.saturating_sub(before.committed);
                if folded || committed != 0 {
                    if self.changes.len() == 24 {
                        self.changes.pop_front();
                    }
                    self.changes.push_back(json!({
                        "observed_on": hand.street, "seat": after.seat, "folded": folded, "chips_added": committed,
                    }));
                }
            }
        } else {
            self.changes.clear();
        }
        self.previous = Some((number, hand.clone()));
    }
}

fn card_names(cards: &[u8]) -> Vec<String> {
    cards
        .iter()
        .filter_map(|&c| {
            let rank = *b"23456789TJQKA".get(usize::from(c % 13))?;
            let suit = *b"cdhs".get(usize::from(c / 13))?;
            Some(format!("{}{}", char::from(rank), char::from(suit)))
        })
        .collect()
}

fn prompt(
    view: &Table,
    turn: &Turn<'_>,
    history: &History,
    notes: Option<&watch::Receiver<notes::Snapshot>>,
) -> Value {
    let notes = notes.map(watch::Receiver::borrow);
    let hand = turn.hand;
    let players: Vec<_> = hand
        .players
        .iter()
        .filter(|p| p.occupied)
        .map(|p| {
            let id = view
                .table
                .seats
                .get(p.seat)
                .and_then(Option::as_ref)
                .map(|s| s.player);
            let note = id
                .filter(|_| p.seat != turn.you)
                .and_then(|id| notes.as_ref()?.notes.get(&id))
                .map(|note| note.text.as_str());
            json!({
                "seat": p.seat, "name": id.and_then(|id| view.names.get(&id)),
                "stack": p.stack, "street_bet": p.street_bet,
                "folded": p.folded, "all_in": p.all_in, "opponent_note": note
            })
        })
        .collect();
    let cards = hand.players.get(turn.you).and_then(|p| p.hole_cards);
    json!({
        "hand_number": turn.key.hand, "street": hand.street, "you": turn.you,
        "button": hand.button, "small_blind_seat": hand.small_blind_seat, "big_blind_seat": hand.big_blind_seat,
        "blinds": [hand.small_blind, hand.big_blind], "legal": turn.legal,
        "hole_cards": card_names(cards.as_ref().map_or(&[], |c| &c[..])),
        "board": card_names(&hand.board), "pot": hand.pot, "current_bet": hand.current_bet,
        "players": players, "observed_changes": history.changes,
    })
}
