//! Agent keys, their scope, the agent mark on seats and the turn long poll.

use std::{sync::Arc, time::Duration};

use axum::http::StatusCode;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::common::*;

pub const SEAT: fn() -> Value = || json!({"preset": "PLAY 1/2", "buy_in": 100});

/// Mints an agent key for `p` with its account token.
pub async fn agent_key(app: &App, p: &Player, name: &str) -> (String, String) {
    let (s, v) = app
        .post("/v1/me/agent-keys", &p.token, json!({"name": name}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    (
        v["id"].as_str().expect("id").to_owned(),
        v["token"].as_str().expect("token").to_owned(),
    )
}

pub async fn edit_key(app: &App, owner: &Player, id: &str, body: Value) -> Value {
    let (status, reply) = app
        .call(
            "PATCH",
            &format!("/v1/me/agent-keys/{id}"),
            Some(&owner.token),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

/// Seats `a` and `b` at one table and deals; returns the table id.
pub async fn heads_up(app: &App, a: &Player, b: &Player) -> String {
    let (s, v) = app.post("/v1/tables/seat", &a.token, SEAT()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let table = v["id"].as_str().expect("table").to_owned();
    let (s, v) = app
        .post(
            &format!("/v1/tables/{table}/join"),
            &b.token,
            json!({"buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    app.tick(0);
    table
}

async fn table(app: &App, id: &str, token: Option<&str>) -> Value {
    let (s, v) = app.get(&format!("/v1/tables/{id}"), token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

/// The player to act at `table` and the other one.
fn actor_first<'a>(view: &Value, a: &'a Player, b: &'a Player) -> (&'a Player, &'a Player) {
    let seat = view["table"]["hand"]["actor"].as_u64().expect("actor") as usize;
    let who = view["table"]["seats"][seat]["player"].as_str().expect("id");
    if a.id.to_string() == who {
        (a, b)
    } else {
        (b, a)
    }
}

pub fn live_seat<'a>(seats: &'a Value, player: &Player) -> &'a Value {
    seats
        .as_array()
        .unwrap()
        .iter()
        .find(|seat| seat["player"] == player.id.to_string())
        .unwrap()
}

#[tokio::test]
async fn live_alias_follows_the_exact_latest_accepted_cash_action() {
    let app = App::play("");
    let (a, b) = (app.signup("Alice").await, app.signup("Bob").await);
    let id = heads_up(&app, &a, &b).await;
    let initial = table(&app, &id, None).await;
    let (actor, other) = actor_first(&initial, &a, &b);
    let (first_id, first) = agent_key(&app, actor, "Private laptop").await;
    let (second_id, second) = agent_key(&app, actor, "Private phone").await;
    edit_key(
        &app,
        actor,
        &first_id,
        json!({
            "benchmark_label":"Public Model A", "benchmark_profile":true
        }),
    )
    .await;
    edit_key(
        &app,
        actor,
        &second_id,
        json!({"benchmark_label":"Public Model B"}),
    )
    .await;
    let initial = table(&app, &id, None).await;
    assert!(
        live_seat(&initial["table"]["seats"], actor)
            .get("agent_alias")
            .is_none()
    );
    let actions = format!("/v1/tables/{id}/actions");

    let mut view = initial;
    for (token, action, alias, agent) in [
        (&first, json!({"type":"call"}), Some("Public Model A"), true),
        (
            &other.token,
            json!({"type":"raise","to":6}),
            Some("Public Model A"),
            true,
        ),
        (&second, json!({"type":"call"}), None, true),
        (
            &other.token,
            json!({"type":"check"}),
            Some("Public Model B"),
            true,
        ),
        (&actor.token, json!({"type":"check"}), None, false),
    ] {
        let (status, reply) = app
            .post(
                &actions,
                token,
                json!({
                    "revision":view["revision"], "action":action
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        assert_eq!(live_seat(&reply["table"]["seats"], actor)["agent"], agent);
        assert_eq!(
            live_seat(&reply["table"]["seats"], actor)
                .get("agent_alias")
                .and_then(Value::as_str),
            alias
        );
        assert_eq!(reply["names"][actor.id.to_string()], actor.name);
        let public = table(&app, &id, None).await;
        assert_eq!(
            live_seat(&public["table"]["seats"], actor)
                .get("agent_alias")
                .and_then(Value::as_str),
            alias
        );
        let (_, compact) = app
            .get(&format!("/v1/tables/{id}?format=compact"), None)
            .await;
        assert_eq!(
            live_seat(&compact["seats"], actor)
                .get("agent_alias")
                .and_then(Value::as_str),
            alias
        );
        for private in [
            "Private laptop",
            "Private phone",
            &first_id,
            &second_id,
            &first,
            &second,
        ] {
            assert!(!public.to_string().contains(private), "{public}");
        }
        if token == &second {
            // Profile consent is live; enabling it discloses this exact key
            // with no new accepted action. A stale owner action cannot clear it.
            edit_key(&app, actor, &second_id, json!({"benchmark_profile":true})).await;
            let (status, _) = app
                .post(
                    &actions,
                    &actor.token,
                    json!({
                        "revision":view["revision"], "action":{"type":"check"}
                    }),
                )
                .await;
            assert_eq!(status, StatusCode::CONFLICT);
            let changed = table(&app, &id, None).await;
            assert_eq!(changed["revision"], reply["revision"]);
            assert_eq!(
                live_seat(&changed["table"]["seats"], actor)["agent_alias"],
                "Public Model B"
            );
        }
        view = reply;
    }
}

#[tokio::test]
async fn benchmarks_use_accepted_decisions_not_the_seat_mark() {
    let app = App::play("");
    let a = app.signup("Alice").await;
    let b = app.signup("Bob").await;
    let id = heads_up(&app, &a, &b).await;
    let view = table(&app, &id, None).await;
    let (first, other) = actor_first(&view, &a, &b);
    let (first_id, first_key) = agent_key(&app, first, "first").await;
    let (other_id, other_key) = agent_key(&app, other, "other").await;
    let actions = format!("/v1/tables/{id}/actions");
    for (token, action) in [
        (&first.token, json!({"type":"call"})),
        (&other_key, json!({"type":"raise","to":6})),
        (&first_key, json!({"type":"fold"})),
    ] {
        let v = table(&app, &id, None).await;
        let (s, reply) = app
            .post(
                &actions,
                token,
                json!({"revision":v["revision"],"action":action}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{reply}");
    }
    // Both seats now have agent marks. Neither player acts in the next
    // hand: the small blind times out and the big blind gets a walk.
    app.tick(1_000);
    app.tick(10_001);
    let (s, v) = app
        .get("/v1/benchmarks?mode=agent&money=play&asset=play", None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v,
        json!({"total":1,"players":[{
            "id":other.id,"name":other.name,"hands":1,"net_bb":1.0,
            "bb_per_100":100.0,"last_played":START
        }]})
    );
    let (_, all) = app
        .get(
            "/v1/benchmarks?min_hands=2&sort=name&order=asc&limit=1",
            None,
        )
        .await;
    assert_eq!(all["total"], 2, "{all}");
    assert_eq!(all["players"][0]["name"], "Alice");
    assert_eq!(all["players"][0]["last_played"], START + 11_001);
    let (_, beyond) = app.get("/v1/benchmarks?offset=2", None).await;
    assert_eq!(beyond, json!({"total":2,"players":[]}));
    for player in ["aLiCe".to_owned(), a.id.to_string()] {
        let (_, page) = app
            .get(
                &format!(
                    "/v1/benchmarks?from={START}&to={}&kind=cash&asset=play&player={player}",
                    START + 11_001
                ),
                None,
            )
            .await;
        assert_eq!(page["total"], 1, "{page}");
        assert_eq!(page["players"][0]["id"], a.id.to_string());
        assert_eq!(page["players"][0]["hands"], 1);
    }
    for filter in [
        "kind=tournament",
        "min_hands=3",
        "player=nobody",
        "asset=other",
        "money=real&asset=play",
    ] {
        let (_, page) = app.get(&format!("/v1/benchmarks?{filter}"), None).await;
        assert_eq!(page, json!({"total":0,"players":[]}));
    }

    let key_benchmarks = "/v1/benchmarks?mode=key";
    let (_, hidden) = app.get(key_benchmarks, None).await;
    assert_eq!(hidden, json!({"total":0,"players":[]}));
    for (owner, key_id) in [(first, &first_id), (other, &other_id)] {
        let (s, body) = app
            .call(
                "PATCH",
                &format!("/v1/me/agent-keys/{key_id}"),
                Some(&owner.token),
                Some(json!({"name":" private nickname ","benchmark_label":" Model One "})),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["id"], *key_id);
        assert_eq!(body["name"], "private nickname");
        assert_eq!(body["benchmark_label"], "Model One");
        assert_eq!(body["benchmark_profile"], false);
        assert!(body.get("token").is_none());
    }
    // The owner+key decisions on the first seat don't qualify. The other
    // key's earlier hand becomes visible only under its public alias.
    let (s, published) = app
        .get(&format!("{key_benchmarks}&player=model%20one"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{published}");
    let public_id = published["players"][0]["id"].as_str().expect("public id");
    assert!(public_id.parse::<uuid::Uuid>().is_ok());
    assert_ne!(public_id, other_id);
    assert_ne!(public_id, other.id.to_string());
    assert_eq!(
        published,
        json!({"total":1,"players":[{
            "id":public_id,"name":"Model One","hands":1,"net_bb":1.0,
            "bb_per_100":100.0,"last_played":START
        }]})
    );
    for private in [&other_id, &other.id.to_string(), &other.name] {
        let (_, page) = app
            .get(&format!("{key_benchmarks}&player={private}"), None)
            .await;
        assert_eq!(page["total"], 0, "{page}");
    }
    let path = format!("/v1/me/agent-keys/{other_id}");
    let (_, hands) = app.get(&format!("/v1/hands?table={id}"), None).await;
    let hand = hands["hands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hand| hand["ended_at"] == START)
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let export = format!("/hand/{hand}.json");
    let other_account = other.id.to_string();
    let other_seat = |detail: &Value| {
        detail["seats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|seat| seat["player"] == other_account)
            .unwrap()
            .clone()
    };
    let (_, detail) = app.get(&export, None).await;
    assert!(other_seat(&detail).get("agent_alias").is_none());
    for (auth, want) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some(other_key.as_str()), StatusCode::FORBIDDEN),
        (Some(first.token.as_str()), StatusCode::NOT_FOUND),
    ] {
        let (s, body) = app
            .call("PATCH", &path, auth, Some(json!({"name":"no"})))
            .await;
        assert_eq!(s, want, "{body}");
    }
    for body in [
        json!({}),
        json!({"name":""}),
        json!({"name":null}),
        json!({"benchmark_label":" "}),
    ] {
        let (s, reply) = app
            .call("PATCH", &path, Some(&other.token), Some(body))
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{reply}");
    }
    let (s, renamed) = app
        .call(
            "PATCH",
            &path,
            Some(&other.token),
            Some(json!({"name":"new private"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["benchmark_label"], "Model One");
    assert_eq!(app.get("/v1/me", Some(&other_key)).await.0, StatusCode::OK);
    let (_, svg) = app.get("/benchmarks.svg?players=key", None).await;
    let svg = svg.as_str().unwrap();
    assert!(svg.contains("Model One"));
    assert!(!svg.contains("/player/"));
    let (s, linked) = app
        .call(
            "PATCH",
            &path,
            Some(&other.token),
            Some(json!({"benchmark_profile":true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{linked}");
    assert_eq!(linked["benchmark_profile"], true);
    let (_, detail) = app.get(&export, None).await;
    let seat = other_seat(&detail);
    assert_eq!(seat["agent_alias"], "Model One");
    assert_eq!(seat["name"], other.name);
    assert!(seat.get("agent_key").is_none());
    let (_, keys) = app.get("/v1/me/agent-keys", Some(&other.token)).await;
    assert!(
        keys["keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|key| { key["id"] == other_id && key["benchmark_profile"] == true })
    );
    let (_, page) = app.get(key_benchmarks, None).await;
    assert_eq!(page["players"][0]["player_id"], other.id.to_string());
    let (_, svg) = app.get("/benchmarks.svg?players=key", None).await;
    assert!(
        svg.as_str()
            .unwrap()
            .contains(&format!("/player/{}?benchmark_key={public_id}", other.id))
    );
    let (_, image) = app.get(&format!("/hand/{hand}.svg"), None).await;
    assert!(image.as_str().unwrap().contains("Model One"));
    let (s, unlinked) = app
        .call(
            "PATCH",
            &path,
            Some(&other.token),
            Some(json!({"benchmark_profile":false})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{unlinked}");
    let (_, detail) = app.get(&export, None).await;
    assert!(other_seat(&detail).get("agent_alias").is_none());
    assert_eq!(app.get(key_benchmarks, None).await.1, published);
    let (s, _) = app
        .call(
            "PATCH",
            &path,
            Some(&other.token),
            Some(json!({"benchmark_profile":true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = app
        .call(
            "PATCH",
            &path,
            Some(&other.token),
            Some(json!({"benchmark_label":null})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        app.get(key_benchmarks, None).await.1,
        json!({"total":0,"players":[]})
    );
    let (s, _) = app
        .call(
            "PATCH",
            &path,
            Some(&other.token),
            Some(json!({"benchmark_label":"Model Two"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, page) = app
        .get(&format!("{key_benchmarks}&player={public_id}"), None)
        .await;
    assert_eq!(page["players"][0]["name"], "Model Two");
    assert_eq!(page["players"][0]["hands"], 1);
    assert!(page["players"][0].get("player_id").is_none());
    assert_eq!(
        app.call("DELETE", &path, Some(&other.token), None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.get(key_benchmarks, None).await.1["total"], 0);
    assert_eq!(app.get("/v1/benchmarks?mode=agent", None).await.1, v);
}

#[tokio::test]
async fn agent_key_lifecycle_and_last_use() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    // Every account starts with its default key; `max` counts only the keys
    // the owner creates.
    let (s, v) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["max"], 5);
    assert_eq!(v["keys"].as_array().expect("keys").len(), 1);
    assert_eq!(v["keys"][0]["default"], true);
    assert_eq!(v["keys"][0]["name"], "Default");

    let (s, created) = app
        .post(
            "/v1/me/agent-keys",
            &alice.token,
            json!({"name": " laptop "}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("token").to_owned();
    assert!(
        token.starts_with("nlh_agent_") && token.len() == 10 + 43,
        "{token}"
    );
    assert_eq!(created["name"], "laptop");
    assert_eq!(created["created_at"], START);
    let id = created["id"].as_str().expect("id").to_owned();

    // Listing never reveals the secret.
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    // The default key comes first.
    assert_eq!(listed["keys"][0]["default"], true);
    assert_eq!(listed["keys"][1]["id"], id);
    assert_eq!(listed["keys"][1]["default"], false);
    assert!(
        listed["keys"][1].get("token").is_none() && listed["keys"][1]["last_used_at"].is_null()
    );

    // The key authenticates as the account.
    let (s, me) = app.get("/v1/me", Some(&token)).await;
    assert_eq!(s, StatusCode::OK, "{me}");
    assert_eq!(me["id"], alice.id.to_string());
    let used = |v: &Value| v["keys"][1]["last_used_at"].as_u64();
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(used(&listed), Some(START));
    // The use is recorded at most once a minute.
    app.clock.advance(30_000);
    app.get("/v1/me", Some(&token)).await;
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(used(&listed), Some(START));
    app.clock.advance(31_000);
    app.get("/v1/me", Some(&token)).await;
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(used(&listed), Some(START + 61_000));

    // Bodies are strict.
    for body in [
        json!({"name": "x", "scope": "all"}),
        json!({}),
        json!({"name": "  "}),
    ] {
        let (s, v) = app.post("/v1/me/agent-keys", &alice.token, body).await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY, "{s} {v}");
    }

    // Revocation is immediate, and only the owner's own key can be revoked.
    let bob = app.signup("bob").await;
    let (s, v) = app
        .call(
            "DELETE",
            &format!("/v1/me/agent-keys/{id}"),
            Some(&bob.token),
            None,
        )
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");
    let (s, _) = app
        .call(
            "DELETE",
            &format!("/v1/me/agent-keys/{id}"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, v) = app.get("/v1/me", Some(&token)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    // Revoking an ordinary key leaves the default key alone.
    let (s, _) = app
        .get("/v1/me/agent-keys/default", Some(&alice.token))
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = app
        .call(
            "DELETE",
            &format!("/v1/me/agent-keys/{id}"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_error(s, &v, StatusCode::NOT_FOUND, "not_found");

    // Malformed keys never reach the database.
    for bad in ["nlh_agent_short", &format!("nlh_agent_{}", "!".repeat(43))] {
        let (s, v) = app.get("/v1/me", Some(bad)).await;
        assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    }
}

/// The owner's default key: `GET /v1/me/agent-keys/default`.
async fn default_key(app: &App, token: &str) -> (StatusCode, Value) {
    app.get("/v1/me/agent-keys/default", Some(token)).await
}

#[tokio::test]
async fn the_default_key_is_there_from_sign_up_and_can_be_shown_again() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (s, first) = default_key(&app, &alice.token).await;
    assert_eq!(s, StatusCode::OK, "{first}");
    let key = first["token"].as_str().expect("token").to_owned();
    assert!(
        key.starts_with("nlh_agent_") && key.len() == 10 + 43,
        "{key}"
    );
    // Shown again and again, always the same secret, and it plays.
    let (_, second) = default_key(&app, &alice.token).await;
    assert_eq!(second, first);
    let (s, me) = app.get("/v1/me", Some(&key)).await;
    assert_eq!(s, StatusCode::OK, "{me}");
    assert_eq!(me["id"], alice.id.to_string());
    // It is the key the list calls the default one; the list never has secrets.
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(listed["keys"][0]["id"], first["id"]);
    assert_eq!(listed["keys"][0]["default"], true);
    assert!(listed["keys"][0].get("token").is_none());
    // Another account has another key.
    let bob = app.signup("bob").await;
    let (_, theirs) = default_key(&app, &bob.token).await;
    assert_ne!(theirs["token"], first["token"]);

    // The secret is never shown to an agent key, not even its own.
    let (s, v) = default_key(&app, &key).await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "agent_key_forbidden");
    let (s, v) = default_key(&app, "nlh_nope").await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, v) = app.get("/v1/me/agent-keys/default", None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
}

#[tokio::test]
async fn accounts_from_before_default_keys_get_theirs_on_first_sight() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nlh.sqlite");
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("cfg");
    cfg.database.path = path.to_string_lossy().into_owned();
    let store = nlh::store::Store::open(&cfg.database).expect("store");
    let app = App::with_store(cfg, &secrets(false), store, nlh::Clock::manual(START));
    let alice = app.signup("alice").await;
    // Make alice look like an account created before the default key existed.
    let side = rusqlite::Connection::open(&path).expect("side connection");
    side.execute("DELETE FROM agent_keys", []).expect("legacy");
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert!(listed["keys"].as_array().expect("keys").is_empty());
    let (s, shown) = default_key(&app, &alice.token).await;
    assert_eq!(s, StatusCode::OK, "{shown}");
    let (s, _) = app
        .get("/v1/me", Some(shown["token"].as_str().expect("token")))
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(listed["keys"].as_array().expect("keys").len(), 1);
    // Only the hash is stored, never the secret.
    let stored: Vec<Vec<u8>> = side
        .prepare("SELECT token_hash FROM agent_keys")
        .expect("prepare")
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].len(), 32);
}

#[tokio::test]
async fn rotating_the_account_token_changes_the_default_key_only() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (_, old) = default_key(&app, &alice.token).await;
    let old = old["token"].as_str().expect("token").to_owned();
    let (_, own) = agent_key(&app, &alice, "mine").await;
    let (s, rotated) = app.post_empty("/v1/me/token", &alice.token).await;
    assert_eq!(s, StatusCode::OK, "{rotated}");
    let token = rotated["token"].as_str().expect("token");
    // The old default key stops working; the new one is derived from the new token.
    let (s, v) = app.get("/v1/me", Some(&old)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, new) = default_key(&app, token).await;
    assert_eq!(s, StatusCode::OK, "{new}");
    let new = new["token"].as_str().expect("token").to_owned();
    assert_ne!(new, old);
    let (s, _) = app.get("/v1/me", Some(&new)).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = app.get("/v1/me", Some(&own)).await;
    assert_eq!(s, StatusCode::OK, "ordinary keys are untouched");
    let (_, listed) = app.get("/v1/me/agent-keys", Some(token)).await;
    assert_eq!(listed["keys"].as_array().expect("keys").len(), 2);
}

#[tokio::test]
async fn revoking_the_default_key_resets_it() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (_, shown) = default_key(&app, &alice.token).await;
    let (id, key) = (
        shown["id"].as_str().expect("id").to_owned(),
        shown["token"].as_str().expect("token").to_owned(),
    );
    let (s, _) = app
        .call(
            "DELETE",
            &format!("/v1/me/agent-keys/{id}"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, v) = app.get("/v1/me", Some(&key)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    // The owner always has a default key: the next request provisions a new
    // one with another id and another working secret.
    let (s, fresh) = default_key(&app, &alice.token).await;
    assert_eq!(s, StatusCode::OK, "{fresh}");
    assert_ne!(fresh["id"], shown["id"]);
    assert_ne!(fresh["token"], shown["token"]);
    let fresh_key = fresh["token"].as_str().expect("token").to_owned();
    let (s, _) = app.get("/v1/me", Some(&fresh_key)).await;
    assert_eq!(s, StatusCode::OK);
    let (_, again) = default_key(&app, &alice.token).await;
    assert_eq!(again, fresh, "stable until revoked again");
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(listed["keys"].as_array().expect("keys").len(), 1);
    // A rotation of the account token still re-derives it.
    let (_, rotated) = app.post_empty("/v1/me/token", &alice.token).await;
    let token = rotated["token"].as_str().expect("token").to_owned();
    let (s, v) = app.get("/v1/me", Some(&fresh_key)).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
    let (s, rederived) = default_key(&app, &token).await;
    assert_eq!(s, StatusCode::OK, "{rederived}");
    assert_eq!(rederived["id"], fresh["id"]);
    assert_ne!(rederived["token"], fresh["token"]);
    let (s, _) = app
        .get("/v1/me", Some(rederived["token"].as_str().expect("token")))
        .await;
    assert_eq!(s, StatusCode::OK);
    // Ordinary keys still work, with the full limit.
    for i in 0..5 {
        agent_key(
            &app,
            &Player {
                token: token.clone(),
                ..alice.clone()
            },
            &format!("k{i}"),
        )
        .await;
    }
}

#[tokio::test]
async fn keys_per_account_are_capped_by_config() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    // The default key is extra: five more fit.
    for i in 0..5 {
        agent_key(&app, &alice, &format!("key {i}")).await;
    }
    let (s, v) = app
        .post(
            "/v1/me/agent-keys",
            &alice.token,
            json!({"name": "one too many"}),
        )
        .await;
    assert_error(s, &v, StatusCode::CONFLICT, "agent_keys_limit");
    // The cap is per account.
    let bob = app.signup("bob").await;
    agent_key(&app, &bob, "bob's").await;
}

#[tokio::test]
async fn agent_keys_cannot_reach_owner_only_endpoints() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let (id, key) = agent_key(&app, &alice, "bot").await;
    let owner_only = [
        ("POST", "/v1/me/token", None),
        ("PUT", "/v1/me/payout", Some(json!({"address": null}))),
        (
            "POST",
            "/v1/withdrawals",
            Some(json!({"asset": "play", "chips": 1})),
        ),
        ("DELETE", "/v1/withdrawals/anything", None),
        ("GET", "/v1/me/agent-keys", None),
        ("GET", "/v1/me/agent-keys/default", None),
        ("POST", "/v1/me/agent-keys", Some(json!({"name": "child"}))),
    ];
    for (method, path, body) in owner_only {
        let (s, v) = app.call(method, path, Some(&key), body).await;
        assert_error(s, &v, StatusCode::FORBIDDEN, "agent_key_forbidden");
    }
    let (s, v) = app
        .call(
            "DELETE",
            &format!("/v1/me/agent-keys/{id}"),
            Some(&key),
            None,
        )
        .await;
    assert_error(s, &v, StatusCode::FORBIDDEN, "agent_key_forbidden");
    // Nothing happened: the key is still there and the payout untouched.
    let (_, listed) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert_eq!(listed["keys"].as_array().expect("keys").len(), 2);

    // Everything a player needs works with the key.
    for (method, path, body) in [
        ("GET", "/v1/me", None),
        ("GET", "/v1/me/notes", None),
        ("GET", "/v1/me/turns", None),
        ("GET", "/v1/withdrawals", None),
        ("POST", "/v1/ws/ticket", None),
        ("POST", "/v1/tables/seat", Some(SEAT())),
    ] {
        let (s, v) = app.call(method, path, Some(&key), body).await;
        assert_eq!(s, StatusCode::OK, "{method} {path}: {v}");
    }

    // Rotating the account token does not touch ordinary agent keys.
    let (s, v) = app.post_empty("/v1/me/token", &alice.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = app.get("/v1/me", Some(&key)).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn the_agent_mark_follows_who_acted() {
    let app = App::play("");
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let (_, key_a) = agent_key(&app, &alice, "a").await;
    let table_id = heads_up(&app, &alice, &bob).await;
    let flags = |v: &Value| -> Vec<bool> {
        v["table"]["seats"]
            .as_array()
            .expect("seats")
            .iter()
            .filter(|s| !s.is_null())
            .map(|s| s["agent"].as_bool().expect("every seat has the flag"))
            .collect()
    };
    let seat_of = |v: &Value, p: &Player| -> usize {
        v["table"]["seats"]
            .as_array()
            .expect("seats")
            .iter()
            .position(|s| s["player"] == p.id.to_string())
            .expect("seated")
    };
    let v = table(&app, &table_id, None).await;
    assert_eq!(flags(&v), [false, false]);

    // Whoever is to act plays; make alice act through her agent key.
    let order = |v: &Value| actor_first(v, &alice, &bob).0.id == alice.id;
    if !order(&v) {
        let (s, r) = app
            .post(
                &format!("/v1/tables/{table_id}/actions"),
                &bob.token,
                json!({"revision": v["revision"], "action": {"type": "call"}}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{r}");
    }
    let v = table(&app, &table_id, None).await;
    assert!(order(&v), "alice acts now");
    let (s, r) = app
        .post(
            &format!("/v1/tables/{table_id}/actions"),
            &key_a,
            json!({"revision": v["revision"], "action": {"type": "raise", "to": 6}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let v = table(&app, &table_id, None).await;
    let a = seat_of(&v, &alice);
    assert_eq!(
        v["table"]["seats"][a]["agent"], true,
        "alice's seat is marked for everyone"
    );
    assert_eq!(v["table"]["seats"][seat_of(&v, &bob)]["agent"], false);
    // The flag is part of the player's own view too, and of the turn long poll.
    let (_, mine) = app.get("/v1/me/turns", Some(&bob.token)).await;
    // (the compact view lists only occupied seats and marks agents with `agent`).
    let marked = mine["turns"][0]["seats"]
        .as_array()
        .expect("seats")
        .iter()
        .find(|s| s["seat"] == a)
        .expect("alice's seat");
    assert_eq!(marked["agent"], true);

    // Bob (full token) calls; then alice takes back control with her account token.
    let (s, r) = app
        .post(
            &format!("/v1/tables/{table_id}/actions"),
            &bob.token,
            json!({"revision": v["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let v = table(&app, &table_id, None).await;
    assert_eq!(
        v["table"]["seats"][a]["agent"], true,
        "other players' actions do not clear it"
    );
    app.tick(1_100);
    let v = table(&app, &table_id, Some(&alice.token)).await;
    if v["table"]["hand"]["actor"].as_u64() == Some(a as u64) {
        let (s, r) = app
            .post(
                &format!("/v1/tables/{table_id}/actions"),
                &alice.token,
                json!({"revision": v["revision"], "action": {"type": "check"}}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{r}");
        let v = table(&app, &table_id, None).await;
        assert_eq!(
            v["table"]["seats"][a]["agent"], false,
            "the owner took control back"
        );
        // An agent action sets it again, and leaving clears it.
        let (_, turns) = app.get("/v1/me/turns", Some(&key_a)).await;
        if let Some(turn) = turns["turns"].get(0) {
            let (s, r) = app
                .post(
                    &format!("/v1/tables/{table_id}/actions"),
                    &key_a,
                    json!({"revision": turn["revision"], "action": {"type": "check"}}),
                )
                .await;
            assert_eq!(s, StatusCode::OK, "{r}");
            let v = table(&app, &table_id, None).await;
            assert_eq!(v["table"]["seats"][a]["agent"], true);
        }
    }
    let (s, r) = app
        .post_empty(&format!("/v1/tables/{table_id}/leave"), &key_a)
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let v = table(&app, &table_id, None).await;
    let still_seated = v["table"]["seats"]
        .as_array()
        .expect("seats")
        .iter()
        .any(|s| s["player"] == alice.id.to_string());
    if still_seated {
        assert_eq!(
            v["table"]["seats"][a]["agent"], false,
            "leaving clears the mark"
        );
    }
    app.assert_books();
}

#[tokio::test]
async fn the_agent_mark_and_alias_attribution_are_persisted_with_the_table() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut cfg = nlh::config::Config::from_toml_str(&play_config("")).expect("config");
    cfg.database.path = dir.path().join("nlh.sqlite").to_string_lossy().into_owned();
    let open = || {
        let store = nlh::store::Store::open(&cfg.database).expect("store");
        App::with_store(
            cfg.clone(),
            &secrets(false),
            store,
            nlh::Clock::manual(START),
        )
    };
    let app = open();
    app.tick(0);
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let table_id = heads_up(&app, &alice, &bob).await;
    let v = table(&app, &table_id, None).await;
    let (first, _) = actor_first(&v, &alice, &bob);
    let (id, key) = agent_key(&app, first, "Private").await;
    edit_key(
        &app,
        first,
        &id,
        json!({
            "benchmark_label":"Public Model", "benchmark_profile":true
        }),
    )
    .await;
    let (s, r) = app
        .post(
            &format!("/v1/tables/{table_id}/actions"),
            &key,
            json!({"revision": v["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    // Reopen both the SQLite alias index source and the game snapshot.
    drop(app);
    let restored = open();
    let view = table(&restored, &table_id, None).await;
    let seat = live_seat(&view["table"]["seats"], first);
    assert_eq!(seat["agent"], true);
    assert_eq!(seat["agent_alias"], "Public Model");
}

#[tokio::test]
async fn turns_answer_at_once_when_it_is_your_turn() {
    let app = App::play("");
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let (s, v) = app.get("/v1/me/turns", Some(&alice.token)).await;
    assert_eq!((s, &v), (StatusCode::OK, &json!({"turns": [], "seats": 0})));
    let table_id = heads_up(&app, &alice, &bob).await;
    let v = table(&app, &table_id, None).await;
    let (actor, other) = actor_first(&v, &alice, &bob);

    let started = Instant::now();
    let (s, mine) = app.get("/v1/me/turns?wait=30", Some(&actor.token)).await;
    assert_eq!(s, StatusCode::OK, "{mine}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "a pending turn does not wait"
    );
    assert_eq!(mine["seats"], 1);
    // A turn is the compact table view: ids, revision and deadline are in it.
    let turn = &mine["turns"][0];
    assert_eq!(turn["table"], table_id);
    assert_eq!(turn["revision"], v["revision"]);
    assert_eq!(turn["turn_deadline"], v["turn_deadline"]);
    assert!(turn.get("view").is_none() && turn.get("kind").is_none());
    assert!(turn.get("tournament").is_none() && turn.get("table_no").is_none());
    // It is exactly what the table endpoint shows this viewer in compact form.
    let (s, own) = app
        .get(
            &format!("/v1/tables/{table_id}?format=compact"),
            Some(&actor.token),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{own}");
    assert_eq!(turn, &own);
    // Your own cards are two-character strings.
    let me = turn["you"].as_u64().expect("you");
    let cards = turn["seats"]
        .as_array()
        .expect("seats")
        .iter()
        .find(|s| s["seat"] == me)
        .expect("own seat")["cards"]
        .as_array()
        .expect("cards")
        .clone();
    assert_eq!(cards.len(), 2);
    assert!(
        cards
            .iter()
            .all(|c| c.as_str().is_some_and(|c| c.len() == 2))
    );
    assert_eq!(turn["actor"], turn["you"]);
    assert!(turn["legal"]["actions"].as_array().expect("legal").len() >= 2);

    let (s, theirs) = app.get("/v1/me/turns", Some(&other.token)).await;
    assert_eq!(
        (s, &theirs),
        (StatusCode::OK, &json!({"turns": [], "seats": 1}))
    );
    // The wait is validated.
    let (s, v) = app.get("/v1/me/turns?wait=51", Some(&actor.token)).await;
    assert_error(s, &v, StatusCode::UNPROCESSABLE_ENTITY, "invalid_request");
    let (s, v) = app.get("/v1/me/turns?waiting=1", Some(&actor.token)).await;
    assert_error(s, &v, StatusCode::BAD_REQUEST, "invalid_query");
    let (s, v) = app.get("/v1/me/turns", None).await;
    assert_error(s, &v, StatusCode::UNAUTHORIZED, "unauthorized");
}

#[tokio::test]
async fn turns_wake_when_the_action_reaches_you_and_when_a_hand_is_dealt() {
    let app = Arc::new(App::play(""));
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let (s, v) = app.post("/v1/tables/seat", &alice.token, SEAT()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let table_id = v["id"].as_str().expect("id").to_owned();
    let (s, v) = app
        .post(
            &format!("/v1/tables/{table_id}/join"),
            &bob.token,
            json!({"buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // Nobody is to act before the deal; both wait.
    let poll = |app: &Arc<App>, p: &Player| {
        let (app, token) = (Arc::clone(app), p.token.clone());
        tokio::spawn(async move { app.get("/v1/me/turns?wait=20", Some(&token)).await })
    };
    let (wa, wb) = (poll(&app, &alice), poll(&app, &bob));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!wa.is_finished() && !wb.is_finished());
    app.tick(0);
    let v = table(&app, &table_id, None).await;
    let (actor, other) = actor_first(&v, &alice, &bob);
    let (first, second) = if actor.id == alice.id {
        (wa, wb)
    } else {
        (wb, wa)
    };
    let (s, got) = tokio::time::timeout(Duration::from_secs(5), first)
        .await
        .expect("the deal wakes the actor")
        .expect("task");
    assert_eq!(s, StatusCode::OK);
    assert_eq!(got["turns"][0]["table"], table_id);
    assert!(!second.is_finished(), "the other player keeps waiting");

    // The action reaches the other player: his wait ends with the turn.
    let (s, r) = app
        .post(
            &format!("/v1/tables/{table_id}/actions"),
            &actor.token,
            json!({"revision": got["turns"][0]["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let (s, got) = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("the action wakes the other player")
        .expect("task");
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        got["turns"][0]["you"],
        table(&app, &table_id, Some(&other.token)).await["table"]["you"]
    );
}

#[tokio::test]
async fn turns_time_out_empty_and_release_their_slot() {
    let app = App::play("");
    let alice = app.signup("alice").await;
    let started = Instant::now();
    let (s, v) = app.get("/v1/me/turns?wait=1", Some(&alice.token)).await;
    assert_eq!((s, &v), (StatusCode::OK, &json!({"turns": [], "seats": 0})));
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(900) && waited < Duration::from_secs(5),
        "{waited:?}"
    );
    // Waiters leave no subscriptions behind.
    assert_eq!(app.state.store().hub().topics(), 0);
}

#[tokio::test]
async fn turns_cover_tournament_tables() {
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
    app.tick(0);
    let (_, list) = app.get("/v1/tournaments", None).await;
    let id = list[0]["id"].as_str().expect("id").to_owned();
    let (a, b) = (app.signup("a").await, app.signup("b").await);
    let (_, key_a) = agent_key(&app, &a, "bot").await;
    let (_, key_b) = agent_key(&app, &b, "bot").await;
    for key in [&key_a, &key_b] {
        let (s, v) = app
            .post_empty(&format!("/v1/tournaments/{id}/register"), key)
            .await;
        assert_eq!(s, StatusCode::OK, "agent keys may register: {v}");
    }
    app.tick(1_100);
    let (s, ta) = app.get("/v1/me/turns", Some(&key_a)).await;
    assert_eq!(s, StatusCode::OK);
    let (_, tb) = app.get("/v1/me/turns", Some(&key_b)).await;
    let (turns, key) = if ta["turns"].as_array().expect("turns").is_empty() {
        (&tb, &key_b)
    } else {
        (&ta, &key_a)
    };
    assert_eq!(
        (ta["seats"].clone(), tb["seats"].clone()),
        (json!(1), json!(1))
    );
    let turn = &turns["turns"][0];
    assert_eq!(turn["tournament"], id);
    let no = turn["table_no"].as_u64().expect("table_no");
    assert!(turn.get("table").is_none());
    let (_, own) = app
        .get(
            &format!("/v1/tournaments/{id}/tables/{no}?format=compact"),
            Some(key),
        )
        .await;
    assert_eq!(turn, &own);

    // An agent acts, and the seat is marked in the spectator's view.
    let (s, r) = app
        .post(
            &format!("/v1/tournaments/{id}/tables/{no}/actions"),
            key,
            json!({"revision": turn["revision"], "action": {"type": "call"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let (_, spectator) = app
        .get(&format!("/v1/tournaments/{id}/tables/{no}"), None)
        .await;
    let marked: Vec<&Value> = spectator["table"]["seats"]
        .as_array()
        .expect("seats")
        .iter()
        .filter(|s| s["agent"] == true)
        .collect();
    assert_eq!(marked.len(), 1);
}
