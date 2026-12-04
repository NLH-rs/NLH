//! Tournament participation from the player's side.
use super::{
    Ctx, Player,
    feed::{self, Feed},
    play::{self, Loc},
    player::balances,
    util::{id_at, list, str_at, u64_at},
    view,
};
use rand::RngExt;
use rand_chacha::ChaCha8Rng;
use serde_json::Value;
use std::time::{Duration, Instant};

/// Register for a tournament (preferably `preferred`), wait for it, play until bust/finish.
pub async fn session(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng, preferred: Option<String>) {
    let bals = balances(ctx, p).await;
    let listed = ctx.api.tournaments(&p.token).await;
    let all = list(&listed.body);
    let open: Vec<&Value> = all
        .iter()
        .filter(|t| {
            let phase = str_at(t, &["phase", "status", "state"])
                .unwrap_or("")
                .to_lowercase();
            let asset = str_at(t, &["asset"]).unwrap_or("play");
            // The house fee is charged on top of the entry fee.
            let cost = u64_at(t, &["entry_fee"]).unwrap_or(0) + u64_at(t, &["fee"]).unwrap_or(0);
            phase == "registering" && bals.get(asset).copied().unwrap_or(0) >= cost
        })
        .collect();
    if open.is_empty() {
        tokio::time::sleep(Duration::from_millis(rng.random_range(300..1500))).await;
        return;
    }
    let pick = preferred
        .and_then(|id| {
            open.iter()
                .find(|t| id_at(t, &["id"]).as_deref() == Some(&id))
                .copied()
        })
        .unwrap_or_else(|| open[rng.random_range(0..open.len())]);
    let Some(tid) = id_at(pick, &["id"]) else {
        return;
    };

    // Double registration race: exactly one may win.
    let (a, b) = if rng.random_bool(0.15) {
        let (a, b) = tokio::join!(
            ctx.api.tournament_op(&p.token, &tid, "register"),
            ctx.api.tournament_op(&p.token, &tid, "register")
        );
        (a, Some(b))
    } else {
        (
            ctx.api.tournament_op(&p.token, &tid, "register").await,
            None,
        )
    };
    if let Some(b) = &b
        && a.ok()
        && b.ok()
    {
        ctx.stats.fail(
            "double_register",
            format!("{} registered twice for {tid}", p.name),
        );
    }
    let registered = a.ok() || b.as_ref().is_some_and(|b| b.ok());
    if !registered {
        ctx.stats
            .count(&format!("tournament.register_rejected.{}", a.status));
        if !a.client_err() || a.body.get("error").is_none() {
            ctx.stats
                .fail("tournament_register", format!("{tid}: {}", a.brief()));
        }
        return;
    }
    ctx.stats.count("tournament.registered");

    let mut feed = Feed::open(ctx, p, rng, vec![format!("tournament:{tid}")]).await;
    play_out(ctx, p, rng, &tid, &mut feed).await;
    feed.close().await;
}

async fn play_out(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng, tid: &str, feed: &mut Feed) {
    let tid = tid.to_string();
    let tourn_topic = format!("tournament:{tid}");
    let mut table_topic: Option<String> = None;
    let t0 = Instant::now();
    let unregister_after = Some(if rng.random_bool(0.2) {
        Duration::from_secs(rng.random_range(5..40))
    } else {
        Duration::from_secs(150)
    });
    let drop_after = rng
        .random_bool(0.1)
        .then(|| Duration::from_secs(rng.random_range(10..60)));
    let mut dropped = false;
    loop {
        // WebSocket bots wait for a push (or a quiet period: blind levels change without one).
        let pushed = if feed.is_ws() {
            feed.wait(ctx, p, rng, Duration::from_millis(2500)).await;
            feed.data(&tourn_topic)
        } else {
            None
        };
        let r = match pushed {
            Some(body) => super::api::Resp {
                status: 200,
                body,
                text: String::new(),
            },
            None => ctx.api.tournament(&p.token, &tid).await,
        };
        if !r.ok() {
            ctx.stats
                .fail("tournament_view", format!("{tid}: {}", r.brief()));
            return;
        }
        let t = view::parse_tournament(&r.body);
        match t.phase.as_str() {
            "registering" => {
                if unregister_after.is_some_and(|d| t0.elapsed() > d)
                    || !ctx.active() && t0.elapsed() > Duration::from_secs(30)
                    || ctx.aborted()
                {
                    let u = ctx.api.tournament_op(&p.token, &tid, "unregister").await;
                    if u.ok() {
                        ctx.stats.count("tournament.unregistered");
                    } else if !u.client_err() || u.body.get("error").is_none() {
                        ctx.stats
                            .fail("tournament_unregister", format!("{tid}: {}", u.brief()));
                    }
                    return;
                }
                if t0.elapsed() > Duration::from_secs(240) {
                    ctx.stats.count("tournament.registration_timeout_wait");
                }
            }
            "running" => {
                let Some(table) = t.viewer_table else {
                    ctx.stats.count("tournament.busted_or_out");
                    return;
                };
                let loc = Loc::Tourn(tid.clone(), table);
                let topic = feed::topic_of(&loc);
                if feed.is_ws() && table_topic.as_deref() != Some(topic.as_str()) {
                    if let Some(old) = table_topic.take() {
                        feed.remove(&old).await;
                    }
                    feed.add(topic.clone()).await;
                    table_topic = Some(topic.clone());
                }
                let tr = match feed.data(&topic) {
                    Some(body) => super::api::Resp {
                        status: 200,
                        body,
                        text: String::new(),
                    },
                    None => play::fetch(ctx, p, &loc).await,
                };
                if tr.ok() {
                    ctx.rake
                        .observe_tournament_table(&ctx.stats, &loc.label(), &tr.body);
                    let info = view::parse_table(&tr.body);
                    if info.leaked_hole_cards > 0 {
                        ctx.stats.fail(
                            "hole_card_leak",
                            format!(
                                "{}: {} foreign hole card(s) visible",
                                loc.label(),
                                info.leaked_hole_cards
                            ),
                        );
                    }
                    if !dropped && drop_after.is_some_and(|d| t0.elapsed() > d) {
                        dropped = true;
                        ctx.stats.count("tournament.drop");
                        tokio::time::sleep(Duration::from_secs(ctx.args.turn_timeout_secs * 3))
                            .await;
                        continue;
                    }
                    play::act_if_turn(ctx, p, rng, &loc, &info).await;
                } else if tr.status != 404 {
                    ctx.stats.fail(
                        "tournament_table_view",
                        format!("{}: {}", loc.label(), tr.brief()),
                    );
                    return;
                }
            }
            "finished" | "cancelled" | "canceled" => {
                ctx.stats.count(&format!("tournament.seen_{}", t.phase));
                return;
            }
            other => {
                ctx.stats.fail(
                    "tournament_phase",
                    format!("{tid}: unknown phase `{other}` in {}", r.text),
                );
                return;
            }
        }
        if t0.elapsed() > Duration::from_secs(1500) {
            ctx.stats.fail(
                "tournament_stuck",
                format!("{tid}: still {} after 25 min", t.phase),
            );
            return;
        }
        feed.pause(rng).await;
    }
}
