//! End-of-run verification: ledger identity, on-chain effects of withdrawals, admin treasury.
use super::{
    Ctx, Player,
    util::{list, str_at, u64_at, u128_at},
};
use rand::RngExt;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default)]
struct AssetTotals {
    deposited: u128,
    granted: u128,
    withdrawn: u128,
    balances: u128,
    escrow: u128,
    holds: u128,
    rake: u128,
    tfee: u128,
    wfee: u128,
    total: u128,
}

fn parse_treasury(body: &Value) -> BTreeMap<String, AssetTotals> {
    let mut out = BTreeMap::new();
    for a in list(&body["assets"]) {
        let Some(id) = str_at(&a, &["asset"]) else {
            continue;
        };
        let n = |k: &str| u128_at(&a, &[k]).unwrap_or(0);
        let r = |k: &str| u128_at(&a["revenue"], &[k]).unwrap_or(0);
        out.insert(
            id.to_string(),
            AssetTotals {
                deposited: n("deposited"),
                granted: n("granted"),
                withdrawn: n("withdrawn"),
                balances: n("balances"),
                escrow: n("escrow"),
                holds: n("holds"),
                rake: r("rake"),
                tfee: r("tournament_fee"),
                wfee: r("withdrawal_fee"),
                total: r("total"),
            },
        );
    }
    out
}

const TERMINAL: [&str; 3] = ["confirmed", "failed", "cancelled"];

pub async fn run(ctx: &Ctx, players: &[Player]) -> Value {
    // Let in-flight payouts settle (they need confirmations).
    let settle_end = Instant::now() + Duration::from_secs(ctx.args.drain_secs.min(240));
    let mut withdrawals: Vec<(usize, Value)>;
    loop {
        withdrawals = Vec::new();
        for p in players {
            for w in list(&ctx.api.withdrawals(&p.token).await.body) {
                withdrawals.push((p.idx, w));
            }
        }
        let pending = withdrawals
            .iter()
            .filter(|(_, w)| !TERMINAL.contains(&str_at(w, &["status"]).unwrap_or("")))
            .count();
        if pending == 0 {
            break;
        }
        if Instant::now() > settle_end {
            ctx.stats.fail(
                "withdrawals_unsettled",
                format!("{pending} withdrawal(s) not terminal after settling period"),
            );
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    // ---- per player data ----
    let mut balances: BTreeMap<String, u128> = BTreeMap::new();
    let mut receipts_by_asset: BTreeMap<String, u128> = BTreeMap::new();
    for p in players {
        let me = ctx.api.me(&p.token).await;
        if let Some(m) = me.body.get("balances").and_then(Value::as_object) {
            for (k, v) in m {
                *balances.entry(k.clone()).or_default() += u128::from(v.as_u64().unwrap_or(0));
            }
        } else {
            ctx.stats
                .fail("final_me", format!("{}: {}", p.name, me.brief()));
        }
        for d in list(&ctx.api.deposits(&p.token).await.body) {
            if let (Some(a), Some(c)) = (str_at(&d, &["asset"]), u64_at(&d, &["chips"])) {
                *receipts_by_asset.entry(a.to_string()).or_default() += u128::from(c);
            }
        }
    }

    // ---- ledger identity per asset, including house revenue ----
    let treasury = ctx.api.treasury().await;
    let totals = parse_treasury(&treasury.body);
    if !treasury.ok() || totals.is_empty() {
        ctx.stats.fail(
            "final_treasury",
            format!("GET /v1/admin/treasury -> {}", treasury.brief()),
        );
    }
    let observed = ctx.rake.per_asset();
    let mut expected_tfee: BTreeMap<String, u128> = BTreeMap::new();
    let mut tournaments_started: BTreeMap<String, u64> = BTreeMap::new();
    for t in ctx.tfees.lock().unwrap().values() {
        if let Some(n) = t.started_with {
            *expected_tfee.entry(t.asset.clone()).or_default() += u128::from(t.fee) * u128::from(n);
            *tournaments_started.entry(t.asset.clone()).or_default() += 1;
        }
    }
    let mut summary_assets = serde_json::Map::new();
    let mut revenue_summary = serde_json::Map::new();
    for asset in ["play", "eth", "tusd"] {
        let t = totals.get(asset).cloned().unwrap_or_default();
        let (mut confirmed, mut failed, mut cancelled, mut other) = (0u64, 0u64, 0u64, 0u64);
        let (mut confirmed_chips, mut confirmed_fees, mut held) = (0u128, 0u128, 0u128);
        for (_, w) in withdrawals
            .iter()
            .filter(|(_, w)| str_at(w, &["asset"]) == Some(asset))
        {
            let chips = u128::from(u64_at(w, &["chips"]).unwrap_or(0));
            let fee = u128::from(u64_at(w, &["fee"]).unwrap_or(0));
            match str_at(w, &["status"]).unwrap_or("") {
                "confirmed" => {
                    confirmed += 1;
                    confirmed_chips += chips;
                    confirmed_fees += fee;
                }
                "failed" => failed += 1,
                "cancelled" => cancelled += 1,
                _ => {
                    other += 1;
                    held += chips + fee;
                }
            }
        }
        let bal = balances.get(asset).copied().unwrap_or(0);
        let tfee_expected = expected_tfee.get(asset).copied().unwrap_or(0);
        let wfee_per = u128::from(ctx.assets.get(asset).map_or(0, |a| a.fee));
        let wfee_expected = wfee_per * u128::from(confirmed);
        // What entered the system: deposits for crypto, the starting balances for play money.
        // Play money enters as starting balances: one per account. The fuzzer also signs up a few
        // accounts that never play, so their (untouched) balances are part of the system.
        let mut idle_play = 0u128;
        let credited = if asset == "play" {
            let starting: u128 = {
                let r = ctx.api.assets().await;
                list(&r.body)
                    .iter()
                    .find(|a| str_at(a, &["id"]) == Some("play"))
                    .and_then(|a| u128_at(a, &["starting_balance"]))
                    .unwrap_or(0)
            };
            let extra = u128::from(ctx.stats.status_count("fuzz_accounts", 201));
            idle_play = starting * extra;
            starting * (players.len() as u128 + extra)
        } else {
            let credited = receipts_by_asset.get(asset).copied().unwrap_or(0);
            let verified = u128::from(ctx.stats.get(&format!("deposit.chips.{asset}")));
            if credited != verified {
                ctx.stats.fail("credited_vs_sent", format!("{asset}: receipts credit {credited} chips but the harness verified {verified} chips of deposits"));
            }
            credited
        };
        let entered = t.deposited + t.granted;
        if entered != credited {
            ctx.stats.fail(
                "treasury_inflow",
                format!(
                    "{asset}: treasury deposited {} + granted {} != {credited} seen by the clients",
                    t.deposited, t.granted
                ),
            );
        }
        if t.escrow != 0 {
            ctx.stats.fail(
                "escrow_not_empty",
                format!(
                    "{asset}: {} chips still in game escrow after every game ended",
                    t.escrow
                ),
            );
        }
        // Ledger identity with revenue: credited == balances + escrow + holds + paid out + revenue.
        let out = bal + idle_play + t.escrow + held + confirmed_chips + t.total;
        if credited != out {
            ctx.stats.fail(
                "ledger_identity",
                format!("{asset}: credited {credited} != balances {bal} + idle accounts {idle_play} + escrow {} + held {held} + confirmed {confirmed_chips} + revenue {} (diff {})", t.escrow, t.total, credited as i128 - out as i128),
            );
        }
        if t.withdrawn != confirmed_chips || t.holds != held {
            ctx.stats.fail(
                "treasury_withdrawn",
                format!("{asset}: treasury withdrawn {} / holds {} vs clients' confirmed {confirmed_chips} / held {held}", t.withdrawn, t.holds),
            );
        }
        // Each revenue kind against its independent expectation.
        if confirmed_fees != wfee_expected || t.wfee != wfee_expected {
            ctx.stats.fail(
                "withdrawal_fee_revenue",
                format!("{asset}: revenue.withdrawal_fee {} vs fee {wfee_per} x {confirmed} confirmed = {wfee_expected} (withdrawals list the fees {confirmed_fees})", t.wfee),
            );
        }
        if t.tfee != tfee_expected {
            ctx.stats.fail(
                "tournament_fee_revenue",
                format!("{asset}: revenue.tournament_fee {} != sum of fee x entrants over started tournaments = {tfee_expected}", t.tfee),
            );
        }
        // Rake: everything that left the system at tables and was not a tournament fee.
        let derived_rake = credited as i128
            - (bal + idle_play + t.escrow + held + confirmed_chips) as i128
            - tfee_expected as i128
            - wfee_expected as i128;
        if derived_rake != t.rake as i128 {
            ctx.stats.fail(
                "rake_revenue",
                format!("{asset}: revenue.rake {} != chips lost from the system at tables {derived_rake}", t.rake),
            );
        }
        let obs = observed.get(asset).cloned().unwrap_or_default();
        if obs.rake > t.rake {
            ctx.stats.fail(
                "rake_observed_exceeds_revenue",
                format!(
                    "{asset}: observed rake {} in {} hands exceeds revenue.rake {}",
                    obs.rake, obs.raked_hands, t.rake
                ),
            );
        }
        if obs.raked_hands > 0 && t.rake == 0 {
            ctx.stats.fail(
                "rake_presence",
                format!(
                    "{asset}: {} raked hand(s) observed but revenue.rake is 0",
                    obs.raked_hands
                ),
            );
        }
        if t.rake > 0 && obs.raked_hands == 0 {
            ctx.stats.count(&format!("rake.unobserved.{asset}"));
        }
        if asset == "play" && obs.rake > 0 {
            // Only the unraked preset and user-created tables exist for play money.
            ctx.stats.count("rake.play_user_tables");
        }
        if failed > 0 {
            ctx.stats.fail(
                "withdrawal_failed",
                format!("{failed} {asset} withdrawal(s) ended `failed` on a healthy local chain"),
            );
        }
        summary_assets.insert(asset.into(), json!({"credited_chips": credited.to_string(), "balances": bal.to_string(), "held": held.to_string(), "confirmed_chips": confirmed_chips.to_string(), "confirmed": confirmed, "cancelled": cancelled, "failed": failed, "in_flight": other}));
        revenue_summary.insert(asset.into(), json!({
            "rake": t.rake.to_string(), "tournament_fee": t.tfee.to_string(),
            "withdrawal_fee": t.wfee.to_string(), "total": t.total.to_string(),
            "derived_rake": derived_rake.to_string(),
            "expected_tournament_fee": tfee_expected.to_string(),
            "tournaments_started": tournaments_started.get(asset).copied().unwrap_or(0),
            "observed_hands": obs.hands, "observed_raked_hands": obs.raked_hands,
            "observed_rake": obs.rake.to_string(), "observed_pot": obs.pot.to_string(),
            "observed_share_of_rake": if t.rake > 0 { json!(obs.rake as f64 / t.rake as f64) } else { Value::Null },
        }));
    }
    let max_rake_bb = ctx.rake.max_rake_in_bb();

    // ---- admin revenue / deposits endpoints agree with the treasury ----
    let rev = ctx.api.admin_revenue("").await;
    if !rev.ok() {
        ctx.stats.fail("admin_revenue", rev.brief());
    }
    for a in list(&rev.body["assets"]) {
        let Some(id) = str_at(&a, &["asset"]) else {
            continue;
        };
        let t = totals.get(id).cloned().unwrap_or_default();
        let got = [
            u128_at(&a, &["rake"]),
            u128_at(&a, &["tournament_fee"]),
            u128_at(&a, &["withdrawal_fee"]),
            u128_at(&a, &["total"]),
        ];
        if got != [Some(t.rake), Some(t.tfee), Some(t.wfee), Some(t.total)] {
            ctx.stats.fail(
                "admin_revenue",
                format!("{id}: /v1/admin/revenue {a} != treasury revenue {t:?}"),
            );
        }
    }
    let future = ctx.api.admin_revenue("?since=99999999999999").await;
    if !future.ok()
        || list(&future.body["assets"])
            .iter()
            .any(|a| u128_at(a, &["total"]) != Some(0))
    {
        ctx.stats.fail(
            "admin_revenue",
            format!(
                "?since in the future must report no revenue: {:.200}",
                future.text
            ),
        );
    }
    let one = ctx.api.admin_revenue("?asset=eth").await;
    if !one.ok() || list(&one.body["assets"]).len() != 1 {
        ctx.stats
            .fail("admin_revenue", format!("?asset=eth: {:.200}", one.text));
    }
    let bad = ctx.api.admin_revenue("?asset=doge").await;
    if !bad.client_err() {
        ctx.stats
            .fail("admin_revenue", format!("?asset=doge: {}", bad.brief()));
    }
    let credited_list = ctx.api.admin_deposits("credited").await;
    let ours: usize = {
        let mut n = 0;
        for p in players {
            n += list(&ctx.api.deposits(&p.token).await.body).len();
        }
        n
    };
    if !credited_list.ok() || list(&credited_list.body).len() != ours.min(200) {
        ctx.stats.fail(
            "admin_deposits",
            format!(
                "credited: {} listed vs {ours} receipts of the players ({})",
                list(&credited_list.body).len(),
                credited_list.brief()
            ),
        );
    }
    let rejected = ctx.api.admin_deposits("rejected").await;
    if !rejected.ok()
        || list(&rejected.body)
            .iter()
            .any(|d| u64_at(d, &["chips"]) != Some(0))
    {
        ctx.stats.fail(
            "admin_deposits",
            format!(
                "rejected deposits must credit nothing: {:.200}",
                rejected.text
            ),
        );
    }
    ctx.stats
        .add("admin.deposits_rejected", list(&rejected.body).len() as u64);
    if !ctx.api.admin_deposits("bogus").await.client_err() {
        ctx.stats
            .fail("admin_deposits", "status=bogus must be a 4xx");
    }

    // ---- WebSocket bots: the account topic converged on what REST says ----
    let ws_summary = ws_final(ctx, players, &withdrawals).await;

    // ---- on-chain effects of confirmed withdrawals ----
    let mut expected: HashMap<(String, String), u128> = HashMap::new();
    for (_, w) in &withdrawals {
        if str_at(w, &["status"]) != Some("confirmed") {
            continue;
        }
        let asset = str_at(w, &["asset"]).unwrap_or("").to_string();
        let Some(addr) = str_at(w, &["address", "to"]).map(str::to_lowercase) else {
            ctx.stats.fail(
                "withdrawal_shape",
                format!("confirmed withdrawal without address: {w}"),
            );
            continue;
        };
        let chips = u128::from(u64_at(w, &["chips"]).unwrap_or(0));
        let amount = chips * ctx.unit(&asset);
        if let Some(a) = u128_at(w, &["amount"])
            && a != amount
        {
            ctx.stats.fail(
                "withdrawal_amount",
                format!("{w}: amount != chips x unit ({amount})"),
            );
        }
        match str_at(w, &["tx_hash", "tx", "transaction"]) {
            Some(h) => match ctx.rpc.receipt(h).await {
                Ok(Some(r)) if r["status"].as_str() == Some("0x1") => {}
                other => ctx.stats.fail(
                    "withdrawal_tx",
                    format!("{h}: receipt not successful: {other:?}"),
                ),
            },
            None => ctx.stats.fail(
                "withdrawal_shape",
                format!("confirmed withdrawal without tx hash: {w}"),
            ),
        }
        *expected.entry((asset, addr)).or_default() += amount;
    }
    let mut onchain_ok = 0;
    for ((asset, addr), want) in &expected {
        let base = ctx
            .baselines
            .lock()
            .unwrap()
            .get(&(asset.clone(), addr.clone()))
            .copied();
        let Some(base) = base else {
            ctx.stats.fail(
                "baseline_missing",
                format!("no baseline balance recorded for {asset} {addr}"),
            );
            continue;
        };
        match ctx.chain_balance(asset, addr).await {
            Ok(now) if now.checked_sub(base) == Some(*want) => onchain_ok += 1,
            Ok(now) => ctx.stats.fail(
                "onchain_balance",
                format!(
                    "{asset} {addr}: expected +{want}, got {} (base {base}, now {now})",
                    now as i128 - base as i128
                ),
            ),
            Err(e) => ctx
                .stats
                .fail("onchain_balance", format!("{asset} {addr}: {e:#}")),
        }
    }

    // ---- admin view ----
    let mut warned = false;
    let treasury_ok = super::director::check_treasury(ctx, &mut warned).await;
    let admin = ctx.api.admin_withdrawals("confirmed").await;
    let admin_confirmed = list(&admin.body).len();
    let ours = withdrawals
        .iter()
        .filter(|(_, w)| str_at(w, &["status"]) == Some("confirmed"))
        .count();
    if !admin.ok() {
        ctx.stats.fail("admin_withdrawals", admin.brief());
    } else if admin_confirmed != ours.min(200) {
        ctx.stats.fail(
            "admin_withdrawals",
            format!("admin lists {admin_confirmed} confirmed withdrawals, players see {ours}"),
        );
    }
    json!({
        "assets": Value::Object(summary_assets),
        "play_balance_total": balances.get("play").map(ToString::to_string),
        "withdrawals_total": withdrawals.len(),
        "onchain_destinations_checked": onchain_ok,
        "treasury_ok": treasury_ok,
        "revenue": Value::Object(revenue_summary),
        "max_observed_rake_in_big_blinds": max_rake_bb,
        "websocket": ws_summary,
    })
}

/// For every WebSocket bot: the pushed account state equals REST (after the run settled), and a
/// fresh connection's snapshot does too.
async fn ws_final(ctx: &Ctx, players: &[Player], withdrawals: &[(usize, Value)]) -> Value {
    let (mut bots, mut pushed_ok, mut snapshot_ok, mut skipped) = (0u64, 0u64, 0u64, 0u64);
    let mut rng = super::player_rng(ctx.args.seed.unwrap_or(0), 424_242);
    for p in players {
        let Some(bot) = p.ws.clone() else { continue };
        bots += 1;
        super::ws::check_withdrawal_history(&bot.hooks);
        let rest = rest_account(ctx, p).await;
        // 1. The state pushed on the connection that has been open (reconnect only if it died).
        if bot.alive() {
            let end = Instant::now() + Duration::from_secs(15);
            loop {
                let last = bot.hooks.account.lock().unwrap().last.clone();
                match last.as_ref().map(|l| account_diff(l, &rest)) {
                    Some(None) => {
                        pushed_ok += 1;
                        break;
                    }
                    other => {
                        if Instant::now() > end {
                            ctx.stats.fail(
                                "ws_account_stale",
                                format!("{}: pushed account state != REST: {:?}", p.name, other),
                            );
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                }
            }
        } else {
            skipped += 1;
        }
        // 2. A fresh connection: its snapshot.
        bot.disconnect(rng.random_bool(0.5)).await;
        if !bot.ensure(ctx, Some(&p.token), &mut rng).await {
            ctx.stats
                .fail("ws_connect", format!("{}: final reconnect failed", p.name));
            continue;
        }
        let mut seen = HashMap::new();
        let _ = bot
            .wait_new(&["account".to_string()], &mut seen, Duration::from_secs(10))
            .await;
        let last = bot.latest("account").and_then(|s| s.data);
        match last.as_ref().map(|l| account_diff(l, &rest)) {
            Some(None) => snapshot_ok += 1,
            other => ctx.stats.fail(
                "ws_account_snapshot",
                format!("{}: snapshot != REST: {:?}", p.name, other),
            ),
        }
        bot.disconnect(true).await;
    }
    // Every withdrawal the bots created and saw must have been pushed with its final status.
    let terminal_seen = players
        .iter()
        .filter_map(|p| p.ws.as_ref())
        .map(|b| {
            b.hooks
                .account
                .lock()
                .unwrap()
                .withdrawals
                .values()
                .filter(|v| {
                    v.last()
                        .is_some_and(|s| ["confirmed", "failed", "cancelled"].contains(&s.as_str()))
                })
                .count() as u64
        })
        .sum::<u64>();
    let _ = withdrawals;
    ctx.stats
        .add("ws.account.withdrawals_pushed_terminal", terminal_seen);
    json!({
        "bots": bots,
        "account_pushed_matches_rest": pushed_ok,
        "account_snapshot_matches_rest": snapshot_ok,
        "connection_already_closed_at_end": skipped,
    })
}

struct RestAccount {
    me: Value,
    deposits: Vec<Value>,
    withdrawals: Vec<Value>,
}

async fn rest_account(ctx: &Ctx, p: &Player) -> RestAccount {
    RestAccount {
        me: ctx.api.me(&p.token).await.body,
        deposits: list(&ctx.api.deposits(&p.token).await.body),
        withdrawals: list(&ctx.api.withdrawals(&p.token).await.body),
    }
}

/// `None` when the WebSocket `account` data agrees with REST: same `me`, and every deposit and
/// withdrawal it lists equals the REST item with that id (the topic lists only the newest 50).
fn account_diff(ws: &Value, rest: &RestAccount) -> Option<String> {
    if ws["me"] != rest.me {
        return Some(format!("me differs: ws {} rest {}", ws["me"], rest.me));
    }
    let key = |v: &Value, k: &str| str_at(v, &[k]).map(str::to_string);
    for w in list(&ws["withdrawals"]) {
        let id = key(&w, "id");
        match rest.withdrawals.iter().find(|r| key(r, "id") == id) {
            Some(r) if *r == w => {}
            other => return Some(format!("withdrawal {id:?}: ws {w} rest {other:?}")),
        }
    }
    for d in list(&ws["deposits"]) {
        let id = key(&d, "transfer");
        match rest.deposits.iter().find(|r| key(r, "transfer") == id) {
            Some(r) if *r == d => {}
            other => return Some(format!("deposit {id:?}: ws {d} rest {other:?}")),
        }
    }
    let want = rest.withdrawals.len().min(50);
    if list(&ws["withdrawals"]).len() != want {
        return Some(format!(
            "ws lists {} withdrawals, REST has {}",
            list(&ws["withdrawals"]).len(),
            rest.withdrawals.len()
        ));
    }
    let want = rest.deposits.len().min(50);
    if list(&ws["deposits"]).len() != want {
        return Some(format!(
            "ws lists {} deposits, REST has {}",
            list(&ws["deposits"]).len(),
            rest.deposits.len()
        ));
    }
    None
}
