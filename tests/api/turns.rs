//! The turn long poll at scale: the seat index, the per-player wake-up and the
//! separate waiter budget.

use std::{sync::Arc, time::Duration};

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

fn user_table(name: &str, seats: u64) -> Value {
    json!({"name": name, "asset": "play", "seats": seats, "small_blind": 1, "big_blind": 2,
           "min_buy_in": 40, "max_buy_in": 200})
}

async fn open_table(app: &App, owner: &Player, name: &str, seats: u64) -> String {
    let (s, t) = app
        .post("/v1/tables", &owner.token, user_table(name, seats))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    t["id"].as_str().expect("id").to_owned()
}

async fn join(app: &App, table: &str, p: &Player) {
    let (s, v) = app
        .post(
            &format!("/v1/tables/{table}/join"),
            &p.token,
            json!({"buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

fn assert_index(app: &App) {
    app.state
        .games()
        .verify_seat_index()
        .expect("the seat index equals a scan of every game");
}

/// Plays one call-or-check for whoever is to act at `table`; `false` when the
/// hand is not live.
async fn step(app: &App, table: &str, players: &[&Player]) -> bool {
    let (s, v) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let Some(seat) = v["table"]["hand"]["actor"].as_u64() else {
        return false;
    };
    if v["table"]["hand_live"] != true {
        return false;
    }
    let who = v["table"]["seats"][seat as usize]["player"]
        .as_str()
        .expect("actor");
    let player = players
        .iter()
        .find(|p| p.id.to_string() == who)
        .expect("the actor is one of ours");
    let action = if v["table"]["hand"]["legal"]["can_check"] == true {
        json!({"type": "check"})
    } else {
        json!({"type": "call"})
    };
    let (s, r) = app
        .post(
            &format!("/v1/tables/{table}/actions"),
            &player.token,
            json!({"revision": v["revision"], "action": action}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    true
}

async fn seats_of(app: &App, p: &Player) -> u64 {
    let (s, v) = app.get("/v1/me/turns", Some(&p.token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["seats"].as_u64().expect("seats")
}

#[tokio::test]
async fn the_seat_index_follows_joins_leaves_busts_and_removals() {
    let app = App::play("");
    let (a, b, c) = (
        app.signup("a").await,
        app.signup("b").await,
        app.signup("c").await,
    );
    let one = open_table(&app, &a, "one", 3).await;
    let two = open_table(&app, &a, "two", 2).await;
    assert_index(&app);
    for p in [&a, &b, &c] {
        join(&app, &one, p).await;
        assert_index(&app);
    }
    join(&app, &two, &a).await;
    assert_eq!(seats_of(&app, &a).await, 2);
    assert_eq!(seats_of(&app, &c).await, 1);

    // Leaving at once, outside a hand.
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{two}/leave"), &a.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_index(&app);
    assert_eq!(seats_of(&app, &a).await, 1);

    // Leaving mid-hand keeps the seat until the hand ends, then removes it.
    app.tick(0);
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{one}/leave"), &c.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_index(&app);
    while step(&app, &one, &[&a, &b, &c]).await {
        assert_index(&app);
    }
    app.tick(0);
    assert_index(&app);
    assert_eq!(seats_of(&app, &c).await, 0, "the leaver left the index");

    // All-in hands until a stack is gone: the busted player is removed.
    for _ in 0..200 {
        if seats_of(&app, &a).await + seats_of(&app, &b).await < 2 {
            break;
        }
        play_hand(&app, &one, &[&a, &b], Style::AllIn).await;
        app.tick(1_100);
        assert_index(&app);
    }
    assert_eq!(
        seats_of(&app, &a).await + seats_of(&app, &b).await,
        1,
        "one of them busted"
    );

    // A table is deleted when empty; the last player's seat goes first.
    let rest = if seats_of(&app, &a).await == 1 {
        &a
    } else {
        &b
    };
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{one}/leave"), &rest.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_index(&app);
    let (s, v) = app
        .call("DELETE", &format!("/v1/tables/{one}"), Some(&a.token), None)
        .await;
    assert!(s.is_success(), "{s} {v}");
    assert_index(&app);
    assert_eq!(seats_of(&app, &a).await + seats_of(&app, &b).await, 0);
    app.assert_books();
}

#[tokio::test]
async fn waiters_wake_only_when_their_own_turn_begins() {
    let app = Arc::new(App::play(""));
    let (a, b, w1, w2) = (
        app.signup("a").await,
        app.signup("b").await,
        app.signup("w1").await,
        app.signup("w2").await,
    );
    let table = open_table(&app, &a, "wake", 6).await;
    join(&app, &table, &a).await;
    join(&app, &table, &b).await;
    app.tick(0);
    // Seated after the deal: not in this hand, so nothing to act on until the
    // next one.
    join(&app, &table, &w1).await;
    join(&app, &table, &w2).await;
    let poll = |p: &Player| {
        let (app, token) = (Arc::clone(&app), p.token.clone());
        tokio::spawn(async move { app.get("/v1/me/turns?wait=30", Some(&token)).await })
    };
    let (p1, p2) = (poll(&w1), poll(&w2));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(app.state.store().hub().topics(), 2, "one topic per waiter");
    let looked = app.state.games().turn_lookups();

    // A whole hand is played at their table: not one lookup on their behalf.
    let mut actions = 0;
    while step(&app, &table, &[&a, &b]).await {
        actions += 1;
    }
    assert!(actions >= 4, "{actions} actions");
    assert_eq!(app.state.games().turn_lookups(), looked);
    assert!(!p1.is_finished() && !p2.is_finished());

    // The next deal makes exactly one player the actor; only that waiter wakes.
    app.tick(1_100);
    let (_, v) = app.get(&format!("/v1/tables/{table}"), None).await;
    let actor = v["table"]["seats"][v["table"]["hand"]["actor"].as_u64().expect("actor") as usize]
        ["player"]
        .as_str()
        .expect("player")
        .to_owned();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let woken = [(&w1, &p1), (&w2, &p2)]
        .iter()
        .filter(|(_, task)| task.is_finished())
        .count();
    if actor == w1.id.to_string() || actor == w2.id.to_string() {
        assert_eq!(woken, 1, "only the actor wakes");
        assert_eq!(app.state.games().turn_lookups(), looked + 1);
    } else {
        assert_eq!(woken, 0);
        assert_eq!(app.state.games().turn_lookups(), looked);
    }
    for task in [p1, p2] {
        task.abort();
    }
}

#[tokio::test]
async fn waiters_have_their_own_budget_outside_the_admission_limit() {
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("config");
    cfg.server.max_inflight = 2;
    cfg.server.max_turn_waiters = 5;
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = Arc::new(App::with_store(
        cfg,
        &secrets(false),
        store,
        nlh::Clock::manual(START),
    ));
    let mut players = Vec::new();
    for i in 0..6 {
        players.push(app.signup(&format!("p{i}")).await);
    }
    // Five waiters, more than max_inflight: all of them sleep.
    let mut waiting = Vec::new();
    for p in &players[..5] {
        let (app, token) = (Arc::clone(&app), p.token.clone());
        waiting.push(tokio::spawn(async move {
            app.get("/v1/me/turns?wait=30", Some(&token)).await
        }));
        // A waiter holds an admission slot only until it starts to sleep.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(waiting.iter().all(|w| !w.is_finished()));

    // Ordinary requests are not starved by them...
    for _ in 0..4 {
        let (s, v) = app.get("/v1/tables", None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    // ...and the sixth waiter is refused by the waiter budget, not the
    // admission limit.
    let (s, v) = app
        .get("/v1/me/turns?wait=30", Some(&players[5].token))
        .await;
    assert_error(s, &v, StatusCode::SERVICE_UNAVAILABLE, "capacity");

    // A waiter that goes away frees its place.
    waiting.pop().expect("one").abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let sixth = {
        let (app, token) = (Arc::clone(&app), players[5].token.clone());
        tokio::spawn(async move { app.get("/v1/me/turns?wait=1", Some(&token)).await })
    };
    let (s, v) = tokio::time::timeout(Duration::from_secs(5), sixth)
        .await
        .expect("answers")
        .expect("task");
    assert_eq!((s, &v), (StatusCode::OK, &json!({"turns": [], "seats": 0})));
    for w in waiting {
        w.abort();
    }
}

/// Benchmark of the turn long poll: `NLH_BENCH_TABLES` (default 40) tables of
/// two players who play one hand while `NLH_BENCH_WAITERS` (default 4) more
/// players per table are seated and waiting for their next turn. Reports how
/// many turn lookups the hand's actions caused and what they cost. Run with
/// `cargo test --release --test api turn_wait_benchmark -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "benchmark; run explicitly"]
async fn turn_wait_benchmark() {
    let env = |key: &str, default: usize| -> usize {
        std::env::var(key)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (tables, waiters) = (env("NLH_BENCH_TABLES", 40), env("NLH_BENCH_WAITERS", 4));
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("config");
    cfg.games.max_tables = tables + 10;
    cfg.games.max_games_per_account = tables + 10;
    cfg.fair_play.max_cash_tables = u32::try_from(tables + 10).expect("fits");
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = Arc::new(App::with_store(
        cfg,
        &secrets(false),
        store,
        nlh::Clock::manual(START),
    ));
    let owner = app.signup("owner").await;
    let mut pairs = Vec::new();
    let mut ids = Vec::new();
    for t in 0..tables {
        let id = open_table(&app, &owner, &format!("bench {t}"), 6).await;
        let pair = [
            app.signup(&format!("a{t}")).await,
            app.signup(&format!("b{t}")).await,
        ];
        for p in &pair {
            join(&app, &id, p).await;
        }
        pairs.push(pair);
        ids.push(id);
    }
    app.tick(0);
    let mut tasks = Vec::new();
    let mut probe = None;
    for (t, id) in ids.iter().enumerate() {
        for w in 0..waiters {
            let p = app.signup(&format!("w{t}-{w}")).await;
            join(&app, id, &p).await;
            probe.get_or_insert(p.id);
            let (app, token) = (Arc::clone(&app), p.token.clone());
            tasks.push(tokio::spawn(async move {
                app.get("/v1/me/turns?wait=50", Some(&token)).await
            }));
        }
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    if let Some(at) = tasks.iter().position(|t| t.is_finished()) {
        let (s, v) = tasks.remove(at).await.expect("task");
        panic!("a waiter answered at once: {s} {v}");
    }
    let games = app.state.games();
    let looked = games.turn_lookups();
    let started = std::time::Instant::now();
    let mut actions = 0u64;
    loop {
        let mut any = false;
        for (id, pair) in ids.iter().zip(&pairs) {
            if step(&app, id, &[&pair[0], &pair[1]]).await {
                actions += 1;
                any = true;
            }
        }
        // Let woken waiters run, as the server would between requests.
        tokio::task::yield_now().await;
        if !any {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let elapsed = started.elapsed();
    let lookups = games.turn_lookups() - looked;
    println!(
        "{tables} tables x {waiters} waiters ({} waiting): {actions} actions in {elapsed:?}; \
         {lookups} turn lookups ({:.2} per action), {:?} per action",
        tasks.len(),
        lookups as f64 / actions as f64,
        elapsed / u32::try_from(actions).expect("fits"),
    );
    // What one lookup costs with all those tables open.
    if let Some(player) = probe {
        let rounds = 2_000u32;
        let now = app.clock.now();
        let started = std::time::Instant::now();
        for _ in 0..rounds {
            std::hint::black_box(games.turns(player, now));
        }
        println!("one turn lookup: {:?}", started.elapsed() / rounds);
        let started = std::time::Instant::now();
        for _ in 0..rounds {
            std::hint::black_box(games.player_games(player));
        }
        println!("one player games lookup: {:?}", started.elapsed() / rounds);
    }
    for task in tasks {
        task.abort();
    }
}
