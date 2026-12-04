//! Randomized end-to-end simulation against the running stack.
mod api;
mod director;
mod feed;
mod finalize;
mod fuzz;
mod play;
mod player;
mod rake;
mod restart;
mod stats;
mod tourney;
mod util;
mod view;
mod ws;
mod wsfuzz;

use crate::rpc::Rpc;
use anyhow::{Context as _, Result, bail};
use clap::Args;
use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Mutex as AsyncMutex;

pub use api::Api;
pub use stats::Stats;

#[derive(Args, Clone, Debug)]
pub struct SimArgs {
    #[arg(long, env = "ANVIL_URL", default_value = "http://127.0.0.1:8545")]
    pub anvil_url: String,
    #[arg(long, env = "PAYROOF_URL", default_value = "http://127.0.0.1:8081")]
    pub payroof_url: String,
    #[arg(long, env = "NLH_URL", default_value = "http://127.0.0.1:8080")]
    pub nlh_url: String,
    #[arg(long, env = "NLH_ADMIN_TOKEN")]
    pub admin_token: String,
    /// Lowercase address of the deployed TestToken (TUSD).
    #[arg(long, env = "TOKEN_ADDRESS")]
    pub token_address: String,
    #[arg(long, default_value = "target/report.json")]
    pub report: PathBuf,
    /// RNG seed (printed at start); default: random.
    #[arg(long)]
    pub seed: Option<u64>,
    #[arg(long, default_value_t = 40)]
    pub players: usize,
    /// How long players keep starting new activities.
    #[arg(long, default_value_t = 120)]
    pub duration_secs: u64,
    /// Extra time allowed afterwards for tournaments / withdrawals to settle.
    #[arg(long, default_value_t = 300)]
    pub drain_secs: u64,
    /// User-created tournaments opened by the director (lobby templates come on top).
    #[arg(long, default_value_t = 3)]
    pub tournaments: usize,
    /// Must match nlh.e2e.toml [games] (used to size "connection drop" waits).
    #[arg(long, default_value_t = 6)]
    pub turn_timeout_secs: u64,
    #[arg(long, default_value_t = 2)]
    pub max_missed_turns: u64,
    /// Restart the nlh container once, this many seconds into the run (needs `--restart-cmd`), and
    /// assert that games, balances and the ledger survive.
    #[arg(long)]
    pub restart_at_secs: Option<u64>,
    /// Shell command that restarts nlh gracefully (SIGTERM) and waits until it is up again. If its
    /// last stdout line is an `http://` URL it replaces the nlh base URL (the published port can change).
    #[arg(long, env = "NLH_RESTART_CMD")]
    pub restart_cmd: Option<String>,
    /// Skip the API fuzzing behaviours (HTTP and WebSocket).
    #[arg(long)]
    pub no_fuzz: bool,
    /// Fraction of the players that are WebSocket bots (push updates instead of polling).
    #[arg(long, default_value_t = 0.4)]
    pub ws_fraction: f64,
    /// Must match nlh.e2e.toml [websocket] max_subscriptions (sizes the "too many subscriptions" fuzz).
    #[arg(long, default_value_t = 6)]
    pub ws_max_subscriptions: usize,
    /// Must match nlh.e2e.toml [websocket] max_message_bytes (sizes the oversize-frame fuzz).
    #[arg(long, default_value_t = 4096)]
    pub ws_max_message_bytes: usize,
    /// Abort once this many failures were recorded.
    #[arg(long, default_value_t = 60)]
    pub max_failures: u64,
}

#[derive(Clone, Debug)]
pub struct AssetInfo {
    pub id: String,
    pub kind: String,
    pub unit: u128,
    pub min_withdrawal: u64,
    pub max_withdrawal: u64,
    pub fee: u64,
}

impl AssetInfo {
    pub fn withdrawable(&self) -> bool {
        self.kind == "native" || self.kind == "erc20"
    }
}

#[derive(Clone, Debug)]
pub struct Player {
    pub idx: usize,
    pub name: String,
    pub id: String,
    pub token: String,
    pub payout: Option<String>,
    pub auto_withdraw: bool,
    pub deposit_addr: Option<String>,
    /// Present for WebSocket bots (`--ws-fraction`).
    pub ws: Option<Arc<ws::WsBot>>,
}

/// House fee of one tournament as observed in the lobby list.
#[derive(Clone, Debug)]
pub struct TFee {
    pub asset: String,
    pub fee: u64,
    /// Entrants once the tournament was seen running or finished (fees are booked at the start).
    pub started_with: Option<u64>,
}

pub struct Ctx {
    pub args: SimArgs,
    pub api: Api,
    pub rpc: Rpc,
    pub stats: Arc<Stats>,
    pub assets: BTreeMap<String, AssetInfo>,
    pub payer_addrs: Vec<String>,
    pub payer_locks: Vec<AsyncMutex<()>>,
    pub deadline: Instant,
    pub abort: AtomicBool,
    /// Bumped by the director to make idle players pile into the tournament in `rush_target`.
    pub rush_epoch: AtomicU64,
    pub rush_target: Mutex<Option<String>>,
    /// (asset, lowercase address) -> on-chain balance before the first withdrawal to it.
    pub baselines: Mutex<HashMap<(String, String), u128>>,
    pub verified_tournaments: Mutex<HashSet<String>>,
    pub tournament_log: Mutex<Vec<Value>>,
    pub deposit_log: Mutex<Vec<Value>>,
    pub restart_log: Mutex<Option<Value>>,
    pub rake: Arc<rake::RakeBook>,
    /// Tournament id -> house fee bookkeeping (see `director`).
    pub tfees: Mutex<HashMap<String, TFee>>,
    /// Last revenue total per asset seen by the monitor (it must never shrink).
    pub revenue_seen: Mutex<BTreeMap<String, u128>>,
    /// Chips credited per asset according to receipts verified in-flight (sanity cross-check).
    pub token_address: String,
}

impl Ctx {
    pub fn active(&self) -> bool {
        Instant::now() < self.deadline && !self.abort.load(Ordering::Relaxed)
    }
    pub fn aborted(&self) -> bool {
        self.abort.load(Ordering::Relaxed)
    }
    pub fn unit(&self, asset: &str) -> u128 {
        self.assets.get(asset).map_or(1, |a| a.unit)
    }
    /// Reads the on-chain balance of `addr` once (before the first withdrawal that targets it).
    pub async fn baseline(&self, asset: &str, addr: &str) {
        let key = (asset.to_string(), addr.to_lowercase());
        if self.baselines.lock().unwrap().contains_key(&key) {
            return;
        }
        if let Ok(b) = self.chain_balance(asset, addr).await {
            self.baselines.lock().unwrap().entry(key).or_insert(b);
        }
    }
    pub async fn chain_balance(&self, asset: &str, addr: &str) -> Result<u128> {
        match self.assets.get(asset).map(|a| a.kind.as_str()) {
            Some("native") => self.rpc.balance(addr).await,
            Some("erc20") => self.rpc.erc20_balance(&self.token_address, addr).await,
            _ => bail!("asset {asset} has no chain balance"),
        }
    }
}

fn default_asset(id: &str) -> AssetInfo {
    match id {
        "eth" => AssetInfo {
            id: id.into(),
            kind: "native".into(),
            unit: 1_000_000_000_000,
            min_withdrawal: 1000,
            max_withdrawal: 100_000_000,
            fee: 10,
        },
        "tusd" => AssetInfo {
            id: id.into(),
            kind: "erc20".into(),
            unit: 10_000,
            min_withdrawal: 100,
            max_withdrawal: 10_000_000,
            fee: 0,
        },
        _ => AssetInfo {
            id: id.into(),
            kind: "play".into(),
            unit: 1,
            min_withdrawal: 0,
            max_withdrawal: 0,
            fee: 0,
        },
    }
}

fn parse_assets(body: &Value) -> BTreeMap<String, AssetInfo> {
    let mut out = BTreeMap::new();
    for a in util::list(body) {
        let Some(id) = util::str_at(&a, &["id"]) else {
            continue;
        };
        let d = default_asset(id);
        out.insert(
            id.to_string(),
            AssetInfo {
                id: id.to_string(),
                kind: util::str_at(&a, &["kind"]).map_or(d.kind, str::to_string),
                unit: util::u128_at(&a, &["unit"]).unwrap_or(d.unit),
                min_withdrawal: util::u64_at(&a, &["min_withdrawal"]).unwrap_or(d.min_withdrawal),
                max_withdrawal: util::u64_at(&a, &["max_withdrawal"]).unwrap_or(d.max_withdrawal),
                fee: util::u64_at(&a, &["withdrawal_fee", "fee"]).unwrap_or(d.fee),
            },
        );
    }
    out
}

pub fn player_rng(seed: u64, idx: u64) -> ChaCha8Rng {
    ChaCha8Rng::seed_from_u64(seed ^ idx.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

pub async fn run(args: SimArgs) -> Result<bool> {
    let seed = args.seed.unwrap_or_else(rand::random::<u64>);
    eprintln!(
        "simulate: seed={seed} players={} duration={}s tournaments={}",
        args.players, args.duration_secs, args.tournaments
    );
    let started = Instant::now();
    let stats = Arc::new(Stats::default());
    let api = Api::new(&args.nlh_url, &args.admin_token, stats.clone());
    let rpc = Rpc::new(&args.anvil_url);

    // ---- stack sanity ----
    rpc.wait_ready(Duration::from_secs(30))
        .await
        .context("anvil")?;
    for _ in 0..60 {
        if api.readyz().await.ok() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if !api.healthz().await.ok() {
        bail!("nlh /healthz not ok at {}", args.nlh_url);
    }
    let assets_resp = api.assets().await;
    if !assets_resp.ok() {
        bail!("GET /v1/assets: {}", assets_resp.brief());
    }
    let assets = parse_assets(&assets_resp.body);
    for needed in ["play", "eth", "tusd"] {
        if !assets.contains_key(needed) {
            bail!(
                "nlh does not expose asset `{needed}` (got {:?}); this harness expects nlh.e2e.toml",
                assets.keys().collect::<Vec<_>>()
            );
        }
    }
    let mut payer_addrs = Vec::new();
    for i in 1..=crate::keys::PAYERS {
        payer_addrs.push(crate::keys::anvil_account(i)?.address);
    }
    let payer_locks = payer_addrs.iter().map(|_| AsyncMutex::new(())).collect();

    let ctx = Arc::new(Ctx {
        deadline: Instant::now() + Duration::from_secs(args.duration_secs),
        token_address: args.token_address.to_lowercase(),
        args: args.clone(),
        api: api.clone(),
        rpc,
        stats: stats.clone(),
        assets,
        payer_addrs,
        payer_locks,
        abort: AtomicBool::new(false),
        rush_epoch: AtomicU64::new(0),
        rush_target: Mutex::new(None),
        baselines: Mutex::new(HashMap::new()),
        verified_tournaments: Mutex::new(HashSet::new()),
        tournament_log: Mutex::new(Vec::new()),
        deposit_log: Mutex::new(Vec::new()),
        restart_log: Mutex::new(None),
        rake: Arc::new(rake::RakeBook::default()),
        tfees: Mutex::new(HashMap::new()),
        revenue_seen: Mutex::new(BTreeMap::new()),
    });

    // ---- accounts ----
    let mut players = Vec::new();
    let mut ws_rng = player_rng(seed, 1_000_003);
    for i in 0..args.players + 1 {
        let name = if i == args.players {
            "director".to_string()
        } else {
            format!("p{i}-{:04x}", rand::random::<u16>())
        };
        let r = api.create_account(&name).await;
        if r.status != 201 {
            bail!("create account {name}: {}", r.brief());
        }
        let (Some(id), Some(token)) = (
            util::str_at(&r.body, &["id"]),
            util::str_at(&r.body, &["token"]),
        ) else {
            bail!("account response lacks id/token: {}", r.text);
        };
        if !token.starts_with("nlh_") {
            stats.fail(
                "token_format",
                format!("token {token:.8}... lacks nlh_ prefix"),
            );
        }
        players.push(Player {
            idx: i,
            name,
            id: id.to_string(),
            token: token.to_string(),
            payout: None,
            auto_withdraw: false,
            deposit_addr: None,
            ws: None,
        });
        if i < args.players && ws_rng.random_bool(args.ws_fraction.clamp(0.0, 1.0)) {
            let last = players.last_mut().expect("just pushed");
            last.ws = Some(ws::WsBot::new(
                &last.name,
                false,
                stats.clone(),
                ctx.rake.clone(),
            ));
        }
    }
    let director = players.pop().unwrap();
    let ws_bots = players.iter().filter(|p| p.ws.is_some()).count();
    eprintln!(
        "created {} accounts (+director), {ws_bots} WebSocket bot(s)",
        players.len()
    );
    stats.add("ws.bots", ws_bots as u64);

    // ---- run ----
    let monitor = tokio::spawn(director::monitor(ctx.clone()));
    let dir = tokio::spawn(director::run(ctx.clone(), director.clone()));
    let restarter = match (args.restart_at_secs, &args.restart_cmd) {
        (Some(at), Some(cmd)) => Some(tokio::spawn(restart::run(
            ctx.clone(),
            Duration::from_secs(at),
            cmd.clone(),
        ))),
        (Some(_), None) => bail!("--restart-at-secs needs --restart-cmd (or NLH_RESTART_CMD)"),
        _ => None,
    };
    let mut handles = Vec::new();
    for p in players {
        let c = ctx.clone();
        let rng = player_rng(seed, p.idx as u64);
        handles.push(tokio::spawn(player::run(c, p, rng)));
    }
    let mut finished_players = Vec::new();
    for h in handles {
        match h.await {
            Ok(p) => finished_players.push(p),
            Err(e) => stats.fail("player_task_panic", e.to_string()),
        }
    }
    let _ = dir.await;
    if let Some(r) = restarter {
        let _ = r.await;
    }
    ctx.abort.store(true, Ordering::Relaxed); // stops the monitor
    let _ = monitor.await;

    // ---- final verification ----
    let mut all = finished_players;
    all.push(director);
    let summary = finalize::run(&ctx, &all).await;
    let elapsed = started.elapsed().as_secs();

    // Seat matching must not be degenerate when enough players sat down: spread over several tables
    // and several seat positions (the server picks both at random).
    if ctx.args.players >= 12
        && stats.seat_total() >= 20
        && (stats.distinct_tables() < 3 || stats.distinct_seats() < 3)
    {
        stats.fail(
            "seat_distribution",
            format!(
                "{} seat assignments landed on {} table(s) and {} seat index(es)",
                stats.seat_total(),
                stats.distinct_tables(),
                stats.distinct_seats()
            ),
        );
    }
    if args.restart_at_secs.is_some() && ctx.restart_log.lock().unwrap().is_none() {
        stats.fail("restart", "the run ended before the restart happened");
    }
    let mut snapshot = stats.snapshot();
    let ok = stats.failed() == 0;
    snapshot["seed"] = json!(seed);
    snapshot["args"] = json!(format!("{:?}", {
        let mut a = args.clone();
        a.admin_token = "<redacted>".into();
        a
    }));
    snapshot["elapsed_secs"] = json!(elapsed);
    snapshot["passed"] = json!(ok);
    snapshot["final"] = summary;
    snapshot["tournaments"] = json!(ctx.tournament_log.lock().unwrap().clone());
    snapshot["restart"] = ctx
        .restart_log
        .lock()
        .unwrap()
        .clone()
        .unwrap_or(Value::Null);
    snapshot["deposits_verified"] = json!(ctx.deposit_log.lock().unwrap().len());
    if let Some(dir) = args.report.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&args.report, serde_json::to_vec_pretty(&snapshot)?)?;
    eprintln!(
        "simulate: {} in {elapsed}s, {} failure(s), report {}",
        if ok { "PASSED" } else { "FAILED" },
        stats.failed(),
        args.report.display()
    );
    eprintln!("counts: {}", snapshot["counts"]);
    eprintln!(
        "seat histogram: {}",
        snapshot["seat_assignments"]["tables_by_times_seated"]
    );
    if !ok {
        for f in snapshot["failures"]
            .as_array()
            .into_iter()
            .flatten()
            .take(15)
        {
            eprintln!("  {}", f.as_str().unwrap_or(""));
        }
    }
    Ok(ok)
}
