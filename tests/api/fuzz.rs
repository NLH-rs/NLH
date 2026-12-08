//! Randomized API fuzzing: whatever is thrown at the server, a client mistake
//! is a 4xx with the uniform body, never a 5xx, and the books always balance.

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};

use crate::common::*;

const TEMPLATE: &str = r#"
[[lobby.tournaments]]
name = "HU"
asset = "play"
entry_fee = 10
min_entrants = 2
max_entrants = 3
starting_stack = 300
level_secs = 5
blinds = [[10,20],[20,40],[40,80],[80,160]]
payouts_bps = [7000, 3000]
start = "full"
"#;

#[derive(Clone, Copy)]
enum Shape {
    None,
    Account,
    Payout,
    Withdrawal,
    CreateTable,
    Seat,
    Join,
    Rebuy,
    Action,
    CreateTournament,
    Note,
}

const ENDPOINTS: &[(&str, &str, Shape)] = &[
    ("GET", "/v1/assets", Shape::None),
    ("POST", "/v1/accounts", Shape::Account),
    ("GET", "/v1/altcha", Shape::None),
    ("GET", "/v1/games", Shape::None),
    ("GET", "/v1/games/{w}", Shape::None),
    ("GET", "/v1/players/{w}", Shape::None),
    ("GET", "/v1/hands", Shape::None),
    ("GET", "/v1/hands/{w}", Shape::None),
    ("GET", "/v1/me/notes", Shape::None),
    ("PUT", "/v1/me/notes/{w}", Shape::Note),
    ("DELETE", "/v1/me/notes/{w}", Shape::None),
    ("GET", "/v1/me", Shape::None),
    ("POST", "/v1/me/token", Shape::None),
    ("PUT", "/v1/me/payout", Shape::Payout),
    ("GET", "/v1/deposit-address", Shape::None),
    ("GET", "/v1/deposits", Shape::None),
    ("POST", "/v1/withdrawals", Shape::Withdrawal),
    ("GET", "/v1/withdrawals", Shape::None),
    ("GET", "/v1/withdrawals/{w}", Shape::None),
    ("DELETE", "/v1/withdrawals/{w}", Shape::None),
    ("GET", "/v1/tables", Shape::None),
    ("POST", "/v1/tables", Shape::CreateTable),
    ("POST", "/v1/tables/seat", Shape::Seat),
    ("GET", "/v1/tables/{t}", Shape::None),
    ("DELETE", "/v1/tables/{t}", Shape::None),
    ("POST", "/v1/tables/{t}/join", Shape::Join),
    ("POST", "/v1/tables/{t}/rebuy", Shape::Rebuy),
    ("POST", "/v1/tables/{t}/leave", Shape::None),
    ("POST", "/v1/tables/{t}/actions", Shape::Action),
    ("GET", "/v1/tournaments", Shape::None),
    ("POST", "/v1/tournaments", Shape::CreateTournament),
    ("GET", "/v1/tournaments/{g}", Shape::None),
    ("POST", "/v1/tournaments/{g}/register", Shape::None),
    ("POST", "/v1/tournaments/{g}/unregister", Shape::None),
    ("POST", "/v1/tournaments/{g}/start", Shape::None),
    ("POST", "/v1/tournaments/{g}/cancel", Shape::None),
    ("GET", "/v1/tournaments/{g}/tables/{n}", Shape::None),
    (
        "POST",
        "/v1/tournaments/{g}/tables/{n}/actions",
        Shape::Action,
    ),
    ("GET", "/v1/admin/treasury", Shape::None),
    ("GET", "/v1/admin/withdrawals", Shape::None),
    ("GET", "/v1/admin/revenue", Shape::None),
    ("GET", "/v1/admin/deposits", Shape::None),
    ("POST", "/v1/ws/ticket", Shape::None),
    ("POST", "/v1/payroof/webhook", Shape::None),
    ("GET", "/healthz", Shape::None),
    ("GET", "/readyz", Shape::None),
    ("PATCH", "/v1/me", Shape::None),
];

struct Gen {
    rng: Rng,
    tables: Vec<String>,
    tournaments: Vec<String>,
    tokens: Vec<String>,
}

impl Gen {
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.rng.below(items.len())]
    }

    fn number(&mut self) -> Value {
        match self.rng.below(12) {
            0 => json!(0),
            1 => json!(1),
            2 => json!(2),
            3 => json!(-1),
            4 => json!(u64::MAX),
            5 => json!(i64::MAX),
            6 => json!(1.5),
            7 => json!(u64::MAX / 2),
            8 => json!(40),
            9 => json!(200),
            _ => json!(self.rng.below(400)),
        }
    }

    fn string(&mut self) -> Value {
        let long = "z".repeat(300);
        let choices = [
            "play",
            "eth",
            "PLAY 1/2",
            "HU",
            "",
            " ",
            "nope",
            "\u{0}",
            "0x70997970c51812dc3a010c7d01b50e0d17dc79c8",
            "0xzz",
            "tab\t",
            "emoji \u{1F600}",
            &long,
        ];
        json!(*self.pick(&choices))
    }

    fn junk(&mut self, depth: u32) -> Value {
        match self.rng.below(if depth > 2 { 5 } else { 8 }) {
            0 => Value::Null,
            1 => json!(self.rng.below(2) == 0),
            2 => self.number(),
            3 => self.string(),
            4 => json!([]),
            5 => Value::Array(
                (0..self.rng.below(4))
                    .map(|_| self.junk(depth + 1))
                    .collect(),
            ),
            _ => {
                let mut m = serde_json::Map::new();
                for _ in 0..self.rng.below(4) {
                    let key = ["type", "to", "name", "revision", "action", "chips", "bet"]
                        [self.rng.below(7)];
                    m.insert(key.to_owned(), self.junk(depth + 1));
                }
                Value::Object(m)
            }
        }
    }

    /// Sometimes a plausible body, sometimes mutated or replaced by junk.
    fn body(&mut self, kind: Shape) -> Option<Value> {
        if self.rng.below(10) == 0 {
            return Some(self.junk(0));
        }
        let mut v = match kind {
            Shape::None => return (self.rng.below(8) == 0).then(|| self.junk(0)),
            Shape::Account => json!({"name": self.string()}),
            Shape::Payout => {
                json!({"address": self.string(), "auto_withdraw": self.rng.below(2) == 0})
            }
            Shape::Withdrawal => {
                json!({"asset": self.string(), "chips": self.number(), "address": self.string()})
            }
            Shape::CreateTable => json!({
                "name": self.string(), "asset": "play", "seats": self.rng.below(12),
                "small_blind": self.number(), "big_blind": self.number(),
                "min_buy_in": self.number(), "max_buy_in": self.number(),
            }),
            Shape::Note => {
                let label = ["red", "purple", "pink", ""][self.rng.below(4)];
                json!({"text": self.string(), "label": if self.rng.below(2) == 0 { Value::Null } else { json!(label) }})
            }
            Shape::Seat => json!({"preset": "PLAY 1/2", "buy_in": self.number()}),
            Shape::Join => json!({"buy_in": self.number(), "seat": self.number()}),
            Shape::Rebuy => json!({"chips": self.number()}),
            Shape::Action => {
                let action = match self.rng.below(6) {
                    0 => json!({"type": "fold"}),
                    1 => json!({"type": "check"}),
                    2 => json!({"type": "call"}),
                    3 => json!({"type": "all_in"}),
                    4 => json!({"type": "raise", "to": self.number()}),
                    _ => self.junk(1),
                };
                json!({"revision": self.number(), "action": action})
            }
            Shape::CreateTournament => json!({
                "name": self.string(), "asset": "play", "entry_fee": self.number(),
                "min_entrants": self.number(), "max_entrants": self.number(),
                "starting_stack": self.number(), "level_secs": self.number(),
                "blinds": [[self.number(), self.number()]], "payouts_bps": [self.number()],
            }),
        };
        if self.rng.below(12) == 0
            && let Some(map) = v.as_object_mut()
        {
            map.insert("extra".into(), json!(1));
        }
        if self.rng.below(12) == 0
            && let Some(map) = v.as_object_mut()
            && let Some(k) = map.keys().next().cloned()
        {
            map.remove(&k);
        }
        Some(v)
    }

    fn id(&mut self, known: &[String]) -> String {
        match self.rng.below(8) {
            0 => "not-a-uuid".into(),
            1 => "00000000-0000-4000-8000-000000000000".into(),
            2 => "%ff".into(),
            3 => "9".repeat(400),
            _ if known.is_empty() => "00000000-0000-4000-8000-000000000001".into(),
            _ => known[self.rng.below(known.len())].clone(),
        }
    }
}

#[tokio::test]
async fn random_requests_never_cause_a_server_error_and_the_books_balance() {
    let app = App::play(TEMPLATE);
    app.tick(0);
    let mut players = Vec::new();
    for i in 0..5 {
        players.push(app.signup(&format!("fuzz{i}")).await);
    }
    let mut g = Gen {
        rng: Rng::new(0xF00D),
        tables: Vec::new(),
        tournaments: Vec::new(),
        tokens: players.iter().map(|p| p.token.clone()).collect(),
    };
    let mut seen_success = 0usize;
    let mut seen_client_error = 0usize;
    for step in 0..4_000 {
        if step % 5 == 0 {
            app.tick(g.rng.below(25_000) as u64);
            let (_, t) = app.get("/v1/tables", None).await;
            g.tables = t
                .as_array()
                .expect("tables")
                .iter()
                .map(|t| t["id"].as_str().expect("id").to_owned())
                .collect();
            let (_, t) = app.get("/v1/tournaments", None).await;
            g.tournaments = t
                .as_array()
                .expect("tournaments")
                .iter()
                .map(|t| t["id"].as_str().expect("id").to_owned())
                .collect();
        }
        // Now and then play properly so that hands, busts and prizes happen.
        if g.rng.below(3) == 0 && !g.tables.is_empty() {
            let id = g.tables[g.rng.below(g.tables.len())].clone();
            let (_, v) = app.get(&format!("/v1/tables/{id}"), None).await;
            if let (Some(seat), true) = (
                v["table"]["hand"]["actor"].as_u64(),
                v["table"]["hand_live"] == true,
            ) {
                let who = v["table"]["seats"][seat as usize]["player"]
                    .as_str()
                    .expect("player");
                if let Some(p) = players.iter().find(|p| p.id.to_string() == who) {
                    let action = random_action(&mut g.rng, &v["table"]["hand"]["legal"]);
                    let (s, r) = app
                        .post(
                            &format!("/v1/tables/{id}/actions"),
                            &p.token,
                            json!({"revision": v["revision"], "action": action}),
                        )
                        .await;
                    assert!(s.as_u16() < 500, "{s} {r}");
                }
            }
        }

        let (method, template, kind) = *g.pick(ENDPOINTS);
        let path = template
            .replace("{t}", &{
                let known = g.tables.clone();
                g.id(&known)
            })
            .replace("{g}", &{
                let known = g.tournaments.clone();
                g.id(&known)
            })
            .replace("{n}", &g.rng.below(4).to_string())
            .replace("{w}", &{
                let known = Vec::new();
                g.id(&known)
            });
        let query = match g.rng.below(10) {
            0 => "?limit=0",
            1 => "?limit=99999999999999999999",
            2 => "?asset=play&limit=3",
            3 => "?status=pending",
            4 => "?x=%zz",
            _ => "",
        };
        let token = match g.rng.below(10) {
            0 => None,
            1 => Some("nlh_garbage".to_owned()),
            2 => Some(ADMIN_TOKEN.to_owned()),
            _ => Some(g.tokens[g.rng.below(g.tokens.len())].clone()),
        };
        let mut req = Request::builder()
            .method(method)
            .uri(format!("{path}{query}"));
        // Mostly a solved proof, so the guarded endpoints see real traffic;
        // now and then none, which must be a plain 403.
        if needs_proof(method, &path)
            && g.rng.below(8) != 0
            && let Some(proof) = app.proof().await
        {
            req = req.header("altcha", proof);
        }
        if let Some(t) = &token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let raw_body = match g.rng.below(25) {
            0 => Some(vec![0xff, 0xfe, 0x00, b'{']),
            1 => Some(b"{\"name\":".to_vec()),
            _ => g.body(kind).map(|b| b.to_string().into_bytes()),
        };
        if g.rng.below(15) != 0 {
            req = req.header(header::CONTENT_TYPE, "application/json");
        }
        let req = match req.body(raw_body.map_or_else(Body::empty, Body::from)) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let (status, _, body) = app.send(req).await;
        assert!(
            status.as_u16() < 500,
            "step {step}: {method} {path}{query} -> {status} {body}"
        );
        if status.is_client_error() {
            seen_client_error += 1;
            assert!(
                body["error"].as_str().is_some_and(
                    |c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                ),
                "step {step}: {method} {path} -> {status} without a uniform body: {body}"
            );
            assert!(body["message"].is_string(), "step {step}: {body}");
        } else if status.is_success() {
            seen_success += 1;
        }
        assert_ne!(status, StatusCode::REQUEST_TIMEOUT);
    }
    assert!(
        seen_success > 300 && seen_client_error > 300,
        "{seen_success} ok, {seen_client_error} errors"
    );
    // Settle everything and check the books once more.
    for _ in 0..200 {
        app.tick(3_000);
    }
    app.assert_books();
}
