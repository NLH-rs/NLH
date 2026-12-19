//! Cash game ids: listing, lookup and quick seat by game.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

fn user_table(name: &str, seats: u64) -> Value {
    json!({"name": name, "asset": "play", "seats": seats, "small_blind": 1, "big_blind": 2,
           "min_buy_in": 40, "max_buy_in": 200})
}

#[tokio::test]
async fn cached_catalog_follows_empty_opens_joins_leaves_and_closures() {
    let app = App::play("");
    let p = app.signup("player").await;
    let path = "/v1/games/play-1-2-2max-40-200";
    assert_eq!(app.get(path, None).await.0, StatusCode::NOT_FOUND);
    let mut tables = Vec::new();
    for name in ["One", "Two"] {
        let (s, table) = app.post("/v1/tables", &p.token, user_table(name, 2)).await;
        assert_eq!(s, StatusCode::CREATED);
        tables.push(table["id"].as_str().unwrap().to_owned());
        let (_, game) = app.get(path, None).await;
        assert_eq!(game["tables"], tables.len());
        assert_eq!(game["players"], 0);
        assert_eq!(game["free_seats"], 2 * tables.len());
    }
    tables.sort();
    let table = format!("/v1/tables/{}", tables[0]);
    let (s, _) = app
        .post(&format!("{table}/join"), &p.token, json!({"buy_in":100}))
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, game) = app.get(path, None).await;
    assert_eq!(game["watch_table"], tables[0]);
    assert_eq!(game["free_seats"], 3);
    let (_, list) = app.get("/v1/games", None).await;
    assert!(list.as_array().unwrap().contains(&game));
    assert_eq!(
        app.post_empty(&format!("{table}/leave"), &p.token).await.0,
        StatusCode::OK
    );
    let (_, game) = app.get(path, None).await;
    assert_eq!(game["watch_table"], tables[1]);
    assert_eq!(game["free_seats"], 4);
    app.tick(61_000);
    assert_eq!(app.get(path, None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn spectator_cash_discovery_pages_concrete_tables_in_the_requested_game() {
    let app = App::play("");
    let owner = app.signup("owner").await;
    let guest = app.signup("guest").await;
    let mut active = None;
    let mut idle = None;
    for name in ["Friday Alpha", "Friday Beta"] {
        let (status, table) = app
            .post("/v1/tables", &owner.token, user_table(name, 2))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{table}");
        if active.is_none() {
            let id = table["id"].as_str().unwrap();
            let (status, view) = app
                .post(
                    &format!("/v1/tables/{id}/join"),
                    &guest.token,
                    json!({"buy_in": 100}),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{view}");
            active = Some(table["id"].clone());
        } else {
            idle = Some(table["id"].as_str().unwrap().to_owned());
        }
    }
    let path = "/v1/tables/discover?money=play&q=FRIDAY+1%2F2";
    let (status, live) = app.get(path, None).await;
    assert_eq!(status, StatusCode::OK, "{live}");
    assert_eq!(live["items"].as_array().unwrap().len(), 1);
    assert_eq!(live["items"][0]["id"], active.unwrap());
    assert!(live["next"].is_null());
    let idle = idle.unwrap();
    for exact in ["Friday+Beta", &idle] {
        let (_, result) = app
            .get(&format!("/v1/tables/discover?q={exact}"), None)
            .await;
        assert_eq!(result["items"].as_array().unwrap().len(), 1);
        assert_eq!(result["items"][0]["id"], idle);
    }
    let scoped = format!("{path}&scope=play-1-2-2max-40-200&limit=1");
    let (_, first) = app.get(&scoped, None).await;
    let after = first["next"].as_str().unwrap();
    assert_eq!(first["items"][0]["id"], after);
    let (_, second) = app.get(&format!("{scoped}&after={after}"), None).await;
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_ne!(second["items"][0]["id"], first["items"][0]["id"]);
    assert!(second["next"].is_null());
    let (_, wrong_money) = app.get("/v1/tables/discover?money=real", None).await;
    assert_eq!(wrong_money, json!({"items": [], "next": null}));
    let (status, invalid) = app.get("/v1/tables/discover?after=invalid", None).await;
    assert_error(
        status,
        &invalid,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_request",
    );
}

#[tokio::test]
async fn every_game_has_a_url_safe_id_and_can_be_fetched() {
    let app = App::play(
        r#"
[[lobby.cash]]
name = "PLAY 5/10"
asset = "play"
seats = 9
small_blind = 5
big_blind = 10
min_buy_in = 400
max_buy_in = 2000
"#,
    );
    app.tick(0);
    let owner = app.signup("owner").await;
    let (s, t) = app
        .post("/v1/tables", &owner.token, user_table("mine", 6))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");

    let (s, games) = app.get("/v1/games", None).await;
    assert_eq!(s, StatusCode::OK, "{games}");
    let mut ids: Vec<(String, Value)> = games
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["id"].as_str().expect("id").to_owned(),
                g["preset"].clone(),
            )
        })
        .collect();
    ids.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ids,
        [
            ("play-1-2".to_owned(), json!("PLAY 1/2")),
            ("play-1-2-6max-40-200".to_owned(), Value::Null),
            ("play-5-10".to_owned(), json!("PLAY 5/10")),
        ]
    );
    for (id, _) in &ids {
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
        let (s, one) = app.get(&format!("/v1/games/{id}"), None).await;
        assert_eq!(s, StatusCode::OK, "{one}");
        assert_eq!(&one["id"], id);
        assert!(
            games.as_array().unwrap().contains(&one),
            "same JSON as the list"
        );
    }
    let (_, big) = app.get("/v1/games/play-5-10", None).await;
    assert_eq!(
        (big["seats"].clone(), big["big_blind"].clone()),
        (json!(9), json!(10))
    );
    assert_eq!(big["tables"], 1);

    // The ids of a game do not change as tables come and go.
    let (_, before) = app.get("/v1/games/play-1-2-6max-40-200", None).await;
    assert_eq!(before["tables"], 1);

    for unknown in ["nope", "PLAY-1-2", "play-1-2-6max-40-201", ""] {
        let (s, v) = app.get(&format!("/v1/games/{unknown}"), None).await;
        let want = if unknown.is_empty() {
            (StatusCode::NOT_FOUND, "not_found")
        } else {
            (StatusCode::NOT_FOUND, "game_not_found")
        };
        assert_error(s, &v, want.0, want.1);
    }
}

#[tokio::test]
async fn quick_seat_takes_a_game_id() {
    let app = App::play("");
    app.tick(0);
    let (owner, a, b, c) = (
        app.signup("owner").await,
        app.signup("a").await,
        app.signup("b").await,
        app.signup("c").await,
    );
    // By preset id.
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &a.token,
            json!({"game": "play-1-2", "buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["lobby"], "PLAY 1/2");
    // The table view and the account's seats name the game, one seat per game.
    assert_eq!(v["game"], "play-1-2");
    let (_, me) = app.get("/v1/me", Some(&a.token)).await;
    assert_eq!(me["games"]["tables"][0]["id"], v["id"]);
    assert_eq!(me["games"]["tables"][0]["game"], "play-1-2");

    // By the id of a user-created game, which has no preset to open tables from.
    let (s, t) = app
        .post("/v1/tables", &owner.token, user_table("duel", 2))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let game = "play-1-2-2max-40-200";
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &b.token,
            json!({"game": game, "buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["id"], t["id"]);
    assert!(v["lobby"].is_null());
    assert_eq!(v["game"], game);
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &owner.token,
            json!({"game": game, "buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &c.token,
            json!({"game": game, "buy_in": 100}),
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "table_full");
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &c.token,
            json!({"game": game, "buy_in": 5}),
        )
        .await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "buy_in_out_of_range",
    );

    // Mistakes.
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &c.token,
            json!({"game": "nope", "buy_in": 100}),
        )
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "game_not_found");
    for body in [
        json!({"game": "play-1-2", "preset": "PLAY 1/2", "buy_in": 100}),
        json!({"game": "play-1-2", "asset": "play", "buy_in": 100}),
        json!({"game": "play-1-2", "big_blind": 2, "buy_in": 100}),
        json!({"buy_in": 100}),
    ] {
        let (s, v) = app.post("/v1/tables/seat", &c.token, body).await;
        assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");
    }
    // The old ways still work.
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &c.token,
            json!({"preset": "PLAY 1/2", "buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    app.assert_books();
}

#[test]
fn presets_with_colliding_or_table_like_ids_are_refused_at_start_up() {
    use nlh::config::Config;
    let base = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    assert!(base.validate().is_ok());
    let with = |extra: &str| -> Result<(), String> {
        Config::from_toml_str(&play_config(extra))
            .map_err(|e| e.to_string())?
            .validate()
            .map_err(|e| e.to_string())
    };
    let preset = |name: &str| {
        format!(
            "[[lobby.cash]]\nname = \"{name}\"\nasset = \"play\"\nseats = 6\nsmall_blind = 1\n\
             big_blind = 2\nmin_buy_in = 40\nmax_buy_in = 200\nmin_open = 0\n"
        )
    };
    let err = with(&preset("play 1 2")).unwrap_err();
    assert!(
        err.contains("lobby.cash[1].name") && err.contains("play-1-2"),
        "{err}"
    );
    let err = with(&preset("Play 1/2 6max 40/200")).unwrap_err();
    assert!(err.contains("user-created game"), "{err}");
    assert!(with(&preset("PLAY 3/6")).is_ok());
}

/// Driver benchmark: the cost of a tick while `NLH_BENCH_TABLES` (default 300)
/// tables are mid-hand and nothing is due. Run with
/// `cargo test --release --test api tick_benchmark -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "benchmark; run explicitly"]
async fn tick_benchmark() {
    let tables: usize = std::env::var("NLH_BENCH_TABLES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("config");
    cfg.games.max_tables = tables + 10;
    cfg.assets[0].starting_balance = 1_000_000;
    cfg.games.max_games_per_account = tables + 10;
    cfg.fair_play.max_cash_tables = u32::try_from(tables + 10).expect("fits");
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START));
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for i in 0..tables {
        let (s, t) = app
            .post("/v1/tables", &a.token, user_table(&format!("bench {i}"), 2))
            .await;
        assert_eq!(s, StatusCode::CREATED, "{t}");
        let id = t["id"].as_str().expect("id").to_owned();
        for p in [&a, &b] {
            let (s, v) = app
                .post(
                    &format!("/v1/tables/{id}/join"),
                    &p.token,
                    json!({"buy_in": 40}),
                )
                .await;
            assert_eq!(s, StatusCode::OK, "{v}");
        }
    }
    app.tick(0); // deals every table
    let ticks = 2_000u32;
    let games = app.state.games();
    let now = app.clock.now();
    let started = std::time::Instant::now();
    for _ in 0..ticks {
        let report = games.tick(now + 1);
        assert_eq!(report.changed + report.opened + report.closed, 0);
    }
    let per_tick = started.elapsed() / ticks;
    println!("{tables} live tables, nothing due: {per_tick:?} per tick");
}
