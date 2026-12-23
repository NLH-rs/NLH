//! Cash tables: random matching, the driver, leaving, timeouts, the lobby.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

const SEAT: fn() -> Value = || json!({"preset": "PLAY 1/2", "buy_in": 100});

async fn view(app: &App, table: &str) -> Value {
    let (s, v) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

/// Plays random legal actions through the API until the current hand is over.
async fn finish_hand(app: &App, table: &str, players: &[&Player], rng: &mut Rng) {
    for _ in 0..500 {
        let v = view(app, table).await;
        if !v["table"]["hand_live"].as_bool().expect("hand_live") {
            assert!(v["turn_deadline"].is_null(), "no clock between hands");
            return;
        }
        // The deadline is the actor's clock start plus games.turn_timeout_secs.
        let started = v["table"]["turn_started_at"].as_u64().expect("clock runs");
        assert_eq!(v["turn_deadline"].as_u64(), Some(started + 10_000));
        let hand = &v["table"]["hand"];
        let Some(seat) = hand["actor"].as_u64() else {
            return;
        };
        let who = v["table"]["seats"][seat as usize]["player"]
            .as_str()
            .expect("actor id");
        let player = players
            .iter()
            .find(|p| p.id.to_string() == who)
            .expect("actor is one of ours");
        let action = random_action(rng, &hand["legal"]);
        let (s, r) = app
            .post(
                &format!("/v1/tables/{table}/actions"),
                &player.token,
                json!({"revision": v["revision"], "action": action}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "action {action} failed: {r}");
    }
    panic!("hand did not finish");
}

fn seated(v: &Value) -> Vec<(String, u64)> {
    v["table"]["seats"]
        .as_array()
        .expect("seats")
        .iter()
        .filter(|s| !s.is_null())
        .map(|s| {
            (
                s["player"].as_str().expect("player").to_owned(),
                s["stack"].as_u64().expect("stack"),
            )
        })
        .collect()
}

#[tokio::test]
async fn random_matching_auto_deal_and_chip_conservation() {
    let app = App::play("");
    let report = app.tick(0);
    assert_eq!(report.opened, 1, "the lobby opens its preset table");
    let (_, lobby) = app.get("/v1/tables", None).await;
    assert_eq!(lobby.as_array().expect("list").len(), 1);
    assert_eq!(lobby[0]["lobby"], "PLAY 1/2");
    assert_eq!(lobby[0]["free"], 6);

    let ps = [
        app.signup("a").await,
        app.signup("b").await,
        app.signup("c").await,
    ];
    let mut table = String::new();
    for p in &ps {
        let (s, v) = app.post("/v1/tables/seat", &p.token, SEAT()).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let id = v["id"].as_str().expect("id").to_owned();
        assert!(
            table.is_empty() || table == id,
            "all land at the only open table"
        );
        table = id;
        assert!(v["table"]["you"].is_u64());
        assert_eq!(app.balance(p, "play").await, 9900);
    }

    // Nothing is dealt until the driver ticks.
    assert_eq!(view(&app, &table).await["table"]["hand_live"], false);
    app.tick(0);
    let v = view(&app, &table).await;
    assert_eq!(v["table"]["hand_live"], true);
    assert_eq!(v["table"]["hand_number"], 1);
    assert_eq!(
        app.tick(0),
        nlh::games::TickReport::default(),
        "a tick with nothing due writes nothing"
    );

    // Hole cards are private: a spectator sees none, a player sees only their own.
    let spectator_cards = v["table"]["hand"]["players"]
        .as_array()
        .expect("players")
        .iter()
        .filter(|p| !p["hole_cards"].is_null())
        .count();
    assert_eq!(spectator_cards, 0);
    let (_, mine) = app
        .get(&format!("/v1/tables/{table}"), Some(&ps[0].token))
        .await;
    let seat = mine["table"]["you"].as_u64().expect("you") as usize;
    let visible: Vec<usize> = mine["table"]["hand"]["players"]
        .as_array()
        .expect("players")
        .iter()
        .filter(|p| !p["hole_cards"].is_null())
        .map(|p| p["seat"].as_u64().expect("seat") as usize)
        .collect();
    assert_eq!(visible, vec![seat]);

    let refs: Vec<&Player> = ps.iter().collect();
    let mut rng = Rng::new(7);
    for _ in 0..30 {
        let v = view(&app, &table).await;
        if seated(&v).iter().filter(|(_, s)| *s > 0).count() < 2 {
            // Busted players were cashed out; sit them back down.
            for p in &ps {
                let (s, _) = app.post("/v1/tables/seat", &p.token, SEAT()).await;
                assert!(
                    s == StatusCode::OK
                        || s == StatusCode::CONFLICT
                        || s == StatusCode::UNPROCESSABLE_ENTITY
                );
            }
        }
        // Respect the pause between hands.
        app.tick(0);
        let live = view(&app, &table).await["table"]["hand_live"]
            .as_bool()
            .expect("live");
        if !live {
            let before = view(&app, &table).await["table"]["hand_number"]
                .as_u64()
                .expect("n");
            app.tick(300);
            assert_eq!(
                view(&app, &table).await["table"]["hand_number"].as_u64(),
                Some(before),
                "delay not over"
            );
            app.tick(1000);
        }
        finish_hand(&app, &table, &refs, &mut rng).await;

        // Σ balances + Σ stacks + the house's rake == what the players started with.
        let v = view(&app, &table).await;
        let on_table: u64 = seated(&v).iter().map(|(_, s)| s).sum();
        let mut wallet = 0;
        for p in &ps {
            wallet += app.balance(p, "play").await;
        }
        let rake = app.revenue("play", "rake").await;
        assert_eq!(u128::from(wallet + on_table) + rake, 30_000);
    }
    app.assert_books();
}

#[tokio::test]
async fn leaving_between_hands_pays_out_at_once() {
    let app = App::play("");
    app.tick(0);
    let a = app.signup("a").await;
    let (_, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    assert_eq!(app.balance(&a, "play").await, 9900);
    // Quick seat never opens a second table for someone who already has a seat with room.
    let (s, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    assert_error(s, &v, StatusCode::CONFLICT, "already_seated");
    assert_eq!(app.balance(&a, "play").await, 9900);
    let (s, left) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &a.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{left}");
    assert!(left["table"]["you"].is_null());
    assert_eq!(app.balance(&a, "play").await, 10_000);
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &a.token)
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "not_seated");
    app.assert_books();
}

#[tokio::test]
async fn leaving_after_hand_does_not_forfeit_the_current_turn() {
    let app = App::play("");
    app.tick(0);
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let (_, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    app.post("/v1/tables/seat", &b.token, SEAT()).await;
    app.tick(0);
    let live = view(&app, &table).await;
    let actor = live["table"]["hand"]["actor"].as_u64().expect("actor");
    let player_id = &live["table"]["seats"][actor as usize]["player"];
    let player = if *player_id == a.id.to_string() {
        &a
    } else {
        &b
    };
    let (s, queued) = app
        .post_empty(
            &format!("/v1/tables/{table}/leave-after-hand"),
            &player.token,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{queued}");
    assert_eq!(queued["table"]["seats"][actor as usize]["leaving"], true);
    assert_eq!(queued["table"]["hand"]["actor"], actor);
    assert_eq!(app.balance(player, "play").await, 9900);
    finish_hand(&app, &table, &[&a, &b], &mut Rng::new(3)).await;
    let finished = view(&app, &table).await;
    assert!(
        !seated(&finished)
            .iter()
            .any(|(id, _)| id == &player.id.to_string())
    );
    app.assert_books();
}

#[tokio::test]
async fn leaving_mid_hand_folds_and_pays_out_when_the_hand_ends() {
    let app = App::play("");
    app.tick(0);
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let (_, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    app.post("/v1/tables/seat", &b.token, SEAT()).await;
    app.tick(0);
    assert_eq!(view(&app, &table).await["table"]["hand_live"], true);

    let (s, left) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &b.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{left}");
    let finished_at_once = !view(&app, &table).await["table"]["hand_live"]
        .as_bool()
        .expect("live");
    if !finished_at_once {
        let v = view(&app, &table).await;
        let me = v["table"]["seats"]
            .as_array()
            .expect("seats")
            .iter()
            .find(|s| s["player"] == b.id.to_string())
            .expect("still seated until the hand ends");
        assert_eq!(me["leaving"], true);
        // Rebuying while leaving is refused.
        let (s, v) = app
            .post(
                &format!("/v1/tables/{table}/rebuy"),
                &b.token,
                json!({"chips": 10}),
            )
            .await;
        assert_error(s, &v, StatusCode::CONFLICT, "player_leaving");
        finish_hand(&app, &table, &[&a, &b], &mut Rng::new(3)).await;
    }
    let v = view(&app, &table).await;
    assert!(
        !seated(&v).iter().any(|(p, _)| *p == b.id.to_string()),
        "the leaver is gone"
    );
    let a_stack = seated(&v)
        .iter()
        .find(|(p, _)| *p == a.id.to_string())
        .map_or(0, |(_, s)| *s);
    let (bal_a, bal_b) = (app.balance(&a, "play").await, app.balance(&b, "play").await);
    assert_eq!(
        bal_b - 9900 + a_stack,
        200,
        "the 200 chips on the table went home or stayed"
    );
    assert_eq!(bal_a + bal_b + a_stack, 20_000);
    app.assert_books();
}

#[tokio::test]
async fn inactive_players_time_out_and_are_removed() {
    let app = App::play("");
    app.tick(0);
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let (_, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    app.post("/v1/tables/seat", &b.token, SEAT()).await;
    let mut removed = false;
    for _ in 0..60 {
        app.tick(11_000); // longer than the 10 s turn clock
        let v = view(&app, &table).await;
        if seated(&v).len() < 2 {
            removed = true;
            break;
        }
    }
    assert!(
        removed,
        "a player who never acts is removed after max_missed_turns"
    );
    let v = view(&app, &table).await;
    let on_table: u64 = seated(&v).iter().map(|(_, s)| s).sum();
    let wallet = app.balance(&a, "play").await + app.balance(&b, "play").await;
    assert_eq!(wallet + on_table, 20_000);
    app.assert_books();
}

#[tokio::test]
async fn lobby_replenishes_and_retires_idle_tables() {
    let extra = r#"
[[lobby.cash]]
name = "HU"
asset = "play"
seats = 2
small_blind = 1
big_blind = 2
min_buy_in = 40
max_buy_in = 200
min_open = 1
"#;
    let app = App::play(extra);
    app.tick(0);
    let hu = |v: &Value| {
        v.as_array()
            .expect("list")
            .iter()
            .filter(|t| t["lobby"] == "HU")
            .count()
    };
    assert_eq!(hu(&app.get("/v1/tables", None).await.1), 1);

    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let seat = json!({"preset": "HU", "buy_in": 100});
    let (_, v) = app.post("/v1/tables/seat", &a.token, seat.clone()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    app.post("/v1/tables/seat", &b.token, seat).await;
    let report = app.tick(0);
    assert_eq!(report.opened, 1, "a full table is replaced");
    assert_eq!(hu(&app.get("/v1/tables", None).await.1), 2);

    // The game list counts both HU tables as one game.
    let (s, games) = app.get("/v1/games?asset=play", None).await;
    assert_eq!(s, StatusCode::OK, "{games}");
    let game = games
        .as_array()
        .expect("list")
        .iter()
        .find(|g| g["preset"] == "HU")
        .expect("HU game");
    assert_eq!(
        game["watch_table"], table,
        "watch the full table, not its replacement"
    );
    assert_eq!(
        (&game["tables"], &game["players"], &game["free_seats"]),
        (&json!(2), &json!(2), &json!(2))
    );
    assert_eq!(
        (&game["seats"], &game["small_blind"], &game["big_blind"]),
        (&json!(2), &json!(1), &json!(2))
    );
    assert!(
        games
            .as_array()
            .expect("list")
            .iter()
            .all(|g| g["asset"] == "play"),
        "filtered by asset"
    );

    // Both leave; the surplus empty table is retired after the idle period.
    finish_hand(&app, &table, &[&a, &b], &mut Rng::new(5)).await;
    for p in [&a, &b] {
        let (s, _) = app
            .post_empty(&format!("/v1/tables/{table}/leave"), &p.token)
            .await;
        assert!(s == StatusCode::OK || s == StatusCode::CONFLICT);
    }
    app.tick(0);
    assert_eq!(
        hu(&app.get("/v1/tables", None).await.1),
        2,
        "not before the idle period"
    );
    app.tick(61_000);
    app.tick(0);
    assert_eq!(hu(&app.get("/v1/tables", None).await.1), 1);
    app.assert_books();

    // User-created empty tables are retired too; their owner may also delete them.
    let (s, t) = app
        .post(
            "/v1/tables",
            &a.token,
            json!({"name":"mine","asset":"play","seats":2,"small_blind":1,"big_blind":2,"min_buy_in":20,"max_buy_in":100}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().expect("id");
    assert_eq!(
        app.get(&format!("/v1/tables/{id}"), None).await.0,
        StatusCode::OK
    );
    app.tick(61_000);
    assert_eq!(
        app.get(&format!("/v1/tables/{id}"), None).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn limits_and_validation() {
    let app = App::play("");
    app.tick(0);
    let a = app.signup("a").await;
    let body = |name: &str| json!({"name":name,"asset":"play","seats":6,"small_blind":1,"big_blind":2,"min_buy_in":20,"max_buy_in":1_000_000});
    // Per-account quota (3 in the test config).
    let mut ids = Vec::new();
    for i in 0..3 {
        let (s, t) = app
            .post("/v1/tables", &a.token, body(&format!("t{i}")))
            .await;
        assert_eq!(s, StatusCode::CREATED, "{t}");
        ids.push(t["id"].as_str().expect("id").to_owned());
    }
    let (s, v) = app.post("/v1/tables", &a.token, body("t4")).await;
    assert_error(s, &v, StatusCode::SERVICE_UNAVAILABLE, "capacity");
    // Invalid parameters are 422.
    for (i, bad) in [
        json!({"name":"x","asset":"nope","seats":6,"small_blind":1,"big_blind":2,"min_buy_in":20,"max_buy_in":100}),
        json!({"name":"x","asset":"play","seats":1,"small_blind":1,"big_blind":2,"min_buy_in":20,"max_buy_in":100}),
        json!({"name":"x","asset":"play","seats":6,"small_blind":2,"big_blind":2,"min_buy_in":20,"max_buy_in":100}),
        json!({"name":"x","asset":"play","seats":6,"small_blind":1,"big_blind":2,"min_buy_in":1,"max_buy_in":100}),
        json!({"name":"","asset":"play","seats":6,"small_blind":1,"big_blind":2,"min_buy_in":20,"max_buy_in":100}),
    ]
    .into_iter()
    .enumerate()
    {
        let b = app.signup(&format!("tmp{i}")).await;
        let (s, v) = app.post("/v1/tables", &b.token, bad).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    }

    let path = format!("/v1/tables/{}", ids[0]);
    let b = app.signup("b").await;
    let join = |buy_in: u64, seat: Value| json!({"buy_in": buy_in, "seat": seat});
    let (s, v) = app
        .post(&format!("{path}/join"), &b.token, join(10, Value::Null))
        .await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "buy_in_out_of_range",
    );
    let (s, v) = app
        .post(&format!("{path}/join"), &b.token, join(50_000, Value::Null))
        .await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "insufficient_funds",
    );
    let (s, v) = app
        .post(&format!("{path}/join"), &b.token, join(50, json!(99)))
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "seat_unavailable");
    let (s, v) = app
        .post(&format!("{path}/join"), &b.token, join(50, json!(2)))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["table"]["you"], 2);
    let (s, v) = app
        .post(&format!("{path}/join"), &b.token, join(50, Value::Null))
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "already_seated");
    let (s, v) = app
        .post(&format!("{path}/rebuy"), &b.token, json!({"chips": 25}))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["table"]["seats"][2]["stack"], 75);
    assert_eq!(app.balance(&b, "play").await, 9925);
    let (s, v) = app
        .post(&format!("{path}/rebuy"), &b.token, json!({"chips": 0}))
        .await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "rebuy_out_of_range",
    );
    // Not seated: rebuy and actions are conflicts, not errors on our side.
    let c = app.signup("c").await;
    let (s, v) = app
        .post(&format!("{path}/rebuy"), &c.token, json!({"chips": 25}))
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "not_seated");
    let (s, v) = app
        .post(
            &format!("{path}/actions"),
            &c.token,
            json!({"revision": 1, "action": {"type": "fold"}}),
        )
        .await;
    assert!(s == StatusCode::CONFLICT, "{s} {v}");

    // Quick seat: bad requests.
    for body in [
        json!({"buy_in": 100}),
        json!({"preset": "PLAY 1/2", "asset": "play", "buy_in": 100}),
        json!({"preset": "PLAY 1/2", "big_blind": 2, "buy_in": 100}),
        json!({"asset": "nope", "buy_in": 100}),
    ] {
        let (s, v) = app.post("/v1/tables/seat", &c.token, body).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    }
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &c.token,
            json!({"preset": "nope", "buy_in": 100}),
        )
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &c.token,
            json!({"preset": "PLAY 1/2", "buy_in": 5}),
        )
        .await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "buy_in_out_of_range",
    );
    // By asset and big blind, including a user table that matches.
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &c.token,
            json!({"asset": "play", "big_blind": 2, "buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    app.assert_books();
}

#[tokio::test]
async fn random_matching_spreads_over_matching_tables() {
    let app = App::play("");
    app.tick(0);
    // Two more empty tables of the same blinds: matching must pick among all three.
    let a = app.signup("a").await;
    for i in 0..2 {
        let (s, _) = app
            .post(
                "/v1/tables",
                &a.token,
                json!({"name": format!("t{i}"), "asset":"play","seats":6,"small_blind":1,"big_blind":2,"min_buy_in":40,"max_buy_in":200}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let mut hit = std::collections::BTreeSet::new();
    // 18 players exactly fill the three tables, so each table must be hit.
    for i in 0..18 {
        let p = app.signup(&format!("p{i}")).await;
        let (s, v) = app
            .post(
                "/v1/tables/seat",
                &p.token,
                json!({"asset": "play", "big_blind": 2, "buy_in": 50}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        hit.insert(v["id"].as_str().expect("id").to_owned());
    }
    assert_eq!(hit.len(), 3, "uniform random matching reaches every table");
    app.assert_books();
}

#[tokio::test]
async fn random_matching_seats_two_waiting_players_together() {
    let app = App::play("");
    app.tick(0);
    let a = app.signup("a").await;
    for i in 0..3 {
        let (s, _) = app
            .post(
                "/v1/tables",
                &a.token,
                json!({"name": format!("t{i}"), "asset":"play","seats":2,"small_blind":1,"big_blind":2,"min_buy_in":40,"max_buy_in":200}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let mut tables = Vec::new();
    for i in 0..6 {
        let p = app.signup(&format!("p{i}")).await;
        let (s, v) = app
            .post(
                "/v1/tables/seat",
                &p.token,
                json!({"game": "play-1-2-2max-40-200", "buy_in": 50}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        tables.push(v["id"].as_str().expect("id").to_owned());
    }
    for pair in tables.chunks(2) {
        assert_eq!(
            pair[0], pair[1],
            "nobody waits alone next to an empty table"
        );
    }
    app.assert_books();
}

#[tokio::test]
async fn games_survive_a_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nlh.sqlite");
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.database.path = path.to_string_lossy().into_owned();
    let clock = nlh::Clock::manual(START);

    let open = |cfg: &nlh::config::Config| {
        let store = nlh::store::Store::open(&cfg.database).expect("store");
        App::with_store(cfg.clone(), &secrets(false), store, clock.clone())
    };
    let first = open(&cfg);
    first.tick(0);
    let (a, b) = (first.signup("a").await, first.signup("b").await);
    let (_, v) = first.post("/v1/tables/seat", &a.token, SEAT()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    first.post("/v1/tables/seat", &b.token, SEAT()).await;
    first.tick(0);
    let before = view(&first, &table).await;
    assert_eq!(before["table"]["hand_live"], true);
    drop(first);

    let second = open(&cfg);
    let (_, mine) = second
        .get(&format!("/v1/tables/{table}"), Some(&a.token))
        .await;
    assert_eq!(mine["revision"], before["revision"]);
    assert_eq!(mine["table"]["hand_number"], 1);
    assert_eq!(mine["table"]["hand_live"], true);
    assert_eq!(second.balance(&a, "play").await, 9900);
    finish_hand(&second, &table, &[&a, &b], &mut Rng::new(11)).await;
    second.assert_books();
    // The old token still works after the restart; tokens are persisted hashed.
    assert_eq!(second.get("/v1/me", Some(&a.token)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_failed_commit_keeps_the_old_state() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nlh.sqlite");
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.database.path = path.to_string_lossy().into_owned();
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START));
    app.tick(0);
    let a = app.signup("a").await;
    let (_, lobby) = app.get("/v1/tables", None).await;
    let table = lobby[0]["id"].as_str().expect("id").to_owned();
    let before = view(&app, &table).await;

    // Make every snapshot write fail from outside the process' connection.
    let side = rusqlite::Connection::open(&path).expect("side connection");
    side.execute_batch(
        "CREATE TRIGGER sabotage BEFORE UPDATE ON game_snapshots
         BEGIN SELECT RAISE(ABORT, 'disk on fire'); END;",
    )
    .expect("trigger");
    let (s, v) = app
        .post(
            &format!("/v1/tables/{table}/join"),
            &a.token,
            json!({"buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR, "{v}");
    assert_eq!(v["error"], "internal");
    assert!(
        !v["message"].as_str().expect("message").contains("fire"),
        "details stay in the log"
    );
    assert_eq!(
        app.balance(&a, "play").await,
        10_000,
        "the buy-in was rolled back"
    );
    assert_eq!(
        view(&app, &table).await,
        before,
        "memory did not run ahead of the database"
    );

    side.execute_batch("DROP TRIGGER sabotage").expect("drop");
    let (s, v) = app
        .post(
            &format!("/v1/tables/{table}/join"),
            &a.token,
            json!({"buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(app.balance(&a, "play").await, 9900);
    app.assert_books();
}

/// Seats `players` at the lobby table and returns its id.
async fn seat_all(app: &App, players: &[&Player]) -> String {
    app.tick(0);
    let mut table = String::new();
    for p in players {
        let (s, v) = app.post("/v1/tables/seat", &p.token, SEAT()).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        table = v["id"].as_str().expect("id").to_owned();
    }
    table
}

#[tokio::test]
async fn an_idle_table_stops_showing_the_last_hand() {
    // Regression: a finished hand used to stay in the table view for good, so
    // players opening a table nobody played at saw a face-up river board and
    // the winner of a hand from long ago.
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = seat_all(&app, &[&a, &b]).await;
    let done = play_hand(&app, &table, &[&a, &b], Style::AllIn).await;
    let hand = &done["table"]["hand"];
    assert_eq!(hand["finished"], true);
    assert_eq!(
        hand["board"].as_array().expect("board").len(),
        5,
        "an all-in runs out the board"
    );
    // The finished hand carries, for everybody, what was shown and who won
    // each pot with which hand.
    assert_eq!(hand["showdown"], true);
    for player in hand["players"]
        .as_array()
        .expect("players")
        .iter()
        .filter(|p| p["occupied"] == true)
    {
        assert!(player["hole_cards"].is_array(), "{player}");
        assert!(player["hand"].is_string(), "{player}");
        assert_eq!(player["best"].as_array().expect("best five").len(), 5);
    }
    let pots = hand["pots"].as_array().expect("pots");
    assert!(!pots.is_empty());
    for pot in pots {
        let winners = pot["winners"].as_array().expect("winners");
        assert!(!winners.is_empty());
        let paid: u64 = winners.iter().map(|w| w["amount"].as_u64().unwrap()).sum();
        assert_eq!(paid, pot["amount"].as_u64().unwrap());
        for w in winners {
            let seat = w["seat"].as_u64().unwrap() as usize;
            assert_eq!(w["hand"], hand["players"][seat]["hand"]);
            assert_eq!(w["best"], hand["players"][seat]["best"]);
        }
    }
    let last_hand = done["last_hand"].clone();
    assert!(
        last_hand.is_string(),
        "the finished hand is in the history: {done}"
    );

    // Everybody leaves (the loser of the all-in already went bust); the
    // result stays up for the length of the hand delay.
    for p in [&a, &b] {
        let (s, v) = app
            .post_empty(&format!("/v1/tables/{table}/leave"), &p.token)
            .await;
        assert!(s == StatusCode::OK || v["error"] == "not_seated", "{v}");
    }
    assert!(
        view(&app, &table).await["table"]["seats"]
            .as_array()
            .unwrap()
            .iter()
            .all(Value::is_null)
    );
    let shown = view(&app, &table).await;
    assert!(
        shown["table"]["hand"].is_object(),
        "still within the display window"
    );
    app.tick(999);
    let still = view(&app, &table).await;
    assert!(still["table"]["hand"].is_object());
    assert_eq!(still["revision"], shown["revision"], "nothing changed yet");

    // Once the window is over the driver clears it and bumps the revision, so
    // pollers and WebSocket clients see the change.
    let report = app.tick(1);
    assert!(report.changed >= 1, "{report:?}");
    let cleared = view(&app, &table).await;
    assert!(cleared["table"]["hand"].is_null(), "{cleared}");
    assert!(cleared["revision"].as_u64() > shown["revision"].as_u64());
    assert_eq!(cleared["table"]["hand_live"], false);
    assert_eq!(
        cleared["last_hand"], last_hand,
        "the hand stays in the history"
    );
    assert!(cleared["turn_deadline"].is_null());
    // And it is a one-off: an idle table costs no writes.
    assert_eq!(app.tick(10_000), nlh::games::TickReport::default());
    app.assert_books();
}

#[tokio::test]
async fn a_lone_player_does_not_keep_an_old_result_on_the_table() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = seat_all(&app, &[&a, &b]).await;
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    let (s, _) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &b.token)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(view(&app, &table).await["table"]["hand"].is_object());
    app.tick(1_000);
    let v = view(&app, &table).await;
    assert!(v["table"]["hand"].is_null());
    assert_eq!(v["table"]["hand_live"], false);
    assert_eq!(
        v["table"]["seats"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| !s.is_null())
            .count(),
        1
    );
}

#[tokio::test]
async fn the_next_hand_replaces_the_result_without_a_gap() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = seat_all(&app, &[&a, &b]).await;
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    assert_eq!(view(&app, &table).await["table"]["hand"]["finished"], true);
    app.tick(1_000);
    let v = view(&app, &table).await;
    assert_eq!(v["table"]["hand_live"], true);
    assert_eq!(v["table"]["hand_number"], 2);
    assert_eq!(v["table"]["hand"]["finished"], false);
}

#[tokio::test]
async fn a_restart_shows_no_hand_at_tables_nobody_played_since() {
    let cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(
        cfg.clone(),
        &secrets(false),
        store.clone(),
        nlh::Clock::manual(START),
    );
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = seat_all(&app, &[&a, &b]).await;
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    let live = view(&app, &table).await;
    assert!(live["table"]["hand"].is_object());

    let restarted = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START + 1));
    let v = view(&restarted, &table).await;
    assert!(v["table"]["hand"].is_null(), "{v}");
    assert_eq!(v["table"]["hand_number"], live["table"]["hand_number"]);
    assert_eq!(v["last_hand"], live["last_hand"]);
    assert_eq!(
        v["revision"], live["revision"],
        "loading changes nothing in the database"
    );
    // The seated players are still seated and play on.
    restarted.tick(1_000);
    assert_eq!(view(&restarted, &table).await["table"]["hand_live"], true);
}
