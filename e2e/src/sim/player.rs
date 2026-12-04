//! One simulated player: a sequential loop of weighted random behaviours.
use super::{
    Ctx, Player, fuzz, play, tourney,
    util::{self, id_at, list, str_at, u64_at, u128_at},
};
use crate::rpc;
use rand::RngExt;
use rand_chacha::ChaCha8Rng;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

pub async fn run(ctx: Arc<Ctx>, mut p: Player, mut rng: ChaCha8Rng) -> Player {
    if let Some(bot) = p.ws.clone() {
        // The account topic stays subscribed for the whole run; some bots also follow the lobby.
        bot.sub("account").await;
        if rng.random_bool(0.3) {
            bot.sub("lobby").await;
        }
        bot.ensure(&ctx, Some(&p.token), &mut rng).await;
    }
    setup(&ctx, &mut p, &mut rng).await;
    let mut seen_rush = ctx.rush_epoch.load(Ordering::Relaxed);
    while ctx.active() {
        if let Some(bot) = p.ws.clone() {
            if rng.random_bool(0.03) && bot.alive() {
                let clean = rng.random_bool(0.5);
                ctx.stats.count(if clean {
                    "ws.drop.clean"
                } else {
                    "ws.drop.abrupt"
                });
                bot.disconnect(clean).await;
            }
            bot.ensure(&ctx, Some(&p.token), &mut rng).await;
        }
        let rush = ctx.rush_epoch.load(Ordering::Relaxed);
        if rush != seen_rush {
            seen_rush = rush;
            let target = ctx.rush_target.lock().unwrap().clone();
            tourney::session(&ctx, &mut p, &mut rng, target).await;
            continue;
        }
        let fuzz_w = if ctx.args.no_fuzz { 0 } else { 14 };
        let weights: [(u32, u8); 8] = [
            (14, 0),
            (34, 1),
            (10, 2),
            (10, 3),
            (6, 4),
            (fuzz_w, 5),
            (2, 6),
            (3, 7),
        ];
        let total: u32 = weights.iter().map(|w| w.0).sum();
        let mut roll = rng.random_range(0..total);
        let mut pick = 0;
        for (w, k) in weights {
            if roll < w {
                pick = k;
                break;
            }
            roll -= w;
        }
        match pick {
            0 => topup(&ctx, &mut p, &mut rng).await,
            1 => cash(&ctx, &mut p, &mut rng).await,
            2 => tourney::session(&ctx, &mut p, &mut rng, None).await,
            3 => withdraw(&ctx, &mut p, &mut rng).await,
            4 => settings(&ctx, &mut p, &mut rng).await,
            5 => fuzz::round(&ctx, &mut p, &mut rng).await,
            6 => rotate(&ctx, &mut p).await,
            _ => tokio::time::sleep(Duration::from_millis(rng.random_range(200..2000))).await,
        }
    }
    p
}

async fn setup(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng) {
    // Fresh account: starting play balance, nothing else.
    let me = ctx.api.me(&p.token).await;
    if !me.ok() {
        ctx.stats
            .fail("me", format!("{} -> {}", p.name, me.brief()));
        return;
    }
    if me.body["balances"]["play"].as_u64().is_none() {
        ctx.stats
            .fail("me_shape", format!("no balances.play in {}", me.text));
    }
    settings(ctx, p, rng).await;
    // Deposit address: concurrent first calls must converge on one address.
    let (a, b) = tokio::join!(
        ctx.api.deposit_address(&p.token),
        ctx.api.deposit_address(&p.token)
    );
    let (aa, bb) = (
        str_at(&a.body, &["address"]).map(str::to_lowercase),
        str_at(&b.body, &["address"]).map(str::to_lowercase),
    );
    if !a.ok() || !b.ok() || aa.is_none() || aa != bb {
        ctx.stats.fail(
            "deposit_address",
            format!("{}: {} / {}", p.name, a.brief(), b.brief()),
        );
    } else {
        p.deposit_addr = aa;
    }
    // Most players start with some crypto so cash tables / tournaments in eth and tusd are used.
    if rng.random_bool(0.8) {
        topup_asset(ctx, p, rng, "eth").await;
    }
    if rng.random_bool(0.6) {
        topup_asset(ctx, p, rng, "tusd").await;
    }
}

pub async fn balances(ctx: &Ctx, p: &Player) -> BTreeMap<String, u64> {
    let me = ctx.api.me(&p.token).await;
    let mut out = BTreeMap::new();
    if let Some(m) = me.body.get("balances").and_then(Value::as_object) {
        for (k, v) in m {
            out.insert(k.clone(), v.as_u64().unwrap_or(0));
        }
    }
    out
}

// ---------------------------------------------------------------- settings

async fn settings(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng) {
    let (addr, auto) = match rng.random_range(0..10) {
        0 => (None, false),
        1..=3 => (Some(util::random_address(rng)), false),
        _ => (Some(util::random_address(rng)), true),
    };
    let sent = addr.as_ref().map(|a| util::spell(a, rng));
    let r = ctx.api.set_payout(&p.token, sent.as_deref(), auto).await;
    if !r.ok() {
        ctx.stats.fail(
            "set_payout",
            format!("{} {:?} auto={auto} -> {}", p.name, sent, r.brief()),
        );
        return;
    }
    p.payout = addr.map(|a| a.to_lowercase());
    p.auto_withdraw = auto;
    if let Some(a) = &p.payout {
        for asset in ["eth", "tusd"] {
            ctx.baseline(asset, a).await;
        }
    }
    let me = ctx.api.me(&p.token).await;
    let got = str_at(&me.body, &["payout_address"]).map(str::to_lowercase);
    if got != p.payout || me.body["auto_withdraw"].as_bool() != Some(p.auto_withdraw) {
        ctx.stats.fail(
            "payout_roundtrip",
            format!(
                "{} wanted {:?}/{} got {}",
                p.name, p.payout, p.auto_withdraw, me.text
            ),
        );
    }
}

async fn rotate(ctx: &Ctx, p: &mut Player) {
    let old = p.token.clone();
    let r = ctx.api.rotate_token(&old).await;
    let Some(new) = str_at(&r.body, &["token"]).filter(|_| r.ok()) else {
        ctx.stats.fail("rotate_token", r.brief());
        return;
    };
    p.token = new.to_string();
    let stale = ctx.api.me(&old).await;
    if stale.status != 401 {
        ctx.stats.fail(
            "old_token_valid",
            format!("{}: old token -> {}", p.name, stale.brief()),
        );
    }
    if !ctx.api.me(&p.token).await.ok() {
        ctx.stats.fail("new_token_invalid", p.name.clone());
    }
    ctx.stats.count("token.rotated");
}

// ---------------------------------------------------------------- deposits

async fn topup(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng) {
    let asset = if rng.random_bool(0.55) { "eth" } else { "tusd" };
    topup_asset(ctx, p, rng, asset).await;
}

/// Sends a random amount to the player's deposit address and checks the credited receipt.
pub async fn topup_asset(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng, asset: &str) {
    if p.deposit_addr.is_none() {
        let r = ctx.api.deposit_address(&p.token).await;
        p.deposit_addr = str_at(&r.body, &["address"]).map(str::to_lowercase);
    }
    let Some(addr) = p.deposit_addr.clone() else {
        return;
    };
    let unit = ctx.unit(asset);
    let (chips_target, sub_unit): (u128, bool) = match asset {
        "eth" => (rng.random_range(2_000..300_000), rng.random_bool(0.03)),
        _ => (rng.random_range(100..60_000), rng.random_bool(0.03)),
    };
    let dust: u128 = if rng.random_bool(0.5) {
        0
    } else {
        rng.random_range(0..unit)
    };
    let amount = if sub_unit {
        rng.random_range(1..unit)
    } else {
        chips_target * unit + dust
    };
    let pi = rng.random_range(0..ctx.payer_addrs.len());
    let payer = ctx.payer_addrs[pi].clone();
    let sent = {
        let _g = ctx.payer_locks[pi].lock().await;
        if asset == "eth" {
            ctx.rpc.send(&payer, Some(&addr), amount, &[]).await
        } else {
            match rpc::call_addr_amount("transfer(address,uint256)", &addr, amount) {
                Ok(d) => ctx.rpc.send(&payer, Some(&ctx.token_address), 0, &d).await,
                Err(e) => Err(e),
            }
        }
    };
    let hash = match sent {
        Ok(h) => h.to_lowercase(),
        Err(e) => {
            ctx.stats
                .fail("chain_send", format!("{asset} {amount} -> {addr}: {e:#}"));
            return;
        }
    };
    if let Err(e) = ctx.rpc.wait_ok(&hash, Duration::from_secs(60)).await {
        ctx.stats.fail("chain_send", format!("{e:#}"));
        return;
    }
    let t0 = Instant::now();
    let want_chips = (amount / unit) as u64;
    let want_dust = amount % unit;
    let deadline = Duration::from_secs(if sub_unit { 25 } else { 120 });
    loop {
        let r = ctx.api.deposits(&p.token).await;
        let rec = list(&r.body).into_iter().find(|d| {
            str_at(d, &["tx", "tx_hash", "transaction"]).is_some_and(|t| t.to_lowercase() == hash)
        });
        if let Some(d) = rec {
            let chips = u64_at(&d, &["chips"]);
            let dust = u128_at(&d, &["dust"]).unwrap_or(0);
            let amt = u128_at(&d, &["amount"]);
            let a = str_at(&d, &["asset"]).unwrap_or("");
            if chips != Some(want_chips)
                || dust != want_dust
                || amt.is_some_and(|x| x != amount)
                || a != asset
            {
                ctx.stats.fail(
                    "deposit_mismatch",
                    format!("{} sent {amount} {asset} (want {want_chips} chips + {want_dust} dust): receipt {d}", p.name),
                );
            } else {
                ctx.stats.count(&format!("deposit.verified.{asset}"));
                ctx.stats.add(&format!("deposit.chips.{asset}"), want_chips);
                ctx.stats.add(
                    &format!("deposit.dust.{asset}"),
                    want_dust.min(u128::from(u64::MAX)) as u64,
                );
                ctx.deposit_log.lock().unwrap().push(json!({"asset": asset, "amount": amount.to_string(), "chips": want_chips, "latency_ms": t0.elapsed().as_millis() as u64}));
                ws_expect_deposit(ctx, p, rng, &hash).await;
            }
            return;
        }
        if t0.elapsed() > deadline {
            if sub_unit {
                ctx.stats.count("deposit.sub_unit_unlisted");
            } else {
                ctx.stats.fail(
                    "deposit_not_credited",
                    format!(
                        "{} {asset} {amount} tx {hash} not credited after {deadline:?}",
                        p.name
                    ),
                );
            }
            return;
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

/// Waits (up to 20 s) until `check` holds for the account state the bot has been pushed.
async fn ws_await_account(
    ctx: &Ctx,
    p: &Player,
    rng: &mut ChaCha8Rng,
    check: impl Fn(&super::ws::AccountSeen) -> bool,
) -> Option<Duration> {
    let bot = p.ws.clone()?;
    let t0 = Instant::now();
    let mut seen = std::collections::HashMap::new();
    loop {
        if !bot.alive() {
            bot.ensure(ctx, Some(&p.token), rng).await;
        }
        if check(&bot.hooks.account.lock().unwrap()) {
            return Some(t0.elapsed());
        }
        if t0.elapsed() > Duration::from_secs(20) {
            return None;
        }
        bot.wait_new(&["account".to_string()], &mut seen, Duration::from_secs(1))
            .await;
    }
}

/// A credited deposit must show up on the account topic (pushed, or in the resubscribe snapshot).
async fn ws_expect_deposit(ctx: &Ctx, p: &Player, rng: &mut ChaCha8Rng, tx: &str) {
    if p.ws.is_none() {
        return;
    }
    let tx = tx.to_lowercase();
    match ws_await_account(ctx, p, rng, |a| a.deposit_txs.contains(&tx)).await {
        Some(d) => {
            ctx.stats.count("ws.account.deposit_seen");
            ctx.stats
                .add("ws.account.deposit_lag_ms_total", d.as_millis() as u64);
        }
        None => ctx.stats.fail(
            "ws_account_deposit_missing",
            format!(
                "{}: credited deposit {tx} never reached the account topic",
                p.name
            ),
        ),
    }
}

/// A new withdrawal must show up on the account topic.
async fn ws_expect_withdrawal(ctx: &Ctx, p: &Player, rng: &mut ChaCha8Rng, id: &str) {
    if p.ws.is_none() {
        return;
    }
    match ws_await_account(ctx, p, rng, |a| a.withdrawals.contains_key(id)).await {
        Some(_) => ctx.stats.count("ws.account.withdrawal_seen"),
        None => ctx.stats.fail(
            "ws_account_withdrawal_missing",
            format!(
                "{}: withdrawal {id} never reached the account topic",
                p.name
            ),
        ),
    }
}

// ---------------------------------------------------------------- withdrawals

async fn withdraw(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng) {
    let asset = if rng.random_bool(0.5) { "eth" } else { "tusd" };
    let info = ctx.assets[asset].clone();
    let bal = balances(ctx, p).await.get(asset).copied().unwrap_or(0);

    // Invalid requests: documented code, and nothing may be created (no withdrawal to `good`).
    if rng.random_bool(0.35) {
        let good = util::random_address(rng);
        // (name, body, status, error code)
        let bad: Vec<(&str, Value, u16, &str)> = vec![
            (
                "zero",
                json!({"asset": asset, "chips": 0, "address": good}),
                422,
                "invalid_request",
            ),
            (
                "below_min",
                json!({"asset": asset, "chips": info.min_withdrawal.saturating_sub(1), "address": good}),
                422,
                "invalid_request",
            ),
            (
                "above_max",
                json!({"asset": asset, "chips": info.max_withdrawal + 1, "address": good}),
                422,
                "invalid_request",
            ),
            (
                "above_balance",
                json!({"asset": asset, "chips": (bal + info.fee + 1).max(info.min_withdrawal), "address": good}),
                422,
                "insufficient_funds",
            ),
            (
                "bad_address",
                json!({"asset": asset, "chips": info.min_withdrawal, "address": "0x1234"}),
                422,
                "invalid_request",
            ),
            (
                "not_hex",
                json!({"asset": asset, "chips": info.min_withdrawal, "address": format!("0x{}", "zz".repeat(20))}),
                422,
                "invalid_request",
            ),
            (
                "zero_address",
                json!({"asset": asset, "chips": info.min_withdrawal, "address": format!("0x{}", "00".repeat(20))}),
                422,
                "invalid_request",
            ),
            (
                "bad_checksum",
                json!({"asset": asset, "chips": info.min_withdrawal, "address": util::break_checksum(&good).unwrap_or(good.clone())}),
                422,
                "invalid_request",
            ),
            (
                "play_asset",
                json!({"asset": "play", "chips": 100, "address": good}),
                422,
                "invalid_request",
            ),
            (
                "unknown_asset",
                json!({"asset": "doge", "chips": 100, "address": good}),
                422,
                "invalid_request",
            ),
            (
                "negative",
                json!({"asset": asset, "chips": -5, "address": good}),
                422,
                "invalid_body",
            ),
            (
                "huge",
                json!({"asset": asset, "chips": u64::MAX, "address": good}),
                422,
                "invalid_request",
            ),
            (
                "huger",
                json!({"asset": asset, "chips": "99999999999999999999999999", "address": good}),
                422,
                "invalid_body",
            ),
            (
                "float",
                json!({"asset": asset, "chips": 10.5, "address": good}),
                422,
                "invalid_body",
            ),
        ];
        let (name, body, status, code) = &bad[rng.random_range(0..bad.len())];
        let r = ctx.api.withdraw(&p.token, body.clone()).await;
        ctx.stats.count(&format!("withdraw.invalid.{name}"));
        if r.status != *status || r.code() != *code {
            ctx.stats.fail(
                "invalid_withdrawal",
                format!("{name}: {body} -> {} (want {status} {code})", r.brief()),
            );
        }
        let all = ctx.api.withdrawals(&p.token).await;
        let created = list(&all.body)
            .iter()
            .any(|w| str_at(w, &["address"]) == Some(good.as_str()));
        if created {
            ctx.stats.fail(
                "invalid_withdrawal_created",
                format!("{name}: a withdrawal to {good} exists"),
            );
        }
        return;
    }

    let min = info.min_withdrawal;
    if bal < min + info.fee {
        topup_asset(ctx, p, rng, asset).await;
        return;
    }
    let max_now = (bal - info.fee).min(info.max_withdrawal);
    let chips = if rng.random_bool(0.2) {
        max_now.min(min + rng.random_range(0..50))
    } else {
        rng.random_range(min..=max_now)
    };
    let (address, dest) = if let Some(a) = p.payout.clone().filter(|_| rng.random_bool(0.5)) {
        (None, a)
    } else {
        let a = util::random_address(rng);
        (Some(util::spell(&a, rng)), a)
    };
    ctx.baseline(asset, &dest).await;
    let mut body = json!({"asset": asset, "chips": chips});
    if let Some(a) = &address {
        body["address"] = json!(a);
    }
    let r = ctx.api.withdraw(&p.token, body).await;
    if r.status != 201 {
        // Balance can legitimately have moved (seat chips, auto-withdraw); only 4xx with a code is fine.
        ctx.stats.count(&format!("withdraw.rejected.{}", r.status));
        if !r.client_err() || r.body.get("error").is_none() {
            ctx.stats.fail(
                "withdraw",
                format!("{} {asset} {chips} -> {}", p.name, r.brief()),
            );
        }
        return;
    }
    ctx.stats.count(&format!("withdraw.created.{asset}"));
    let Some(id) = id_at(&r.body, &["id"]) else {
        ctx.stats.fail("withdraw_shape", r.text);
        return;
    };
    ws_expect_withdrawal(ctx, p, rng, &id).await;
    if u64_at(&r.body, &["chips"]) != Some(chips) {
        ctx.stats.fail(
            "withdraw_shape",
            format!("asked {chips} chips, got {}", r.text),
        );
    }
    if let Some(m) = u128_at(&r.body, &["amount"])
        && m != u128::from(chips) * info.unit
    {
        ctx.stats.fail(
            "withdraw_amount",
            format!("{chips} chips -> amount {m}, unit {}", info.unit),
        );
    }
    // Cancel some right away (only pending ones can be cancelled), twice concurrently.
    if rng.random_bool(0.25) {
        let (a, b) = tokio::join!(
            ctx.api.cancel_withdrawal(&p.token, &id),
            ctx.api.cancel_withdrawal(&p.token, &id)
        );
        let wins = [&a, &b].iter().filter(|x| x.ok()).count();
        for x in [&a, &b] {
            if !x.ok() && (!x.client_err() || x.body.get("error").is_none()) {
                ctx.stats.fail("cancel_withdrawal", x.brief());
            }
        }
        ctx.stats
            .count(&format!("withdraw.cancel_attempt.wins{wins}"));
        if wins > 1 {
            ctx.stats
                .fail("double_cancel", format!("withdrawal {id} cancelled twice"));
        }
    }
}

// ---------------------------------------------------------------- cash tables

async fn cash(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng) {
    let bals = balances(ctx, p).await;
    let asset = match rng.random_range(0..10) {
        0..=4 => "play",
        5..=7 => "eth",
        _ => "tusd",
    };
    let bal = bals.get(asset).copied().unwrap_or(0);
    let asset = if bal < 400 && asset != "play" {
        "play"
    } else {
        asset
    };
    let bal = bals.get(asset).copied().unwrap_or(0);
    // Reconnect case: sometimes sit twice in a row at the same table (join while seated must be a 4xx).
    let Some((table, _)) = play::sit(ctx, p, rng, asset, bal).await else {
        tokio::time::sleep(Duration::from_millis(rng.random_range(200..1000))).await;
        return;
    };
    if rng.random_bool(0.1) {
        let again = ctx.api.join(&p.token, &table, 1_000_000, None).await;
        if again.ok() {
            ctx.stats.fail(
                "double_join",
                format!("{} joined {table} twice: {}", p.name, again.text),
            );
        } else if !matches!(
            (again.status, again.code()),
            (409, "already_seated") | (422, "buy_in_out_of_range" | "insufficient_funds")
        ) {
            ctx.stats.fail("double_join", again.brief());
        }
    }
    let end = play::cash_session(ctx, p, rng, &table, asset).await;
    ctx.stats.count(&format!("cash_session.{end:?}"));
    // Removed seats (timeouts) or drops: come back later via the normal loop (random rejoin).
    if end == play::SessionEnd::Dropped {
        tokio::time::sleep(Duration::from_millis(rng.random_range(500..3000))).await;
    }
}
