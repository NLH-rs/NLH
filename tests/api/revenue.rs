//! House revenue: cash-game rake, tournament fees, withdrawal fees, the
//! revenue endpoints, the treasury invariant and rejected deposits.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

/// A user table with a 10 chip big blind and a wide buy-in range.
fn table_body() -> Value {
    json!({
        "name": "rake", "asset": "play", "seats": 6, "small_blind": 5, "big_blind": 10,
        "min_buy_in": 100, "max_buy_in": 1000,
    })
}

async fn open_table(app: &App, owner: &Player, players: &[&Player], buy_in: u64) -> String {
    let (s, v) = app.post("/v1/tables", &owner.token, table_body()).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id = v["id"].as_str().expect("id").to_owned();
    for p in players {
        let (s, v) = app
            .post(
                &format!("/v1/tables/{id}/join"),
                &p.token,
                json!({"buy_in": buy_in}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    id
}

fn stacks(v: &Value) -> u64 {
    v["table"]["seats"]
        .as_array()
        .expect("seats")
        .iter()
        .filter(|s| !s.is_null())
        .map(|s| s["stack"].as_u64().expect("stack"))
        .sum()
}

#[tokio::test]
async fn rake_is_capped_taken_from_the_pot_and_booked_as_revenue() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = open_table(&app, &a, &[&a, &b], 500).await;

    // The rake is part of the table configuration, in the table view and the lobby.
    let (_, v) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(
        v["table"]["config"]["rake"],
        json!({"bps": 500, "cap": 30, "no_flop_no_drop": true}),
        "5% capped at 3 big blinds"
    );
    let (_, list) = app.get("/v1/tables", None).await;
    let line = list
        .as_array()
        .expect("list")
        .iter()
        .find(|t| t["id"] == table.as_str())
        .expect("listed");
    assert_eq!(line["rake"]["bps"], 500);
    assert_eq!(line["rake"]["cap"], 30);

    // Both shove: the pot is 1000, 5% would be 50, the cap makes it 30.
    let v = play_hand(&app, &table, &[&a, &b], Style::AllIn).await;
    assert_eq!(v["table"]["hand"]["rake"], 30);
    assert_eq!(v["table"]["hand"]["pots"][0]["rake"], 30);
    let awarded: u64 = v["table"]["hand"]["payouts"]
        .as_array()
        .expect("payouts")
        .iter()
        .map(|p| p.as_u64().expect("payout"))
        .sum();
    assert_eq!(awarded, 970, "winners receive the pot minus the rake");
    assert_eq!(app.revenue("play", "rake").await, 30);
    assert_eq!(app.revenue("play", "total").await, 30);

    // Chips are conserved: wallets + table + house revenue == what was issued.
    let wallets = app.balance(&a, "play").await + app.balance(&b, "play").await;
    assert_eq!(u128::from(wallets + stacks(&v)) + 30, 20_000);
    app.assert_books();

    // The treasury reports it per asset.
    let (s, t) = app.get("/v1/admin/treasury", Some(ADMIN_TOKEN)).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let play = &t["assets"][0];
    assert_eq!(play["asset"], "play");
    assert_eq!(play["revenue"]["rake"], "30");
    assert_eq!(play["revenue"]["tournament_fee"], "0");
    assert_eq!(play["revenue"]["withdrawal_fee"], "0");
    assert_eq!(play["revenue"]["total"], "30");
    assert_eq!(t["invariant_ok"], true);
}

#[tokio::test]
async fn nothing_is_raked_when_the_hand_ends_before_the_flop() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = open_table(&app, &a, &[&a, &b], 500).await;
    let v = play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    assert_eq!(v["table"]["hand"]["rake"], 0);
    assert_eq!(v["table"]["hand"]["board"], json!([]));
    assert_eq!(app.revenue("play", "rake").await, 0);
    assert_eq!(stacks(&v), 1000, "nothing left the table");
    app.assert_books();
}

#[tokio::test]
async fn clients_cannot_set_the_rake_and_presets_may_override_it() {
    let extra = r#"
[[lobby.cash]]
name = "free"
asset = "play"
seats = 6
small_blind = 1
big_blind = 2
min_buy_in = 40
max_buy_in = 200
rake_bps = 0
[[lobby.cash]]
name = "uncapped"
asset = "play"
seats = 6
small_blind = 1
big_blind = 2
min_buy_in = 40
max_buy_in = 200
rake_bps = 1000
rake_cap_big_blinds = 0
"#;
    let app = App::play(extra);
    app.tick(0);
    let (_, list) = app.get("/v1/tables", None).await;
    let rake_of = |name: &str| {
        list.as_array()
            .expect("list")
            .iter()
            .find(|t| t["lobby"] == name)
            .unwrap_or_else(|| panic!("{name} listed"))["rake"]
            .clone()
    };
    assert_eq!(
        rake_of("PLAY 1/2"),
        json!({"bps": 500, "cap": 6, "no_flop_no_drop": true})
    );
    assert_eq!(
        rake_of("free"),
        json!({"bps": 0, "cap": 6, "no_flop_no_drop": true})
    );
    assert_eq!(
        rake_of("uncapped"),
        json!({"bps": 1000, "cap": 0, "no_flop_no_drop": true}),
        "0 means no cap"
    );

    let a = app.signup("a").await;
    for field in [("rake", json!({"bps": 0})), ("rake_bps", json!(0))] {
        let mut body = table_body();
        body[field.0] = field.1;
        let (s, v) = app.post("/v1/tables", &a.token, body).await;
        assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
    }
    // A table created through the API always gets the server default.
    let (_, v) = app.post("/v1/tables", &a.token, table_body()).await;
    assert_eq!(v["table"]["config"]["rake"]["bps"], 500);
}

fn mtt(entry_fee: u64, max: u64) -> Value {
    json!({
        "name": "fees", "asset": "play", "entry_fee": entry_fee, "min_entrants": 2,
        "max_entrants": max, "starting_stack": 1500, "level_secs": 60,
        "blinds": [[10,20],[20,40],[40,80]], "payouts_bps": [10000],
    })
}

#[tokio::test]
async fn tournament_fee_is_charged_on_top_refunded_and_booked_at_the_start() {
    let app = App::play("");
    let (owner, b, c) = (
        app.signup("o").await,
        app.signup("b").await,
        app.signup("c").await,
    );
    // fee = floor(55 * 10%) = 5, derived by the server; clients cannot set it.
    let mut forged = mtt(55, 3);
    forged["fee"] = json!(0);
    let (s, v) = app.post("/v1/tournaments", &owner.token, forged).await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
    let (s, t) = app.post("/v1/tournaments", &owner.token, mtt(55, 3)).await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    assert_eq!(t["tournament"]["config"]["entry_fee"], 55);
    assert_eq!(t["tournament"]["config"]["fee"], 5);
    let id = t["id"].as_str().expect("id").to_owned();
    let (_, list) = app.get("/v1/tournaments", None).await;
    assert_eq!(
        (list[0]["entry_fee"].as_u64(), list[0]["fee"].as_u64()),
        (Some(55), Some(5))
    );

    // Registering debits entry fee + fee into escrow; unregistering refunds both.
    let path = |action: &str| format!("/v1/tournaments/{id}/{action}");
    app.post_empty(&path("register"), &b.token).await;
    app.post_empty(&path("register"), &c.token).await;
    assert_eq!(app.balance(&b, "play").await, 10_000 - 60);
    let (_, t) = app.get(&format!("/v1/tournaments/{id}"), None).await;
    assert_eq!(
        t["tournament"]["prize_pool"], 110,
        "fees are not in the prize pool"
    );
    app.assert_books();
    let (s, _) = app.post_empty(&path("unregister"), &c.token).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(app.balance(&c, "play").await, 10_000);
    assert_eq!(
        app.revenue("play", "tournament_fee").await,
        0,
        "nothing before the start"
    );
    app.post_empty(&path("register"), &c.token).await;

    // The start moves the fees from escrow to revenue; the prize pool stays.
    let (s, v) = app.post_empty(&path("start"), &owner.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(app.revenue("play", "tournament_fee").await, 10);
    assert_eq!(app.revenue("play", "total").await, 10);
    let escrow = app
        .state
        .store()
        .with_read(|tx| tx.escrow(&id))
        .expect("escrow");
    assert_eq!(escrow, 110);
    app.assert_books();

    // A cancelled tournament never took its fees.
    let (_, t) = app.post("/v1/tournaments", &owner.token, mtt(100, 4)).await;
    let cancel_id = t["id"].as_str().expect("id").to_owned();
    app.post_empty(&format!("/v1/tournaments/{cancel_id}/register"), &b.token)
        .await;
    assert_eq!(app.balance(&b, "play").await, 10_000 - 60 - 110);
    let (s, _) = app
        .post_empty(&format!("/v1/tournaments/{cancel_id}/cancel"), &owner.token)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(app.balance(&b, "play").await, 10_000 - 60);
    assert_eq!(app.revenue("play", "tournament_fee").await, 10);
    app.assert_books();
}

#[tokio::test]
async fn lobby_templates_state_their_own_fee() {
    let extra = r#"
[[lobby.tournaments]]
name = "HU 100+7"
asset = "play"
entry_fee = 100
fee = 7
min_entrants = 2
max_entrants = 2
starting_stack = 200
level_secs = 5
blinds = [[10,20],[20,40]]
payouts_bps = [10000]
"#;
    let app = App::play(extra);
    app.tick(0);
    let (_, list) = app.get("/v1/tournaments", None).await;
    assert_eq!(
        (list[0]["entry_fee"].as_u64(), list[0]["fee"].as_u64()),
        (Some(100), Some(7))
    );
    let id = list[0]["id"].as_str().expect("id").to_owned();
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for p in [&a, &b] {
        app.post_empty(&format!("/v1/tournaments/{id}/register"), &p.token)
            .await;
    }
    assert_eq!(app.balance(&a, "play").await, 10_000 - 107);
    assert_eq!(app.revenue("play", "tournament_fee").await, 14);
    app.assert_books();
}

#[tokio::test]
async fn api_tournaments_must_have_increasing_blinds() {
    let app = App::play("");
    let owner = app.signup("o").await;
    for blinds in [
        json!([[10, 20], [10, 20]]),
        json!([[10, 20], [5, 40]]),
        json!([[10, 20], [20, 20]]),
        json!([[20, 20]]),
        json!([]),
    ] {
        let mut body = mtt(10, 4);
        body["blinds"] = blinds.clone();
        let (s, v) = app.post("/v1/tournaments", &owner.token, body).await;
        assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_config");
        assert!(
            v["message"].as_str().expect("message").contains("blind"),
            "{blinds}: {v}"
        );
    }
    let mut ok = mtt(10, 4);
    ok["blinds"] = json!([[10, 20], [10, 40], [25, 50]]);
    let (s, v) = app.post("/v1/tournaments", &owner.token, ok).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[tokio::test]
async fn admin_revenue_endpoint_filters_and_is_protected() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = open_table(&app, &a, &[&a, &b], 500).await;
    app.clock.advance(5_000);
    let before = app.clock.now();
    play_hand(&app, &table, &[&a, &b], Style::AllIn).await;

    let (s, v) = app.get("/v1/admin/revenue", None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = app.get("/v1/admin/revenue", Some(&a.token)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = app
        .get("/v1/admin/revenue?asset=nope", Some(ADMIN_TOKEN))
        .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");

    let (s, v) = app.get("/v1/admin/revenue", Some(ADMIN_TOKEN)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["since"], Value::Null);
    assert_eq!(
        v["assets"],
        json!([{"asset": "play", "rake": "30", "tournament_fee": "0", "withdrawal_fee": "0", "total": "30"}])
    );
    let (_, v) = app
        .get(
            &format!("/v1/admin/revenue?since={before}"),
            Some(ADMIN_TOKEN),
        )
        .await;
    assert_eq!(v["assets"][0]["total"], "30");
    assert_eq!(v["since"], before);
    let (_, v) = app
        .get(
            &format!("/v1/admin/revenue?asset=play&since={}", app.clock.now() + 1),
            Some(ADMIN_TOKEN),
        )
        .await;
    assert_eq!(v["assets"][0]["total"], "0", "nothing after the hand");
}

#[tokio::test]
async fn eth_rake_and_withdrawal_fees_keep_the_treasury_balanced() {
    let m = money_app().await;
    let app = &m.app;
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for (p, id) in [(&a, "trf-a"), (&b, "trf-b")] {
        assert_eq!(
            app.deposit(p, id, "5000000000000000").await,
            StatusCode::NO_CONTENT
        );
    }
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
    // The pot is 400 chips; 5% is 20, capped at 3 x 2 = 6.
    play_hand(app, &table, &[&a, &b], Style::AllIn).await;
    assert_eq!(app.revenue("eth", "rake").await, 6);
    app.assert_books();

    // Withdrawal fees are booked when the withdrawal confirms, not before.
    let (s, w) = app
        .post(
            "/v1/withdrawals",
            &a.token,
            json!({"asset": "eth", "chips": 100, "address": "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{w}");
    let wid = w["id"].as_str().expect("id").to_owned();
    assert_eq!(app.revenue("eth", "withdrawal_fee").await, 0);
    let (s, w2) = app
        .post(
            "/v1/withdrawals",
            &b.token,
            json!({"asset": "eth", "chips": 50, "address": "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{w2}");
    let failing = w2["id"].as_str().expect("id").to_owned();
    let at = app.clock.now();
    app.state
        .store()
        .with_tx(|tx| {
            tx.mark_signed(&wid, 0, &[1], "0x01", at)?;
            tx.mark_broadcast(&wid, at)?;
            tx.mark_confirmed(&wid, 5, at)?;
            tx.mark_signed(&failing, 1, &[2], "0x02", at)?;
            tx.mark_failed(&failing, "reverted", at)
        })
        .expect("payout lifecycle");
    assert_eq!(
        app.revenue("eth", "withdrawal_fee").await,
        1,
        "only the confirmed withdrawal's fee is revenue; the failed one was refunded"
    );
    assert_eq!(app.revenue("eth", "total").await, 7);
    let (_, t) = app.get("/v1/admin/treasury", Some(ADMIN_TOKEN)).await;
    assert_eq!(t["invariant_ok"], true, "{t}");
    let eth = t["assets"]
        .as_array()
        .expect("assets")
        .iter()
        .find(|x| x["asset"] == "eth")
        .expect("eth");
    assert_eq!(
        eth["withdrawn"], "100",
        "chips sent on chain, without the fee"
    );
    assert_eq!(eth["holds"], "0");
    assert_eq!(
        eth["revenue"],
        json!({"rake": "6", "tournament_fee": "0", "withdrawal_fee": "1", "total": "7"})
    );
    // deposited == balances + escrow + holds + withdrawn + revenue
    let n = |k: &str| eth[k].as_str().expect(k).parse::<u128>().expect("number");
    assert_eq!(
        n("deposited"),
        n("balances") + n("escrow") + n("holds") + n("withdrawn") + 7
    );
    app.assert_books();
}

#[tokio::test]
async fn a_deposit_that_would_overflow_the_balance_is_recorded_as_rejected() {
    let m = money_app().await;
    let app = &m.app;
    let p = app.signup("p").await;
    // i64::MAX chips of 1e12 wei each, then one more chip.
    assert_eq!(
        app.deposit(&p, "trf-max", "9223372036854775807000000000000")
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.balance(&p, "eth").await, i64::MAX as u64);
    // 204: the event is stored, so retrying could never help.
    assert_eq!(
        app.deposit(&p, "trf-over", "1000000000000").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.balance(&p, "eth").await,
        i64::MAX as u64,
        "nothing credited"
    );
    // A redelivery stays a no-op.
    assert_eq!(
        app.deposit(&p, "trf-over", "1000000000000").await,
        StatusCode::NO_CONTENT
    );

    let (_, receipts) = app.get("/v1/deposits", Some(&p.token)).await;
    assert_eq!(receipts.as_array().expect("receipts").len(), 2);
    assert_eq!(receipts[0]["transfer"], "trf-over");
    assert_eq!(receipts[0]["status"], "rejected");
    assert_eq!(receipts[0]["chips"], 0);
    assert_eq!(receipts[0]["amount"], "1000000000000");
    assert!(
        receipts[0]["reason"]
            .as_str()
            .expect("reason")
            .contains("overflow")
    );
    assert_eq!(receipts[1]["status"], "credited");
    assert_eq!(receipts[1]["reason"], Value::Null);

    // Visible to the admin, by default and by status.
    let (s, rejected) = app.get("/v1/admin/deposits", Some(ADMIN_TOKEN)).await;
    assert_eq!(s, StatusCode::OK, "{rejected}");
    assert_eq!(rejected.as_array().expect("list").len(), 1);
    assert_eq!(rejected[0]["transfer"], "trf-over");
    let (_, credited) = app
        .get("/v1/admin/deposits?status=credited", Some(ADMIN_TOKEN))
        .await;
    assert_eq!(credited.as_array().expect("list").len(), 1);
    let (s, v) = app
        .get("/v1/admin/deposits?status=weird", Some(ADMIN_TOKEN))
        .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");
    let (s, v) = app.get("/v1/admin/deposits", None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");

    let (_, t) = app.get("/v1/admin/treasury", Some(ADMIN_TOKEN)).await;
    let eth = t["assets"]
        .as_array()
        .expect("assets")
        .iter()
        .find(|x| x["asset"] == "eth")
        .expect("eth");
    assert_eq!(eth["rejected_deposits"], 1);
    assert_eq!(eth["rejected_base_units"], "1000000000000");
    assert_eq!(t["invariant_ok"], true);
    app.assert_books();
}

#[tokio::test]
async fn admin_series_buckets_revenue_and_players_and_validates_its_query() {
    let app = App::play("");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let table = open_table(&app, &a, &[&a, &b], 500).await;
    play_hand(&app, &table, &[&a, &b], Style::AllIn).await;

    let (s, v) = app.get("/v1/admin/series", None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = app.get("/v1/admin/series", Some(&a.token)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    for bad in ["period=1y", "mode=fake", "asset=nope"] {
        let (s, v) = app
            .get(&format!("/v1/admin/series?{bad}"), Some(ADMIN_TOKEN))
            .await;
        assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");
    }

    let (s, v) = app.get("/v1/admin/series?x=1", Some(ADMIN_TOKEN)).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "invalid_query");

    let (s, v) = app.get("/v1/admin/series", Some(ADMIN_TOKEN)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["period"], "7d");
    assert_eq!(v["bucket_ms"], 86_400_000);
    assert_eq!(
        v["to"].as_u64().unwrap() - v["from"].as_u64().unwrap(),
        7 * 86_400_000
    );
    assert_eq!(
        v["previous_from"].as_u64().unwrap() + 7 * 86_400_000,
        v["from"]
    );
    let play = v["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["asset"] == "play")
        .expect("play asset");
    assert_eq!(play["revenue"]["total"], "30");
    assert_eq!(play["revenue"]["previous"], "0");
    assert_eq!(play["rake"], "30");
    // The hand was played in the last bucket (now).
    let buckets = play["revenue"]["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 7);
    assert_eq!(buckets[6], "30");
    assert_eq!(v["players"]["registered"], 2);
    assert_eq!(v["players"]["new"]["total"], 2);
    assert_eq!(v["players"]["active"]["total"], 2);

    // Filters and the other periods.
    let (_, v) = app
        .get("/v1/admin/series?period=24h&mode=play", Some(ADMIN_TOKEN))
        .await;
    assert_eq!(v["bucket_ms"], 3_600_000);
    assert_eq!(v["assets"].as_array().unwrap().len(), 1);
    let (_, v) = app
        .get("/v1/admin/series?period=all&asset=play", Some(ADMIN_TOKEN))
        .await;
    assert_eq!(v["previous_from"], v["from"]);
    assert_eq!(v["assets"][0]["revenue"]["previous"], Value::Null);
    assert_eq!(v["assets"][0]["revenue"]["total"], "30");
    let (_, v) = app
        .get("/v1/admin/series?mode=real", Some(ADMIN_TOKEN))
        .await;
    assert!(
        v["assets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["asset"] != "play")
    );
}
