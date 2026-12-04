//! Graceful-restart scenario: restart the nlh container mid-run and check that games, tournaments,
//! balances and the ledger survive. Players keep playing throughout; `Api` waits out refused
//! connections while `restarting` is set.
use super::{
    Ctx,
    api::{Api, Body, Resp},
    util::{id_at, list, str_at, u64_at},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Debug, Default)]
struct Snapshot {
    /// table id -> (occupied seats, hand number)
    tables: BTreeMap<String, (u64, u64)>,
    /// tournament id -> (phase rank, entrants)
    tournaments: BTreeMap<String, (u8, u64)>,
    /// asset -> (deposited, granted, withdrawn, revenue total)
    treasury: BTreeMap<String, [u64; 4]>,
    tables_listed: usize,
    tournaments_listed: usize,
}

fn phase_rank(phase: &str) -> u8 {
    match phase {
        "registering" => 0,
        "running" => 1,
        _ => 2, // finished | cancelled
    }
}

/// Unauthenticated GET (the lobby and game views are public).
async fn get(api: &Api, path: &str) -> Resp {
    api.raw(
        reqwest::Method::GET,
        path,
        None,
        Body::None,
        "restart_snapshot",
    )
    .await
}

async fn snapshot(ctx: &Ctx) -> Snapshot {
    let mut s = Snapshot::default();
    let tables = list(&get(&ctx.api, "/v1/tables?limit=200").await.body);
    s.tables_listed = tables.len();
    for t in &tables {
        let (Some(id), Some(occ)) = (id_at(t, &["id"]), u64_at(t, &["occupied"])) else {
            continue;
        };
        // Also for empty tables: the hand counter must survive the restart.
        let d = get(&ctx.api, &format!("/v1/tables/{id}")).await;
        let hand = d
            .body
            .get("table")
            .and_then(|t| u64_at(t, &["hand_number"]))
            .unwrap_or(0);
        s.tables.insert(id, (occ, hand));
    }
    let tournaments = list(&get(&ctx.api, "/v1/tournaments?limit=200").await.body);
    s.tournaments_listed = tournaments.len();
    for t in &tournaments {
        if let Some(id) = id_at(t, &["id"]) {
            s.tournaments.insert(
                id,
                (
                    phase_rank(str_at(t, &["phase"]).unwrap_or("")),
                    u64_at(t, &["entrants"]).unwrap_or(0),
                ),
            );
        }
    }
    let tr = ctx.api.treasury().await;
    for a in list(&tr.body["assets"]) {
        if let Some(id) = str_at(&a, &["asset"]) {
            let n = |k: &str| u64_at(&a, &[k]).unwrap_or(0);
            s.treasury.insert(
                id.to_string(),
                [
                    n("deposited"),
                    n("granted"),
                    n("withdrawn"),
                    u64_at(&a["revenue"], &["total"]).unwrap_or(0),
                ],
            );
        }
    }
    s
}

pub async fn run(ctx: std::sync::Arc<Ctx>, at: Duration, cmd: String) {
    let t0 = Instant::now();
    while t0.elapsed() < at {
        if ctx.aborted() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if !ctx.active() {
        return; // the run is over; the final check reports that no restart happened
    }
    let before = snapshot(&ctx).await;
    eprintln!(
        "restart: {} tables ({} occupied), {} tournaments before the restart",
        before.tables.len(),
        before.tables.values().filter(|t| t.0 > 0).count(),
        before.tournaments.len()
    );

    ctx.api.restarting.store(true, Ordering::Relaxed);
    let began = Instant::now();
    let out = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(&cmd)
        .output()
        .await;
    let took = began.elapsed();
    let mut new_base = None;
    match out {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            new_base = stdout
                .lines()
                .last()
                .filter(|l| l.starts_with("http://"))
                .map(str::to_string);
        }
        Ok(o) => ctx.stats.fail(
            "restart",
            format!(
                "restart command failed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        ),
        Err(e) => ctx
            .stats
            .fail("restart", format!("cannot run the restart command: {e}")),
    }
    if let Some(b) = &new_base {
        ctx.api.set_base(b);
    }
    // Ready again?
    let mut ready = false;
    for _ in 0..120 {
        if ctx.api.readyz().await.ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    ctx.api.restarting.store(false, Ordering::Relaxed);
    if !ready {
        ctx.stats
            .fail("restart", "nlh is not ready 60s after the restart");
        return;
    }
    let after = snapshot(&ctx).await;
    let mut problems: Vec<String> = Vec::new();

    for (id, (occ, hand)) in &before.tables {
        match after.tables.get(id) {
            Some((_, h)) if h < hand => {
                problems.push(format!("table {id}: hand number went back {hand} -> {h}"))
            }
            Some(_) => {}
            None if before.tables_listed >= 200 => {} // list truncated
            None => {
                // Only an empty table may legitimately vanish (idle tables are reaped, owners delete theirs).
                if *occ > 0 {
                    problems.push(format!(
                        "table {id} with {occ} seated player(s) is gone after the restart"
                    ));
                } else if get(&ctx.api, &format!("/v1/tables/{id}")).await.status != 404 {
                    problems.push(format!("table {id} is listed nowhere but still fetchable"));
                }
            }
        }
    }
    for (id, (rank, entrants)) in &before.tournaments {
        match after.tournaments.get(id) {
            Some((r, e)) => {
                if r < rank {
                    problems.push(format!(
                        "tournament {id}: phase went back (rank {rank} -> {r})"
                    ));
                }
                // Entrant counts may legitimately move (unregistrations); a running or finished
                // tournament keeps its entrants.
                if *rank >= 1 && *r >= 1 && e != entrants {
                    problems.push(format!(
                        "tournament {id}: entrants changed {entrants} -> {e}"
                    ));
                }
            }
            None if before.tournaments_listed >= 200 => {}
            None => problems.push(format!("tournament {id} is gone after the restart")),
        }
    }
    for (asset, b) in &before.treasury {
        match after.treasury.get(asset) {
            Some(a) if a.iter().zip(b).all(|(x, y)| x >= y) => {}
            other => problems.push(format!(
                "treasury totals of {asset} shrank: {b:?} -> {other:?}"
            )),
        }
    }
    if after.treasury.len() != before.treasury.len() {
        problems.push("treasury assets differ after the restart".into());
    }
    let treasury = ctx.api.treasury().await;
    if treasury.body["invariant_ok"].as_bool() != Some(true) {
        problems.push(format!(
            "treasury invariant not ok after the restart: {:.300}",
            treasury.text
        ));
    }
    // Accounts and tokens survive: every player keeps playing, so spot-check with fresh calls.
    let assets = ctx.api.assets().await;
    if !assets.ok() || list(&assets.body).len() != ctx.assets.len() {
        problems.push("asset list changed across the restart".into());
    }
    for p in &problems {
        ctx.stats.fail("restart", p);
    }
    ctx.stats.count("restart.done");
    *ctx.restart_log.lock().unwrap() = Some(json!({
        "command_secs": took.as_secs_f64(),
        "tables_before": before.tables.len(),
        "occupied_tables_before": before.tables.values().filter(|t| t.0 > 0).count(),
        "tournaments_before": before.tournaments.len(),
        "tables_after": after.tables.len(),
        "tournaments_after": after.tournaments.len(),
        "new_base_url": new_base,
        "problems": problems,
    }));
    eprintln!(
        "restart: done in {:.1}s, {} problem(s)",
        began.elapsed().as_secs_f64(),
        problems.len()
    );
}
