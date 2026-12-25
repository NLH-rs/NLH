//! The Altcha proof of work in front of sign-up and table creation.

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use nlh::config::Secret;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::common::*;

fn signup_body(name: &str) -> Option<Value> {
    Some(json!({"name": name}))
}

fn table_body(name: &str) -> Value {
    json!({"name": name, "asset": "play", "seats": 6, "small_blind": 1, "big_blind": 2,
           "min_buy_in": 40, "max_buy_in": 200})
}

fn tournament_body(name: &str) -> Value {
    json!({"name": name, "asset": "play", "entry_fee": 10, "min_entrants": 2, "max_entrants": 4,
           "starting_stack": 1000, "level_secs": 60, "blinds": [[10, 20]], "payouts_bps": [10000]})
}

#[tokio::test]
async fn the_challenge_has_the_altcha_v1_shape_and_is_solvable() {
    let app = App::play("");
    let (s, c) = app.get("/v1/altcha", None).await;
    assert_eq!(s, StatusCode::OK, "{c}");
    let mut keys: Vec<&str> = c
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["algorithm", "challenge", "maxnumber", "salt", "signature"]
    );
    assert_eq!(c["algorithm"], "SHA-256");
    assert_eq!(c["maxnumber"], 1000);
    let salt = c["salt"].as_str().expect("salt");
    let (random, params) = salt.split_once("?expires=").expect("expires parameter");
    assert!(random.len() >= 32 && random.bytes().all(|b| b.is_ascii_hexdigit()));
    let expires = params
        .strip_suffix('&')
        .expect("a delimiter before the number");
    assert_eq!(expires.parse::<u64>().unwrap(), START / 1000 + 300);
    let challenge = c["challenge"].as_str().expect("challenge");
    assert_eq!(challenge.len(), 64);
    assert_eq!(c["signature"].as_str().expect("signature").len(), 64);
    let solved =
        (0..=1000u32).any(|n| hex::encode(Sha256::digest(format!("{salt}{n}"))) == challenge);
    assert!(
        solved,
        "sha256(salt + number) == challenge for some number <= maxnumber"
    );
    // Every challenge is fresh.
    let (_, other) = app.get("/v1/altcha", None).await;
    assert_ne!(other["salt"], c["salt"]);
    assert_ne!(other["challenge"], c["challenge"]);
}

#[tokio::test]
async fn sign_up_and_table_creation_need_a_solved_challenge() {
    let app = App::play("");
    // Missing header.
    let (s, v) = app
        .call_unproven("POST", "/v1/accounts", None, signup_body("alice"))
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_required");
    // A malformed name is refused before the proof is looked at.
    let (s, v) = app
        .call_unproven("POST", "/v1/accounts", None, signup_body("  "))
        .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");

    // A proof works once.
    let proof = app.proof().await.expect("altcha is on");
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/accounts",
            None,
            signup_body("alice"),
            Some(&proof),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let alice = v["token"].as_str().expect("token").to_owned();
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/accounts",
            None,
            signup_body("bob"),
            Some(&proof),
        )
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_invalid");

    // Tables and tournaments too, each with a proof of its own.
    let (s, v) = app
        .call_unproven("POST", "/v1/tables", Some(&alice), Some(table_body("t")))
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_required");
    let (s, v) = app
        .call_unproven(
            "POST",
            "/v1/tournaments",
            Some(&alice),
            Some(tournament_body("m")),
        )
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_required");
    let proof = app.proof().await.unwrap();
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/tables",
            Some(&alice),
            Some(table_body("t")),
            Some(&proof),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/tournaments",
            Some(&alice),
            Some(tournament_body("m")),
            Some(&proof),
        )
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_invalid");
    let (s, v) = app
        .post("/v1/tournaments", &alice, tournament_body("m"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");

    // Authentication comes first: with no token no proof is spent.
    let proof = app.proof().await.unwrap();
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/tables",
            None,
            Some(table_body("x")),
            Some(&proof),
        )
        .await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, _) = app
        .call_with_proof(
            "POST",
            "/v1/tables",
            Some(&alice),
            Some(table_body("y")),
            Some(&proof),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "the proof was still unspent");
    app.assert_books();
}

#[tokio::test]
async fn other_endpoints_need_no_proof() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    app.tick(0);
    let (s, v) = app
        .call_unproven(
            "POST",
            "/v1/tables/seat",
            Some(&alice.token),
            Some(json!({"preset": "PLAY 1/2", "buy_in": 100})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = app.call_unproven("GET", "/v1/tables", None, None).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn bad_proofs_are_all_the_same_403() {
    let app = App::play("");
    let good = app.proof().await.unwrap();
    let decode = |header: &str| -> Value {
        serde_json::from_slice(&STANDARD.decode(header).unwrap()).unwrap()
    };
    let encode = |v: &Value| STANDARD.encode(v.to_string());
    let mut wrong_number = decode(&good);
    wrong_number["number"] = json!(wrong_number["number"].as_u64().unwrap() + 1);
    let mut wrong_signature = decode(&good);
    wrong_signature["signature"] = json!("0".repeat(64));
    let mut other_algorithm = decode(&good);
    other_algorithm["algorithm"] = json!("SHA-512");
    let mut extended = decode(&good);
    extended["salt"] = json!(extended["salt"].as_str().unwrap().replace(
        &format!("expires={}", START / 1000 + 300),
        &format!("expires={}", START / 1000 + 30_000),
    ));
    for (what, header) in [
        ("tampered number", encode(&wrong_number)),
        ("forged signature", encode(&wrong_signature)),
        ("other algorithm", encode(&other_algorithm)),
        ("extended expiry", encode(&extended)),
        ("garbage", "not base64!".to_owned()),
        ("empty", String::new()),
        ("huge", "A".repeat(5000)),
    ] {
        let (s, v) = app
            .call_with_proof(
                "POST",
                "/v1/accounts",
                None,
                signup_body("mallory"),
                Some(&header),
            )
            .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{what}: {v}");
        assert_eq!(v["error"], "altcha_invalid", "{what}");
    }
    // None of that spent the genuine proof.
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/accounts",
            None,
            signup_body("mallory"),
            Some(&good),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[tokio::test]
async fn challenges_expire() {
    let app = App::play("");
    let proof = app.proof().await.unwrap();
    app.clock.advance(300_000);
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/accounts",
            None,
            signup_body("alice"),
            Some(&proof),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "valid through its last second: {v}");
    let proof = app.proof().await.unwrap();
    app.clock.advance(301_000);
    let (s, v) = app
        .call_with_proof(
            "POST",
            "/v1/accounts",
            None,
            signup_body("bob"),
            Some(&proof),
        )
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_invalid");
}

#[tokio::test]
async fn the_replay_set_is_bounded() {
    let toml = play_config("").replace(
        "[altcha]\nmax_number = 1000",
        "[altcha]\nmax_number = 1000\nmax_pending = 2",
    );
    let app = App::new(&toml, &secrets(false));
    app.signup("a").await;
    app.signup("b").await;
    let proof = app.proof().await.unwrap();
    let request = |name: &str, proof: &str| {
        Request::post("/v1/accounts")
            .header(header::CONTENT_TYPE, "application/json")
            .header("altcha", proof)
            .body(Body::from(format!(r#"{{"name":"{name}"}}"#)))
            .expect("request")
    };
    let (s, headers, v) = app.send(request("c", &proof)).await;
    assert_error(s, &v, StatusCode::SERVICE_UNAVAILABLE, "busy");
    assert_eq!(headers[header::RETRY_AFTER], "1");
    // Expired entries make room again; the refused proof was never spent, but
    // it has expired too, so a fresh one is needed.
    app.clock.advance(301_000);
    let (s, v) = app
        .call("POST", "/v1/accounts", None, signup_body("c"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[tokio::test]
async fn the_rate_limit_answers_before_the_proof_is_checked() {
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.server.signups_per_minute = 1;
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START));
    let peer: std::net::SocketAddr = "192.0.2.9:4000".parse().unwrap();
    let junk = || {
        Request::post("/v1/accounts")
            .header(header::CONTENT_TYPE, "application/json")
            .header("altcha", "junk")
            .extension(ConnectInfo(peer))
            .body(Body::from(r#"{"name":"x"}"#))
            .expect("request")
    };
    let (s, _, v) = app.send(junk()).await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_invalid");
    let (s, headers, v) = app.send(junk()).await;
    assert_error(s, &v, StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    assert!(headers.contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn switched_off_there_is_no_route_and_no_requirement() {
    let toml = play_config("").replace("[altcha]\nmax_number = 1000", "[altcha]\nenabled = false");
    let app = App::new(&toml, &secrets(false));
    let (s, v) = app.get("/v1/altcha", None).await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    assert!(app.proof().await.is_none());
    let alice = app.signup("alice").await;
    let (s, v) = app.post("/v1/tables", &alice.token, table_body("t")).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[tokio::test]
async fn instances_sharing_a_key_accept_each_others_challenges() {
    let mut keyed = secrets(false);
    keyed.altcha_hmac_key = Some(Secret::new("a-shared-key-of-at-least-32-bytes!!"));
    let (one, two) = (
        App::new(&play_config(""), &keyed),
        App::new(&play_config(""), &keyed),
    );
    let proof = one.proof().await.unwrap();
    let (s, v) = two
        .call_with_proof(
            "POST",
            "/v1/accounts",
            None,
            signup_body("alice"),
            Some(&proof),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    // Without a shared key each process signs with its own.
    let (three, four) = (App::play(""), App::play(""));
    let proof = three.proof().await.unwrap();
    let (s, v) = four
        .call_with_proof(
            "POST",
            "/v1/accounts",
            None,
            signup_body("alice"),
            Some(&proof),
        )
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "altcha_invalid");
}

#[tokio::test]
async fn a_short_configured_key_refuses_to_start() {
    let mut short = secrets(false);
    short.altcha_hmac_key = Some(Secret::new("short"));
    let cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let err = nlh::api::AppState::new(cfg, &short, store, nlh::Clock::manual(START))
        .expect_err("short key");
    assert!(err.to_string().contains("Altcha"), "{err}");
}
