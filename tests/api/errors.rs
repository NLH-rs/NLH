//! Error mapping, admission control and request hardening.

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;

use crate::common::*;

async fn raw(app: &App, req: Request<Body>) -> (StatusCode, serde_json::Value) {
    let (s, _, v) = app.send(req).await;
    (s, v)
}

#[tokio::test]
async fn malformed_json_and_wrong_shapes_use_the_uniform_body() {
    let app = App::play("");

    let req = |body: &'static str, content_type: Option<&str>| {
        let mut b = Request::post("/v1/accounts");
        if let Some(ct) = content_type {
            b = b.header(header::CONTENT_TYPE, ct);
        }
        b.body(Body::from(body)).expect("request")
    };
    let (s, v) = raw(&app, req("{not json", Some("application/json"))).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "malformed_json");

    let (s, v) = raw(&app, req("{\"name\":\"a\"}", None)).await;
    assert_error(
        s,
        &v,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "unsupported_media_type",
    );

    let (s, v) = raw(
        &app,
        req("{\"name\":\"a\",\"extra\":1}", Some("application/json")),
    )
    .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");

    let (s, v) = raw(&app, req("{\"name\":5}", Some("application/json"))).await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");

    let (s, v) = raw(&app, req("{}", Some("application/json"))).await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");

    // Unknown fields are rejected on authenticated endpoints too.
    let alice = app.signup("alice").await;
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &alice.token,
            json!({"preset": "PLAY 1/2", "buy_in": 100, "bet": 1}),
        )
        .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
}

#[tokio::test]
async fn authentication_errors() {
    let app = App::play("");
    let alice = app.signup("alice").await;

    let (s, v) = app.get("/v1/me", None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    for header_value in [
        "",
        "Bearer",
        "Bearer ",
        "Basic abc",
        "Bearer nlh_short",
        "Bearer nope",
    ] {
        let req = Request::get("/v1/me")
            .header(header::AUTHORIZATION, header_value)
            .body(Body::empty())
            .expect("request");
        let (s, headers, v) = app.send(req).await;
        assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
        assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");
    }
    // Well formed but unknown.
    let forged = format!("nlh_{}", "A".repeat(43));
    let (s, v) = app.get("/v1/me", Some(&forged)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    // Scheme is case-insensitive.
    let req = Request::get("/v1/me")
        .header(header::AUTHORIZATION, format!("bearer {}", alice.token))
        .body(Body::empty())
        .expect("request");
    assert_eq!(raw(&app, req).await.0, StatusCode::OK);

    // Authentication comes before body validation.
    let req = Request::post("/v1/withdrawals")
        .body(Body::from("garbage"))
        .expect("request");
    let (s, v) = raw(&app, req).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");

    // A present but bad token is rejected even where auth is optional.
    let (s, v) = app.get("/v1/tables", Some("nlh_bad")).await;
    assert_eq!(s, StatusCode::OK, "lists are public: {v}");
    let id = "00000000-0000-4000-8000-000000000000";
    let (s, v) = app.get(&format!("/v1/tables/{id}"), Some("nlh_bad")).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
}

#[tokio::test]
async fn admin_authentication() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (s, v) = app.get("/v1/admin/treasury", None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = app.get("/v1/admin/treasury", Some(&alice.token)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = app.get("/v1/admin/treasury", Some("wrong")).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = app.get("/v1/admin/treasury", Some(ADMIN_TOKEN)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["invariant_ok"], true);
    // The admin token is not a player token.
    let (s, v) = app.get("/v1/me", Some(ADMIN_TOKEN)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");

    // Without NLH_ADMIN_TOKEN the endpoints do not exist.
    let mut none = secrets(false);
    none.admin_token = None;
    let off = App::new(&play_config(""), &none);
    let (s, v) = off.get("/v1/admin/treasury", Some(ADMIN_TOKEN)).await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "admin_disabled");
}

#[tokio::test]
async fn unknown_routes_methods_ids_and_queries() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (s, v) = app.get("/nope", None).await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    let (s, v) = app.call("DELETE", "/v1/me", Some(&alice.token), None).await;
    assert_error(s, &v, StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    let (s, v) = app.get("/v1/tables/not-a-uuid", None).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "invalid_path");
    let (s, v) = app
        .get("/v1/tables/00000000-0000-4000-8000-000000000000", None)
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    let (s, v) = app.get("/v1/tables?bogus=1", None).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "invalid_query");
    let (s, v) = app.get("/v1/tables?limit=abc", None).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "invalid_query");
    let (s, v) = app
        .get("/v1/withdrawals/does-not-exist", Some(&alice.token))
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    let (s, v) = app
        .get(
            "/v1/tournaments/00000000-0000-4000-8000-000000000000/tables/1",
            None,
        )
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn stale_revision_is_a_409_and_wrong_player_is_a_409() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    app.tick(0);
    let seat = json!({"preset": "PLAY 1/2", "buy_in": 100});
    let (s, v) = app.post("/v1/tables/seat", &a.token, seat.clone()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let table = v["id"].as_str().expect("id").to_owned();
    let (s, v) = app.post("/v1/tables/seat", &b.token, seat).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["id"], table.as_str());
    app.tick(0); // deals

    let (_, view) = app.get(&format!("/v1/tables/{table}"), None).await;
    let revision = view["revision"].as_u64().expect("revision");
    let actor = view["table"]["hand"]["actor"].as_u64().expect("actor") as usize;
    let actor_id = view["table"]["seats"][actor]["player"]
        .as_str()
        .expect("player");
    let (acting, other) = if actor_id == a.id.to_string() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    let path = format!("/v1/tables/{table}/actions");

    let (s, v) = app
        .post(
            &path,
            &acting.token,
            json!({"revision": revision - 1, "action": {"type": "call"}}),
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "stale_revision");
    let (s, v) = app
        .post(
            &path,
            &other.token,
            json!({"revision": revision, "action": {"type": "call"}}),
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "not_your_turn");
    // Illegal values are 422, not 5xx.
    let (s, v) = app
        .post(
            &path,
            &acting.token,
            json!({"revision": revision, "action": {"type": "raise", "to": 1}}),
        )
        .await;
    assert!(s == StatusCode::UNPROCESSABLE_ENTITY, "{s} {v}");
    let (s, v) = app
        .post(
            &path,
            &acting.token,
            json!({"revision": revision, "action": {"type": "bet", "to": 10}}),
        )
        .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
    // Unknown fields are rejected for every action, including the unit ones (a fold with a stray
    // field must not be executed), and `to` belongs to raises only.
    for action in [
        json!({"type": "call", "x": 1}),
        json!({"type": "fold", "x": 1}),
        json!({"type": "call", "to": 4}),
        json!({"type": "raise"}),
    ] {
        let (s, v) = app
            .post(
                &path,
                &acting.token,
                json!({"revision": revision, "action": action}),
            )
            .await;
        assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
    }
    // Nothing changed through any of the rejected requests.
    let (_, again) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(again["revision"], revision);
    let fold = json!({"revision": revision, "action": {"type": "fold"}});
    let (s, finished) = app.post(&path, &acting.token, fold.clone()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(finished["table"]["hand_live"], false);
    let (s, v) = app.post(&path, &acting.token, fold.clone()).await;
    assert_error(s, &v, StatusCode::CONFLICT, "stale_revision");
    app.tick(1_000); // Next hand at the same table.
    let (_, next) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(next["table"]["hand_live"], true);
    let (s, v) = app.post(&path, &acting.token, fold).await;
    assert_error(s, &v, StatusCode::CONFLICT, "stale_revision");
    let (_, after) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(after["revision"], next["revision"]);
    // The clock reached the cutoff but the driver has not ticked yet.
    app.clock.set(next["turn_deadline"].as_u64().unwrap());
    let index = next["table"]["hand"]["actor"].as_u64().unwrap() as usize;
    let id = next["table"]["seats"][index]["player"].as_str().unwrap();
    let actor = if id == a.id.to_string() { &a } else { &b };
    let (s, v) = app
        .post(
            &path,
            &actor.token,
            json!({"revision": next["revision"], "action": {"type": "fold"}}),
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "turn_expired");
    assert_eq!(
        app.get(&format!("/v1/tables/{table}"), None).await.1["revision"],
        next["revision"],
    );
    app.assert_books();
}

#[tokio::test]
async fn request_budgets_apply_per_peer_with_retry_after() {
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.server.requests_per_minute = 5;
    cfg.server.signups_per_minute = 2;
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START));
    let peer = "192.0.2.7:4000".parse().expect("addr");
    let other = "192.0.2.8:4000".parse().expect("addr");

    for i in 0..2 {
        let (s, _, v) = app
            .call_from(
                peer,
                "POST",
                "/v1/accounts",
                Some(json!({"name": format!("p{i}")})),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
    }
    let (s, headers, v) = app
        .call_from(peer, "POST", "/v1/accounts", Some(json!({"name": "p3"})))
        .await;
    assert_error(s, &v, StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    assert!(headers.contains_key(header::RETRY_AFTER));
    // Another peer has its own budget; /healthz is exempt.
    let (s, _, _) = app
        .call_from(other, "POST", "/v1/accounts", Some(json!({"name": "q"})))
        .await;
    assert_eq!(s, StatusCode::CREATED);
    for _ in 0..20 {
        let (s, _, _) = app.call_from(peer, "GET", "/healthz", None).await;
        assert_eq!(s, StatusCode::OK);
    }
    // Two sign-ups were admitted; the overall budget of 5 leaves three more.
    for _ in 0..3 {
        let (s, _, _) = app.call_from(peer, "GET", "/v1/assets", None).await;
        assert_eq!(s, StatusCode::OK);
    }
    let (s, _, v) = app.call_from(peer, "GET", "/v1/assets", None).await;
    assert_error(s, &v, StatusCode::TOO_MANY_REQUESTS, "rate_limited");
}

#[tokio::test]
async fn oversized_bodies_are_413() {
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.server.max_body_bytes = 64;
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START));
    let big = json!({"name": "x".repeat(200)});
    let (s, v) = app.call("POST", "/v1/accounts", None, Some(big)).await;
    assert_error(s, &v, StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");
}

#[tokio::test]
async fn forbidden_and_conflict_on_ownership() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let (s, t) = app
        .post(
            "/v1/tables",
            &a.token,
            json!({"name":"mine","asset":"play","seats":2,"small_blind":1,"big_blind":2,"min_buy_in":20,"max_buy_in":100}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let path = format!("/v1/tables/{}", t["id"].as_str().expect("id"));
    let (s, v) = app.call("DELETE", &path, Some(&b.token), None).await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "forbidden");
    let (s, _) = app
        .post(&format!("{path}/join"), &b.token, json!({"buy_in": 50}))
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = app.call("DELETE", &path, Some(&a.token), None).await;
    assert_error(s, &v, StatusCode::CONFLICT, "conflict");
    let (s, _) = app.post_empty(&format!("{path}/leave"), &b.token).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = app.call("DELETE", &path, Some(&a.token), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, v) = app.get(&path, None).await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    app.assert_books();
}
