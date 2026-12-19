//! Tournaments: registration, lobby templates, play to completion, prizes.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

fn mtt(name: &str, fee: u64, min: u64, max: u64) -> Value {
    json!({
        "name": name, "asset": "play", "entry_fee": fee, "min_entrants": min,
        "max_entrants": max, "starting_stack": 1500, "level_secs": 5,
        "blinds": [[10,20],[20,40],[40,80],[80,160],[160,320],[320,640],[640,1280]],
        "payouts_bps": [5000, 3000, 2000],
    })
}

#[tokio::test]
async fn spectator_tournament_discovery_searches_and_pages_only_running_tables() {
    let app = App::play("");
    let owner = app.signup("owner").await;
    let mut id = String::new();
    for name in ["Friday Cup", "Friday Qualifier"] {
        let (status, value) = app
            .post("/v1/tournaments", &owner.token, mtt(name, 100, 2, 10))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{value}");
        if name == "Friday Cup" {
            id = value["id"].as_str().unwrap().to_owned();
        }
    }
    let path = "/v1/tournaments/discover?money=play&q=FRIDAY&limit=1";
    let (_, empty) = app.get(path, None).await;
    assert_eq!(empty, json!({"items": [], "next": null}));
    for i in 0..10 {
        let player = app.signup(&format!("entrant {i}")).await;
        let (status, value) = app
            .post_empty(&format!("/v1/tournaments/{id}/register"), &player.token)
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
    }
    let (status, first) = app.get(path, None).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["items"][0]["tournament"], id);
    assert_eq!(first["items"][0]["name"], "Friday Cup");
    assert_eq!(first["items"][0]["id"], 0);
    let cursor = first["next"].as_str().unwrap();
    let (_, second) = app.get(&format!("{path}&after={cursor}"), None).await;
    assert_eq!(second["items"][0]["id"], 1);
    assert!(second["next"].is_null());
    let (_, exact) = app
        .get(
            &format!("/v1/tournaments/discover?scope={id}&q=table+2"),
            None,
        )
        .await;
    assert_eq!(exact, second);
    let (_, found) = app
        .get(
            &format!("/v1/tournaments/discover?scope={id}&q=ENTRANT+3"),
            None,
        )
        .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["matched_players"], json!(["entrant 3"]));
    let table_no = found["items"][0]["id"].as_u64().unwrap();
    let (status, found_table) = app
        .get(&format!("/v1/tournaments/{id}/tables/{table_no}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{found_table}");
    assert!(
        found_table["table"]["seats"]
            .as_array()
            .unwrap()
            .iter()
            .any(|seat| seat["player"]
                .as_str()
                .is_some_and(|player| found_table["names"][player] == "entrant 3"))
    );
    let (status, table) = app
        .get(&format!("/v1/tournaments/{id}/tables/1"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{table}");
}

#[tokio::test]
async fn deploy_drain_finishes_running_tournaments_but_keeps_registrations_refundable() {
    let app = App::play("[tournaments]\ninactivity_timeout_secs = 25");
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let mut paths = Vec::new();
    for (name, max) in [("Running", 2), ("Registering", 4)] {
        let mut req = mtt(name, 100, 2, max);
        req["blinds"] = json!([[100, 200]]);
        req["payouts_bps"] = json!([10_000]);
        let (s, v) = app.post("/v1/tournaments", &a.token, req).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        paths.push(format!("/v1/tournaments/{}", v["id"].as_str().expect("id")));
    }
    let [running, registering] = paths.as_slice() else {
        unreachable!()
    };
    for (path, p) in [(running, &a), (running, &b), (registering, &a)] {
        let (s, v) = app.post_empty(&format!("{path}/register"), &p.token).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    assert_eq!(app.balance(&a, "play").await, 9_780);
    let (s, v) = app
        .call(
            "PUT",
            "/v1/admin/drain",
            Some(ADMIN_TOKEN),
            Some(json!({"draining": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["running_tournaments"], 1);
    assert_eq!(v["ready_to_stop"], false);
    for (s, v) in [
        app.post_empty(&format!("{registering}/register"), &b.token)
            .await,
        app.post_empty(&format!("{registering}/start"), &a.token)
            .await,
        app.post("/v1/tournaments", &a.token, mtt("No new events", 100, 2, 4))
            .await,
    ] {
        assert_error(s, &v, StatusCode::SERVICE_UNAVAILABLE, "draining");
    }
    let (s, v) = app
        .post_empty(&format!("{registering}/unregister"), &a.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["tournament"]["phase"], "registering");
    assert_eq!(app.balance(&a, "play").await, 9_890, "full entry refund");

    app.tick(1_000);
    let (s, v) = app.get(running, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["tournament"]["tables"][0]["hand_live"], true);
    for _ in 0..4 {
        app.tick(10_000);
    }
    let (_, v) = app.get(running, None).await;
    assert_eq!(v["tournament"]["phase"], "finished");
    let (_, v) = app.get("/v1/admin/drain", Some(ADMIN_TOKEN)).await;
    assert_eq!(v["ready_to_stop"], true);
    assert_eq!(
        app.balance(&a, "play").await + app.balance(&b, "play").await,
        19_980
    );
    app.assert_books();
}

/// Ticks and plays random legal actions through the API until the tournament
/// finishes. Also checks that actions at one table do not make revisions at
/// another table stale.
pub(crate) async fn play_tournament(
    app: &App,
    id: &str,
    players: &[Player],
    rng: &mut Rng,
) -> Value {
    let mut independence_checked = false;
    // Table revisions only grow, so clients can order the views they get.
    let mut last_revision: std::collections::BTreeMap<u64, u64> = Default::default();
    for _ in 0..30_000 {
        app.tick(1_100);
        let (s, ov) = app.get(&format!("/v1/tournaments/{id}"), None).await;
        assert_eq!(s, StatusCode::OK, "{ov}");
        if ov["tournament"]["phase"] == "finished" {
            return ov;
        }
        // (table id, revision, actor token, legal) for every table waiting on a player.
        let mut waiting = Vec::new();
        for t in ov["tournament"]["tables"].as_array().expect("tables") {
            if t["hand_live"] != true {
                continue;
            }
            let tid = t["id"].as_u64().expect("table id");
            let (s, tv) = app
                .get(&format!("/v1/tournaments/{id}/tables/{tid}"), None)
                .await;
            if s != StatusCode::OK {
                continue;
            }
            let revision = tv["revision"].as_u64().expect("revision");
            let seated = tv["table"]["seats"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| !s.is_null())
                .count();
            assert_eq!(
                tv["names"].as_object().unwrap().len(),
                seated,
                "only this table's names"
            );
            let seen = last_revision.entry(tid).or_insert(0);
            assert!(
                revision >= *seen,
                "table {tid} revision went back: {seen} -> {revision}"
            );
            *seen = revision;
            let hand = &tv["table"]["hand"];
            let Some(actor) = hand["actor"].as_u64() else {
                continue;
            };
            let who = tv["table"]["seats"][actor as usize]["player"]
                .as_str()
                .expect("player");
            let p = players
                .iter()
                .find(|p| p.id.to_string() == who)
                .expect("ours");
            waiting.push((
                tid,
                tv["revision"].clone(),
                p.token.clone(),
                hand["legal"].clone(),
            ));
        }
        if waiting.len() >= 2 && !independence_checked {
            independence_checked = true;
            let (t1, r1, k1, l1) = waiting[0].clone();
            let (t2, r2, k2, l2) = waiting[1].clone();
            let act = |tid: u64, rev: Value, tok: String, legal: Value, rng: &mut Rng| {
                let body = json!({"revision": rev, "action": random_action(rng, &legal)});
                (
                    format!("/v1/tournaments/{id}/tables/{tid}/actions"),
                    tok,
                    body,
                )
            };
            let (p2, k2, b2) = act(t2, r2, k2, l2, rng);
            let (s, v) = app.post(&p2, &k2, b2).await;
            assert_eq!(s, StatusCode::OK, "{v}");
            // Table 1 did not move: its old revision is still good...
            let (p1, k1x, b1) = act(t1, r1.clone(), k1.clone(), l1.clone(), rng);
            let (s, v) = app.post(&p1, &k1x, b1).await;
            assert_eq!(s, StatusCode::OK, "{v}");
            // ...and reusing it afterwards is stale.
            let (p1, k1x, b1) = act(t1, r1, k1, l1, rng);
            let (s, v) = app.post(&p1, &k1x, b1).await;
            assert!(s == StatusCode::CONFLICT, "{s} {v}");
            continue;
        }
        for (tid, rev, token, legal) in waiting {
            let body = json!({"revision": rev, "action": random_action(rng, &legal)});
            let (s, v) = app
                .post(
                    &format!("/v1/tournaments/{id}/tables/{tid}/actions"),
                    &token,
                    body,
                )
                .await;
            // A table can vanish when an earlier action in this round finished
            // the tournament or rebalanced the field.
            assert!(
                s == StatusCode::OK || s == StatusCode::CONFLICT || s == StatusCode::NOT_FOUND,
                "{s} {v}"
            );
        }
    }
    panic!("tournament did not finish");
}

#[tokio::test]
async fn twenty_player_mtt_plays_to_completion_and_pays_prizes() {
    let app = App::play("");
    let owner = app.signup("owner").await;
    let mut players = Vec::new();
    for i in 0..20 {
        players.push(app.signup(&format!("p{i}")).await);
    }
    let (s, created) = app
        .post("/v1/tournaments", &owner.token, mtt("Big 20", 100, 2, 20))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["tournament"]["phase"], "registering");

    for (i, p) in players.iter().enumerate() {
        let (s, v) = app
            .post_empty(&format!("/v1/tournaments/{id}/register"), &p.token)
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(
            v["tournament"]["entrants"]
                .as_array()
                .expect("entrants")
                .len(),
            i + 1
        );
        // Registration debits the entry fee plus the 10% house fee ("100+10").
        assert_eq!(app.balance(p, "play").await, 9_890);
    }
    let (_, ov) = app
        .get(&format!("/v1/tournaments/{id}"), Some(&players[0].token))
        .await;
    assert_eq!(ov["tournament"]["phase"], "running", "starts when full");
    assert_eq!(
        ov["tournament"]["tables"].as_array().expect("tables").len(),
        3
    );
    assert_eq!(ov["tournament"]["prize_pool"], 2_000);
    assert!(ov["tournament"]["your_table"].is_u64());
    assert_eq!(ov["names"].as_object().expect("names").len(), 20);
    let (s, v) = app
        .post_empty(&format!("/v1/tournaments/{id}/register"), &owner.token)
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "wrong_phase");
    app.assert_books();

    let done = play_tournament(&app, &id, &players, &mut Rng::new(42)).await;
    let standings = done["tournament"]["standings"]
        .as_array()
        .expect("standings");
    assert_eq!(standings.len(), 20);
    let mut places: Vec<u64> = standings
        .iter()
        .map(|s| s["place"].as_u64().expect("place"))
        .collect();
    places.sort_unstable();
    assert_eq!(places, (1..=20).collect::<Vec<_>>());
    let prizes: u64 = standings
        .iter()
        .map(|s| s["prize"].as_u64().expect("prize"))
        .sum();
    assert_eq!(prizes, 2_000);
    assert_eq!(standings[0]["prize"], 1_000);

    // Prizes are in the balances: everything paid in came back out.
    let mut total = 0;
    for p in &players {
        let won = standings
            .iter()
            .find(|s| s["player"] == p.id.to_string())
            .expect("standing")["prize"]
            .as_u64()
            .expect("prize");
        let bal = app.balance(p, "play").await;
        assert_eq!(bal, 9_890 + won);
        total += bal;
    }
    // The prize pool came back; the 20 house fees became revenue.
    assert_eq!(total, 20 * 10_000 - 20 * 110 + 2_000);
    let (s, revenue) = app
        .get("/v1/admin/revenue?asset=play", Some(ADMIN_TOKEN))
        .await;
    assert_eq!(s, StatusCode::OK, "{revenue}");
    assert_eq!(revenue["assets"][0]["tournament_fee"], "200");
    assert_eq!(revenue["assets"][0]["total"], "200");
    app.assert_books();

    // Finished tournaments stay visible for the retention period, then close.
    let (_, list) = app.get("/v1/tournaments", None).await;
    assert_eq!(list[0]["phase"], "finished");
    app.tick(101_000);
    assert_eq!(
        app.get(&format!("/v1/tournaments/{id}"), None).await.0,
        StatusCode::NOT_FOUND
    );
    let left = app
        .state
        .store()
        .with_read(|tx| tx.load_snapshots(Some("tournament")))
        .expect("snapshots");
    assert!(left.is_empty());
    app.assert_books();
}

#[tokio::test]
async fn tournament_lobby_reserves_the_first_page_for_open_registration() {
    let app = App::play("");
    let owner = app.signup("lobby-owner").await;
    let (status, old) = app
        .post("/v1/tournaments", &owner.token, mtt("Old event", 100, 2, 4))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{old}");
    let id = old["id"].as_str().unwrap();
    let (status, cancelled) = app
        .post_empty(&format!("/v1/tournaments/{id}/cancel"), &owner.token)
        .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    app.tick(1);
    let (status, open) = app
        .post("/v1/tournaments", &owner.token, mtt("New event", 100, 2, 4))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{open}");
    let (status, list) = app.get("/v1/tournaments?limit=1", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], open["id"]);
    assert_eq!(list[0]["phase"], "registering");
}

#[tokio::test]
async fn owner_controls_registration_start_and_cancel() {
    let app = App::play("");
    let (owner, b, c) = (
        app.signup("o").await,
        app.signup("b").await,
        app.signup("c").await,
    );
    let (s, t) = app
        .post("/v1/tournaments", &owner.token, mtt("small", 50, 2, 4))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().expect("id").to_owned();
    let path = |action: &str| format!("/v1/tournaments/{id}/{action}");

    let (s, _) = app.post_empty(&path("register"), &b.token).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = app.post_empty(&path("register"), &b.token).await;
    assert_error(s, &v, StatusCode::CONFLICT, "already_registered");
    let (s, v) = app.post_empty(&path("unregister"), &c.token).await;
    assert_error(s, &v, StatusCode::CONFLICT, "not_registered");
    let (s, v) = app.post_empty(&path("start"), &b.token).await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "forbidden");
    let (s, v) = app.post_empty(&path("start"), &owner.token).await;
    assert_error(s, &v, StatusCode::CONFLICT, "too_few_entrants");

    app.post_empty(&path("register"), &c.token).await;
    assert_eq!(app.balance(&c, "play").await, 9_945, "50 + 5 fee");
    let (s, v) = app.post_empty(&path("unregister"), &c.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        app.balance(&c, "play").await,
        10_000,
        "entry fee and fee refunded"
    );
    app.post_empty(&path("register"), &c.token).await;
    app.assert_books();

    let (s, v) = app.post_empty(&path("start"), &owner.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["tournament"]["phase"], "running");
    let (s, v) = app.post_empty(&path("cancel"), &owner.token).await;
    assert_error(s, &v, StatusCode::CONFLICT, "wrong_phase");
    let (s, v) = app.post_empty(&path("unregister"), &b.token).await;
    assert_error(s, &v, StatusCode::CONFLICT, "wrong_phase");

    // Cancelling refunds everyone.
    let (_, t) = app
        .post("/v1/tournaments", &owner.token, mtt("cancelled", 50, 2, 4))
        .await;
    let cancel_id = t["id"].as_str().expect("id").to_owned();
    for p in [&b] {
        // b is already playing the first one; entry fees are per tournament.
        let (s, _) = app
            .post_empty(&format!("/v1/tournaments/{cancel_id}/register"), &p.token)
            .await;
        assert_eq!(s, StatusCode::OK);
    }
    // 50 + 5 for each of the two tournaments.
    assert_eq!(app.balance(&b, "play").await, 9_890);
    let (s, v) = app
        .post_empty(&format!("/v1/tournaments/{cancel_id}/cancel"), &b.token)
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "forbidden");
    let (s, v) = app
        .post_empty(&format!("/v1/tournaments/{cancel_id}/cancel"), &owner.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["tournament"]["phase"], "cancelled");
    assert_eq!(
        app.balance(&b, "play").await,
        9_945,
        "entry fee and fee refunded; only the started tournament keeps its 55"
    );
    // Only the tournament that started produced revenue (2 x 5).
    assert_eq!(app.revenue("play", "tournament_fee").await, 10);
    app.assert_books();

    // Funds and validation.
    let (_, t) = app
        .post("/v1/tournaments", &owner.token, mtt("rich", 50_000, 2, 4))
        .await;
    let rich = t["id"].as_str().expect("id").to_owned();
    let (s, v) = app
        .post_empty(&format!("/v1/tournaments/{rich}/register"), &b.token)
        .await;
    assert_error(
        s,
        &v,
        StatusCode::UNPROCESSABLE_ENTITY,
        "insufficient_funds",
    );
    let (_, ov) = app.get(&format!("/v1/tournaments/{rich}"), None).await;
    assert_eq!(
        ov["tournament"]["entrants"]
            .as_array()
            .expect("entrants")
            .len(),
        0
    );

    let mut bad = mtt("bad", 10, 2, 4);
    bad["payouts_bps"] = json!([5000, 4000]);
    let (s, v) = app.post("/v1/tournaments", &owner.token, bad).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let mut huge = mtt("huge", 10, 2, 4);
    huge["max_entrants"] = json!(1_000_000);
    let (s, v) = app.post("/v1/tournaments", &owner.token, huge).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let mut unknown = mtt("unknown", 10, 2, 4);
    unknown["asset"] = json!("nope");
    let (s, v) = app.post("/v1/tournaments", &owner.token, unknown).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    app.assert_books();
}

#[tokio::test]
async fn lobby_templates_reopen_and_heads_up_runs_to_the_end() {
    let extra = r#"
[[lobby.tournaments]]
name = "HU Sit&Go"
asset = "play"
entry_fee = 10
min_entrants = 2
max_entrants = 2
starting_stack = 200
level_secs = 5
blinds = [[10,20],[20,40],[40,80],[80,160],[160,320]]
payouts_bps = [10000]
start = "full"
"#;
    let app = App::play(extra);
    let report = app.tick(0);
    assert!(report.opened >= 1);
    let registering = |v: &Value| {
        v.as_array()
            .expect("list")
            .iter()
            .filter(|t| t["lobby"] == "HU Sit&Go" && t["phase"] == "registering")
            .count()
    };
    let (_, list) = app.get("/v1/tournaments", None).await;
    assert_eq!(registering(&list), 1);
    let id = list[0]["id"].as_str().expect("id").to_owned();

    let (a, b) = (app.signup("a").await, app.signup("b").await);
    for p in [&a, &b] {
        let (s, v) = app
            .post_empty(&format!("/v1/tournaments/{id}/register"), &p.token)
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    let (_, ov) = app.get(&format!("/v1/tournaments/{id}"), None).await;
    assert_eq!(ov["tournament"]["phase"], "running");
    // Lobby tournaments have no owner who could start or cancel them.
    let (s, v) = app
        .post_empty(&format!("/v1/tournaments/{id}/cancel"), &a.token)
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "forbidden");

    app.tick(0);
    let (_, list) = app.get("/v1/tournaments", None).await;
    assert_eq!(registering(&list), 1, "a fresh one is open again");

    let done = play_tournament(&app, &id, &[a.clone(), b.clone()], &mut Rng::new(9)).await;
    let winner = done["tournament"]["standings"][0]["player"]
        .as_str()
        .expect("winner")
        .to_owned();
    assert_eq!(done["tournament"]["standings"][0]["prize"], 20);
    let (wa, wb) = (app.balance(&a, "play").await, app.balance(&b, "play").await);
    assert_eq!(wa + wb, 20_000, "the pool of 20 went to the winner");
    assert_eq!(if winner == a.id.to_string() { wa } else { wb }, 10_010);
    app.assert_books();
}

#[tokio::test]
async fn tournament_inactivity_allows_http_return_and_settles_once_after_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut cfg = nlh::config::Config::from_toml_str(&play_config(
        "[tournaments]\ninactivity_timeout_secs = 25",
    ))
    .expect("config");
    cfg.database.path = dir.path().join("nlh.sqlite").to_string_lossy().into_owned();
    let clock = nlh::Clock::manual(START);
    let open = |cfg: &nlh::config::Config| {
        let store = nlh::store::Store::open(&cfg.database).expect("store");
        App::with_store(cfg.clone(), &secrets(false), store, clock.clone())
    };
    let app = open(&cfg);
    let players = [app.signup("a").await, app.signup("b").await];
    let mut req = mtt("No socket needed", 100, 2, 2);
    req["blinds"] = json!([[100, 200]]);
    req["payouts_bps"] = json!([10_000]);
    let (status, created) = app.post("/v1/tournaments", &players[0].token, req).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let path = format!("/v1/tournaments/{}", created["id"].as_str().unwrap());
    let table = format!("{path}/tables/0");
    let actions = format!("{table}/actions");

    for p in &players {
        let (status, v) = app.post_empty(&format!("{path}/register"), &p.token).await;
        assert_eq!(status, StatusCode::OK, "{v}");
    }
    app.tick(1_000); // all are absent at the automatic start
    let (_, first) = app.get(&table, None).await;
    let first_actor = first["table"]["hand"]["actor"].as_u64().unwrap() as usize;
    let who = first["table"]["seats"][first_actor]["player"]
        .as_str()
        .unwrap();
    let returning = players.iter().find(|p| p.id.to_string() == who).unwrap();
    for _ in 0..2 {
        app.tick(10_000);
        app.tick(1_000);
    }
    // Both have missed a turn; their seats are intact at the third deal.
    let (_, view) = app.get(&table, Some(&returning.token)).await;
    assert_eq!(view["table"]["hand_number"], 3);
    assert_eq!(view["table"]["hand"]["actor"], view["table"]["you"]);
    let (_, before) = app.get(&path, Some(&returning.token)).await;
    assert_eq!(before["tournament"]["inactivity_deadline"], START + 26_000);
    let (status, v) = app
        .post(
            &actions,
            &returning.token,
            json!({"revision": first["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_error(status, &v, StatusCode::CONFLICT, "stale_revision");
    let (_, after) = app.get(&path, Some(&returning.token)).await;
    assert_eq!(after["tournament"]["inactivity_deadline"], START + 26_000);
    app.tick(1_000);
    let (status, played) = app
        .post(
            &actions,
            &returning.token,
            json!({"revision": view["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{played}");
    assert_eq!(played["tournament"]["inactivity_deadline"], START + 49_000);
    app.assert_books();
    drop(app);

    // Reload the live hand and its deadline. Changing operator policy affects
    // new tournaments, not ones whose terms were already set.
    cfg.tournaments.inactivity_timeout_secs = 60;
    let app = open(&cfg);
    let (_, restored) = app.get(&path, None).await;
    assert_eq!(
        restored["tournament"]["inactivity_deadline"],
        START + 49_000
    );
    assert_eq!(restored["tournament"]["inactivity_timeout_secs"], 25);
    app.tick(25_000);
    let (_, pending) = app.get(&path, None).await;
    assert_eq!(pending["tournament"]["phase"], "running");
    assert_eq!(pending["tournament"]["tables"][0]["hand_live"], true);
    for _ in 0..6 {
        app.tick(10_000); // remaining post-flop checks under the ordinary clock
    }
    let (_, finished) = app.get(&path, None).await;
    assert_eq!(finished["tournament"]["phase"], "finished");
    assert_eq!(finished["tournament"]["finished_inactive"], true);
    assert_eq!(finished["tournament"]["tables"][0]["hand_number"], 3);
    let (status, replay) = app
        .post(
            &actions,
            &returning.token,
            json!({"revision": view["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_error(status, &replay, StatusCode::CONFLICT, "stale_revision");
    assert_eq!(
        app.get(&path, None).await.1["revision"],
        finished["revision"]
    );
    assert_eq!(
        finished["tournament"]["standings"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for row in finished["tournament"]["standings"].as_array().unwrap() {
        assert_eq!(row["place"], 1);
        assert_eq!(row["prize"], 100);
    }
    app.assert_books();
    drop(app);

    // A new driver and repeated ticks after the terminal snapshot cannot
    // duplicate the split or charge house fees again.
    let app = open(&cfg);
    app.tick(0);
    app.tick(1_000);
    assert_eq!(
        app.get(&path, None).await.1["revision"],
        finished["revision"]
    );
    for p in &players {
        assert_eq!(app.balance(p, "play").await, 9_990);
    }
    assert_eq!(app.revenue("play", "tournament_fee").await, 20);
    app.assert_books();
}
