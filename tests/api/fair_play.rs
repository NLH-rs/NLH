//! `[fair_play]`: the cash table limit, anti-ratholing and one address per table.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

const SEAT: fn(u64) -> Value = |buy_in| json!({"preset": "PLAY 1/2", "buy_in": buy_in});

fn user_table(name: &str, min: u64, max: u64) -> Value {
    json!({"name": name, "asset": "play", "seats": 6, "small_blind": 1, "big_blind": 2,
           "min_buy_in": min, "max_buy_in": max})
}

async fn open_table(app: &App, owner: &Player, name: &str) -> String {
    let (s, v) = app
        .post("/v1/tables", &owner.token, user_table(name, 40, 200))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v["id"].as_str().expect("id").to_owned()
}

async fn join(app: &App, table: &str, p: &Player, buy_in: u64) -> (StatusCode, Value) {
    app.post(
        &format!("/v1/tables/{table}/join"),
        &p.token,
        json!({"buy_in": buy_in}),
    )
    .await
}

fn range(v: &Value) -> Value {
    v["buy_in"].clone()
}

#[tokio::test]
async fn the_table_limit_counts_seats_and_applies_to_join_and_quick_seat() {
    let app = App::play("[fair_play]\nmax_cash_tables = 2\n");
    app.tick(0);
    let (owner, p) = (app.signup("owner").await, app.signup("p").await);
    let tables = [
        open_table(&app, &owner, "t0").await,
        open_table(&app, &owner, "t1").await,
        open_table(&app, &owner, "t2").await,
    ];
    for t in &tables[..2] {
        let (s, v) = join(&app, t, &p, 100).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    let (s, v) = join(&app, &tables[2], &p, 100).await;
    assert_error(s, &v, StatusCode::CONFLICT, "table_limit");
    // Quick seat is limited too, including the path that opens a preset table.
    let (s, v) = app.post("/v1/tables/seat", &p.token, SEAT(100)).await;
    assert_error(s, &v, StatusCode::CONFLICT, "table_limit");
    // A seat you already hold is reported as such, not as a limit.
    let (s, v) = join(&app, &tables[0], &p, 100).await;
    assert_error(s, &v, StatusCode::CONFLICT, "already_seated");
    assert_eq!(app.balance(&p, "play").await, 9_800);

    // Other accounts are unaffected, and leaving frees a slot.
    let q = app.signup("q").await;
    let (s, _) = join(&app, &tables[2], &q, 100).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{}/leave", tables[0]), &p.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = join(&app, &tables[2], &p, 100).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = app.post("/v1/tables/seat", &p.token, SEAT(100)).await;
    assert_error(s, &v, StatusCode::CONFLICT, "table_limit");
    app.assert_books();
}

#[tokio::test]
async fn anti_ratholing_applies_to_the_preset_and_expires() {
    let app = App::play(
        "[fair_play]\nrathole_secs = 100\n\
         [[lobby.cash]]\nname = \"PLAY 5/10\"\nasset = \"play\"\nseats = 6\n\
         small_blind = 5\nbig_blind = 10\nmin_buy_in = 200\nmax_buy_in = 1000\nmin_open = 1\n",
    );
    app.tick(0);
    let p = app.signup("p").await;
    let (s, seated) = app.post("/v1/tables/seat", &p.token, SEAT(150)).await;
    assert_eq!(s, StatusCode::OK, "{seated}");
    let table = seated["id"].as_str().expect("id").to_owned();
    assert_eq!(range(&seated), Value::Null, "seated players get no range");
    let (_, mine) = app
        .get(&format!("/v1/tables/{table}"), Some(&p.token))
        .await;
    assert_eq!(range(&mine), Value::Null);

    let (s, left) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &p.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{left}");
    assert_eq!(range(&left), json!({"min": 150, "max": 200}), "{left}");
    let (_, anon) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(range(&anon), Value::Null);
    let (_, mine) = app
        .get(&format!("/v1/tables/{table}"), Some(&p.token))
        .await;
    assert_eq!(range(&mine), json!({"min": 150, "max": 200}));

    // Less than she left with is refused, by quick seat and by join, with the range.
    let (s, v) = app.post("/v1/tables/seat", &p.token, SEAT(100)).await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "buy_in_out_of_range",
    );
    assert!(
        v["message"]
            .as_str()
            .expect("message")
            .contains("between 150 and 200"),
        "{v}"
    );
    let (s, v) = join(&app, &table, &p, 100).await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "buy_in_out_of_range",
    );
    // The table's own maximum still holds below what she left with.
    let (s, v) = join(&app, &table, &p, 201).await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "buy_in_out_of_range",
    );
    // Another game is not affected.
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &p.token,
            json!({"preset": "PLAY 5/10", "buy_in": 200}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(app.balance(&p, "play").await, 10_000 - 200);
    let other = v["id"].as_str().expect("id").to_owned();
    app.post_empty(&format!("/v1/tables/{other}/leave"), &p.token)
        .await;

    // Enough chips are fine.
    let (s, v) = app.post("/v1/tables/seat", &p.token, SEAT(150)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = app
        .post_empty(
            &format!("/v1/tables/{}/leave", v["id"].as_str().expect("id")),
            &p.token,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // After the window the normal range is back (the driver forgets the entry).
    app.tick(100_000);
    let (_, mine) = app
        .get(&format!("/v1/tables/{table}"), Some(&p.token))
        .await;
    assert_eq!(range(&mine), json!({"min": 40, "max": 200}));
    let (s, v) = app.post("/v1/tables/seat", &p.token, SEAT(100)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(app.balance(&p, "play").await, 10_000 - 100);
    app.assert_books();
}

#[tokio::test]
async fn anti_ratholing_on_a_user_table_and_when_disabled() {
    let app = App::play("[fair_play]\nrathole_secs = 100\n");
    app.tick(0);
    let (owner, p) = (app.signup("o").await, app.signup("p").await);
    let t1 = open_table(&app, &owner, "t1").await;
    let t2 = open_table(&app, &owner, "t2").await;
    assert_eq!(join(&app, &t1, &p, 120).await.0, StatusCode::OK);
    app.post_empty(&format!("/v1/tables/{t1}/leave"), &p.token)
        .await;
    let (s, v) = join(&app, &t1, &p, 60).await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "buy_in_out_of_range",
    );
    // A different user table is a different game.
    let (s, v) = join(&app, &t2, &p, 60).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(join(&app, &t1, &p, 120).await.0, StatusCode::OK);

    let off = App::play("[fair_play]\nrathole_secs = 0\n");
    off.tick(0);
    let q = off.signup("q").await;
    let (s, seated) = off.post("/v1/tables/seat", &q.token, SEAT(150)).await;
    assert_eq!(s, StatusCode::OK, "{seated}");
    let (s, left) = off
        .post_empty(
            &format!("/v1/tables/{}/leave", seated["id"].as_str().expect("id")),
            &q.token,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{left}");
    assert_eq!(range(&left), json!({"min": 40, "max": 200}));
    let (s, v) = off.post("/v1/tables/seat", &q.token, SEAT(50)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn the_view_names_the_range_of_signed_in_viewers_not_seated() {
    let app = App::play("");
    app.tick(0);
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let t = open_table(&app, &a, "t").await;
    let (_, v) = app.get(&format!("/v1/tables/{t}"), None).await;
    assert_eq!(range(&v), Value::Null);
    let (_, v) = app.get(&format!("/v1/tables/{t}"), Some(&b.token)).await;
    assert_eq!(range(&v), json!({"min": 40, "max": 200}));
    let (s, v) = join(&app, &t, &b, 80).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(range(&v), Value::Null);
}

#[tokio::test]
async fn one_address_per_table_blocks_join_and_quick_seat_skips_the_table() {
    let app = App::play("[fair_play]\none_address_per_table = true\n");
    app.tick(0);
    let (owner, a, b, c) = (
        app.signup("o").await,
        app.signup("a").await,
        app.signup("b").await,
        app.signup("c").await,
    );
    let t = open_table(&app, &owner, "t").await;
    let at = |t: &str| format!("/v1/tables/{t}/join");
    let (s, v) = app
        .post_from(
            "203.0.113.5",
            &at(&t),
            &a.token,
            Some(json!({"buy_in": 100})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = app
        .post_from(
            "203.0.113.5",
            &at(&t),
            &b.token,
            Some(json!({"buy_in": 100})),
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "same_address");
    assert_eq!(app.balance(&b, "play").await, 10_000, "nothing was debited");
    let (s, v) = app
        .post_from(
            "203.0.113.6",
            &at(&t),
            &b.token,
            Some(json!({"buy_in": 100})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // Someone else from a's address is refused while a sits there, but not after a left.
    let (s, v) = app
        .post_from(
            "203.0.113.5",
            &at(&t),
            &c.token,
            Some(json!({"buy_in": 100})),
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "same_address");
    app.post_empty(&format!("/v1/tables/{t}/leave"), &a.token)
        .await;
    let (s, v) = app
        .post_from(
            "203.0.113.5",
            &at(&t),
            &c.token,
            Some(json!({"buy_in": 100})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // Quick seat: the only open lobby table is skipped for a second account of
    // the same address, so a fresh one is opened.
    let (d, e) = (app.signup("d").await, app.signup("e").await);
    let (s, first) = app
        .post_from("198.51.100.1", "/v1/tables/seat", &d.token, Some(SEAT(100)))
        .await;
    assert_eq!(s, StatusCode::OK, "{first}");
    let (s, second) = app
        .post_from("198.51.100.1", "/v1/tables/seat", &e.token, Some(SEAT(100)))
        .await;
    assert_eq!(s, StatusCode::OK, "{second}");
    assert_ne!(first["id"], second["id"]);
    // A different address may share the first table (or the new one).
    let f = app.signup("f").await;
    let (s, v) = app
        .post_from("198.51.100.2", "/v1/tables/seat", &f.token, Some(SEAT(100)))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    app.assert_books();
}

#[tokio::test]
async fn one_address_per_table_is_off_by_default() {
    let app = App::play("");
    app.tick(0);
    let (owner, a, b) = (
        app.signup("o").await,
        app.signup("a").await,
        app.signup("b").await,
    );
    let t = open_table(&app, &owner, "t").await;
    for p in [&a, &b] {
        let (s, v) = app
            .post_from(
                "203.0.113.5",
                &format!("/v1/tables/{t}/join"),
                &p.token,
                Some(json!({"buy_in": 100})),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    let (c, d) = (app.signup("c").await, app.signup("d").await);
    let mut ids = Vec::new();
    for p in [&c, &d] {
        let (s, v) = app
            .post_from("203.0.113.9", "/v1/tables/seat", &p.token, Some(SEAT(100)))
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        ids.push(v["id"].clone());
    }
    assert_eq!(ids[0], ids[1], "one open table, both from one address");
}

#[tokio::test]
async fn one_address_per_tournament() {
    let app = App::play("[fair_play]\none_address_per_table = true\n");
    let (owner, a, b, c) = (
        app.signup("o").await,
        app.signup("a").await,
        app.signup("b").await,
        app.signup("c").await,
    );
    let body = json!({
        "name": "t", "asset": "play", "entry_fee": 50, "min_entrants": 2,
        "max_entrants": 4, "starting_stack": 1500, "level_secs": 5,
        "blinds": [[10,20],[20,40]], "payouts_bps": [10000],
    });
    let (s, t) = app.post("/v1/tournaments", &owner.token, body).await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let path = |action: &str| format!("/v1/tournaments/{}/{action}", t["id"].as_str().expect("id"));
    let (s, v) = app
        .post_from("203.0.113.5", &path("register"), &a.token, None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = app
        .post_from("203.0.113.5", &path("register"), &b.token, None)
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "same_address");
    assert_eq!(app.balance(&b, "play").await, 10_000, "no entry fee taken");
    let (s, v) = app
        .post_from("203.0.113.6", &path("register"), &b.token, None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // Unregistering frees the address.
    app.post_from("203.0.113.5", &path("unregister"), &a.token, None)
        .await;
    let (s, v) = app
        .post_from("203.0.113.5", &path("register"), &c.token, None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    app.assert_books();
}
