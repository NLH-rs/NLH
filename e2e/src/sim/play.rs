//! Playing at cash tables and tournament tables: poll the view, act when it is our turn with a
//! random legal action, plus the random life events (rebuy, leave mid-hand, connection drop).
use super::{
    Ctx, Player,
    feed::{self, Feed},
    util::{id_at, list, str_at, u64_at},
    view::{self, TableInfo},
};
use rand::{Rng, RngExt};
use serde_json::{Value, json};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub enum Loc {
    Cash(String),
    Tourn(String, u64),
}

impl Loc {
    pub fn label(&self) -> String {
        match self {
            Loc::Cash(t) => format!("table {t}"),
            Loc::Tourn(t, n) => format!("tournament {t} table {n}"),
        }
    }
}

pub async fn fetch(ctx: &Ctx, p: &Player, loc: &Loc) -> super::api::Resp {
    match loc {
        Loc::Cash(t) => ctx.api.table(&p.token, t).await,
        Loc::Tourn(t, n) => ctx.api.tournament_table(&p.token, t, *n).await,
    }
}

async fn send_action(
    ctx: &Ctx,
    p: &Player,
    loc: &Loc,
    rev: u64,
    action: Value,
) -> super::api::Resp {
    match loc {
        Loc::Cash(t) => ctx.api.act(&p.token, t, rev, action).await,
        Loc::Tourn(t, n) => ctx.api.tournament_act(&p.token, t, *n, rev, action).await,
    }
}

#[derive(PartialEq, Eq, Debug)]
pub enum Acted {
    Done,
    Raced,
}

/// Acts once if it is our turn. A legal action must never be rejected at the revision we read.
pub async fn act_if_turn(
    ctx: &Ctx,
    p: &Player,
    rng: &mut impl Rng,
    loc: &Loc,
    info: &TableInfo,
) -> Option<Acted> {
    if !info.my_turn() {
        return None;
    }
    let legal = info.legal.as_ref()?;
    // Think time; occasionally nearly burn the whole clock.
    let think = if rng.random_bool(0.015) {
        Duration::from_millis(ctx.args.turn_timeout_secs * 600)
    } else {
        Duration::from_millis(rng.random_range(10..250))
    };
    tokio::time::sleep(think).await;
    let (action, name) = view::choose_action(legal, rng);
    let r = send_action(ctx, p, loc, info.revision, action.clone()).await;
    ctx.stats.count(&format!("action.{name}"));
    if r.ok() {
        return Some(Acted::Done);
    }
    match r.status {
        409 => {
            ctx.stats.count("action.stale_409");
            Some(Acted::Raced)
        }
        422 | 400 | 403 => {
            // Possibly a timeout fired between our read and our write: re-read before blaming the server.
            let again = fetch(ctx, p, loc).await;
            let now = view::parse_table(&again.body);
            if again.ok() && now.revision == info.revision && now.my_turn() {
                ctx.stats.fail(
                    "legal_action_rejected",
                    format!(
                        "{} {} action={action} legal={:?} -> {}",
                        p.name,
                        loc.label(),
                        legal,
                        r.brief()
                    ),
                );
            } else {
                ctx.stats.count("action.rejected_after_race");
            }
            Some(Acted::Raced)
        }
        _ => Some(Acted::Raced),
    }
}

pub fn poll_delay(rng: &mut impl Rng) -> Duration {
    Duration::from_millis(rng.random_range(80..260))
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionEnd {
    Left,
    Removed,
    Dropped,
    Gone,
    Error,
}

/// My seat index in a `TableDetail` response.
fn my_seat(body: &Value) -> Option<u64> {
    body.get("table").and_then(|t| u64_at(t, &["you"]))
}

/// Seat at a cash table via quick-seat (preset or asset + big blind) or an explicit join. Returns
/// the table id and seat. The buy-in always lies inside the range of the table it is based on.
pub async fn sit(
    ctx: &Ctx,
    p: &Player,
    rng: &mut impl Rng,
    asset: &str,
    balance: u64,
) -> Option<(String, Option<u64>)> {
    // Bots that follow the lobby topic choose from the pushed list half of the time.
    let pushed =
        p.ws.as_ref()
            .and_then(|b| b.latest("lobby"))
            .and_then(|l| l.data)
            .filter(|_| rng.random_bool(0.5));
    let list_t = match pushed {
        Some(lobby) => {
            ctx.stats.count("ws.lobby_used");
            list(&lobby["tables"])
        }
        None => list(&ctx.api.tables(&p.token).await.body),
    };
    let cands: Vec<&Value> = list_t
        .iter()
        .filter(|t| {
            str_at(t, &["asset"]) == Some(asset)
                && u64_at(t, &["min_buy_in"]).is_some_and(|m| m <= balance)
                && u64_at(t, &["free"]).is_some_and(|f| f > 0)
        })
        .collect();
    if cands.is_empty() {
        // Nothing open that I can afford: the server may still open a lobby table for a quick seat.
        let buy_in = balance.min(rng.random_range(40..=400));
        let r = ctx
            .api
            .quick_seat(&p.token, json!({"asset": asset, "buy_in": buy_in}))
            .await;
        return seated(ctx, r, "quick_seat", "join.quick_seat");
    }
    let t = cands[rng.random_range(0..cands.len())];
    let min = u64_at(t, &["min_buy_in"]).unwrap_or(1);
    let max = u64_at(t, &["max_buy_in"])
        .unwrap_or(min)
        .min(balance)
        .max(min);
    let buy_in = rng.random_range(min..=max);
    if rng.random_bool(0.6) {
        let body = match str_at(t, &["lobby"]) {
            Some(preset) if rng.random_bool(0.5) => json!({"preset": preset, "buy_in": buy_in}),
            _ => json!({"asset": asset, "big_blind": u64_at(t, &["big_blind"]), "buy_in": buy_in}),
        };
        let r = ctx.api.quick_seat(&p.token, body).await;
        seated(ctx, r, "quick_seat", "join.quick_seat")
    } else {
        let id = id_at(t, &["id"])?;
        let seats = u64_at(t, &["seats"]).unwrap_or(6).max(1);
        let seat = rng.random_bool(0.3).then(|| rng.random_range(0..seats));
        let r = ctx.api.join(&p.token, &id, buy_in, seat).await;
        seated(ctx, r, "join", "join.explicit")
    }
}

/// Handles a join / quick-seat response. Rejections must be documented 4xx (races for the last
/// seat or an already-seated player are expected under load); anything else is a failure.
fn seated(
    ctx: &Ctx,
    r: super::api::Resp,
    what: &str,
    counter: &str,
) -> Option<(String, Option<u64>)> {
    if !r.ok() {
        ctx.stats
            .count(&format!("sit.rejected.{}.{}", r.status, r.code()));
        let expected = matches!(
            (r.status, r.code()),
            (
                409,
                "table_full"
                    | "seat_unavailable"
                    | "already_seated"
                    | "player_leaving"
                    | "table_limit"
            ) | (422, "buy_in_out_of_range" | "insufficient_funds")
        );
        if !expected {
            ctx.stats
                .fail("sit_rejected", format!("{what} -> {}", r.brief()));
        }
        return None;
    }
    let Some(id) = id_at(&r.body, &["id"]) else {
        ctx.stats.fail(
            "seat_response",
            format!("no table id in {what} response: {:.200}", r.text),
        );
        return None;
    };
    let seat = my_seat(&r.body);
    if seat.is_none() {
        ctx.stats.fail(
            "seat_response",
            format!("{what} response has no table.you: {:.200}", r.text),
        );
    }
    ctx.stats.seated(&id, seat);
    ctx.stats.count(counter);
    Some((id, seat))
}

/// Plays at a cash table until a random end condition; returns how the session ended. WebSocket
/// bots follow the table's push topic instead of polling.
pub async fn cash_session(
    ctx: &Ctx,
    p: &mut Player,
    rng: &mut impl Rng,
    table: &str,
    asset: &str,
) -> SessionEnd {
    let loc = Loc::Cash(table.to_string());
    let mut feed = Feed::open(ctx, p, rng, vec![feed::topic_of(&loc)]).await;
    let end = cash_loop(ctx, p, rng, &loc, asset, &mut feed).await;
    feed.close().await;
    end
}

async fn cash_loop(
    ctx: &Ctx,
    p: &mut Player,
    rng: &mut impl Rng,
    loc: &Loc,
    asset: &str,
    feed: &mut Feed,
) -> SessionEnd {
    let table = match loc {
        Loc::Cash(t) | Loc::Tourn(t, _) => t.as_str(),
    };
    let started = Instant::now();
    let lifetime = Duration::from_secs(rng.random_range(10..70));
    let mid_hand_leave = rng.random_bool(0.35);
    let drop_at = rng
        .random_bool(0.2)
        .then(|| Duration::from_secs(rng.random_range(3..25)));
    let mut leave_sent = false;
    let mut last: TableInfo = TableInfo::default();
    let mut w_before: Option<usize> = None;
    let mut expect_auto = false;
    let mut leave_started = Instant::now();
    loop {
        let r = feed
            .table_view(ctx, p, rng, loc, Duration::from_millis(2500))
            .await;
        if r.status == 404 {
            return SessionEnd::Gone;
        }
        if !r.ok() {
            if r.status == 0 {
                return SessionEnd::Error;
            }
            ctx.stats
                .fail("table_view", format!("{} -> {}", loc.label(), r.brief()));
            return SessionEnd::Error;
        }
        ctx.rake.observe_cash(&ctx.stats, &loc.label(), &r.body);
        let info = view::parse_table(&r.body);
        if info.leaked_hole_cards > 0 {
            let t = r.body.get("table").unwrap_or(&Value::Null);
            let h = t.get("hand").unwrap_or(&Value::Null);
            let cards: Vec<String> = h["players"].as_array().map_or_else(Vec::new, |ps| {
                ps.iter()
                    .filter(|p| !p["hole_cards"].is_null())
                    .map(|p| format!("seat {} {}", p["seat"], p["hole_cards"]))
                    .collect()
            });
            ctx.stats.fail(
                "hole_card_leak",
                format!(
                    "{} {} (you={}): {} extra hole card(s) visible: {cards:?} street={} finished={} showdown={} hand_live={} rev={}",
                    p.name, loc.label(), t["you"], info.leaked_hole_cards, h["street"], h["finished"], h["showdown"], t["hand_live"], r.body["revision"]
                ),
            );
        }
        if rng.random_bool(0.1) {
            // Spectators (no token) must never see hole cards before a showdown.
            let public = ctx
                .api
                .raw(
                    reqwest::Method::GET,
                    &match &loc {
                        Loc::Cash(t) => format!("/v1/tables/{t}"),
                        Loc::Tourn(t, n) => format!("/v1/tournaments/{t}/tables/{n}"),
                    },
                    None,
                    super::api::Body::None,
                    "spectator_view",
                )
                .await;
            let hand = public
                .body
                .get("table")
                .and_then(|t| t.get("hand"))
                .filter(|h| h.is_object());
            let n = view::hidden_cards_visible(hand, false);
            if n > 0 {
                ctx.stats.fail(
                    "hole_card_leak",
                    format!("spectator sees {n} hole card(s) at {}", loc.label()),
                );
            }
        }
        if info.my_seat.is_none() {
            // Seat removed (we left, got busted out of chips, or timed out).
            if leave_sent {
                if expect_auto {
                    check_auto_withdraw(ctx, p, asset, w_before.unwrap_or(0), &last, leave_started)
                        .await;
                }
                return SessionEnd::Left;
            }
            return SessionEnd::Removed;
        }
        last = info.clone();
        let elapsed = started.elapsed();

        if leave_sent {
            if leave_started.elapsed() > Duration::from_secs(90) {
                ctx.stats.fail(
                    "leave_stuck",
                    format!("{} {} still seated 90s after leave", p.name, loc.label()),
                );
                return SessionEnd::Error;
            }
            feed.pause(rng).await;
            continue;
        }

        // Connection drop: stop acting entirely; the server must time us out and eventually remove the seat.
        if drop_at.is_some_and(|d| elapsed >= d) {
            return drop_connection(ctx, p, rng, loc).await;
        }

        let leave_now = !ctx.active()
            || (elapsed > lifetime && (mid_hand_leave || !info.hand_live))
            || info.stack == Some(0) && !info.hand_live;
        if leave_now {
            w_before = Some(count_withdrawals(ctx, p, asset).await);
            if let Some(s) = info.stack {
                let a = ctx.assets.get(asset);
                let bb = info.big_blind.unwrap_or(0);
                expect_auto = p.auto_withdraw
                    && p.payout.is_some()
                    && a.is_some_and(|a| {
                        a.withdrawable() && s.saturating_sub(2 * bb) >= a.min_withdrawal + a.fee
                    })
                    && !info.hand_live;
            }
            let lr = ctx.api.leave(&p.token, table).await;
            if lr.ok() {
                leave_sent = true;
                leave_started = Instant::now();
                ctx.stats.count(if info.hand_live {
                    "leave.mid_hand"
                } else {
                    "leave.between_hands"
                });
                continue;
            }
            if lr.status == 404 {
                return SessionEnd::Gone;
            }
            ctx.stats.count(&format!("leave.rejected.{}", lr.status));
            if !(lr.status == 409 || lr.status == 422) {
                ctx.stats.fail(
                    "leave",
                    format!("{} {} -> {}", p.name, loc.label(), lr.brief()),
                );
                return SessionEnd::Error;
            }
        }

        // Random rebuy (valid or not).
        if rng.random_bool(0.01) {
            let max = ctx.assets.get(asset).map_or(200, |_| 200);
            let chips = rng.random_range(1..=max);
            let rb = ctx.api.rebuy(&p.token, table, json!(chips)).await;
            ctx.stats.count(&format!(
                "rebuy.{}",
                if rb.ok() { "ok" } else { "rejected" }
            ));
            if !rb.ok() && !rb.client_err() {
                ctx.stats.fail("rebuy", rb.brief());
            }
        }

        act_if_turn(ctx, p, rng, loc, &info).await;
        feed.pause(rng).await;
    }
}

async fn count_withdrawals(ctx: &Ctx, p: &Player, asset: &str) -> usize {
    let r = ctx.api.withdrawals(&p.token).await;
    list(&r.body)
        .iter()
        .filter(|w| str_at(w, &["asset"]) == Some(asset))
        .count()
}

/// An auto-withdraw player who cashed out a sizeable stack must get a queued withdrawal.
async fn check_auto_withdraw(
    ctx: &Ctx,
    p: &Player,
    asset: &str,
    before: usize,
    last: &TableInfo,
    since: Instant,
) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let n = count_withdrawals(ctx, p, asset).await;
        if n > before {
            ctx.stats.count("auto_withdraw.created");
            return;
        }
        if Instant::now() > end {
            ctx.stats.fail(
                "auto_withdraw_missing",
                format!("{} auto_withdraw on, left {asset} table with stack {:?} (leave took {:?}) but no withdrawal queued", p.name, last.stack, since.elapsed()),
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn drop_turn(info: &TableInfo) -> Option<(u64, u64)> {
    // Revision can change during a turn (e.g. another seat joins or rebuys). The
    // clock distinguishes successive turns of the same actor, even in one hand.
    (info.hand_live && !info.leaving && info.my_seat.is_some() && info.actor == info.my_seat)
        .then_some((info.hand_number, info.turn_deadline?))
}

fn drop_failure(before: Option<&TableInfo>, now: &TableInfo, limit: u64) -> Option<&'static str> {
    now.my_seat?;
    if let Some(before) = before
        && let Some(turn) = drop_turn(before)
        && Some(turn) != drop_turn(now)
        && now.missed_turns <= before.missed_turns
    {
        // We didn't act and the engine moved past our observed turn. Other
        // players folding, all-in runouts, and blind posts can skip us, but
        // cannot advance a turn once we are the actor.
        return Some("drop_not_timed_out");
    }
    if (now.missed_turns >= limit && !now.leaving)
        || (now.leaving && !now.hand_live)
        || before.is_some_and(|before| {
            before.leaving && (before.hand_number != now.hand_number || !now.leaving)
        })
    {
        // The threshold marks the seat leaving immediately. The actual cash-out
        // is deferred until settlement, which may take arbitrarily many turns.
        return Some("drop_seat_not_removed");
    }
    None
}

const DROP_CLOCK_GRACE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct DropClock {
    // The observed turn, its first observation, and the most recent fresh observation.
    seen: Option<((u64, u64), Duration, Duration)>,
}

impl DropClock {
    fn stalled(&mut self, info: Option<&TableInfo>, at: Duration, timeout: Duration) -> bool {
        let Some(turn) = info.and_then(drop_turn) else {
            self.seen = None;
            return false;
        };
        let since = match self.seen {
            Some((prev, since, last)) if prev == turn && at - last < DROP_CLOCK_GRACE => since,
            _ => at,
        };
        self.seen = Some((turn, since, at));
        // Neither host clock skew nor time before the first observation counts.
        at - since > timeout.saturating_add(DROP_CLOCK_GRACE)
    }
}

/// Stop acting, and observe real turn opportunities without making any assumptions about how
/// many hands it takes to get one. Unobserved turns and a hand still settling are inconclusive.
async fn drop_connection(ctx: &Ctx, p: &Player, rng: &mut impl Rng, loc: &Loc) -> SessionEnd {
    ctx.stats.count("drop.started");
    let per_turn = ctx.args.turn_timeout_secs + 2;
    let window = Duration::from_secs(per_turn * (ctx.args.max_missed_turns + 4) + 20);
    let timeout = Duration::from_secs(ctx.args.turn_timeout_secs);
    let begin = Instant::now();
    let mut last: Option<TableInfo> = None;
    let mut clock = DropClock::default();
    let mut failed = false;
    while begin.elapsed() < window {
        // Fresh sequential reads: a cached push at drop entry could still show
        // a turn that our last voluntary action already advanced.
        let restarting = ctx.api.restarting.load(Ordering::Relaxed);
        let r = fetch(ctx, p, loc).await;
        if r.status == 404 {
            return SessionEnd::Gone;
        }
        if r.ok() {
            let info = view::parse_table(&r.body);
            if info.my_seat.is_none() {
                ctx.stats.count("drop.removed");
                return SessionEnd::Dropped;
            }
            let clock_view =
                (!restarting && !ctx.api.restarting.load(Ordering::Relaxed)).then_some(&info);
            let elapsed = begin.elapsed();
            let stalled = clock.stalled(clock_view, elapsed, timeout);
            if let Some(code) = drop_failure(last.as_ref(), &info, ctx.args.max_missed_turns)
                .or(stalled.then_some("drop_turn_stalled"))
            {
                ctx.stats.fail(
                    code,
                    format!(
                        "{} {} after {:?}: previous (hand, turn, misses, leaving)={:?}, \
                         now=({}, {:?}, {}, {}), live={}",
                        p.name,
                        loc.label(),
                        elapsed,
                        last.as_ref().map(|t| (
                            t.hand_number,
                            drop_turn(t),
                            t.missed_turns,
                            t.leaving
                        )),
                        info.hand_number,
                        drop_turn(&info),
                        info.missed_turns,
                        info.leaving,
                        info.hand_live,
                    ),
                );
                failed = true;
                break;
            }
            if last
                .as_ref()
                .is_some_and(|t| info.missed_turns > t.missed_turns)
            {
                ctx.stats.count("drop.timeout_observed");
            }
            last = Some(info);
        } else {
            clock.stalled(None, begin.elapsed(), timeout);
        }
        tokio::time::sleep(Duration::from_millis(rng.random_range(700..1200))).await;
    }
    if !failed {
        ctx.stats.count("drop.inconclusive");
    }
    // Come back: resume as a normal session by leaving cleanly.
    let _ = ctx
        .api
        .leave(
            &p.token,
            match loc {
                Loc::Cash(t) => t,
                Loc::Tourn(t, _) => t,
            },
        )
        .await;
    SessionEnd::Dropped
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    fn snapshot(hand: u64, actor: Option<u64>, misses: u64, leaving: bool) -> TableInfo {
        view::parse_table(&json!({
            "revision": 1, "turn_deadline": actor.map(|_| 42_000),
            "table": {
                "you": 0, "hand_number": hand, "hand_live": actor.is_some(),
                "seats": [{"missed_turns": misses, "leaving": leaving, "in_hand": true}, {}],
                "hand": {"actor": actor, "legal": {"can_check": true}},
            },
        }))
    }

    #[test]
    fn seven_hands_can_have_only_one_timeout() {
        let mut before = snapshot(10, Some(0), 0, false);
        for hand in 11..=17 {
            let after = snapshot(hand, Some(1), 1, false);
            assert_eq!(drop_failure(Some(&before), &after, 2), None);
            before = after;
        }
    }

    #[test]
    fn a_completed_silent_turn_must_increment_even_below_the_limit() {
        let turn = snapshot(10, Some(0), 0, false);
        let other_actor = snapshot(10, Some(1), 0, false);
        assert_eq!(
            drop_failure(Some(&turn), &other_actor, 2),
            Some("drop_not_timed_out")
        );
        let previous_miss = snapshot(10, Some(0), 1, false);
        let same_counter = snapshot(11, Some(1), 1, false);
        assert_eq!(
            drop_failure(Some(&previous_miss), &same_counter, 2),
            Some("drop_not_timed_out")
        );
    }

    #[test]
    fn turn_clock_not_revision_distinguishes_successive_turns_in_a_hand() {
        let turn = snapshot(10, Some(0), 0, false);
        let mut later = turn.clone();
        later.revision += 1;
        assert_eq!(drop_failure(Some(&turn), &later, 2), None);
        later.turn_deadline = Some(48_000);
        assert_eq!(
            drop_failure(Some(&turn), &later, 2),
            Some("drop_not_timed_out")
        );
        later.missed_turns = 1;
        assert_eq!(drop_failure(Some(&turn), &later, 2), None);
    }

    #[test]
    fn a_stalled_turn_needs_continuous_observations_past_grace() {
        let turn = snapshot(10, Some(0), 0, false);
        let mut clock = DropClock::default();
        let timeout = Duration::from_secs(6);
        let mut stalled = |info, secs| clock.stalled(info, Duration::from_secs(secs), timeout);
        assert!(!stalled(Some(&turn), 0));
        assert!(!stalled(Some(&turn), 8));
        assert!(!stalled(Some(&turn), 16));
        assert!(stalled(Some(&turn), 17));
        assert!(!stalled(Some(&turn), 30)); // Long sampling gap: start again.
        assert!(!stalled(Some(&turn), 38));
        assert!(!stalled(None, 39)); // Failed fetch or restart.
        assert!(!stalled(Some(&turn), 40));
        assert!(!stalled(Some(&turn), 48));
        assert!(!stalled(Some(&turn), 56));
        let mut next = turn.clone();
        next.turn_deadline = Some(48_000);
        assert!(!stalled(Some(&next), 57));
    }

    #[test]
    fn threshold_marks_leaving_and_settlement_requires_removal() {
        let turn = snapshot(10, Some(0), 1, false);
        let unmarked = snapshot(10, Some(1), 2, false);
        assert_eq!(
            drop_failure(Some(&turn), &unmarked, 2),
            Some("drop_seat_not_removed")
        );
        let leaving = snapshot(10, Some(1), 2, true);
        assert_eq!(drop_failure(Some(&turn), &leaving, 2), None);
        assert_eq!(drop_failure(Some(&leaving), &leaving, 2), None);
        for still_seated in [snapshot(10, None, 2, true), snapshot(11, Some(1), 2, true)] {
            assert_eq!(
                drop_failure(Some(&leaving), &still_seated, 2),
                Some("drop_seat_not_removed")
            );
        }
        assert_eq!(drop_failure(Some(&leaving), &TableInfo::default(), 2), None);
    }
}
