use clap::Parser;

use super::*;
use crate::{
    cli::{Cli, Command},
    poker::{
        TableTiming,
        cash::{CashConfig, CashTable, CashView},
        engine::{Action, Rake},
    },
    testutil,
};

fn options(args: &[&str]) -> Options {
    let cli = Cli::try_parse_from(["nlh", "agent"].iter().chain(args)).unwrap();
    let Some(Command::Agent(options)) = cli.command else {
        panic!("expected the agent subcommand");
    };
    options
}

/// Keeps the directory alive as long as the file is needed.
fn token_file(url: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token.json");
    std::fs::write(
        &token,
        json!({"base": format!("{url}/"), "token": "nlh_agent_test"}).to_string(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let path = token.to_str().unwrap().to_owned();
    (dir, path)
}

#[test]
fn help_and_required_arguments() {
    let error = Cli::try_parse_from(["nlh", "agent", "--help"]).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
    let help = error.to_string();
    for hint in [
        "--game",
        "--goal",
        "--max-loss",
        "--policy",
        "--fallback",
        "--token-file",
        "--hands",
        "NLH_TOKEN",
        "OPENAI_MODEL",
    ] {
        assert!(help.contains(hint), "{hint} missing from help");
    }
    assert!(Cli::try_parse_from(["nlh", "agent", "--policy", "rules"]).is_err());
    assert!(Cli::try_parse_from(["nlh", "agent", "--game", "play-5-10", "--hands", "0"]).is_err());
    assert!(Cli::try_parse_from(["nlh", "agent", "--game", "a", "--max-loss", "-5"]).is_err());
    let goal = options(&["--goal", "Play 100 hands", "--max-loss", "20bb"]);
    assert!(goal.game.is_none() && goal.max_loss == Some(Money::BigBlinds(20.0)));
}

#[tokio::test]
async fn rules_session_falls_back_to_polling_retries_stale_and_leaves_at_limit() {
    let now = unix_millis();
    let (alice, bob, id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let mut table = CashTable::new(CashConfig {
        seats: 2,
        small_blind: 5,
        big_blind: 10,
        min_buy_in: 200,
        max_buy_in: 1000,
        rake: Rake::NONE,
    })
    .unwrap();
    table.join(alice, 1000, Some(0)).unwrap();
    table.join(bob, 1000, Some(1)).unwrap();
    let waiting = table.view(Some(alice));
    assert!(table.tick(now, &TableTiming::default()).dealt);
    assert_eq!(table.actor(), Some(alice));
    let mut live = table.view(Some(alice));
    live.hand.as_mut().unwrap().players[0].hole_cards = Some([0, 18]); // 7d 2c: fold
    table.act(alice, Action::Fold, now + 1).unwrap();
    let finished = table.view(Some(alice));
    let completed = table.last_hand().expect("fold ended this heads-up hand");
    table.leave(alice, now + 2).unwrap();
    let left = table.view(Some(alice));
    let pack = |table: CashView, revision, deadline: Option<u64>, last_hand: Option<Uuid>| {
        json!({
            "id": id, "game": "play-5-10", "asset": "chips", "names": {},
            "table": table, "revision": revision, "turn_deadline": deadline, "last_hand": last_hand,
        })
    };
    let seat = pack(waiting, 1, None, None);
    let before_conflict = pack(live.clone(), 2, Some(now + 30_000), None);
    let after_conflict = pack(live, 3, Some(now + 30_000), None);
    let acted = pack(finished, 4, None, Some(completed));
    let left = pack(left, 5, None, Some(completed));
    let table_path = format!("/v1/tables/{id}");
    let act_path = format!("{table_path}/actions");
    let leave_path = format!("{table_path}/leave");
    let (url, log) = testutil::serve({
        let (table_path, act_path, leave_path) = (table_path.clone(), act_path.clone(), leave_path.clone());
        let conflicted = std::sync::atomic::AtomicBool::new(false);
        move |request| {
            use std::sync::atomic::Ordering::Relaxed;
            let (status, data) = match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/v1/games/play-5-10") => (200, json!({
                    "id": "play-5-10", "asset": "chips", "big_blind": 10, "min_buy_in": 200, "max_buy_in": 1000,
                })),
                ("GET", "/v1/assets") => (200, json!([{ "id": "chips", "kind": "play" }])),
                ("GET", "/v1/me") => (200, json!({"id": alice, "name": "alice", "games": {"tables": []}})),
                ("POST", "/v1/tables/seat") => (200, seat.clone()),
                ("GET", "/v1/ws") => (404, json!({"error": "not_found"})),
                ("GET", path) if path == table_path => {
                    (200, if conflicted.load(Relaxed) { after_conflict.clone() } else { before_conflict.clone() })
                }
                ("POST", path) if path == act_path => {
                    if conflicted.swap(true, Relaxed) {
                        (200, acted.clone())
                    } else {
                        (409, json!({"error": "stale_revision"}))
                    }
                }
                ("POST", path) if path == leave_path => (200, left.clone()),
                ("GET", path) if path.starts_with("/v1/hands/") => (404, json!({"error": "not_found"})),
                _ => (500, json!({"error": "unexpected_request"})),
            };
            (status, data.to_string())
        }
    }).await;
    let (_dir, token) = token_file(&url);
    let options = options(&[
        "--game",
        "play-5-10",
        "--policy",
        "rules",
        "--hands",
        "1",
        "--base",
        &url,
        "--token-file",
        &token,
    ]);
    let achieved = timeout(
        Duration::from_secs(6),
        run_until(options, std::future::pending()),
    )
    .await
    .expect("hand limit must stop the agent")
    .unwrap();
    assert!(achieved);
    let requests = log.lock().unwrap();
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert!(paths.contains(&"/v1/ws"));
    let posts: Vec<_> = requests.iter().filter(|r| r.method == "POST").collect();
    let writes: Vec<&str> = posts.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        writes,
        ["/v1/tables/seat", &act_path, &act_path, &leave_path]
    );
    assert!(
        posts
            .iter()
            .all(|r| r.header("authorization") == Some("Bearer nlh_agent_test"))
    );
    assert_eq!(
        serde_json::from_str::<Value>(&posts[0].body).unwrap(),
        json!({"game": "play-5-10", "buy_in": 1000})
    );
    for (revision, request) in (2..=3).zip(&posts[1..3]) {
        assert_eq!(
            serde_json::from_str::<Value>(&request.body).unwrap(),
            json!({"revision": revision, "action": {"type": "fold"}})
        );
    }
}

#[tokio::test]
async fn an_on_chain_asset_is_rejected_before_seating() {
    let (url, log) = testutil::serve(|request| {
        match request.path.as_str() {
        "/v1/games/stakes" => (200, json!({
            "id": "stakes", "asset": "eth", "big_blind": 10, "min_buy_in": 200, "max_buy_in": 1000,
        }).to_string()),
        "/v1/assets" => (200, r#"[{"id":"eth","kind":"native"}]"#.into()),
        _ => (500, "{}".into()),
    }
    })
    .await;
    let api = Api::new(api::base_url(&url).unwrap()).unwrap();
    let result = Game::find(&api, "stakes", false).await;
    assert!(result.is_err_and(|e| e.to_string().contains("play-chip")));
    assert_eq!(log.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn an_interrupt_leaves_the_table_and_reports_an_unmet_limit() {
    let (alice, id) = (Uuid::new_v4(), Uuid::new_v4());
    let mut table = CashTable::new(CashConfig {
        seats: 2,
        small_blind: 5,
        big_blind: 10,
        min_buy_in: 200,
        max_buy_in: 1000,
        rake: Rake::NONE,
    })
    .unwrap();
    table.join(alice, 1000, Some(0)).unwrap();
    let seat = json!({
        "id": id, "game": "play-5-10", "asset": "chips", "names": {}, "revision": 1,
        "table": table.view(Some(alice)), "turn_deadline": null, "last_hand": null,
    });
    let (url, log) = testutil::serve(move |request| {
        let data = match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/v1/games/play-5-10") => json!({
                "id": "play-5-10", "asset": "chips", "big_blind": 10,
                "min_buy_in": 200, "max_buy_in": 1000,
            }),
            ("GET", "/v1/assets") => json!([{ "id": "chips", "kind": "play" }]),
            ("GET", "/v1/me") => {
                json!({"id": alice, "name": "alice", "games": {"tables": []}})
            }
            ("GET", "/v1/ws") => return (404, json!({"error": "not_found"}).to_string()),
            _ => seat.clone(),
        };
        (200, data.to_string())
    })
    .await;
    let (_dir, token) = token_file(&url);
    let options = options(&[
        "--game",
        "play-5-10",
        "--policy",
        "rules",
        "--hands",
        "5",
        "--max-loss",
        "300",
        "--base",
        &url,
        "--token-file",
        &token,
    ]);
    let achieved = timeout(
        Duration::from_secs(6),
        run_until(options, sleep(Duration::from_millis(600))),
    )
    .await
    .expect("an interrupt ends the session")
    .unwrap();
    assert!(!achieved, "five hands were asked for");
    let requests = log.lock().unwrap();
    let posts: Vec<_> = requests.iter().filter(|r| r.method == "POST").collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&posts[0].body).unwrap(),
        json!({"game": "play-5-10", "buy_in": 300}),
        "no more than the loss limit is put at risk"
    );
    assert_eq!(posts[1].path, format!("/v1/tables/{id}/leave"));
}
