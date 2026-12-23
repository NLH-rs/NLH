//! Hand history: recording, listing, paging and the reveal policy.

use axum::http::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::common::*;

const DAY_MS: u64 = 86_400_000;

/// Seats two players ("ann" and "bob") at the lobby table and returns its id.
async fn seat_two(app: &App) -> (String, Player, Player) {
    app.tick(0);
    let (a, b) = (app.signup("ann").await, app.signup("bob").await);
    let mut table = String::new();
    for p in [&a, &b] {
        let (s, v) = app
            .post(
                "/v1/tables/seat",
                &p.token,
                json!({"preset": "PLAY 1/2", "buy_in": 100}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        table = v["id"].as_str().expect("id").to_owned();
    }
    (table, a, b)
}

async fn last_hand(app: &App, table: &str) -> String {
    let (_, v) = app.get(&format!("/v1/tables/{table}"), None).await;
    v["last_hand"].as_str().expect("a recorded hand").to_owned()
}

fn cards(hand: &Value) -> Vec<Value> {
    hand["seats"]
        .as_array()
        .expect("seats")
        .iter()
        .map(|s| s["cards"].clone())
        .collect()
}

#[tokio::test]
async fn a_finished_hand_is_recorded_with_its_whole_betting() {
    let app = App::play("");
    let (table, a, b) = seat_two(&app).await;
    assert!(app.get(&format!("/v1/tables/{table}"), None).await.1["last_hand"].is_null());
    app.tick(0);
    // What the players held, as the live table showed them.
    let held = |p: &Player| {
        let app = &app;
        let table = table.clone();
        let token = p.token.clone();
        async move {
            let (_, v) = app.get(&format!("/v1/tables/{table}"), Some(&token)).await;
            let seat = v["table"]["you"].as_u64().unwrap() as usize;
            (
                seat,
                v["table"]["hand"]["players"][seat]["hole_cards"].clone(),
            )
        }
    };
    let (seat_a, cards_a) = held(&a).await;
    let (seat_b, cards_b) = held(&b).await;
    assert!(cards_a.is_array() && cards_b.is_array());

    app.clock.advance(2_500);
    play_hand(&app, &table, &[&a, &b], Style::AllIn).await;
    let id = last_hand(&app, &table).await;

    let (s, hand) = app.get(&format!("/v1/hands/{id}"), None).await;
    assert_eq!(s, StatusCode::OK, "{hand}");
    assert_eq!(hand["id"], id);
    assert_eq!(hand["table"], table.as_str());
    assert!(hand["tournament"].is_null() && hand["table_number"].is_null());
    assert_eq!(hand["hand_number"], 1);
    assert_eq!(hand["asset"], "play");
    assert_eq!(
        (&hand["small_blind"], &hand["big_blind"], &hand["ante"]),
        (&json!(1), &json!(2), &json!(0))
    );
    assert!(hand["started_at"].as_u64().unwrap() < hand["ended_at"].as_u64().unwrap() + 1);
    assert_eq!(hand["ended_at"], START + 2_500);
    assert_eq!(hand["players"].as_array().unwrap().len(), 2);
    assert_eq!(hand["board"].as_array().unwrap().len(), 5);
    assert_eq!(hand["streets"]["flop"].as_array().unwrap().len(), 3);
    assert_eq!(hand["streets"]["turn"].as_array().unwrap().len(), 1);
    assert_eq!(hand["streets"]["river"].as_array().unwrap().len(), 1);
    assert_eq!(
        hand["rake"], 6,
        "5% of the pot of 200, capped at 3 big blinds"
    );

    // The seats carry names, starting stacks and the tabled cards.
    let seats = hand["seats"].as_array().unwrap();
    assert_eq!(seats.len(), 2);
    for seat in seats {
        assert_eq!(seat["stack"], 100);
        assert_eq!(seat["shown"], true, "an all-in goes to showdown");
        assert!(seat["cards"].is_array());
    }
    let mine = |seat: usize| seats.iter().find(|s| s["seat"] == seat).unwrap();
    assert_eq!(mine(seat_a)["player"], a.id.to_string());
    assert_eq!(mine(seat_a)["name"], "ann");
    assert_eq!(mine(seat_a)["cards"], cards_a);
    assert_eq!(mine(seat_b)["cards"], cards_b);

    // The action log: blinds, then the shove and the call.
    let actions = hand["actions"].as_array().unwrap();
    let kinds: Vec<&str> = actions
        .iter()
        .map(|x| x["type"].as_str().unwrap())
        .collect();
    assert_eq!(&kinds[..2], ["small_blind", "big_blind"]);
    assert_eq!(actions[0]["amount"], 1);
    assert_eq!(actions[1]["amount"], 2);
    assert_eq!(actions[1]["pot"], 3);
    assert_eq!(kinds.len(), 4, "{kinds:?}");
    assert!(
        kinds[2..].iter().all(|k| ["all_in", "call"].contains(k)),
        "{kinds:?}"
    );
    assert!(actions.iter().all(|x| x["street"] == "preflop"));
    let total: u64 = actions.iter().map(|x| x["amount"].as_u64().unwrap()).sum();
    assert_eq!(actions.last().unwrap()["pot"], total);
    assert_eq!(hand["actions"][0]["at"], START);

    // Pots and winners agree with the balances.
    let pots = hand["pots"].as_array().unwrap();
    let won: u64 = pots
        .iter()
        .flat_map(|p| p["winners"].as_array().unwrap())
        .map(|w| w["amount"].as_u64().unwrap())
        .sum();
    assert_eq!(won + hand["rake"].as_u64().unwrap(), total);
    assert_eq!(hand["pot"], total);
    let categories = [
        "high_card",
        "pair",
        "two_pair",
        "three_of_a_kind",
        "straight",
        "flush",
        "full_house",
        "four_of_a_kind",
        "straight_flush",
    ];
    for winner in pots.iter().flat_map(|p| p["winners"].as_array().unwrap()) {
        let name = winner["hand"].as_str().expect("a shown hand is named");
        assert!(categories.contains(&name), "{name}");
        assert_eq!(winner["best"].as_array().expect("best five").len(), 5);
    }
    // Both seats showed: each names its hand and the five cards that make it,
    // taken from its hole cards and the board.
    for seat in seats {
        assert!(categories.contains(&seat["hand"].as_str().expect("shown hand")));
        let pool: Vec<&Value> = seat["cards"]
            .as_array()
            .unwrap()
            .iter()
            .chain(hand["board"].as_array().unwrap())
            .collect();
        let best = seat["best"].as_array().expect("best five");
        assert_eq!(best.len(), 5);
        assert!(best.iter().all(|c| pool.contains(&c)), "{seat}");
    }
    let summary_winners: u64 = hand["winners"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["amount"].as_u64().unwrap())
        .sum();
    assert_eq!(summary_winners, won);

    // The undealt deck is nowhere to be found.
    let text = hand.to_string();
    assert!(!text.contains("deck"));
    assert_eq!(
        hand["reveal"], "partial",
        "tabled cards are not the same as a public hand"
    );
    assert_eq!(hand["reveal_at"], START + 2_500 + DAY_MS);

    // The compact form for agents names the shown hands and the pots too.
    let (s, compact) = app
        .get(&format!("/v1/hands/{id}?format=compact"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{compact}");
    for seat in compact["seats"].as_array().unwrap() {
        assert!(seat["hand"].is_string(), "{seat}");
        assert_eq!(seat["best"].as_array().expect("best five").len(), 5);
        assert!(seat["best"][0].as_str().unwrap().len() == 2);
    }
    let pots = compact["pots"].as_array().expect("pots");
    assert_eq!(pots.len(), hand["pots"].as_array().unwrap().len());
    assert_eq!(pots[0]["amount"], hand["pots"][0]["amount"]);
    let first = &pots[0]["winners"][0];
    assert!(
        first["hand"].is_string() && first["best"].is_array(),
        "{first}"
    );
    assert!(compact["winners"][0]["best"].is_array());
    app.assert_books();
}

#[tokio::test]
async fn folded_cards_stay_hidden_until_the_hand_is_old_enough() {
    let app = App::play("");
    let (table, a, b) = seat_two(&app).await;
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    let id = last_hand(&app, &table).await;
    let path = format!("/v1/hands/{id}");
    let ended = START;

    // A spectator sees no hole cards, and nobody tabled any.
    let (_, spectator) = app.get(&path, None).await;
    assert_eq!(cards(&spectator), [Value::Null, Value::Null]);
    let export = format!("/hand/{id}.json");
    assert_eq!(
        app.get(&export, Some(&a.token)).await,
        (StatusCode::OK, spectator.clone())
    );
    assert!(
        spectator["seats"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["shown"] == false)
    );
    assert_eq!(
        (
            spectator["reveal"].as_str(),
            spectator["reveal_at"].as_u64()
        ),
        (Some("partial"), Some(ended + DAY_MS))
    );
    assert!(spectator["pots"][0]["winners"][0]["hand"].is_null());

    // Each player sees their own and only their own.
    for p in [&a, &b] {
        let (_, v) = app.get(&path, Some(&p.token)).await;
        let seats = v["seats"].as_array().unwrap();
        for seat in seats {
            assert_eq!(
                seat["cards"].is_array(),
                seat["player"] == p.id.to_string(),
                "{}: {v}",
                p.name
            );
        }
    }
    // A stranger signed in is a spectator.
    let carol = app.signup("carol").await;
    let (_, v) = app.get(&path, Some(&carol.token)).await;
    assert_eq!(cards(&v), [Value::Null, Value::Null]);

    // One second early, then on time.
    app.clock.advance(DAY_MS - 1);
    let (_, v) = app.get(&path, None).await;
    assert_eq!(cards(&v), [Value::Null, Value::Null]);
    app.clock.advance(1);
    let (_, public) = app.get(&path, None).await;
    assert!(cards(&public).iter().all(Value::is_array), "{public}");
    assert_eq!(
        app.get(&export, Some(&b.token)).await,
        (StatusCode::OK, public.clone())
    );
    assert_eq!(public["reveal"], "all");
    assert_eq!(public["reveal_at"], ended + DAY_MS);
    // The same cards the owners always saw.
    let (_, own) = app.get(&path, Some(&a.token)).await;
    assert_eq!(cards(&public), cards(&own));
}

#[tokio::test]
async fn share_cards_serve_real_images_and_crawler_metadata() {
    use axum::{
        body::Body,
        http::{Request, header},
    };
    use tower::ServiceExt;

    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("config");
    cfg.server.public_url = Some("https://room.example".into());
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(
        cfg,
        &secrets(false),
        store,
        nlh::clock::Clock::manual(START),
    );
    let (table, a, b) = seat_two(&app).await;
    play_hand(&app, &table, &[&a, &b], Style::AllIn).await;
    let id = last_hand(&app, &table).await;
    let (status, export) = app.get(&format!("/hand/{id}.json"), None).await;
    assert_eq!(status, StatusCode::OK);
    let hand: nlh::history::HandDetail = serde_json::from_value(export.clone()).unwrap();
    assert_eq!(
        hand.room.as_ref().unwrap().website.as_deref(),
        Some("room.example")
    );
    assert_eq!(serde_json::to_value(hand).unwrap(), export);
    for (path, width, height) in [
        (
            "/benchmarks.png?players=all&mode=play&from=2023-11-14&to=2023-11-14",
            1200,
            630,
        ),
        (&format!("/hand/{id}.png?lang=es&step=0"), 1200, 630),
        (
            &format!("/hand/{id}.png?lang=es&step=0&layout=portrait"),
            720,
            1280,
        ),
    ] {
        let resp = app
            .router
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            resp.headers()[header::CACHE_CONTROL],
            "public, max-age=30, must-revalidate"
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 2_000_000)
            .await
            .unwrap();
        assert_eq!(&bytes[..16], b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR");
        assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), width);
        assert_eq!(
            u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
            height
        );
    }
    let (status, svg) = app
        .get(
            &format!(
                "/hand/{id}.svg?lang=es&step=0&theme=light&felt=burgundy&deck=four&layout=portrait"
            ),
            Some(&a.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let svg = svg.as_str().unwrap();
    assert!(svg.contains("Mano n.º 1 · Preflop"));
    assert!(svg.contains("#f5f3eb") && svg.contains("#9b3445") && svg.contains("#2155be"));
    assert!(svg.contains(r#"viewBox="0 0 720 1280""#));
    assert!(svg.contains(">ROOM.EXAMPLE</text>") && svg.contains(">room.example</text>"));
    assert!(svg.contains("url(#back)") && !svg.contains("COMMUNITY CARDS"));
    let (status, svg) = app.get(&format!("/hand/{id}.svg?lang=es"), None).await;
    assert_eq!(status, StatusCode::OK);
    let svg = svg.as_str().unwrap();
    assert!(
        svg.contains("Resultado")
            && svg.contains("#8be2a3")
            && svg.contains(">ROOM.EXAMPLE</text>")
    );
    assert_eq!(
        app.get(
            &format!("/hand/{id}.svg?accent=url%28https%3A%2F%2Fexample.com%29"),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, svg) = app.get(&format!("/hand/{id}.svg?ref=123"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(svg.as_str().unwrap().contains(">room.example?123</text>"));
    for bad in ["0", "abc", "-1", "1%26x"] {
        let (status, _) = app.get(&format!("/hand/{id}.svg?ref={bad}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (status, svg) = app
        .get(
            "/benchmarks.svg?players=all&min_hands=1&from=2023-11-14&to=2023-11-14",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let svg = svg.as_str().unwrap();
    assert!(svg.contains("All players") && svg.contains("Minimum hands 1"));
    assert!(svg.contains("2023-11-14 — 2023-11-14 UTC"));

    let (status, meta) = app
        .get(
            &format!("/share/hand/{id}?lang=es&step=0&theme=light&felt=sapphire&deck=four&layout=portrait"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let meta = meta.as_str().unwrap();
    assert!(meta.contains("<html lang=\"es\" dir=\"ltr\">"));
    assert!(meta.contains("twitter:card"));
    assert!(meta.contains(&format!(
        "https://room.example/hand/{id}.png?lang=es&amp;step=0&amp;theme=light&amp;felt=sapphire&amp;deck=four&amp;layout=portrait"
    )));
    assert!(meta.contains(r#"property="og:image:width" content="720""#));
    assert!(meta.contains(r#"property="og:image:height" content="1280""#));
    let (status, meta) = app
        .get(
            "/share/benchmarks?players=key&mode=play&from=2023-11-14&to=2023-11-14",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let meta = meta.as_str().unwrap();
    assert!(meta.contains(
        "benchmarks.png?mode=key&amp;money=play&amp;from=1699920000000&amp;to=1700006400000"
    ));
    assert!(
        meta.contains("benchmarks?players=key&amp;mode=play&amp;from=2023-11-14&amp;to=2023-11-14")
    );
    assert_eq!(
        app.get("/benchmarks.svg?players=all&limit=101", None)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.get("/benchmarks.svg?from=2023-02-29", None).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.get(&format!("/hand/{}.json", Uuid::nil()), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn reveal_can_be_delayed_differently_or_switched_off() {
    let app = App::play("[history]\nreveal_after_secs = 120");
    let (table, a, b) = seat_two(&app).await;
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    let path = format!("/v1/hands/{}", last_hand(&app, &table).await);
    app.clock.advance(119_999);
    assert_eq!(
        cards(&app.get(&path, None).await.1),
        [Value::Null, Value::Null]
    );
    app.clock.advance(1);
    assert!(
        cards(&app.get(&path, None).await.1)
            .iter()
            .all(Value::is_array)
    );

    let app = App::play("[history]\nreveal_hole_cards = false");
    let (table, a, b) = seat_two(&app).await;
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    let path = format!("/v1/hands/{}", last_hand(&app, &table).await);
    app.clock.advance(1_000 * DAY_MS);
    let (_, v) = app.get(&path, None).await;
    assert_eq!(cards(&v), [Value::Null, Value::Null]);
    assert_eq!(
        (v["reveal"].as_str(), v["reveal_at"].clone()),
        (Some("partial"), Value::Null)
    );
    let (_, own) = app.get(&path, Some(&b.token)).await;
    assert_eq!(
        own["seats"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["cards"].is_array())
            .count(),
        1
    );

    // Showdown cards are tabled whatever the policy.
    let app = App::play("[history]\nreveal_hole_cards = false");
    let (table, a, b) = seat_two(&app).await;
    play_hand(&app, &table, &[&a, &b], Style::AllIn).await;
    let path = format!("/v1/hands/{}", last_hand(&app, &table).await);
    let (_, v) = app.get(&path, None).await;
    assert!(cards(&v).iter().all(Value::is_array));
}

#[tokio::test]
async fn lists_filter_page_and_stay_newest_first() {
    let app = App::play("");
    let (table, a, b) = seat_two(&app).await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        app.clock.advance(5_000);
        play_hand(&app, &table, &[&a, &b], Style::Fold).await;
        ids.push(last_hand(&app, &table).await);
    }
    ids.reverse(); // newest first
    let list = |query: String| {
        let app = &app;
        async move {
            let (s, v) = app.get(&format!("/v1/hands{query}"), None).await;
            assert_eq!(s, StatusCode::OK, "{v}");
            v
        }
    };
    let listed = |v: &Value| -> Vec<String> {
        v["hands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let all = list(String::new()).await;
    assert_eq!(listed(&all), ids);
    assert!(all["next"].is_null());
    let summary = &all["hands"][0];
    assert_eq!(summary["table"], table.as_str());
    assert_eq!(summary["hand_number"], 3);
    for key in [
        "id",
        "table",
        "tournament",
        "table_number",
        "hand_number",
        "asset",
        "small_blind",
        "big_blind",
        "ante",
        "started_at",
        "ended_at",
        "players",
        "pot",
        "board",
        "winners",
    ] {
        assert!(summary.get(key).is_some(), "summary lacks {key}");
    }
    assert!(summary.get("seats").is_none() && summary.get("actions").is_none());
    assert!(
        !summary.to_string().contains("cards"),
        "lists never carry hole cards"
    );
    assert_eq!(
        summary["players"][0]["name"].as_str().map(str::len),
        Some(3)
    );
    assert_eq!(summary["winners"].as_array().unwrap().len(), 1);

    assert_eq!(listed(&list(format!("?table={table}")).await), ids);
    assert_eq!(listed(&list(format!("?player={}", a.id)).await), ids);
    assert!(listed(&list(format!("?player={}", Uuid::nil())).await).is_empty());
    // Play and real money never mix: these hands are all play money.
    assert_eq!(
        listed(&list(format!("?player={}&money=play", a.id)).await),
        ids
    );
    assert!(listed(&list(format!("?player={}&money=real", a.id)).await).is_empty());
    assert_eq!(listed(&list("?money=play".to_owned()).await), ids);
    assert!(listed(&list(format!("?table={}", Uuid::nil())).await).is_empty());
    assert!(listed(&list(format!("?tournament={table}")).await).is_empty());

    // Paging by cursor.
    let first = list("?limit=2".into()).await;
    assert_eq!(listed(&first), ids[..2]);
    let cursor = first["next"].as_str().expect("more to come").to_owned();
    let second = list(format!("?limit=2&before={cursor}")).await;
    assert_eq!(listed(&second), ids[2..]);
    assert!(second["next"].is_null());
    let exact = list("?limit=3".into()).await;
    assert!(exact["next"].is_null(), "no empty last page");
    // The cursor survives new hands: it names a position, not an offset.
    app.clock.advance(5_000);
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    let again = list(format!("?limit=2&before={cursor}")).await;
    assert_eq!(listed(&again), ids[2..]);
    // Limits are clamped.
    assert_eq!(
        list("?limit=0".into()).await["hands"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        list("?limit=5000".into()).await["hands"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    for (query, status, code) in [
        ("?before=garbage", StatusCode::BAD_REQUEST, "invalid_cursor"),
        ("?table=nope", StatusCode::BAD_REQUEST, "invalid_query"),
        ("?color=red", StatusCode::BAD_REQUEST, "invalid_query"),
    ] {
        let (s, v) = app.get(&format!("/v1/hands{query}"), None).await;
        assert_error(s, &v, status, code);
    }
    let (s, v) = app
        .get(&format!("/v1/hands?table={table}&player={}", a.id), None)
        .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");

    let (s, v) = app.get(&format!("/v1/hands/{}", Uuid::nil()), None).await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "hand_not_found");
    let (s, v) = app.get("/v1/hands/nope", None).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "invalid_path");
    let (s, v) = app.get("/v1/hands/x", Some("nlh_bad")).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
}

#[tokio::test]
async fn names_are_kept_as_they_were_played() {
    let app = App::play("");
    let (table, a, b) = seat_two(&app).await;
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    let id = last_hand(&app, &table).await;
    // The table forgets players who leave; the hand does not.
    for p in [&a, &b] {
        app.post_empty(&format!("/v1/tables/{table}/leave"), &p.token)
            .await;
    }
    let (_, v) = app.get(&format!("/v1/tables/{table}"), None).await;
    assert_eq!(v["names"], json!({}));
    let (s, hand) = app.get(&format!("/v1/hands/{id}"), None).await;
    assert_eq!(s, StatusCode::OK, "{hand}");
    let mut names: Vec<&str> = hand["players"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["ann", "bob"]);
    assert_eq!(hand["winners"].as_array().unwrap().len(), 1);
    let winner = hand["winners"][0]["name"].as_str().unwrap();
    assert!(
        names.contains(&winner),
        "a winner who left the table still has a name"
    );
}

#[tokio::test]
async fn tournament_hands_are_listed_per_tournament_and_reveal_after_it_ends() {
    let app = App::play("");
    let (owner, p, q) = (
        app.signup("owner").await,
        app.signup("p").await,
        app.signup("q").await,
    );
    let (s, t) = app
        .post(
            "/v1/tournaments",
            &owner.token,
            json!({"name": "duel", "asset": "play", "entry_fee": 50, "min_entrants": 2,
                   "max_entrants": 2, "starting_stack": 1500, "level_secs": 5,
                   "blinds": [[10,20],[20,40],[40,80],[80,160],[160,320],[320,640],[640,1280]],
                   "payouts_bps": [10000]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let id = t["id"].as_str().unwrap().to_owned();
    for who in [&p, &q] {
        let (s, v) = app
            .post_empty(&format!("/v1/tournaments/{id}/register"), &who.token)
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    // Fold one hand: the tournament goes on.
    app.tick(1_500);
    let (_, ov) = app.get(&format!("/v1/tournaments/{id}"), None).await;
    let tid = ov["tournament"]["tables"][0]["id"].as_u64().unwrap();
    let (_, tv) = app
        .get(&format!("/v1/tournaments/{id}/tables/{tid}"), None)
        .await;
    assert!(tv["last_hand"].is_null());
    let seat = tv["table"]["hand"]["actor"].as_u64().unwrap() as usize;
    let actor = tv["table"]["seats"][seat]["player"].as_str().unwrap();
    let who = if actor == p.id.to_string() { &p } else { &q };
    let (s, v) = app
        .post(
            &format!("/v1/tournaments/{id}/tables/{tid}/actions"),
            &who.token,
            json!({"revision": tv["revision"], "action": {"type": "fold"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, tv) = app
        .get(&format!("/v1/tournaments/{id}/tables/{tid}"), None)
        .await;
    let hand_id = tv["last_hand"].as_str().expect("recorded").to_owned();

    let (s, hand) = app.get(&format!("/v1/hands/{hand_id}"), None).await;
    assert_eq!(s, StatusCode::OK, "{hand}");
    assert_eq!(hand["tournament"], id.as_str());
    assert!(hand["table"].is_null());
    assert_eq!(hand["table_number"], tid);
    assert_eq!(
        hand["reveal_at"],
        Value::Null,
        "unknown while the tournament runs"
    );
    assert_eq!(cards(&hand), [Value::Null, Value::Null]);
    // However long it runs, nothing opens up.
    app.clock.advance(10 * DAY_MS);
    let (_, hand) = app.get(&format!("/v1/hands/{hand_id}"), None).await;
    assert_eq!(cards(&hand), [Value::Null, Value::Null]);
    assert_eq!(hand["reveal"], "partial");
    let (_, mine) = app
        .get(&format!("/v1/hands/{hand_id}"), Some(&p.token))
        .await;
    assert_eq!(
        mine["seats"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["cards"].is_array())
            .count(),
        1
    );
    let (_, list) = app.get(&format!("/v1/hands?tournament={id}"), None).await;
    assert_eq!(list["hands"].as_array().unwrap().len(), 1);
    assert_eq!(list["hands"][0]["table"], Value::Null);

    // Play it out: the hands become public a day after the finish.
    let players = [p.clone(), q.clone()];
    let mut rng = Rng::new(3);
    let done = crate::tournaments::play_tournament(&app, &id, &players, &mut rng).await;
    assert_eq!(done["tournament"]["phase"], "finished");
    let (_, hand) = app.get(&format!("/v1/hands/{hand_id}"), None).await;
    let reveal_at = hand["reveal_at"].as_u64().expect("known once it finished");
    let finished = reveal_at - DAY_MS;
    assert!(
        (START + 10 * DAY_MS..=app.clock.now()).contains(&finished),
        "finished at {finished}"
    );
    assert_eq!(cards(&hand), [Value::Null, Value::Null]);
    app.clock.set(reveal_at);
    let (_, hand) = app.get(&format!("/v1/hands/{hand_id}"), None).await;
    assert!(cards(&hand).iter().all(Value::is_array), "{hand}");
    assert_eq!(hand["reveal"], "all");
}
