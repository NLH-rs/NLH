//! Account lifecycle, public endpoints and response hardening.

use axum::http::{StatusCode, header};
use serde_json::json;

use crate::common::*;

#[tokio::test]
async fn health_and_ready_are_public_and_hardened() {
    let app = App::play("");
    let (status, headers, body) = app
        .send(
            axum::http::Request::get("/healthz")
                .body(axum::body::Body::empty())
                .expect("request"),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "ok"}));
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

    let (status, body) = app.get("/readyz", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "ready"}));
}

#[tokio::test]
async fn assets_are_listed_publicly() {
    let app = App::play("");
    let (status, body) = app.get("/v1/assets", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body[0]["id"], "play");
    assert_eq!(body[0]["kind"], "play");
    assert_eq!(body[0]["starting_balance"], 10000);
    assert!(body[0]["unit"].is_null());
}

#[tokio::test]
async fn invitation_numbers_belong_to_accounts_not_games() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (_, me) = app.get("/v1/me", Some(&alice.token)).await;
    assert_eq!(me["invite_number"], 1);
    assert!(me["invited_by"].is_null());
    let (status, _) = app
        .call(
            "POST",
            "/v1/accounts",
            None,
            Some(json!({"name":"bob","invited_by":2})),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, bob) = app
        .call(
            "POST",
            "/v1/accounts",
            None,
            Some(json!({"name":"bob","invited_by":1})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(bob["invite_number"], 2);
    let (_, me) = app.get("/v1/me", bob["token"].as_str()).await;
    assert_eq!(me["invited_by"], 1);
    assert_eq!(me["balances"]["play"], 10000);
}

#[tokio::test]
async fn account_lifecycle() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    assert!(alice.token.starts_with("nlh_"));

    let (status, me) = app.get("/v1/me", Some(&alice.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["name"], "alice");
    assert_eq!(me["id"], alice.id.to_string());
    assert_eq!(me["balances"]["play"], 10000);
    assert_eq!(me["auto_withdraw"], false);
    assert!(me["payout_address"].is_null());

    // Rotation invalidates the old token immediately.
    let (status, rotated) = app.post_empty("/v1/me/token", &alice.token).await;
    assert_eq!(status, StatusCode::OK);
    let new_token = rotated["token"].as_str().expect("token").to_owned();
    assert_ne!(new_token, alice.token);
    let (status, body) = app.get("/v1/me", Some(&alice.token)).await;
    assert_error(status, &body, StatusCode::UNAUTHORIZED, "unauthorized");
    let (status, _) = app.get("/v1/me", Some(&new_token)).await;
    assert_eq!(status, StatusCode::OK);

    // Payout settings: address is validated, auto-withdraw needs one.
    let addr = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";
    let (status, acct) = app
        .call(
            "PUT",
            "/v1/me/payout",
            Some(&new_token),
            Some(json!({"address": addr, "auto_withdraw": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{acct}");
    assert_eq!(acct["payout_address"], addr.to_lowercase());
    assert_eq!(acct["auto_withdraw"], true);

    let (status, body) = app
        .call(
            "PUT",
            "/v1/me/payout",
            Some(&new_token),
            Some(json!({"address": "0xnothex", "auto_withdraw": false})),
        )
        .await;
    assert_error(
        status,
        &body,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_request",
    );
    let (status, body) = app
        .call(
            "PUT",
            "/v1/me/payout",
            Some(&new_token),
            Some(json!({"address": null, "auto_withdraw": true})),
        )
        .await;
    assert_error(
        status,
        &body,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_request",
    );
    let (status, acct) = app
        .call(
            "PUT",
            "/v1/me/payout",
            Some(&new_token),
            Some(json!({"address": null, "auto_withdraw": false})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(acct["payout_address"].is_null());
    app.assert_books();
}

#[tokio::test]
async fn sign_up_validates_names_and_capacity() {
    let app = App::play("");
    for bad in ["", "   ", "tab\there", &"x".repeat(33)] {
        let (status, body) = app
            .call("POST", "/v1/accounts", None, Some(json!({"name": bad})))
            .await;
        assert_error(
            status,
            &body,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_request",
        );
    }
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.accounts.max_accounts = 1;
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let tiny = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START));
    tiny.signup("first").await;
    let (status, body) = tiny
        .call(
            "POST",
            "/v1/accounts",
            None,
            Some(json!({"name": "second"})),
        )
        .await;
    assert_error(status, &body, StatusCode::SERVICE_UNAVAILABLE, "capacity");
}

#[tokio::test]
async fn tokens_are_never_listed_or_logged_in_bodies() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (_, me) = app.get("/v1/me", Some(&alice.token)).await;
    assert!(!me.to_string().contains(&alice.token));
}

#[tokio::test]
async fn room_defaults_and_configured_branding() {
    let app = App::play("");
    let (status, room) = app.get("/v1/room", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(room["name"], "NLH");
    assert_eq!(room["money_mode"], "play");
    assert_eq!(room["play_money_default"], false);
    assert_eq!(
        room["invitations"],
        json!({"inviter_bps":500,"friend_bps":1000})
    );
    assert!(room["logo"].is_null());
    assert_eq!(room["theme"]["dark"], json!({}));
    assert_eq!(room["themed"], false);

    let app = App::play(
        r##"
[room]
play_money_default = true
name = "Royal Flush"
tagline = "Poker on every chain"
logo = "/royal.svg"
website = "royal.example"
[[room.links]]
label = "Rules"
url = "https://royal.example/rules"
[room.theme]
default = "light"
felt = "room"
font = ["Inter", "system-ui", "sans-serif"]
[room.theme.dark]
accent = "#c0392b"
felt_hi = "#3a7bd5"
felt_mid = "#2b5fa8"
felt_lo = "#173a6b"
[room.theme.light]
accent = "rgb(160 40 30)"
"##,
    );
    let (status, room) = app.get("/v1/room", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(room["name"], "Royal Flush");
    assert_eq!(room["themed"], true);
    assert_eq!(room["play_money_default"], true);
    assert_eq!(room["logo"], "/royal.svg");
    assert_eq!(room["website"], "royal.example");
    assert_eq!(room["links"][0]["label"], "Rules");
    assert_eq!(room["theme"]["felt"], "room");
    assert_eq!(room["theme"]["dark"]["accent"], "#c0392b");
    assert_eq!(room["theme"]["light"]["accent"], "#a0281e");
    assert_eq!(
        room["theme"]["font"],
        json!(["Inter", "system-ui", "sans-serif"])
    );
    assert_eq!(room["theme"]["font_mono"], json!([]));
}

#[tokio::test]
async fn room_files_are_served_with_revalidation_and_isolation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/logo.svg"), "<svg/>").unwrap();
    let file = dir.path().join("nlh.toml");
    std::fs::write(
        &file,
        play_config("[room]\nassets = \"assets\"\nlogo = \"/v1/room/assets/logo.svg\"\n"),
    )
    .unwrap();
    // Files resolve next to the configuration, not the working directory.
    let cfg = nlh::config::Config::load(Some(&file), &|_| None).unwrap();
    let store = nlh::store::Store::open(&cfg.database).unwrap();
    let app = App::with_store(
        cfg,
        &secrets(false),
        store,
        nlh::clock::Clock::manual(START),
    );
    let get = |path: &str, tag: Option<&str>| {
        let mut request =
            axum::http::Request::get(path).header("origin", "https://nlh-rs.github.io");
        if let Some(tag) = tag {
            request = request.header("if-none-match", tag);
        }
        app.send(request.body(axum::body::Body::empty()).unwrap())
    };
    let (status, headers, _) = get("/v1/room/assets/logo.svg", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "image/svg+xml");
    assert_eq!(headers["cache-control"], "no-cache");
    assert_eq!(headers["cross-origin-resource-policy"], "cross-origin");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    // Fonts and masks are fetched with CORS.
    assert_eq!(
        headers["access-control-allow-origin"],
        "https://nlh-rs.github.io"
    );
    assert!(
        headers["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("sandbox")
    );
    let etag = headers["etag"].to_str().unwrap();
    for tag in [etag.to_owned(), format!("\"old\", W/{etag}")] {
        let (status, _, _) = get("/v1/room/assets/logo.svg", Some(&tag)).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
    }
    for path in ["other.svg", "..%2Fnlh.toml"] {
        let (status, _, _) = get(&format!("/v1/room/assets/{path}"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn room_money_modes_follow_assets_not_lobby_presets() {
    use nlh::{Clock, config::Config, store::Store};

    let mut cfg = Config::from_toml_str(&money_config(
        "http://127.0.0.1:4001",
        "http://127.0.0.1:4002",
    ))
    .unwrap();
    cfg.lobby.cash.clear();
    cfg.room.play_money_default = true;
    for mode in ["both", "real"] {
        if mode == "real" {
            cfg.assets.retain(|asset| asset.is_onchain());
        }
        let store = Store::open(&cfg.database).unwrap();
        let app = App::with_store(cfg.clone(), &secrets(true), store, Clock::manual(START));
        let (status, room) = app.get("/v1/room", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(room["money_mode"], mode);
    }
}
