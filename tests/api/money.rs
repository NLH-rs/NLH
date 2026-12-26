//! Deposits (Payroof webhook), withdrawals, auto-withdraw and the treasury.

use std::{sync::Arc, sync::atomic::Ordering};

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::{Value, json};

use crate::common::*;

const PAYOUT: &str = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";
/// 5000 chips of 1e12 wei.
const FIVE_THOUSAND_CHIPS: &str = "5000000000000000";

#[tokio::test]
async fn assets_carry_the_explorer_of_their_chain() {
    let m = money_app().await;
    let (status, body) = m.app.get("/v1/assets", None).await;
    assert_eq!(status, StatusCode::OK);
    let asset = |id: &str| {
        body.as_array()
            .and_then(|all| all.iter().find(|a| a["id"] == id))
            .unwrap_or_else(|| panic!("asset {id}"))
    };
    assert_eq!(asset("eth")["explorer_url"], "https://explorer.example");
    assert!(asset("play")["explorer_url"].is_null());
}

#[tokio::test]
async fn webhook_credits_once_and_rejects_everything_else() {
    let m = money_app().await;
    let app = &m.app;
    let p = app.signup("p").await;

    assert_eq!(
        app.deposit(&p, "trf-1", FIVE_THOUSAND_CHIPS).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.balance(&p, "eth").await, 5_000);
    let (_, receipts) = app.get("/v1/deposits", Some(&p.token)).await;
    assert_eq!(receipts.as_array().expect("receipts").len(), 1);
    assert_eq!(receipts[0]["chips"], 5_000);
    assert_eq!(receipts[0]["dust"], "0");
    assert_eq!(receipts[0]["asset"], "eth");

    // Replays (same delivery, or a redelivery under a new event id) do not credit again.
    assert_eq!(
        app.deposit(&p, "trf-1", FIVE_THOUSAND_CHIPS).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.balance(&p, "eth").await, 5_000);

    // Sub-chip remainders are kept as dust on the receipt.
    assert_eq!(
        app.deposit(&p, "trf-2", "2500000000001").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.balance(&p, "eth").await, 5_002);
    let (_, receipts) = app.get("/v1/deposits", Some(&p.token)).await;
    assert_eq!(receipts[0]["dust"], "500000000001");
    assert_eq!(receipts.as_array().expect("receipts").len(), 2);

    let (_, addr) = app.get("/v1/deposit-address", Some(&p.token)).await;
    let (reference, address) = (
        addr["reference"].as_str().expect("ref"),
        addr["address"].as_str().expect("addr"),
    );
    assert_eq!(address, mock_address(reference));
    let good = deposit_event("evt-x", "trf-x", reference, address, FIVE_THOUSAND_CHIPS);
    let now = app.now_secs();

    // Authenticity.
    let (s, _, v) = app.send(webhook_request(&good, now, "evt-x", false)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "bad_signature");
    for skew in [301, -301] {
        let ts = now.checked_add_signed(skew).expect("ts");
        let (s, _, v) = app.send(webhook_request(&good, ts, "evt-x", true)).await;
        assert_error(s, &v, StatusCode::UNAUTHORIZED, "bad_signature");
    }
    let (s, _, v) = app
        .send(webhook_request(&good, now - 299, "evt-x", true))
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(
        app.balance(&p, "eth").await,
        10_002,
        "inside the tolerance it credits"
    );
    let (s, _, v) = app
        .send(webhook_request(&good, now, "evt-other", true))
        .await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "bad_signature");
    let no_headers = Request::post("/v1/payroof/webhook")
        .body(Body::from(good.clone()))
        .expect("request");
    let (s, _, v) = app.send(no_headers).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "bad_signature");
    // A tampered body invalidates the signature.
    let tampered = good.replace("5000000000000000", "9000000000000000");
    let mut req = webhook_request(&good, now, "evt-x", true);
    *req.body_mut() = Body::from(tampered);
    let (s, _, v) = app.send(req).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "bad_signature");
    // Signed garbage is a 400, not a crash.
    let (s, _, v) = app
        .send(webhook_request("{\"id\": 1", now, "x", true))
        .await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "malformed_event");
    let big = "x".repeat(70_000);
    let (s, _, v) = app.send(webhook_request(&big, now, "x", true)).await;
    assert_error(s, &v, StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");

    // Signed events that cannot be credited are acknowledged (204) and ignored.
    let variants = [
        good.replace("\"confirmed\"", "\"seen\""),
        good.replace("slip44:60", "slip44:61"),
        good.replace("my-poker", "other-project"),
        good.replace("eip155:31337\"", "eip155:1\""),
        good.replace(reference, "acct-00000000-0000-4000-8000-000000000000"),
        good.replace(address, "0x0000000000000000000000000000000000000001"),
        good.replace("\"amount\":\"5000000000000000\"", "\"amount\":\"-5\""),
    ];
    for (i, body) in variants.iter().enumerate() {
        let (s, _, v) = app.send(webhook_request(body, now, "evt-x", true)).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "variant {i}: {v}");
    }
    assert_eq!(app.balance(&p, "eth").await, 10_002);
    app.assert_books();

    // Play-only servers have no webhook endpoint.
    let play = App::play("");
    let (s, _, v) = play.send(webhook_request(&good, now, "evt-x", true)).await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn deposit_address_is_allocated_once_even_under_concurrency() {
    let m = money_app().await;
    let app = Arc::new(m.app);
    let p = app.signup("p").await;
    let q = app.signup("q").await;
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let (app, token) = (app.clone(), p.token.clone());
        tasks.spawn(async move { app.get("/v1/deposit-address", Some(&token)).await });
    }
    let mut addresses = std::collections::BTreeSet::new();
    while let Some(done) = tasks.join_next().await {
        let (s, v) = done.expect("task");
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["assets"], json!(["eth"]));
        assert_eq!(
            v["chains"],
            json!([{"chain": "eip155:31337", "chain_id": 31337, "name": "Anvil",
                    "address": v["address"], "assets": ["eth"]}])
        );
        assert_eq!(v["watch_until"], MOCK_WATCH_UNTIL_MS);
        addresses.insert(v["address"].as_str().expect("address").to_owned());
    }
    assert_eq!(addresses.len(), 1, "concurrent requests converge");
    assert_eq!(
        m.payroof.calls.load(Ordering::SeqCst),
        1,
        "one upstream allocation"
    );
    // Later calls are served from the database.
    let (_, again) = app.get("/v1/deposit-address", Some(&p.token)).await;
    assert!(addresses.contains(again["address"].as_str().expect("address")));
    assert_eq!(m.payroof.calls.load(Ordering::SeqCst), 1);
    let (_, other) = app.get("/v1/deposit-address", Some(&q.token)).await;
    assert!(!addresses.contains(other["address"].as_str().expect("address")));
    assert_eq!(m.payroof.calls.load(Ordering::SeqCst), 2);

    // Without chain assets there is nothing to deposit.
    let play = App::play("");
    let z = play.signup("z").await;
    let (s, v) = play.get("/v1/deposit-address", Some(&z.token)).await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
}

/// Payroof stops watching an address that was never paid. The server asks again before
/// that, and follows when the account got new addresses.
#[tokio::test]
async fn deposit_addresses_are_refreshed_until_they_are_paid() {
    const HOUR_MS: u64 = 60 * 60 * 1000;
    let m = money_app().await;
    let app = &m.app;
    let p = app.signup("p").await;
    let calls = || m.payroof.calls.load(Ordering::SeqCst);
    let show = || async {
        let (s, v) = app.get("/v1/deposit-address", Some(&p.token)).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    };
    let first = show().await;
    let reference = first["reference"].as_str().expect("reference").to_owned();
    let old = first["address"].as_str().expect("address").to_owned();
    app.clock.advance(HOUR_MS - 1);
    assert_eq!(show().await, first);
    assert_eq!(calls(), 1, "a recent answer is reused");
    app.clock.advance(1);
    assert_eq!(show().await, first);
    assert_eq!(calls(), 2, "asking again keeps the address watched");

    // Payroof forgot the address: the reference has a new one.
    m.payroof.index.store(5, Ordering::SeqCst);
    app.clock.advance(HOUR_MS);
    let second = show().await;
    assert_eq!(second["address"], mock_address_at(&reference, 5));
    assert_eq!(second["chains"][0]["address"], second["address"]);
    assert_eq!(calls(), 3);

    // Events of the former address still credit the account.
    let event = deposit_event("evt-old", "trf-old", &reference, &old, FIVE_THOUSAND_CHIPS);
    let (s, _, v) = app
        .send(webhook_request(&event, app.now_secs(), "evt-old", true))
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(app.balance(&p, "eth").await, 5_000);

    // A paid address is permanent: Payroof is asked once more, then never again.
    m.payroof.paid.store(true, Ordering::SeqCst);
    app.clock.advance(HOUR_MS);
    let paid = show().await;
    assert_eq!(paid["address"], second["address"]);
    assert_eq!(paid["watch_until"], Value::Null);
    app.clock.advance(100 * HOUR_MS);
    assert_eq!(show().await, paid);
    assert_eq!(calls(), 4);
}

#[tokio::test]
async fn withdrawals_are_validated_held_and_cancellable() {
    let m = money_app().await;
    let app = &m.app;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    app.deposit(&a, "trf-a", FIVE_THOUSAND_CHIPS).await;
    let ask = |chips: u64, address: Option<&str>, asset: &str| {
        let mut body = json!({"asset": asset, "chips": chips});
        if let Some(a) = address {
            body["address"] = json!(a);
        }
        body
    };

    // Validation: all client errors.
    for (body, status, code) in [
        (ask(5, Some(PAYOUT), "eth"), 422, "invalid_request"),
        (ask(2_000_000, Some(PAYOUT), "eth"), 422, "invalid_request"),
        (ask(100, None, "eth"), 422, "invalid_request"),
        (ask(100, Some("0x123"), "eth"), 422, "invalid_request"),
        (
            ask(
                100,
                Some("0x0000000000000000000000000000000000000000"),
                "eth",
            ),
            422,
            "invalid_request",
        ),
        (ask(100, Some(PAYOUT), "play"), 422, "invalid_request"),
        (ask(100, Some(PAYOUT), "nope"), 422, "invalid_request"),
        (ask(6_000, Some(PAYOUT), "eth"), 422, "insufficient_funds"),
    ] {
        let (s, v) = app.post("/v1/withdrawals", &a.token, body.clone()).await;
        assert_error(s, &v, StatusCode::from_u16(status).expect("status"), code);
    }
    assert_eq!(app.balance(&a, "eth").await, 5_000, "nothing was held");

    // A request holds chips + fee.
    let (s, w) = app
        .post("/v1/withdrawals", &a.token, ask(100, Some(PAYOUT), "eth"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{w}");
    assert_eq!(w["status"], "pending");
    assert_eq!(w["chips"], 100);
    assert_eq!(w["fee"], 1);
    assert_eq!(w["amount"], "100000000000000");
    assert_eq!(w["address"], PAYOUT);
    assert!(w.get("raw_tx").is_none(), "internal fields are not exposed");
    assert_eq!(app.balance(&a, "eth").await, 4_899);
    let id = w["id"].as_str().expect("id").to_owned();
    app.assert_books();

    let (_, list) = app.get("/v1/withdrawals", Some(&a.token)).await;
    assert_eq!(list.as_array().expect("list").len(), 1);
    let (s, one) = app
        .get(&format!("/v1/withdrawals/{id}"), Some(&a.token))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(one["id"], id.as_str());
    // Other accounts cannot see or cancel it.
    let (s, v) = app
        .get(&format!("/v1/withdrawals/{id}"), Some(&b.token))
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    let (s, v) = app
        .call(
            "DELETE",
            &format!("/v1/withdrawals/{id}"),
            Some(&b.token),
            None,
        )
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");

    // The saved payout address is the default.
    app.call(
        "PUT",
        "/v1/me/payout",
        Some(&a.token),
        Some(json!({"address": PAYOUT, "auto_withdraw": false})),
    )
    .await;
    let (s, w2) = app
        .post("/v1/withdrawals", &a.token, ask(50, None, "eth"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{w2}");
    assert_eq!(app.balance(&a, "eth").await, 4_848);

    // Cancel while pending refunds the hold; a second cancel conflicts.
    let (s, c) = app
        .call(
            "DELETE",
            &format!("/v1/withdrawals/{id}"),
            Some(&a.token),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{c}");
    assert_eq!(c["status"], "cancelled");
    assert_eq!(app.balance(&a, "eth").await, 4_949);
    let (s, v) = app
        .call(
            "DELETE",
            &format!("/v1/withdrawals/{id}"),
            Some(&a.token),
            None,
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "conflict");
    app.assert_books();
}

#[tokio::test]
async fn cash_outs_queue_an_auto_withdrawal() {
    let m = money_app().await;
    let app = &m.app;
    app.tick(0);
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for (p, t) in [(&a, "ta"), (&b, "tb")] {
        app.deposit(p, t, FIVE_THOUSAND_CHIPS).await;
    }
    let (s, _) = app
        .call(
            "PUT",
            "/v1/me/payout",
            Some(&a.token),
            Some(json!({"address": PAYOUT, "auto_withdraw": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);

    let seat = json!({"preset": "ETH 1/2", "buy_in": 100});
    let (s, v) = app.post("/v1/tables/seat", &a.token, seat.clone()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let table = v["id"].as_str().expect("id").to_owned();
    app.post("/v1/tables/seat", &b.token, seat).await;
    assert_eq!(app.balance(&a, "eth").await, 4_900);

    // a leaves before a hand is dealt: 100 chips come back and, with the fee
    // of 1, a withdrawal of 99 is queued in the same transaction. b has
    // auto-withdraw off and simply gets the chips back.
    let (s, _) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &a.token)
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, list) = app.get("/v1/withdrawals", Some(&a.token)).await;
    let list = list.as_array().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["status"], "pending");
    assert_eq!(list[0]["chips"], 99);
    assert_eq!(list[0]["fee"], 1);
    assert_eq!(list[0]["address"], PAYOUT);
    assert_eq!(
        app.balance(&a, "eth").await,
        4_900,
        "returned chips went straight into the hold"
    );

    let (s, _) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &b.token)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(app.balance(&b, "eth").await, 5_000);
    let (_, none) = app.get("/v1/withdrawals", Some(&b.token)).await;
    assert!(none.as_array().expect("list").is_empty());
    app.assert_books();
}

#[tokio::test]
async fn deploy_drain_settles_cash_preserves_auto_withdraw_and_credits_webhooks() {
    let m = money_app().await;
    let app = &m.app;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for (p, transfer) in [(&a, "before-a"), (&b, "before-b")] {
        assert_eq!(
            app.deposit(p, transfer, FIVE_THOUSAND_CHIPS).await,
            StatusCode::NO_CONTENT
        );
    }
    let (_, addr) = app.get("/v1/deposit-address", Some(&a.token)).await;
    let status = app
        .call(
            "PUT",
            "/v1/me/payout",
            Some(&a.token),
            Some(json!({"address": PAYOUT, "auto_withdraw": true})),
        )
        .await
        .0;
    assert_eq!(status, StatusCode::OK);

    let seat = json!({"preset": "ETH 1/2", "buy_in": 100});
    let (s, table) = app.post("/v1/tables/seat", &a.token, seat.clone()).await;
    assert_eq!(s, StatusCode::OK, "{table}");
    let id = table["id"].as_str().expect("table id");
    let (s, result) = app
        .post(
            &format!("/v1/tables/{id}/join"),
            &b.token,
            json!({"buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{result}");
    app.tick(0);

    let drain = |token, draining| {
        app.call(
            "PUT",
            "/v1/admin/drain",
            Some(token),
            Some(json!({"draining": draining})),
        )
    };
    let (s, v) = drain(&a.token, true).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = drain(ADMIN_TOKEN, true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["cash_hands"], 1);
    assert_eq!(v["ready_to_stop"], false);
    for (s, v) in [
        app.get("/v1/deposit-address", Some(&a.token)).await,
        app.post("/v1/tables/seat", &a.token, seat).await,
        app.post(
            &format!("/v1/tables/{id}/rebuy"),
            &a.token,
            json!({"chips": 25}),
        )
        .await,
        app.post(
            "/v1/withdrawals",
            &a.token,
            json!({"asset": "eth", "chips": 100}),
        )
        .await,
        app.call("POST", "/v1/accounts", None, Some(json!({"name": "c"})))
            .await,
    ] {
        assert_error(s, &v, StatusCode::SERVICE_UNAVAILABLE, "draining");
    }
    assert_eq!(m.payroof.calls.load(Ordering::SeqCst), 2);

    let event = deposit_event(
        "evt-during",
        "trf-during",
        addr["reference"].as_str().expect("reference"),
        addr["address"].as_str().expect("address"),
        FIVE_THOUSAND_CHIPS,
    );
    for _ in 0..2 {
        let (s, _, v) = app
            .send(webhook_request(&event, app.now_secs(), "evt-during", true))
            .await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    }
    assert_eq!(app.balance(&a, "eth").await, 9_900);

    let settled = play_hand(app, id, &[&a, &b], Style::Fold).await;
    assert_eq!(settled["table"]["hand_number"], 1);
    app.tick(10_000);
    let (_, table) = app.get(&format!("/v1/tables/{id}"), Some(&a.token)).await;
    assert_eq!(table["table"]["hand_live"], false);
    assert_eq!(table["table"]["hand_number"], 1, "no next deal");
    let (_, v) = app.get("/v1/admin/drain", Some(ADMIN_TOKEN)).await;
    assert_eq!(v["ready_to_stop"], true);
    let seat = table["table"]["you"].as_u64().expect("seat") as usize;
    let stack = table["table"]["seats"][seat]["stack"]
        .as_u64()
        .expect("stack");
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{id}/leave"), &a.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(app.balance(&a, "eth").await, 9_900);
    let (_, v) = app.get("/v1/withdrawals", Some(&a.token)).await;
    assert_eq!(v.as_array().expect("withdrawals").len(), 1);
    assert_eq!(v[0]["status"], "pending", "cash-out queued auto-withdraw");
    assert_eq!(v[0]["chips"], stack - 1);
    assert_eq!(v[0]["fee"], 1);
    let wid = v[0]["id"].as_str().expect("withdrawal id");
    let (s, v) = app
        .call(
            "DELETE",
            &format!("/v1/withdrawals/{wid}"),
            Some(&a.token),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "cancelled");
    assert_eq!(app.balance(&a, "eth").await, 9_900 + stack);
    app.assert_books();

    let (s, v) = drain(ADMIN_TOKEN, false).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["draining"], false);
    let (s, v) = app.get("/v1/deposit-address", Some(&a.token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["address"], addr["address"]);
}

#[tokio::test]
async fn admin_treasury_matches_the_ledger() {
    let m = money_app().await;
    let app = &m.app;
    let p = app.signup("p").await;
    app.deposit(&p, "trf-1", FIVE_THOUSAND_CHIPS).await;
    app.post(
        "/v1/withdrawals",
        &p.token,
        json!({"asset": "eth", "chips": 100, "address": PAYOUT}),
    )
    .await;
    app.tick(0);
    app.post(
        "/v1/tables/seat",
        &p.token,
        json!({"preset": "ETH 1/2", "buy_in": 100}),
    )
    .await;

    let (s, t) = app.get("/v1/admin/treasury", Some(ADMIN_TOKEN)).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(t["invariant_ok"], true);
    let eth = t["assets"]
        .as_array()
        .expect("assets")
        .iter()
        .find(|a| a["asset"] == "eth")
        .expect("eth");
    // Sums are `u128`, hence decimal strings; counts are numbers.
    assert_eq!(eth["deposited"], "5000");
    assert_eq!(eth["holds"], "101");
    assert_eq!(eth["escrow"], "100");
    assert_eq!(eth["balances"], (5_000 - 101 - 100).to_string());
    assert_eq!(eth["withdrawn"], "0");
    assert_eq!(eth["revenue"]["total"], "0");
    assert_eq!(eth["open_withdrawals"], 1);
    assert_eq!(t["withdrawals"]["pending"], 1);
    assert_eq!(t["games"]["tables"], 1);
    let play = t["assets"]
        .as_array()
        .expect("assets")
        .iter()
        .find(|a| a["asset"] == "play")
        .expect("play");
    assert_eq!(play["granted"], "1000");

    let wallet = nlh::chain::tx::parse_private_key(HOT_KEY)
        .expect("key")
        .address();
    assert_eq!(
        t["hot_wallet"]["address"],
        nlh::chain::address::to_lower_hex(&wallet)
    );
    assert_eq!(
        t["hot_wallet"]["balances"]["eth"]["base_units"],
        "5000000000000000000"
    );
    assert_eq!(t["hot_wallet"]["balances"]["eth"]["chips"], "5000000");

    let (s, list) = app
        .get("/v1/admin/withdrawals?status=pending", Some(ADMIN_TOKEN))
        .await;
    assert_eq!(s, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().expect("list").len(), 1);
    let (_, none) = app
        .get("/v1/admin/withdrawals?status=confirmed", Some(ADMIN_TOKEN))
        .await;
    assert!(none.as_array().expect("list").is_empty());
    let (s, v) = app
        .get("/v1/admin/withdrawals?status=weird", Some(ADMIN_TOKEN))
        .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");
}

#[tokio::test]
async fn readiness_follows_the_database_and_the_chain() {
    let m = money_app().await;
    let (s, v) = m.app.get("/readyz", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(m.rpc.calls.load(Ordering::SeqCst) >= 1);

    // An unreachable node: not ready, but still alive.
    let payroof = payroof_mock(std::time::Duration::ZERO).await;
    let down = App::new(
        &money_config(&payroof.url, "http://127.0.0.1:1"),
        &secrets(true),
    );
    let (s, v) = down.get("/readyz", None).await;
    assert_error(s, &v, StatusCode::SERVICE_UNAVAILABLE, "not_ready");
    let (s, v) = down.get("/healthz", None).await;
    assert_eq!((s, v["status"].as_str()), (StatusCode::OK, Some("ok")));
}

/// Safeguards as shipped: the deposit must be played through, no delays.
const PLAYTHROUGH_ONLY: &str =
    "[withdrawals]\nplaythrough_bps = 10000\ndelay_secs = 0\nnew_address_delay_secs = 0\n";

async fn me(app: &App, p: &Player) -> serde_json::Value {
    let (s, v) = app.get("/v1/me", Some(&p.token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

#[tokio::test]
async fn deposits_are_locked_until_played_and_winnings_are_free() {
    let m = money_app_with(PLAYTHROUGH_ONLY).await;
    let app = &m.app;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for (p, id) in [(&a, "trf-a"), (&b, "trf-b")] {
        assert_eq!(
            app.deposit(p, id, FIVE_THOUSAND_CHIPS).await,
            StatusCode::NO_CONTENT
        );
    }
    // Everything just deposited is locked; play chips have no lock.
    let v = me(app, &a).await;
    assert_eq!(v["withdrawable"], json!({"eth": 0}), "{v}");
    assert_eq!(v["locked"], json!({"eth": 5000}), "{v}");
    let ask = |chips: u64| json!({"asset": "eth", "chips": chips, "address": PAYOUT});
    let (s, v) = app.post("/v1/withdrawals", &a.token, ask(100)).await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "withdrawal_locked");
    let message = v["message"].as_str().expect("message");
    assert!(
        message.contains("only 0 chips") && message.contains("5000 locked chips"),
        "{message}"
    );
    assert_eq!(app.balance(&a, "eth").await, 5_000, "nothing was held");

    // Both put 200 chips into the pot, then leave.
    app.tick(0);
    let mut table = String::new();
    for p in [&a, &b] {
        let (s, v) = app
            .post(
                "/v1/tables/seat",
                &p.token,
                json!({"preset": "ETH 1/2", "buy_in": 200}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        table = v["id"].as_str().expect("id").to_owned();
    }
    play_hand(app, &table, &[&a, &b], Style::AllIn).await;
    for p in [&a, &b] {
        // The loser was already cashed out and is no longer seated.
        app.post_empty(&format!("/v1/tables/{table}/leave"), &p.token)
            .await;
    }
    // 200 of 5000 played: 4800 stay locked, whatever was won on top is free.
    let mut won = 0;
    for p in [&a, &b] {
        let v = me(app, p).await;
        let balance = v["balances"]["eth"].as_u64().expect("balance");
        assert_eq!(v["locked"]["eth"], 4800, "{v}");
        let free = v["withdrawable"]["eth"].as_u64().expect("withdrawable");
        assert_eq!(free, balance - 4800, "{v}");
        won += free;
        // One chip more than withdrawable (the fee is on top) is refused.
        let (s, v) = app
            .post("/v1/withdrawals", &p.token, ask(free.max(10)))
            .await;
        assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "withdrawal_locked");
        if free > 11 {
            let (s, w) = app.post("/v1/withdrawals", &p.token, ask(free - 1)).await;
            assert_eq!(s, StatusCode::CREATED, "{w}");
            assert_eq!(me(app, p).await["withdrawable"]["eth"], 0);
        }
    }
    assert!(won > 0, "the pot minus rake went to someone");
    app.assert_books();
}

#[tokio::test]
async fn tournament_entries_count_as_turnover_when_play_starts() {
    let m = money_app_with(PLAYTHROUGH_ONLY).await;
    let app = &m.app;
    let owner = app.signup("o").await;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for (p, id) in [(&a, "trf-a"), (&b, "trf-b")] {
        app.deposit(p, id, FIVE_THOUSAND_CHIPS).await;
    }
    let (s, t) = app
        .post(
            "/v1/tournaments",
            &owner.token,
            json!({
                "name": "eth", "asset": "eth", "entry_fee": 100, "min_entrants": 2,
                "max_entrants": 3, "starting_stack": 1500, "level_secs": 60,
                "blinds": [[10,20],[20,40]], "payouts_bps": [10000],
            }),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().expect("id").to_owned();
    let fee = t["tournament"]["config"]["fee"].as_u64().expect("fee");
    for p in [&a, &b] {
        app.post_empty(&format!("/v1/tournaments/{id}/register"), &p.token)
            .await;
    }
    let turnover = |p: &Player| {
        app.state
            .store()
            .with_read(|tx| tx.playthrough(&p.id.to_string(), "eth"))
            .expect("playthrough")
            .turnover
    };
    assert_eq!(turnover(&a), 0, "registering alone is no play");
    let (s, v) = app
        .post_empty(&format!("/v1/tournaments/{id}/start"), &owner.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // The whole entry, fee included, counts once play starts.
    for p in [&a, &b] {
        assert_eq!(turnover(p), 100 + fee);
        // Of the 5000 deposited the entry is staked, the rest is still locked.
        let v = me(app, p).await;
        assert_eq!(v["balances"]["eth"], 5000 - 100 - fee, "{v}");
        assert_eq!(v["withdrawable"]["eth"], 0, "{v}");
    }
    app.assert_books();
}

#[tokio::test]
async fn withdrawals_wait_for_their_delays() {
    let m = money_app_with(
        "[withdrawals]\nplaythrough_bps = 0\ndelay_secs = 600\nnew_address_delay_secs = 86400\n",
    )
    .await;
    let app = &m.app;
    let a = app.signup("a").await;
    app.deposit(&a, "trf-a", FIVE_THOUSAND_CHIPS).await;
    let ask = || json!({"asset": "eth", "chips": 100, "address": PAYOUT});
    let (s, w) = app.post("/v1/withdrawals", &a.token, ask()).await;
    assert_eq!(s, StatusCode::CREATED, "{w}");
    let created = w["created_at"].as_u64().expect("created_at");
    assert_eq!(w["available_at"], created + 86_400_000, "{w}");
    let due = |at: u64| {
        app.state
            .store()
            .with_read(|tx| tx.pending_withdrawals(31337, 10, at))
            .expect("pending")
            .len()
    };
    assert_eq!(due(created + 600_000), 0, "the plain delay is not enough");
    assert_eq!(due(created + 86_400_000), 1);

    // Cancelling while it waits refunds it.
    let id = w["id"].as_str().expect("id").to_owned();
    let (s, c) = app
        .call(
            "DELETE",
            &format!("/v1/withdrawals/{id}"),
            Some(&a.token),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{c}");
    assert_eq!(app.balance(&a, "eth").await, 5_000);
    assert_eq!(due(created + 86_400_000), 0);

    // A day later the address is known: only the plain delay applies.
    app.clock.advance(86_400_001);
    let (s, w) = app.post("/v1/withdrawals", &a.token, ask()).await;
    assert_eq!(s, StatusCode::CREATED, "{w}");
    assert_eq!(
        w["available_at"].as_u64().expect("available_at"),
        w["created_at"].as_u64().expect("created_at") + 600_000
    );
    app.assert_books();
}
