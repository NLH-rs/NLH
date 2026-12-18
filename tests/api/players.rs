//! Unique names, public player profiles and private player notes.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

async fn put_note(app: &App, who: &Player, about: &str, body: Value) -> (StatusCode, Value) {
    app.call(
        "PUT",
        &format!("/v1/me/notes/{about}"),
        Some(&who.token),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn benchmark_filters_are_strict() {
    let app = App::play("");
    for query in [
        "from=-1",
        "from=5&to=5",
        "to=bad",
        "player=",
        "asset=!",
        "sort=profit",
        "order=down",
        "mode=bot",
        "money=all",
        "kind=game",
        "limit=0",
        "limit=101",
        "offset=-1",
        "min_hands=-1",
        "unknown=1",
    ] {
        let (s, body) = app.get(&format!("/v1/benchmarks?{query}"), None).await;
        assert_error(s, &body, StatusCode::BAD_REQUEST, "invalid_query");
    }
}

#[tokio::test]
async fn names_are_unique_whatever_their_case_or_spacing() {
    let app = App::play("");
    app.signup("Alice  Smith").await;
    for taken in ["alice smith", "  ALICE SMITH ", "Alice Smith"] {
        let (s, v) = app
            .call("POST", "/v1/accounts", None, Some(json!({"name": taken})))
            .await;
        assert_error(s, &v, StatusCode::CONFLICT, "name_taken");
    }
    // A taken name costs nothing: no account, no starting chips.
    app.signup("Alice").await;
    let (s, v) = app.get("/v1/players/alice", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["name"], "Alice");
    app.assert_books();
}

#[tokio::test]
async fn profiles_are_public_and_found_by_id_or_name() {
    let app = App::play("");
    let alice = app.signup("Alice").await;
    app.clock.advance(5_000);
    let bob = app.signup("Bob").await;

    let (s, v) = app.get(&format!("/v1/players/{}", alice.id), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let empty = json!({"count": 0, "sample_size": 0, "rate": null});
    assert_eq!(
        v,
        json!({
            "id": alice.id.to_string(), "name": "Alice", "created_at": START, "hands_played": 0,
            "stats": {"vpip": empty, "pfr": empty, "aggression": empty,
                      "three_bet": empty, "ats": empty, "fold_to_three_bet": empty,
                      "flop_cbet": empty, "wtsd": empty, "wsd": empty,
                      "bb_per_100": {"sample_size": 0, "rate": null}},
            "segments": []
        })
    );
    let (s, by_name) = app.get("/v1/players/BOB", None).await;
    assert_eq!(s, StatusCode::OK, "{by_name}");
    assert_eq!(by_name["id"], bob.id.to_string());
    assert_eq!(by_name["created_at"], START + 5_000);
    // Names with spaces are percent-encoded.
    app.signup("Carl Jr").await;
    let (s, v) = app.get("/v1/players/carl%20jr", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    for unknown in [
        "00000000-0000-4000-8000-000000000000",
        "nobody",
        "bob%20smith",
    ] {
        let (s, v) = app.get(&format!("/v1/players/{unknown}"), None).await;
        assert_error(s, &v, StatusCode::NOT_FOUND, "player_not_found");
    }
    // Nothing private leaks.
    let (_, v) = app.get(&format!("/v1/players/{}", alice.id), None).await;
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys.len(), 6, "{keys:?}");
}

#[tokio::test]
async fn hands_played_counts_the_hands_a_player_was_dealt_into() {
    let app = App::play("");
    app.tick(0);
    let (a, b, c) = (
        app.signup("a").await,
        app.signup("b").await,
        app.signup("c").await,
    );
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
        table = v["id"].as_str().unwrap().to_owned();
    }
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    app.tick(1_000);
    play_hand(&app, &table, &[&a, &b], Style::Fold).await;
    for (who, hands) in [(&a, 2), (&b, 2), (&c, 0)] {
        let (_, v) = app.get(&format!("/v1/players/{}", who.id), None).await;
        assert_eq!(v["hands_played"], hands, "{}", who.name);
        if hands > 0 {
            assert_eq!(v["segments"].as_array().unwrap().len(), 1);
            let segment = &v["segments"][0];
            assert_eq!(segment["table_id"], table);
            assert_eq!(segment["dealt"], 2);
            assert_eq!(segment["small_blind"], 1);
            assert_eq!(segment["big_blind"], 2);
            assert_eq!(segment["stats"], v["stats"]);
            assert_eq!(segment["hands_played"], hands);
            assert_eq!(
                segment["stats"]["bb_per_100"],
                json!({"sample_size": 2, "rate": 0.0})
            );
            let none = json!({"count": 0, "sample_size": hands, "rate": 0.0});
            assert_eq!(v["stats"]["vpip"], none);
            assert_eq!(v["stats"]["pfr"], none);
            assert_eq!(
                v["stats"]["aggression"],
                json!({"count": 0, "sample_size": 0, "rate": null})
            );
        }
    }

    // Heads-up shove and call: both enter voluntarily, only one raises.
    app.tick(1_000);
    play_hand(&app, &table, &[&a, &b], Style::AllIn).await;
    let mut raises = 0;
    for who in [&a, &b] {
        let (_, v) = app.get(&format!("/v1/players/{}", who.id), None).await;
        let stats = &v["stats"];
        assert_eq!(
            stats["vpip"],
            json!({"count": 1, "sample_size": 3, "rate": 1.0 / 3.0})
        );
        raises += stats["pfr"]["count"].as_u64().unwrap();
        assert_eq!(stats["pfr"]["sample_size"], 3);
        assert_eq!(stats["aggression"]["sample_size"], 0);
        assert_eq!(
            stats["wtsd"],
            json!({"count": 1, "sample_size": 1, "rate": 1.0})
        );
        assert_eq!(stats["wsd"]["sample_size"], 1);
        assert_eq!(stats["flop_cbet"]["sample_size"], 0);
    }
    assert_eq!(raises, 1);
}

#[tokio::test]
async fn notes_are_private_validated_and_bounded() {
    let app = App::play("[accounts]\nmax_notes = 2\nmax_note_bytes = 20");
    let (me, ann, bob, cy) = (
        app.signup("me").await,
        app.signup("ann").await,
        app.signup("bob").await,
        app.signup("cy").await,
    );

    let (s, v) = app.get("/v1/me/notes", Some(&me.token)).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"notes": []})));

    let (s, note) = put_note(
        &app,
        &me,
        &ann.id.to_string(),
        json!({"text": "calls too much", "label": "green"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{note}");
    assert_eq!(
        note,
        json!({"player": ann.id.to_string(), "name": "ann", "text": "calls too much",
               "label": "green", "updated_at": START})
    );
    app.clock.advance(1_000);
    let (s, v) = put_note(
        &app,
        &me,
        &bob.id.to_string(),
        json!({"text": "", "label": "red"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "a label alone is a note: {v}");
    let (_, v) = app.get("/v1/me/notes", Some(&me.token)).await;
    let players: Vec<&str> = v["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["player"].as_str().unwrap())
        .collect();
    assert_eq!(
        players,
        [bob.id.to_string(), ann.id.to_string()],
        "newest first"
    );
    assert!(v["notes"][0]["label"] == "red" && v["notes"][0]["text"] == "");

    // Replacing is allowed at the limit, adding is not.
    app.clock.advance(1_000);
    let (s, v) = put_note(
        &app,
        &me,
        &ann.id.to_string(),
        json!({"text": "folds a lot"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["label"].is_null());
    let (s, v) = put_note(&app, &me, &cy.id.to_string(), json!({"text": "x"})).await;
    assert_error(s, &v, StatusCode::CONFLICT, "notes_limit");

    // Other accounts never see mine.
    let (_, v) = app.get("/v1/me/notes", Some(&ann.token)).await;
    assert_eq!(v, json!({"notes": []}));

    // Validation.
    let (s, v) = put_note(
        &app,
        &me,
        &ann.id.to_string(),
        json!({"text": "x".repeat(21)}),
    )
    .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");
    let (s, v) = put_note(
        &app,
        &me,
        &ann.id.to_string(),
        json!({"text": "ok", "label": "pink"}),
    )
    .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
    let (s, v) = put_note(
        &app,
        &me,
        &ann.id.to_string(),
        json!({"text": "ok", "extra": 1}),
    )
    .await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
    let (s, v) = put_note(&app, &me, &me.id.to_string(), json!({"text": "me"})).await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");
    let (s, v) = put_note(
        &app,
        &me,
        "00000000-0000-4000-8000-000000000000",
        json!({"text": "ghost"}),
    )
    .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "player_not_found");
    let (s, v) = put_note(&app, &me, "not-a-uuid", json!({"text": "x"})).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "invalid_path");
    let (s, v) = app.call("GET", "/v1/me/notes", None, None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");

    // Empty text and no label deletes; so does DELETE, which is idempotent.
    let (s, v) = put_note(
        &app,
        &me,
        &bob.id.to_string(),
        json!({"text": " ", "label": null}),
    )
    .await;
    assert_eq!((s, v), (StatusCode::NO_CONTENT, Value::Null));
    let path = format!("/v1/me/notes/{}", ann.id);
    let (s, _) = app.call("DELETE", &path, Some(&me.token), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = app.call("DELETE", &path, Some(&me.token), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = app.get("/v1/me/notes", Some(&me.token)).await;
    assert_eq!(v, json!({"notes": []}));
    let (s, v) = app
        .call(
            "DELETE",
            "/v1/me/notes/00000000-0000-4000-8000-000000000000",
            Some(&me.token),
            None,
        )
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "player_not_found");
}
