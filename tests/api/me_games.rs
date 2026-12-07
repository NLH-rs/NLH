//! `GET /v1/me` lists the cash seats and live tournaments of the account.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

const SEAT: fn() -> Value = || json!({"preset": "PLAY 1/2", "buy_in": 100});

async fn games(app: &App, p: &Player) -> Value {
    let (s, me) = app.get("/v1/me", Some(&p.token)).await;
    assert_eq!(s, StatusCode::OK, "{me}");
    me["games"].clone()
}

fn mtt(name: &str) -> Value {
    json!({
        "name": name, "asset": "play", "entry_fee": 50, "min_entrants": 2,
        "max_entrants": 4, "starting_stack": 1500, "level_secs": 5,
        "blinds": [[10,20],[20,40],[40,80],[80,160],[160,320],[320,640],[640,1280]],
        "payouts_bps": [5000, 3000, 2000],
    })
}

#[tokio::test]
async fn me_games_is_empty_for_a_new_account() {
    let app = App::play("");
    let p = app.signup("p").await;
    assert_eq!(
        games(&app, &p).await,
        json!({"tables": [], "tournaments": []})
    );
}

#[tokio::test]
async fn me_games_follows_cash_seats_in_creation_order() {
    let app = App::play("");
    app.tick(0);
    let (a, b) = (app.signup("a").await, app.signup("b").await);

    let (s, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let quick = v["id"].as_str().expect("id").to_owned();
    let g = games(&app, &a).await;
    assert_eq!(g["tables"].as_array().expect("tables").len(), 1);
    assert_eq!(g["tables"][0]["id"], quick.as_str());
    assert_eq!(g["tables"][0]["name"], v["name"]);
    assert_eq!(g["tables"][0]["asset"], "play");
    assert_eq!(g["tables"][0]["leaving"], false);
    assert!(g["tables"][0]["seat"].is_u64());
    assert_eq!(games(&app, &b).await["tables"], json!([]));

    // A table created later is listed after the older one.
    app.clock.advance(10);
    let (s, t) = app
        .post(
            "/v1/tables",
            &a.token,
            json!({"name": "mine", "asset": "play", "seats": 6, "small_blind": 5,
                   "big_blind": 10, "min_buy_in": 100, "max_buy_in": 1000}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let own = t["id"].as_str().expect("id").to_owned();
    let (s, v) = app
        .post(
            &format!("/v1/tables/{own}/join"),
            &a.token,
            json!({"buy_in": 200}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let g = games(&app, &a).await;
    let ids: Vec<&str> = g["tables"]
        .as_array()
        .expect("tables")
        .iter()
        .map(|t| t["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, [quick.as_str(), own.as_str()]);
    assert_eq!(g["tables"][1]["name"], "mine");

    for table in [&own, &quick] {
        let (s, v) = app
            .post_empty(&format!("/v1/tables/{table}/leave"), &a.token)
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    assert_eq!(games(&app, &a).await["tables"], json!([]));
}

#[tokio::test]
async fn me_games_shows_a_seat_marked_leaving() {
    let app = App::play("");
    app.tick(0);
    let (a, b, c) = (
        app.signup("a").await,
        app.signup("b").await,
        app.signup("c").await,
    );
    let (_, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    let table = v["id"].as_str().expect("id").to_owned();
    for p in [&b, &c] {
        let (s, v) = app
            .post(
                &format!("/v1/tables/{table}/join"),
                &p.token,
                json!({"buy_in": 100}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    app.tick(0);
    let (_, view) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(view["table"]["hand_live"], true);

    // The leaver is still in the hand, so the seat stays, flagged.
    let mut flagged = false;
    for p in [&a, &b, &c] {
        app.post_empty(&format!("/v1/tables/{table}/leave"), &p.token)
            .await;
        let g = games(&app, p).await;
        if let Some(t) = g["tables"].get(0) {
            assert_eq!(t["leaving"], true, "{g}");
            flagged = true;
        }
    }
    assert!(flagged, "someone's seat was kept until the hand ended");
}

#[tokio::test]
async fn me_games_follows_tournament_registration_start_and_finish() {
    let app = App::play("");
    let (owner, b) = (app.signup("o").await, app.signup("b").await);
    let (s, t) = app
        .post("/v1/tournaments", &owner.token, mtt("Turbo"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().expect("id").to_owned();
    let path = |action: &str| format!("/v1/tournaments/{id}/{action}");

    assert_eq!(games(&app, &b).await["tournaments"], json!([]));
    app.post_empty(&path("register"), &b.token).await;
    assert_eq!(
        games(&app, &b).await["tournaments"],
        json!([{"id": id, "name": "Turbo", "asset": "play",
                "phase": "registering", "table": null}])
    );

    // Unregistering removes it; registering again brings it back.
    let (s, v) = app.post_empty(&path("unregister"), &b.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(games(&app, &b).await["tournaments"], json!([]));
    app.post_empty(&path("register"), &b.token).await;
    app.post_empty(&path("register"), &owner.token).await;

    let (s, v) = app.post_empty(&path("start"), &owner.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    for p in [&owner, &b] {
        let g = games(&app, p).await;
        let t = &g["tournaments"][0];
        assert_eq!(g["tournaments"].as_array().expect("list").len(), 1);
        assert_eq!(t["id"], id.as_str());
        assert_eq!(t["phase"], "running");
        assert!(t["table"].is_u64(), "{t}");
    }

    let done = super::tournaments::play_tournament(
        &app,
        &id,
        &[owner.clone(), b.clone()],
        &mut Rng::new(5),
    )
    .await;
    assert_eq!(done["tournament"]["phase"], "finished");
    for p in [&owner, &b] {
        assert_eq!(games(&app, p).await["tournaments"], json!([]));
    }
}

#[tokio::test]
async fn me_games_drops_cancelled_tournaments() {
    let app = App::play("");
    let (owner, b) = (app.signup("o").await, app.signup("b").await);
    let (_, t) = app.post("/v1/tournaments", &owner.token, mtt("Gone")).await;
    let id = t["id"].as_str().expect("id").to_owned();
    app.post_empty(&format!("/v1/tournaments/{id}/register"), &b.token)
        .await;
    assert_eq!(
        games(&app, &b).await["tournaments"]
            .as_array()
            .expect("list")
            .len(),
        1
    );
    app.post_empty(&format!("/v1/tournaments/{id}/cancel"), &owner.token)
        .await;
    assert_eq!(games(&app, &b).await["tournaments"], json!([]));
}
