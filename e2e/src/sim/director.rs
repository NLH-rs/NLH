//! Background actors: the invariant monitor and the tournament director.
use super::{
    Ctx, Player,
    util::{self, id_at, list, str_at},
    view,
};
use rand::{Rng, RngExt};
use serde_json::{Value, json};
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// Every few seconds: server alive, treasury invariant holds, failure budget not exhausted.
pub async fn monitor(ctx: Arc<Ctx>) {
    let mut warned_shape = false;
    while !ctx.aborted() || ctx.stats.get("monitor.final") == 0 {
        check_treasury(&ctx, &mut warned_shape).await;
        if ctx.stats.failed() >= ctx.args.max_failures && !ctx.aborted() {
            eprintln!(
                "too many failures ({}); aborting the run",
                ctx.stats.failed()
            );
            ctx.abort.store(true, Ordering::Relaxed);
        }
        if ctx.aborted() {
            // One last pass after the players finished, then stop.
            ctx.stats.count("monitor.final");
            continue;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

pub async fn check_treasury(ctx: &Ctx, warned: &mut bool) -> bool {
    let r = ctx.api.treasury().await;
    ctx.stats.count("invariant.checks");
    if !r.ok() {
        ctx.stats.fail(
            "treasury",
            format!("GET /v1/admin/treasury -> {}", r.brief()),
        );
        return false;
    }
    let mut flags = Vec::new();
    util::invariant_flags(&r.body, "", &mut flags);
    if flags.is_empty() && !*warned {
        *warned = true;
        ctx.stats.fail(
            "treasury_shape",
            format!(
                "no invariant flag found in treasury response: {:.300}",
                r.text
            ),
        );
    }
    let mut ok = revenue_checks(ctx, &r.body);
    for (path, v) in flags {
        if !v {
            ok = false;
            ctx.stats.fail(
                "treasury_invariant",
                format!("{path} is false: {:.400}", r.text),
            );
        }
    }
    ok
}

/// Per asset: `revenue` has decimal-string sums that add up, never shrinks, and the removed
/// `fees_collected` field is gone.
fn revenue_checks(ctx: &Ctx, body: &Value) -> bool {
    let mut ok = true;
    for a in list(&body["assets"]) {
        let Some(id) = str_at(&a, &["asset"]) else {
            continue;
        };
        let rev = &a["revenue"];
        let parts = ["rake", "tournament_fee", "withdrawal_fee", "total"].map(|k| {
            let is_string = rev.get(k).is_some_and(Value::is_string);
            (util::u128_at(rev, &[k]), is_string)
        });
        if parts.iter().any(|(v, s)| v.is_none() || !s) || a.get("fees_collected").is_some() {
            ctx.stats.fail(
                "treasury_shape",
                format!("{id}: revenue must be decimal strings, no fees_collected: {a}"),
            );
            ok = false;
            continue;
        }
        let v = |i: usize| parts[i].0.unwrap_or(0);
        if v(0) + v(1) + v(2) != v(3) {
            ctx.stats.fail(
                "revenue_total",
                format!("{id}: rake+tournament_fee+withdrawal_fee != total in {rev}"),
            );
            ok = false;
        }
        let mut seen = ctx.revenue_seen.lock().unwrap();
        let before = seen.insert(id.to_string(), v(3)).unwrap_or(0);
        if v(3) < before {
            ctx.stats.fail(
                "revenue_shrank",
                format!("{id}: revenue total {before} -> {}", v(3)),
            );
            ok = false;
        }
    }
    ok
}

/// Lobby template -> house fee per entrant (nlh.e2e.toml); API-created tournaments pay
/// floor(entry_fee * 500 / 10000) ([tournaments] fee_bps).
fn expected_tournament_fee(t: &Value) -> Option<u64> {
    let entry = util::u64_at(t, &["entry_fee"])?;
    match (
        str_at(t, &["lobby"]),
        t.get("owner").filter(|o| !o.is_null()),
    ) {
        (Some("PLAY Turbo 18"), _) => Some(10),
        (Some("PLAY SNG 4"), _) => Some(5),
        (Some("ETH SNG 3"), _) => Some(40),
        (None, Some(_)) => Some(entry * 500 / 10_000),
        _ => None,
    }
}

/// Remembers the house fee of every tournament (and how many entrants it started with), to compare
/// with the revenue ledger at the end.
fn record_fee(ctx: &Ctx, t: &Value, phase: &str) {
    let (Some(id), Some(asset), Some(fee)) = (
        id_at(t, &["id"]),
        str_at(t, &["asset"]),
        util::u64_at(t, &["fee"]),
    ) else {
        ctx.stats.fail(
            "tournament_fee_shape",
            format!(
                "tournament list item without id/asset/fee: {:.200}",
                t.to_string()
            ),
        );
        return;
    };
    let mut book = ctx.tfees.lock().unwrap();
    let entry = book.entry(id.clone()).or_insert_with(|| {
        if let Some(want) = expected_tournament_fee(t)
            && want != fee
        {
            ctx.stats.fail(
                "tournament_fee_policy",
                format!("{id}: fee {fee}, expected {want}: {:.200}", t.to_string()),
            );
        }
        super::TFee {
            asset: asset.to_string(),
            fee,
            started_with: None,
        }
    });
    if matches!(phase, "running" | "finished") && entry.started_with.is_none() {
        entry.started_with = util::u64_at(t, &["entrants"]);
    }
}

struct Owned {
    id: String,
    min: u64,
    target: u64,
    max: u64,
    created: Instant,
    cancel_at: Option<Duration>,
    started: Option<Instant>,
    done: bool,
}

fn ladder(rng: &mut impl Rng) -> Vec<Value> {
    let mut sb = rng.random_range(5..20u64);
    let mut out = Vec::new();
    for _ in 0..rng.random_range(5..9) {
        out.push(json!([sb, sb * 2]));
        sb = sb * 3 / 2 + rng.random_range(1..8);
    }
    out
}

fn payouts(places: usize) -> Vec<u64> {
    match places {
        1 => vec![10000],
        2 => vec![6500, 3500],
        _ => vec![5000, 3000, 2000],
    }
}

pub async fn run(ctx: Arc<Ctx>, owner: Player) {
    let mut rng = super::player_rng(ctx.args.players as u64 + 7, 99_999);
    let total = ctx.args.tournaments;
    let dur = ctx.args.duration_secs;
    let t0 = Instant::now();
    let mut owned: Vec<Owned> = Vec::new();
    let mut created = 0usize;
    let drain_end = ctx.deadline + Duration::from_secs(ctx.args.drain_secs);

    loop {
        // Open the next tournament when its slot comes up (first one right away).
        if created < total
            && ctx.active()
            && t0.elapsed()
                >= Duration::from_secs(dur * created as u64 / (total as u64 + 1))
                    .max(Duration::from_secs(2 * created as u64))
        {
            let max_entrants: u64 = if created == 0 {
                rng.random_range(12..=27)
            } else {
                [4u64, 6, 9, 10, 14, 18][rng.random_range(0..6)]
            };
            let entry = rng.random_range(20..200u64);
            let body = json!({
                "name": format!("e2e-mtt-{created}"),
                "asset": "play",
                "entry_fee": entry,
                "min_entrants": 2,
                "max_entrants": max_entrants,
                "starting_stack": rng.random_range(8..30u64) * 100,
                "level_secs": rng.random_range(12..30),
                "blinds": ladder(&mut rng),
                "payouts_bps": payouts((max_entrants / 3).clamp(1, 3) as usize),
            });
            let r = ctx.api.create_tournament(&owner.token, body).await;
            if r.status == 201 || r.status == 200 {
                if let Some(id) = id_at(&r.body, &["id", "tournament_id"]) {
                    ctx.stats.count("tournament.created");
                    let multi = max_entrants > 9;
                    owned.push(Owned {
                        id: id.clone(),
                        min: 2,
                        target: if multi {
                            max_entrants.min(rng.random_range(10..=max_entrants.max(10)))
                        } else {
                            max_entrants
                        },
                        max: max_entrants,
                        created: Instant::now(),
                        cancel_at: (created > 0 && rng.random_bool(0.15))
                            .then(|| Duration::from_secs(rng.random_range(10..30))),
                        started: None,
                        done: false,
                    });
                    *ctx.rush_target.lock().unwrap() = Some(id);
                    ctx.rush_epoch.fetch_add(1, Ordering::Relaxed);
                }
            } else {
                ctx.stats.fail("create_tournament", r.brief());
            }
            created += 1;
        }

        for o in owned.iter_mut().filter(|o| !o.done) {
            let r = ctx.api.tournament(&owner.token, &o.id).await;
            if !r.ok() {
                ctx.stats
                    .fail("tournament_view", format!("{}: {}", o.id, r.brief()));
                o.done = true;
                continue;
            }
            let t = view::parse_tournament(&r.body);
            let age = o.created.elapsed();
            match t.phase.as_str() {
                "registering" => {
                    let n = t.players as u64;
                    let past = !ctx.active();
                    if o.cancel_at.is_some_and(|d| age > d)
                        || past && n < o.min
                        || age > Duration::from_secs(110) && n < o.min
                    {
                        let c = ctx.api.tournament_op(&owner.token, &o.id, "cancel").await;
                        if c.ok() {
                            ctx.stats.count("tournament.cancelled_by_owner");
                            let v = ctx.api.tournament(&owner.token, &o.id).await;
                            if view::parse_tournament(&v.body).phase != "cancelled" {
                                ctx.stats.fail(
                                    "tournament_cancel",
                                    format!("{} not cancelled after cancel: {:.200}", o.id, v.text),
                                );
                            }
                        } else if !c.client_err() {
                            ctx.stats.fail("tournament_cancel", c.brief());
                        }
                    } else if n >= o.target
                        || (n >= o.min && (age > Duration::from_secs(70) || past))
                    {
                        let s = ctx.api.tournament_op(&owner.token, &o.id, "start").await;
                        if s.ok() {
                            ctx.stats.count("tournament.started_by_owner");
                            o.started = Some(Instant::now());
                            ctx.stats.add("tournament.entrants_at_start", n);
                            if n > 9 {
                                ctx.stats.count("tournament.multi_table_started");
                            }
                        } else if !s.client_err() {
                            ctx.stats.fail("tournament_start", s.brief());
                        }
                    }
                }
                "running" => {
                    o.started.get_or_insert_with(Instant::now);
                    if Instant::now() > drain_end {
                        ctx.stats.fail(
                            "tournament_stuck",
                            format!(
                                "{} still running {}s after the run ended",
                                o.id, ctx.args.drain_secs
                            ),
                        );
                        o.done = true;
                    }
                }
                "finished" => {
                    verify_finished(&ctx, &owner, &o.id, o.max).await;
                    o.done = true;
                }
                "cancelled" | "canceled" => o.done = true,
                other => {
                    ctx.stats.fail(
                        "tournament_phase",
                        format!("{}: unknown phase `{other}`", o.id),
                    );
                    o.done = true;
                }
            }
        }

        // Lobby templates and anything else: verify every finished tournament once.
        let all = list(&ctx.api.tournaments(&owner.token).await.body);
        let mut running_other = 0;
        let mut registering_other = 0;
        for t in &all {
            let phase = str_at(t, &["phase", "status", "state"])
                .unwrap_or("")
                .to_lowercase();
            let Some(id) = id_at(t, &["id"]) else {
                continue;
            };
            record_fee(&ctx, t, &phase);
            match phase.as_str() {
                "finished" => verify_finished(&ctx, &owner, &id, 0).await,
                "running" => running_other += 1,
                "registering" if !owned.iter().any(|o| o.id == id) => registering_other += 1,
                _ => {}
            }
        }
        let _ = registering_other;
        let all_owned_done = owned.iter().all(|o| o.done);
        if !ctx.active() && created >= total.min(created) && all_owned_done && running_other == 0 {
            break;
        }
        if !ctx.active() && Instant::now() > drain_end + Duration::from_secs(5) {
            if running_other > 0 {
                ctx.stats.fail(
                    "tournament_stuck",
                    format!(
                        "{running_other} tournament(s) still running at the end of the drain period"
                    ),
                );
            }
            break;
        }
        if created < total && !ctx.active() {
            created = total; // run ended before every slot was used
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Prizes must add up to the pool, which must equal entry fees of the entrants.
async fn verify_finished(ctx: &Ctx, owner: &Player, id: &str, _max: u64) {
    if !ctx
        .verified_tournaments
        .lock()
        .unwrap()
        .insert(id.to_string())
    {
        return;
    }
    let r = ctx.api.tournament(&owner.token, id).await;
    let t = view::parse_tournament(&r.body);
    let prize_sum: u64 = t.prizes.iter().sum();
    let fee = t.entry_fee;
    let mut problems = Vec::new();
    if t.prizes.is_empty() {
        problems.push("no standings with prizes".to_string());
    }
    if let Some(pool) = t.prize_pool {
        if pool != prize_sum {
            problems.push(format!("prizes sum {prize_sum} != pool {pool}"));
        }
        if let Some(fee) = fee
            && fee * t.players as u64 != pool
        {
            problems.push(format!(
                "pool {pool} != entry_fee {fee} x {} entrants",
                t.players
            ));
        }
    } else {
        problems.push("no prize pool in view".into());
    }
    // Prizes never increase with worse placing.
    let mut by_place: Vec<(u64, u64)> = t
        .places
        .iter()
        .copied()
        .zip(t.prizes.iter().copied())
        .collect();
    by_place.sort();
    if by_place.windows(2).any(|w| w[0].1 < w[1].1) {
        problems.push(format!("prizes not monotone in place: {by_place:?}"));
    }
    if !problems.is_empty() {
        ctx.stats.fail(
            "tournament_prizes",
            format!("{id}: {}", problems.join("; ")),
        );
    }
    ctx.stats.count("tournament.finished_verified");
    ctx.tournament_log.lock().unwrap().push(json!({
        "id": id, "entrants": t.players, "pool": t.prize_pool, "prize_sum": prize_sum, "ok": problems.is_empty()
    }));
}
