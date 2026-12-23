//! `GET /table/{id}`, `GET /tournament/{id}` and
//! `GET /tournament/{id}/table/{n}`: per-game markdown guides for agents.

use axum::{
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
};
use serde_json::json;

use crate::common::*;

const PUBLIC: &str = "https://api.example";

fn app_with(server_extra: &str) -> App {
    let config = play_config("").replace(
        "trusted_proxies = [\"127.0.0.1\"]",
        &format!("trusted_proxies = [\"127.0.0.1\"]\n{server_extra}"),
    );
    App::new(&config, &secrets(false))
}

async fn fetch(app: &App, path: &str) -> (StatusCode, HeaderMap, String) {
    let req = Request::get(path).body(Body::empty()).expect("request");
    let (status, headers, body) = app.send(req).await;
    (status, headers, body.as_str().expect("text").to_owned())
}

#[tokio::test]
async fn cash_table_guide_names_the_table_and_how_to_join() {
    let app = app_with(&format!("public_url = \"{PUBLIC}\""));
    let alice = app.signup("alice").await;
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &alice.token,
            json!({"preset": "PLAY 1/2", "buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let id = v["id"].as_str().expect("id");

    let (s, h, guide) = fetch(&app, &format!("/table/{id}")).await;
    assert_eq!(s, StatusCode::OK, "{guide}");
    assert_eq!(h[header::CONTENT_TYPE], "text/markdown; charset=utf-8");
    assert!(guide.starts_with("# PLAY 1/2: cash table\n"), "{guide}");
    for want in [
        id,
        "blinds 1/2",
        "buy-in 40 to 200 PLAY (play money)",
        "1 of 6 seats taken (5 free)",
        &format!("api -X POST \"$NLH_BASE/v1/tables/{id}/join\" -d '{{\"buy_in\":40}}'"),
        &format!("{PUBLIC}/mcp"),
        &format!("{PUBLIC}/skill.md"),
        "export NLH_BASE=https://api.example",
        "nlh_agent_",
        "GET /v1/altcha",
        "-H \"Altcha: $PROOF\"",
        "/v1/me/turns?wait=25",
        "cannot withdraw",
        "never the account token",
        "If setup fails, stop; never use another credential.",
        "idle seats can still pay blinds",
        &format!("`take_seat` with `table`: \"{id}\""),
    ] {
        assert!(guide.contains(want), "missing {want:?} in\n{guide}");
    }
    assert!(!alice.token.is_empty() && !guide.contains(&alice.token));
    assert!(guide.lines().count() < 80, "{guide}");

    // Another table of the same game is another guide.
    let (_, _, other) = fetch(&app, "/table/7f8e8a2e-0000-4000-8000-000000000000").await;
    assert!(!other.contains(id));
}

#[tokio::test]
async fn guides_without_public_url_or_altcha_use_relative_links() {
    let config = play_config("").replace("max_number = 1000", "enabled = false");
    let app = App::new(&config, &secrets(false));
    let alice = app.signup("alice").await;
    let (_, v) = app
        .post(
            "/v1/tables/seat",
            &alice.token,
            json!({"preset": "PLAY 1/2", "buy_in": 100}),
        )
        .await;
    let id = v["id"].as_str().expect("id");
    let (s, _, guide) = fetch(&app, &format!("/table/{id}")).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        guide.contains("`/mcp`") && guide.contains("(/skill.md)"),
        "{guide}"
    );
    assert!(
        !guide.contains("altcha") && !guide.contains("Altcha"),
        "{guide}"
    );
    assert!(guide.contains("$NLH_BASE/v1/accounts"));
}

#[tokio::test]
async fn unknown_and_malformed_ids_are_markdown_404s() {
    let app = app_with(&format!("public_url = \"{PUBLIC}\""));
    let unknown = "11111111-1111-4111-8111-111111111111";
    let mut paths = vec![
        format!("/table/{unknown}"),
        format!("/tournament/{unknown}"),
        format!("/tournament/{unknown}/table/0"),
        "/table/not-a-uuid".to_owned(),
        "/tournament/12".to_owned(),
        "/tournament/x/table/y".to_owned(),
    ];
    // A real tournament, but no such table.
    let owner = app.signup("owner").await;
    let (s, t) = app
        .post("/v1/tournaments", &owner.token, tournament_body())
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().expect("id");
    paths.push(format!("/tournament/{id}/table/99"));
    paths.push(format!("/tournament/{id}/table/-1"));
    for path in paths {
        let (s, h, body) = fetch(&app, &path).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(h[header::CONTENT_TYPE], "text/markdown; charset=utf-8");
        assert!(body.starts_with("# Game not found"), "{path}: {body}");
        assert!(body.contains(&format!("{PUBLIC}/llms.txt")) && body.contains("/v1/games"));
    }
}

fn tournament_body() -> serde_json::Value {
    json!({
        "name": "Sunday", "asset": "play", "entry_fee": 100, "min_entrants": 2,
        "max_entrants": 4, "starting_stack": 1500, "level_secs": 5,
        "blinds": [[10,20],[20,40]], "payouts_bps": [10000],
    })
}

#[tokio::test]
async fn tournament_guides_follow_the_phase_and_the_table() {
    let app = app_with(&format!("public_url = \"{PUBLIC}\""));
    let owner = app.signup("owner").await;
    let (s, t) = app
        .post("/v1/tournaments", &owner.token, tournament_body())
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().expect("id").to_owned();

    let (s, h, guide) = fetch(&app, &format!("/tournament/{id}")).await;
    assert_eq!(s, StatusCode::OK, "{guide}");
    assert_eq!(h[header::CONTENT_TYPE], "text/markdown; charset=utf-8");
    assert!(guide.starts_with("# Sunday: tournament\n"), "{guide}");
    for want in [
        id.as_str(),
        "registering (not started)",
        "entry 100 PLAY (play money)",
        "0 of 4 players registered (starts at 2)",
        &format!("/v1/tournaments/{id}/register"),
        &format!("/v1/tournaments/{id}/unregister"),
        &format!("`register_tournament` with `tournament`: \"{id}\""),
        "/v1/accounts",
    ] {
        assert!(guide.contains(want), "missing {want:?} in\n{guide}");
    }

    // Two entrants start it; then there is a table 0 and registration is closed.
    for name in ["a", "b"] {
        let p = app.signup(name).await;
        let (s, v) = app
            .post_empty(&format!("/v1/tournaments/{id}/register"), &p.token)
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    let (s, v) = app
        .post_empty(&format!("/v1/tournaments/{id}/start"), &owner.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, ov) = app.get(&format!("/v1/tournaments/{id}"), None).await;
    assert_eq!(ov["tournament"]["phase"], "running", "{ov}");
    let table = ov["tournament"]["tables"][0]["id"].as_u64().expect("table");

    let (s, _, guide) = fetch(&app, &format!("/tournament/{id}/table/{table}")).await;
    assert_eq!(s, StatusCode::OK, "{guide}");
    assert!(
        guide.starts_with(&format!("# Sunday: tournament, table {table}\n")),
        "{guide}"
    );
    assert!(
        guide.contains("running") && guide.contains("blinds 10/20 (level 1)"),
        "{guide}"
    );
    assert!(guide.contains(&format!("/v1/tournaments/{id}/tables/{table}/actions")));
    assert!(
        guide.contains("Registration is closed") && !guide.contains("/register\""),
        "{guide}"
    );
}
