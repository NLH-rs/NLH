//! An unattended cash game player: it keeps one seat, decides with a language
//! model or built-in rules, and stops when its goal or limits say so.
//!
//! It is a client of the public REST and WebSocket API, not of MCP: a push per
//! turn and revision-guarded actions need no model to run the loop.

mod account;
mod api;
mod coach;
mod context;
mod goal;
mod llm;
mod policy;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use clap::{Args, ValueEnum};
use futures_util::{FutureExt, SinkExt, StreamExt};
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
    history::HandDetail,
    poker::{
        engine::{HandView, LegalActions},
        rng,
    },
};

use self::{
    account::{Account, Game, Seated, Target, patient},
    api::{Api, Frame, Socket, Table},
    coach::{Coach, Duties, Snapshot},
    goal::{End, Limits, Money, Plan},
    llm::{Failure, Llm, Question},
};

type Result<T, E = Box<dyn std::error::Error + Send + Sync>> = std::result::Result<T, E>;

/// The loop looks for the wanted opponent this long, and this often.
const SEARCH_TIME: Duration = Duration::from_secs(600);
const SEARCH_EVERY: Duration = Duration::from_secs(10);
/// An opponent who left may be back for the next hand.
const OPPONENT_GRACE: Duration = Duration::from_secs(45);
/// After this many failed decisions in a row the model gets a rest, so an
/// outage does not run down every clock.
const BREAKER_TRIPS: u32 = 3;
const BREAKER_REST: Duration = Duration::from_secs(60);
const REFUSED_REST: Duration = Duration::from_secs(300);

/// Exit status when the session ended before its goal or limit.
pub(crate) const NOT_ACHIEVED: u8 = 3;

pub(crate) const AFTER_HELP: &str = "\
Environment:
  NLH_BASE         Room URL when --base is not given.
  NLH_TOKEN        Account token or, better, a scoped agent key.
  OPENAI_BASE_URL  Chat Completions base URL (e.g. https://api.openai.com/v1).
  OPENAI_API_KEY   API key of the model provider.
  OPENAI_MODEL     Model name.

Examples:
  nlh agent --game play-6-max-5-10 --hands 200
  nlh agent --goal \"Play 100 hands at a 9-max table and leave\"
  nlh agent --goal \"Join the table with Opus and play until its strategy and weaknesses are clear\"
  nlh agent --goal \"Play until I am 10 USDC up or down\" --real-money
  nlh agent --goal \"...\" --dry-run

Progress goes to stderr; the last line on stdout is a JSON summary.
Exit status: 0 done as asked, 1 error, 2 wrong usage, 3 ended before the goal or limit was reached.

The llm policy sends your view of the game to the model provider. Use HTTPS for remote services.";

#[derive(Args, Debug)]
#[command(group = clap::ArgGroup::new("what").required(true).multiple(true).args(["game", "table", "goal"]))]
pub struct Options {
    /// Cash game to play: an id from GET /v1/games (e.g. play-6-max-5-10).
    #[arg(long, value_name = "ID", value_parser = account::game_id, help_heading = "Task")]
    game: Option<String>,
    /// Sit at exactly this table.
    #[arg(
        long,
        value_name = "UUID",
        conflicts_with = "game",
        help_heading = "Task"
    )]
    table: Option<Uuid>,
    /// What to achieve, in your own words. It is turned into a plan once;
    /// hands, time and money are then enforced exactly, and any other
    /// condition is judged by the model after every hand.
    #[arg(long, value_name = "TEXT", help_heading = "Task")]
    goal: Option<String>,
    /// Print the plan for the task as JSON and exit without playing.
    #[arg(long, help_heading = "Task")]
    dry_run: bool,

    /// Leave after this many completed hands.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..), help_heading = "Limits")]
    hands: Option<u64>,
    /// Leave after this many minutes, once the hand is over.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..), help_heading = "Limits")]
    max_minutes: Option<u64>,
    /// Never put more than this at risk: chips, 50bb, or an amount of the
    /// game's currency such as 10usdc.
    #[arg(long, value_name = "AMOUNT", help_heading = "Limits")]
    max_loss: Option<Money>,
    /// Leave once this much is won, in the same units.
    #[arg(long, value_name = "AMOUNT", help_heading = "Limits")]
    stop_win: Option<Money>,
    /// Buy-in in chips (default: 100 big blinds within the allowed range).
    #[arg(long, value_name = "CHIPS", value_parser = clap::value_parser!(u64).range(1..), help_heading = "Limits")]
    buy_in: Option<u64>,
    /// Allow games for real money. Needs a loss limit, here or in the goal.
    #[arg(long, help_heading = "Limits")]
    real_money: bool,

    /// Room URL.
    #[arg(
        long,
        value_name = "URL",
        env = "NLH_BASE",
        default_value = "http://127.0.0.1:8080",
        hide_env = true,
        help_heading = "Account"
    )]
    base: String,
    /// Name of a new account (default: generated).
    #[arg(long, value_name = "NAME", help_heading = "Account")]
    name: Option<String>,
    /// Read or save the account token in this private file, bound to the room.
    #[arg(long, value_name = "FILE", help_heading = "Account")]
    token_file: Option<PathBuf>,

    /// Who decides: the language model, or built-in rules without one.
    #[arg(long, value_enum, default_value_t = Policy::Llm, help_heading = "Decisions")]
    policy: Policy,
    /// What to play when the model has no legal move in time.
    #[arg(long, value_enum, default_value_t = Fallback::Rules, help_heading = "Decisions")]
    fallback: Fallback,
    /// Reserve this much of every turn for sending the action.
    #[arg(
        long,
        value_name = "MS",
        default_value_t = 4_000,
        help_heading = "Decisions"
    )]
    margin_ms: u64,
    /// Most time for one decision, all retries included.
    #[arg(long, value_name = "MS", default_value_t = 20_000, value_parser = clap::value_parser!(u64).range(1..=300_000), help_heading = "Decisions")]
    llm_timeout_ms: u64,
    /// Neither read nor write notes about opponents.
    #[arg(long, help_heading = "Decisions")]
    no_notes: bool,

    /// Name of this run in the summary (default: the account's name).
    #[arg(long, value_name = "TEXT", help_heading = "Output")]
    label: Option<String>,
    /// Also print the reason for every decision.
    #[arg(short, long, help_heading = "Output")]
    verbose: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Policy {
    /// The model in OPENAI_MODEL.
    Llm,
    /// Built-in rules; no model provider needed.
    Rules,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Fallback {
    /// Play by the built-in rules.
    Rules,
    /// Check if it is free, else fold.
    Safe,
}

/// Plays as asked; `false` if the session ended before its goal was reached.
pub(crate) fn run(options: Options) -> Result<bool> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run_until(options, crate::app::shutdown_signal()))
}

async fn run_until(options: Options, shutdown: impl Future<Output = ()>) -> Result<bool> {
    // Poll the signal during startup as well as play, but do not cancel a
    // seating POST mid-flight: its response is needed for graceful cleanup.
    // Fused, because cleanup polls it again after it has fired.
    let shutdown = shutdown.fuse();
    tokio::pin!(shutdown);
    let setup = setup(&options);
    tokio::pin!(setup);
    let ready = tokio::select! {
        biased;
        () = &mut shutdown => return Ok(true),
        result = &mut setup => result?,
    };
    match ready {
        Some(session) => session.run(shutdown).await,
        None => Ok(true),
    }
}

/// Everything decided before the first seat; `None` after a dry run.
async fn setup(options: &Options) -> Result<Option<Session<'_>>> {
    let mut api = Api::new(api::base_url(&options.base)?)?;
    let llm = match options.policy {
        Policy::Llm => Some(Llm::from_env()?),
        Policy::Rules => None,
    };
    if options.goal.is_some() && llm.is_none() {
        return Err("--goal needs --policy llm".into());
    }
    // Reject a token-file room mismatch before any HTTP request, and settle
    // the task with public requests before using or creating an account.
    let credentials = account::credentials(&api.base, options.token_file.as_deref())?;
    let games = match &options.goal {
        Some(_) => Game::list(&api, options.real_money).await?,
        None => Vec::new(),
    };
    let mut plan = Plan::make(options, &games, llm.as_ref()).await?;
    if let Some(table) = options.table {
        let table = patient(async || api.table(table).await).await?;
        plan.game = Some(table.game);
    }
    let game = match &plan.game {
        Some(id) => Some(Game::find(&api, id, options.real_money).await?),
        None => None,
    };
    let limits = game
        .as_ref()
        .map(|game| Limits::of(&plan, options, game))
        .transpose()?;
    if options.goal.is_some() || options.dry_run {
        let shown = json!({
            "game": plan.game, "table": options.table, "opponent": plan.opponent,
            "limits_in_chips": limits, "until": plan.until, "style": plan.style,
        });
        if options.dry_run {
            println!("{shown:#}");
            return Ok(None);
        }
        eprintln!("agent: plan {shown}");
    }
    api.token = credentials;
    let me = account::bootstrap(&mut api, options).await?;
    Ok(Some(Session {
        api: Arc::new(api),
        tls: Arc::new(crate::http::tls_config()?),
        options,
        plan,
        me,
        breaker: Breaker::default(),
        llm,
        game,
        limits: limits.unwrap_or_default(),
        net: 0,
        started: Instant::now(),
        stats: Stats::default(),
        known: watch::channel(Snapshot::default()).1,
        hands: None,
        unsettled: VecDeque::new(),
    }))
}

/// Why a table was left.
enum Exit {
    End(End),
    /// The seat is gone: busted, or removed for missing turns.
    Lost,
    OpponentLeft,
}

struct Session<'a> {
    api: Arc<Api>,
    tls: Arc<rustls::ClientConfig>,
    options: &'a Options,
    plan: Plan,
    me: Account,
    llm: Option<Llm>,
    breaker: Breaker,
    /// The game being played; an opponent's table may decide it.
    game: Option<Game>,
    limits: Limits,
    /// Chips won or lost in completed hands.
    net: i128,
    started: Instant,
    stats: Stats,
    known: watch::Receiver<Snapshot>,
    hands: Option<mpsc::UnboundedSender<Arc<HandDetail>>>,
    /// Completed hands whose result could not be read yet.
    unsettled: VecDeque<Uuid>,
}

/// Skips the model for a while after it failed repeatedly.
#[derive(Default)]
struct Breaker {
    failed: u32,
    rest_until: Option<Instant>,
}

impl Breaker {
    fn open(&self) -> bool {
        self.rest_until.is_some_and(|until| Instant::now() < until)
    }

    fn succeeded(&mut self) {
        *self = Self::default();
    }

    fn failed(&mut self, failure: Failure) {
        self.failed += 1;
        let rest = match failure {
            Failure::Refused(_) => REFUSED_REST,
            _ if self.failed >= BREAKER_TRIPS => BREAKER_REST,
            _ => return,
        };
        eprintln!(
            "agent: {failure}; playing without it for {} s",
            rest.as_secs()
        );
        // One more failure after the rest opens it again.
        self.rest_until = Some(Instant::now() + rest);
    }
}

impl Session<'_> {
    async fn run(mut self, mut shutdown: Pin<&mut impl Future<Output = ()>>) -> Result<bool> {
        let duties = Duties {
            notes: !self.options.no_notes && self.llm.is_some(),
            until: self.plan.goal.clone().zip(self.plan.until.clone()),
        };
        let (coach, known) = Coach::new(self.api.clone(), self.llm.clone(), self.me.id, duties);
        let (send, receive) = mpsc::unbounded_channel();
        self.known = known;
        self.hands = Some(send);
        let mut coach = tokio::spawn(coach.run(receive));

        let result = self.sit_and_play(shutdown.as_mut()).await;

        self.hands = None;
        // Let the coach finish with the last hand, unless someone waits.
        if !matches!(result, Ok(End::Stopped) | Err(_)) {
            tokio::select! {
                biased;
                () = &mut shutdown => {}
                _ = timeout(Duration::from_secs(20), &mut coach) => {}
            }
        }
        coach.abort();
        let end = match &result {
            Ok(end) => Some(*end),
            Err(_) => None,
        };
        let achieved = end.is_some_and(|end| end.achieved(&self.plan, &self.limits));
        self.summarize(end, achieved);
        result.map(|_| achieved)
    }

    /// Finds a seat and plays, again and again, until something ends it.
    async fn sit_and_play(
        &mut self,
        mut shutdown: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<End> {
        loop {
            if let Some(end) = self.due() {
                return Ok(end);
            }
            let mut table = self.options.table;
            let mut opponent = None;
            if let Some(name) = self.plan.opponent.clone() {
                let found = tokio::select! {
                    biased;
                    () = &mut shutdown => return Ok(End::Stopped),
                    found = self.find_opponent(&name) => found?,
                };
                let Some((player, id)) = found else {
                    return Ok(End::NoOpponent);
                };
                (table, opponent) = (Some(id), Some(player));
            }
            let game = self.game.clone().ok_or("no game to play was chosen")?;
            let mut stopping = false;
            let seated = {
                let (api, me) = (self.api.clone(), &self.me);
                let target = Target { game: &game, table };
                // Play chips may overshoot a loss limit too small for one
                // buy-in; the first seat is taken anyway.
                let strict = game.real_money || self.stats.hands > 0;
                let budget = self.limits.budget(self.net).map(|budget| {
                    if strict {
                        budget
                    } else {
                        budget.max(game.min_buy_in)
                    }
                });
                let seating = account::seat(&api, target, self.options.buy_in, budget, me);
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
            let first = match seated {
                Ok(Seated::At(table, resumed)) => {
                    self.check_exposure(&table, resumed, &game)?;
                    *table
                }
                Ok(Seated::TooExpensive(least)) => {
                    eprintln!(
                        "agent: a seat costs at least {}, more than the loss limit leaves",
                        game.money(least.into())
                    );
                    if self.stats.hands == 0 {
                        return Err("raise the loss limit or choose a smaller game".into());
                    }
                    return Ok(End::Budget);
                }
                Ok(Seated::Full) => {
                    eprintln!("agent: the table is full; waiting for a seat");
                    tokio::select! {
                        biased;
                        () = &mut shutdown => return Ok(End::Stopped),
                        () = sleep(SEARCH_EVERY) => continue,
                    }
                }
                Err(e) if stopping => {
                    eprintln!("agent: could not confirm seat during shutdown: {e}");
                    return Ok(End::Stopped);
                }
                Err(e) => return Err(e),
            };
            let id = first.id;
            eprintln!("agent: seated at {id} ({})", game.id);
            let outcome = if stopping {
                Ok(Exit::End(End::Stopped))
            } else {
                tokio::select! {
                    biased;
                    () = &mut shutdown => Ok(Exit::End(End::Stopped)),
                    result = self.play(first, &game, opponent) => result,
                }
            };
            match outcome {
                Ok(Exit::Lost) => {
                    self.settle().await;
                    tokio::select! {
                        biased;
                        () = &mut shutdown => return Ok(End::Stopped),
                        () = sleep(Duration::from_millis(1500)) => {}
                    }
                }
                Ok(Exit::End(End::Left)) => return Ok(End::Left),
                Ok(Exit::OpponentLeft) => {
                    self.leave(id).await?;
                    eprintln!("agent: the opponent left; looking again");
                }
                Ok(Exit::End(end)) => {
                    self.leave(id).await?;
                    return Ok(end);
                }
                Err(e) => {
                    if let Err(left) = self.leave(id).await {
                        eprintln!("agent: leave failed: {left}");
                    }
                    return Err(e);
                }
            }
        }
    }

    /// Leaving mid-hand folds and gives up the seat under the room's rules.
    async fn leave(&self, table: Uuid) -> Result<()> {
        let path = format!("v1/tables/{table}/leave");
        let left: Result<Table, _> =
            patient(async || api::json(self.api.request(Method::POST, &path)).await).await;
        match left {
            Err(e) if !e.is("not_seated") && !e.status(StatusCode::NOT_FOUND) => {
                Err(format!("could not leave table {table}: {e}").into())
            }
            _ => Ok(()),
        }
    }

    /// A seat from before this session may hold more than the limit allows.
    fn check_exposure(&self, table: &Table, resumed: bool, game: &Game) -> Result<()> {
        let stack = own_seat(table, self.me.id)
            .and_then(|you| table.table.seats[you].as_ref())
            .map_or(0, |seat| seat.stack);
        if resumed
            && game.real_money
            && self
                .limits
                .budget(self.net)
                .is_some_and(|budget| stack > budget)
        {
            return Err(format!(
                "the account already sits at table {} with {}, more than the loss limit; leave it first",
                table.id,
                game.money(stack.into())
            )
            .into());
        }
        Ok(())
    }

    /// Waits for the wanted opponent to sit somewhere with a free seat, and
    /// takes over the game of that table.
    async fn find_opponent(&mut self, name: &str) -> Result<Option<(Uuid, Uuid)>> {
        let (player, name) = account::player(&self.api, name).await?;
        if player == self.me.id {
            return Err("the goal names this account as its own opponent".into());
        }
        let wanted = self.plan.game.clone();
        let give_up = Instant::now() + SEARCH_TIME;
        let mut announced = false;
        loop {
            if let Some(table) = account::table_with(&self.api, player, wanted.as_deref()).await? {
                let game = Game::find(&self.api, &table.game, self.options.real_money).await?;
                let seated = own_seat(&table, self.me.id).is_some();
                if seated || table.table.seats.iter().any(Option::is_none) {
                    self.limits = Limits::of(&self.plan, self.options, &game)?;
                    self.game = Some(game);
                    eprintln!("agent: {name} sits at {}", table.id);
                    return Ok(Some((player, table.id)));
                }
            }
            if Instant::now() >= give_up {
                eprintln!("agent: {name} did not turn up at a table with a free seat");
                return Ok(None);
            }
            if !announced {
                eprintln!("agent: waiting for {name} to sit down");
                announced = true;
            }
            sleep(SEARCH_EVERY).await;
        }
    }

    /// The limit or goal that ends the session now, between hands.
    fn due(&self) -> Option<End> {
        if self.known.borrow().met {
            return Some(End::Goal);
        }
        let minutes = self.started.elapsed().as_secs() / 60;
        self.limits.reached(self.stats.hands, self.net, minutes)
    }

    /// Reads the results of completed hands.
    async fn settle(&mut self) {
        while let Some(&hand) = self.unsettled.front() {
            let path = format!("v1/hands/{hand}");
            let read = timeout(api::TIMEOUT, self.api.get::<HandDetail>(&path)).await;
            let hand = match read {
                Ok(Ok(hand)) => hand,
                Ok(Err(e)) if !e.transient() => {
                    eprintln!("agent: could not read hand {hand}: {e}");
                    self.unsettled.pop_front();
                    continue;
                }
                // The next hand will try again.
                _ => return,
            };
            self.unsettled.pop_front();
            let net = hand.net(self.me.id).unwrap_or_default();
            self.net += net;
            let money = |chips| match &self.game {
                Some(game) => game.money(chips),
                None => format!("{chips} chips"),
            };
            eprintln!(
                "agent: hand {} {:+}; session {} after {} hands",
                hand.summary.hand_number,
                net,
                money(self.net),
                self.stats.hands
            );
            if let Some(hands) = &self.hands {
                let _ = hands.send(Arc::new(hand));
            }
        }
    }

    /// The session as the model sees it.
    fn status(&self) -> Value {
        let known = self.known.borrow();
        json!({
            "hands_played": self.stats.hands, "net_chips": whole(self.net),
            "limits_in_chips": self.limits, "goal_assessment": known.assessment,
        })
    }

    async fn play(&mut self, first: Table, game: &Game, opponent: Option<Uuid>) -> Result<Exit> {
        let id = first.id;
        let player = self.me.id;
        let topic = format!("table:{id}");
        let mut revision = first.revision;
        let mut last_hand = first.last_hand;
        let mut played = None;
        let mut acted = None;
        let mut reasons: (u64, Vec<String>) = Default::default();
        let mut opponent_seen = Instant::now();
        let mut pending = Some(first);
        let mut socket = None;
        let mut retry = Instant::now();
        let mut poll_at = Instant::now() + Duration::from_secs(1);
        let mut backoff = 500;
        loop {
            if let Some(view) = pending.take()
                && view.revision >= revision
            {
                if view.id != id || !game.accepts(&view) {
                    return Err("received a table update for a different game".into());
                }
                let you = own_seat(&view, player);
                revision = view.revision;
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
                        self.unsettled.push_back(hand);
                    }
                }
                self.settle().await;
                let Some(you) = you else {
                    return Ok(Exit::Lost);
                };
                if view.table.seats[you].as_ref().is_some_and(|s| s.leaving) {
                    return Ok(Exit::End(End::Left));
                }
                let playing = dealt && view.table.hand_live;
                if playing {
                    played = Some(view.table.hand_number);
                } else if let Some(end) = self.due() {
                    return Ok(Exit::End(end));
                }
                if let Some(opponent) = opponent {
                    let mut seats = view.table.seats.iter().flatten();
                    if seats.any(|seat| seat.player == opponent) {
                        opponent_seen = Instant::now();
                    } else if !playing && opponent_seen.elapsed() > OPPONENT_GRACE {
                        return Ok(Exit::OpponentLeft);
                    }
                }
                if let Some(turn) = Turn::of(&view, you)
                    && acted != Some(turn.key)
                    && turn.deadline > unix_millis()
                {
                    acted = Some(turn.key);
                    if reasons.0 != turn.key.hand {
                        reasons = (turn.key.hand, Vec::new());
                    }
                    pending = self.act(&view, &turn, game, &mut reasons.1).await?;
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
                        Err(e) if e.status(StatusCode::NOT_FOUND) => return Ok(Exit::Lost),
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

    /// The model's move and why; `None` without a model.
    async fn ask(
        &mut self,
        view: &Table,
        turn: &Turn<'_>,
        reasons: &mut Vec<String>,
    ) -> Option<Result<crate::poker::engine::Action, &'static str>> {
        let llm = self.llm.as_ref()?;
        if self.breaker.open() {
            return Some(Err("model_resting"));
        }
        let budget = turn
            .deadline
            .saturating_sub(unix_millis())
            .saturating_sub(self.options.margin_ms)
            .min(self.options.llm_timeout_ms);
        if budget == 0 {
            return Some(Err("no_time"));
        }
        let deadline = Instant::now() + Duration::from_millis(budget);
        let known = self.known.borrow().clone();
        let data = context::document(view, turn, &known, reasons, self.status());
        let system = policy::instructions(self.plan.goal.as_deref(), self.plan.style.as_deref());
        let question = Question {
            system: &system,
            data: &data,
            name: "decision",
            schema: policy::Decision::schema(),
        };
        let chosen = llm
            .ask_urgently(&question, deadline, |decision: policy::Decision| {
                decision.legalize(turn.legal)
            })
            .await;
        Some(match chosen {
            Ok((action, reason)) => {
                self.breaker.succeeded();
                if let Some(reason) = reason {
                    if self.options.verbose {
                        eprintln!("agent: {reason}");
                    }
                    reasons.push(format!("{:?}: {reason}", turn.hand.street));
                }
                Ok(action)
            }
            Err(failure) => {
                self.breaker.failed(failure);
                Err(failure.name())
            }
        })
    }

    async fn act(
        &mut self,
        view: &Table,
        turn: &Turn<'_>,
        game: &Game,
        reasons: &mut Vec<String>,
    ) -> Result<Option<Table>> {
        let began = Instant::now();
        let mut source = "rules";
        let mut decision = match self.ask(view, turn, reasons).await {
            None => policy::rules(turn.hand, turn.you, turn.legal),
            Some(Ok(action)) => {
                source = "llm";
                Some(action)
            }
            Some(Err(reason)) => {
                source = "fallback";
                self.stats.fallback(reason);
                match self.options.fallback {
                    Fallback::Safe => policy::safe(turn.legal),
                    Fallback::Rules => policy::rules(turn.hand, turn.you, turn.legal),
                }
            }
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
                    eprintln!(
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
                Ok(Ok(updated)) if updated.id == view.id && game.accepts(&updated) => {
                    let current = own_seat(&updated, self.me.id)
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

    /// One JSON line on stdout: what came of the session.
    fn summarize(&mut self, end: Option<End>, achieved: bool) {
        let known = self.known.borrow().clone();
        let usage = self.llm.as_ref().map(Llm::usage).unwrap_or_default();
        let mut latency = Vec::from(std::mem::take(&mut self.stats.latency));
        latency.sort_unstable();
        let percentile =
            |q: usize| latency.get((latency.len() * q).div_ceil(100).saturating_sub(1));
        let stats = &self.stats;
        let mut summary = json!({
            "agent": self.options.label.as_deref().unwrap_or(&self.me.name),
            "goal": self.plan.goal, "ended": end, "achieved": achieved,
            "game": self.game.as_ref().map(|game| &game.id),
            "hands": stats.hands, "net_chips": whole(self.net),
            "minutes": self.started.elapsed().as_secs() / 60,
            "assessment": known.assessment,
            "decisions": stats.decisions,
            "decision_ms_p50": percentile(50), "decision_ms_p95": percentile(95),
            "fallbacks": stats.fallbacks, "tokens": usage,
            "model_retries": self.llm.as_ref().map_or(0, Llm::retries),
            "notes_written": known.written,
            "ws_connects": stats.ws_connects, "ws_errors": stats.ws_errors, "polls": stats.polls,
            "http_errors": stats.http_errors, "stale_revisions": stats.stale_revisions,
        });
        if let Some(game) = &self.game {
            summary["net_big_blinds"] = json!(self.net as f64 / game.big_blind.max(1) as f64);
            if game.real_money {
                summary["net_currency"] = json!(game.worth(self.net));
            }
        }
        println!("{summary}");
    }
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

/// A chip count as JSON knows it.
fn whole(chips: i128) -> i64 {
    chips.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

#[derive(Default)]
struct Stats {
    hands: u64,
    decisions: u64,
    latency: VecDeque<u64>,
    fallbacks: BTreeMap<&'static str, u64>,
    ws_connects: u64,
    ws_errors: u64,
    polls: u64,
    stale_revisions: u64,
    http_errors: u64,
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
}
