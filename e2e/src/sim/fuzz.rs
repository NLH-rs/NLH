//! API fuzzing: malformed / hostile requests must be answered with the documented 4xx, never 5xx,
//! and must never change state.
use super::{
    Ctx, Player,
    api::{Body, Resp},
    play,
    util::{id_at, list, str_at, u64_at},
    view,
};
use rand::{Rng, RngExt};
use rand_chacha::ChaCha8Rng;
use reqwest::Method;
use serde_json::{Value, json};
use std::time::Duration;

fn uuid(rng: &mut impl Rng) -> String {
    let mut b = [0u8; 16];
    rng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// Strict check: the response must be one of the documented `(status, error code)` pairs. An
/// empty code means the response has no JSON error body (router-level 404/405).
fn expect(ctx: &Ctx, case: &str, r: &Resp, allowed: &[(u16, &str)]) {
    ctx.stats.count(&format!("fuzz.{case}"));
    if !allowed
        .iter()
        .any(|(s, c)| *s == r.status && *c == r.code())
    {
        ctx.stats.fail(
            "fuzz_status",
            format!(
                "{case}: got {} (allowed {allowed:?}) body {:.160}",
                r.brief(),
                r.text
            ),
        );
    }
}

/// Like [`expect`], but a connection reset (status 0) is also fine.
fn expect_or_reset(ctx: &Ctx, case: &str, r: &Resp, want: (u16, &str)) {
    if r.status == 0 {
        ctx.stats.count(&format!("fuzz.{case}.reset"));
    } else {
        expect(ctx, case, r, &[want]);
    }
}

const INVALID_BODY: (u16, &str) = (422, "invalid_body");
const INVALID_REQUEST: (u16, &str) = (422, "invalid_request");
const NAME_TAKEN: (u16, &str) = (409, "name_taken");
const UNAUTHORIZED: (u16, &str) = (401, "unauthorized");
const NOT_FOUND: (u16, &str) = (404, "not_found");

pub async fn round(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng) {
    for _ in 0..rng.random_range(2..6) {
        if rng.random_bool(0.3) {
            super::wsfuzz::round(ctx, p, rng).await;
            continue;
        }
        let case = rng.random_range(0..21);
        one(ctx, p, rng, case).await;
    }
}

async fn one(ctx: &Ctx, p: &mut Player, rng: &mut ChaCha8Rng, case: u32) {
    let a = &ctx.api;
    let tok = p.token.clone();
    match case {
        0 => {
            // serde reports a type error as soon as it sees `[1` (before the truncated end): 422.
            let bodies: [(&[u8], (u16, &str)); 6] = [
                (b"{\"name\":", (400, "malformed_json")),
                (b"not json", (400, "malformed_json")),
                (b"", (400, "malformed_json")),
                (b"[1,2", INVALID_BODY),
                (b"[\"x\",", (400, "malformed_json")),
                (b"{\"name\":\"x\"}}", (400, "malformed_json")),
            ];
            let (b, want) = bodies[rng.random_range(0..bodies.len())];
            let r = a
                .raw(
                    Method::POST,
                    "/v1/accounts",
                    None,
                    Body::Raw(b.to_vec(), "application/json"),
                    "fuzz_accounts",
                )
                .await;
            expect(ctx, "malformed_json", &r, &[want]);
        }
        1 => {
            let vals = [
                json!({"name": 123}),
                json!({"name": null}),
                json!({"name": ["a"]}),
                json!({}),
                json!([]),
                json!("str"),
                json!({"name": {"a": 1}}),
            ];
            let v = vals[rng.random_range(0..vals.len())].clone();
            let r = a
                .raw(
                    Method::POST,
                    "/v1/accounts",
                    None,
                    Body::Json(v),
                    "fuzz_accounts",
                )
                .await;
            expect(ctx, "wrong_type", &r, &[INVALID_BODY]);
        }
        2 => {
            let r = a
                .raw(
                    Method::POST,
                    "/v1/accounts",
                    None,
                    Body::Json(json!({"name": "ok-name", "admin": true})),
                    "fuzz_accounts",
                )
                .await;
            expect(ctx, "unknown_field", &r, &[INVALID_BODY]);
            let r = a
                .raw(
                    Method::PUT,
                    "/v1/me/payout",
                    Some(&tok),
                    Body::Json(json!({"address": null, "auto_withdraw": false, "x": 1})),
                    "fuzz_payout",
                )
                .await;
            expect(ctx, "unknown_field_payout", &r, &[INVALID_BODY]);
        }
        3 => {
            let names = [
                "".to_string(),
                "x".repeat(300),
                "bad\u{0}name".to_string(),
                "  ".to_string(),
                "\u{202e}rtl".to_string(),
            ];
            let n = &names[rng.random_range(0..names.len())];
            let r = a
                .raw(
                    Method::POST,
                    "/v1/accounts",
                    None,
                    Body::Json(json!({"name": n})),
                    "fuzz_accounts",
                )
                .await;
            // Some of these may be legal names for the server (e.g. a control character in the middle),
            // and a legal one is taken by the time the same name is drawn again.
            ctx.stats.count("fuzz.odd_names");
            if r.status != 201
                && (r.status, r.code()) != INVALID_REQUEST
                && (r.status, r.code()) != NAME_TAKEN
            {
                ctx.stats
                    .fail("fuzz_status", format!("odd name {n:?}: {}", r.brief()));
            }
        }
        4 => {
            let hdrs: [Option<&str>; 4] = [
                None,
                Some("nlh_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
                Some("garbage"),
                Some(""),
            ];
            let t = hdrs[rng.random_range(0..hdrs.len())];
            for path in [
                "/v1/me",
                "/v1/deposit-address",
                "/v1/withdrawals",
                "/v1/deposits",
            ] {
                let r = a.raw(Method::GET, path, t, Body::None, "fuzz_noauth").await;
                expect(ctx, "bad_auth_get", &r, &[UNAUTHORIZED]);
            }
            // Lobby lists are public and do not look at the Authorization header at all.
            for path in ["/v1/tables", "/v1/tournaments"] {
                let r = a.raw(Method::GET, path, t, Body::None, "fuzz_noauth").await;
                expect(ctx, "public_list_any_auth", &r, &[(200, "")]);
            }
            let r = a
                .raw(
                    Method::POST,
                    "/v1/withdrawals",
                    t,
                    Body::Json(json!({"asset": "eth", "chips": 1})),
                    "fuzz_noauth",
                )
                .await;
            expect(ctx, "bad_auth_withdraw", &r, &[UNAUTHORIZED]);
            let r = a
                .raw(
                    Method::POST,
                    "/v1/tables/seat",
                    t,
                    Body::Json(json!({"asset": "play", "buy_in": 10})),
                    "fuzz_noauth",
                )
                .await;
            expect(ctx, "bad_auth_seat", &r, &[UNAUTHORIZED]);
        }
        5 => {
            let r = a
                .raw(
                    Method::GET,
                    "/v1/admin/treasury",
                    Some(&tok),
                    Body::None,
                    "fuzz_admin",
                )
                .await;
            expect(ctx, "admin_with_player_token", &r, &[UNAUTHORIZED]);
            let r = a
                .raw(
                    Method::GET,
                    "/v1/admin/treasury",
                    None,
                    Body::None,
                    "fuzz_admin",
                )
                .await;
            expect(ctx, "admin_no_token", &r, &[UNAUTHORIZED]);
            let r = a
                .raw(
                    Method::GET,
                    "/v1/admin/withdrawals?status=nonsense",
                    Some("nope"),
                    Body::None,
                    "fuzz_admin",
                )
                .await;
            expect(ctx, "admin_bad_token", &r, &[UNAUTHORIZED]);
        }
        6 => {
            for path in [
                "/v1/tables/not-a-uuid",
                "/v1/tournaments/xyz",
                "/v1/tables/%00",
                "/v1/tournaments/1/tables/x",
            ] {
                let r = a
                    .raw(Method::GET, path, Some(&tok), Body::None, "fuzz_paths")
                    .await;
                expect(ctx, "bad_path_id", &r, &[(400, "invalid_path")]);
            }
            // Withdrawal ids are opaque strings: anything unknown is simply not found.
            let r = a
                .raw(
                    Method::GET,
                    "/v1/withdrawals/123",
                    Some(&tok),
                    Body::None,
                    "fuzz_paths",
                )
                .await;
            expect(ctx, "unknown_withdrawal_id", &r, &[NOT_FOUND]);
            let r = a
                .raw(
                    Method::POST,
                    "/v1/tables/not-a-uuid/join",
                    Some(&tok),
                    Body::Json(json!({"buy_in": 5})),
                    "fuzz_paths",
                )
                .await;
            expect(ctx, "bad_uuid_join", &r, &[(400, "invalid_path")]);
            let r = a
                .raw(
                    Method::DELETE,
                    "/v1/withdrawals/not-a-uuid",
                    Some(&tok),
                    Body::None,
                    "fuzz_paths",
                )
                .await;
            expect(ctx, "bad_uuid_cancel", &r, &[NOT_FOUND]);
        }
        7 => {
            let id = uuid(rng);
            let r = a.table(&tok, &id).await;
            expect(ctx, "unknown_table", &r, &[NOT_FOUND]);
            expect(
                ctx,
                "unknown_table_join",
                &a.join(&tok, &id, 10, None).await,
                &[NOT_FOUND],
            );
            expect(
                ctx,
                "unknown_table_leave",
                &a.leave(&tok, &id).await,
                &[NOT_FOUND],
            );
            expect(
                ctx,
                "unknown_table_act",
                &a.act(&tok, &id, 1, json!({"type": "check"})).await,
                &[NOT_FOUND],
            );
            expect(
                ctx,
                "unknown_tournament",
                &a.tournament(&tok, &id).await,
                &[NOT_FOUND],
            );
            expect(
                ctx,
                "unknown_tournament_register",
                &a.tournament_op(&tok, &id, "register").await,
                &[NOT_FOUND],
            );
            expect(
                ctx,
                "unknown_withdrawal",
                &a.withdrawal(&tok, &id).await,
                &[NOT_FOUND],
            );
            expect(
                ctx,
                "unknown_withdrawal_cancel",
                &a.cancel_withdrawal(&tok, &id).await,
                &[NOT_FOUND],
            );
        }
        8 => stale_and_out_of_turn(ctx, p, rng).await,
        9 => huge_numbers(ctx, p, rng).await,
        10 => {
            // The server answers 413 and may close the connection before the client has finished
            // sending the body, which the client can observe as a reset instead of the response.
            let big = vec![b'a'; 200_000];
            let r = a
                .raw_lenient(
                    Method::POST,
                    "/v1/accounts",
                    None,
                    Body::Raw(big, "application/json"),
                    "fuzz_big",
                )
                .await;
            expect_or_reset(ctx, "oversized_body", &r, (413, "payload_too_large"));
            let r = a
                .raw_lenient(
                    Method::PUT,
                    "/v1/me/payout",
                    Some(&tok),
                    Body::Raw(vec![b' '; 100_000], "application/json"),
                    "fuzz_big",
                )
                .await;
            expect_or_reset(ctx, "oversized_body_auth", &r, (413, "payload_too_large"));
        }
        11 => {
            let r = a
                .raw(
                    Method::PATCH,
                    "/v1/me",
                    Some(&tok),
                    Body::None,
                    "fuzz_method",
                )
                .await;
            expect(
                ctx,
                "wrong_method_patch",
                &r,
                &[(405, "method_not_allowed")],
            );
            let r = a
                .raw(
                    Method::DELETE,
                    "/v1/accounts",
                    None,
                    Body::None,
                    "fuzz_method",
                )
                .await;
            expect(
                ctx,
                "wrong_method_delete",
                &r,
                &[(405, "method_not_allowed")],
            );
            let r = a
                .raw(
                    Method::GET,
                    "/v1/nope",
                    Some(&tok),
                    Body::None,
                    "fuzz_method",
                )
                .await;
            expect(ctx, "unknown_route", &r, &[NOT_FOUND]);
            let r = a
                .raw(
                    Method::GET,
                    &format!("/{}", "a".repeat(9000)),
                    None,
                    Body::None,
                    "fuzz_method",
                )
                .await;
            expect(ctx, "long_path", &r, &[NOT_FOUND]);
        }
        12 => tables_crud(ctx, p, rng).await,
        13 => bad_tournaments(ctx, p, rng).await,
        14 => concurrent_double_join(ctx, p, rng).await,
        15 => webhook(ctx, rng).await,
        16 => {
            let r = a
                .raw(
                    Method::POST,
                    "/v1/accounts",
                    None,
                    Body::Raw(br#"{"name":"ct"}"#.to_vec(), "text/plain"),
                    "fuzz_ct",
                )
                .await;
            expect(
                ctx,
                "wrong_content_type",
                &r,
                &[(415, "unsupported_media_type")],
            );
            let r = a
                .raw(
                    Method::POST,
                    "/v1/withdrawals",
                    Some(&tok),
                    Body::Raw(br#"{"asset":"eth","chips":1}"#.to_vec(), "application/xml"),
                    "fuzz_ct",
                )
                .await;
            expect(
                ctx,
                "wrong_content_type_auth",
                &r,
                &[(415, "unsupported_media_type")],
            );
        }
        17 => {
            // Non-owners must not start/cancel someone else's tournament.
            let t = list(&a.tournaments(&tok).await.body);
            if let Some(id) = t
                .iter()
                .filter(|t| str_at(t, &["phase"]) == Some("registering"))
                .find_map(|t| id_at(t, &["id"]))
            {
                for op in ["start", "cancel"] {
                    let r = a.tournament_op(&tok, &id, op).await;
                    // The phase may have moved on since the listing.
                    expect(
                        ctx,
                        &format!("non_owner_{op}"),
                        &r,
                        &[(403, "forbidden"), (409, "wrong_phase")],
                    );
                }
            }
        }
        18 => {
            let bad = [
                (
                    json!({"address": "0x12", "auto_withdraw": false}),
                    INVALID_REQUEST,
                ),
                (json!({"address": 5, "auto_withdraw": false}), INVALID_BODY),
                (
                    json!({"address": null, "auto_withdraw": "yes"}),
                    INVALID_BODY,
                ),
                (
                    json!({"auto_withdraw": true, "address": format!("0x{}", "g".repeat(40))}),
                    INVALID_REQUEST,
                ),
                (
                    json!({"auto_withdraw": true, "address": null}),
                    INVALID_REQUEST,
                ),
            ];
            let (b, want) = bad[rng.random_range(0..bad.len())].clone();
            let r = a
                .raw(
                    Method::PUT,
                    "/v1/me/payout",
                    Some(&tok),
                    Body::Json(b),
                    "fuzz_payout",
                )
                .await;
            expect(ctx, "bad_payout", &r, &[want]);
        }
        19 => {
            let r = a
                .raw(
                    Method::POST,
                    "/v1/withdrawals",
                    Some(&tok),
                    Body::Json(json!({"asset": "eth"})),
                    "fuzz_withdraw",
                )
                .await;
            expect(ctx, "withdraw_missing_field", &r, &[INVALID_BODY]);
            let r = a.raw(Method::POST, "/v1/withdrawals", Some(&tok), Body::Json(json!({"asset": "eth", "chips": 1000, "address": "0x0000000000000000000000000000000000000000", "x": 1})), "fuzz_withdraw").await;
            expect(ctx, "withdraw_unknown_field", &r, &[INVALID_BODY]);
        }
        _ => {
            let r = a
                .raw(
                    Method::GET,
                    "/v1/tables?limit=-1&cursor=%ff",
                    Some(&tok),
                    Body::None,
                    "fuzz_query",
                )
                .await;
            expect(ctx, "query_noise", &r, &[(400, "invalid_query")]);
        }
    }
}

/// Sits at a play-money table, then sends stale-revision and out-of-turn actions.
async fn stale_and_out_of_turn(ctx: &Ctx, p: &Player, rng: &mut ChaCha8Rng) {
    let a = &ctx.api;
    let bal = super::player::balances(ctx, p)
        .await
        .get("play")
        .copied()
        .unwrap_or(0);
    let Some((table, _)) = play::sit(ctx, p, rng, "play", bal).await else {
        return;
    };
    let mut checked = 0;
    for _ in 0..40 {
        let r = a.table(&p.token, &table).await;
        let info = view::parse_table(&r.body);
        if info.my_seat.is_none() {
            break;
        }
        if info.revision > 0 {
            let r = a
                .act(&p.token, &table, info.revision - 1, json!({"type": "fold"}))
                .await;
            expect(ctx, "stale_revision", &r, &[(409, "stale_revision")]);
            let r = a
                .act(&p.token, &table, u64::MAX, json!({"type": "fold"}))
                .await;
            expect(ctx, "future_revision", &r, &[(409, "stale_revision")]);
            checked += 1;
        }
        if !info.my_turn() && info.hand_live {
            let r = a
                .act(&p.token, &table, info.revision, json!({"type": "check"}))
                .await;
            expect(
                ctx,
                "out_of_turn",
                &r,
                &[(409, "not_your_turn"), (409, "stale_revision")],
            );
            let r = a
                .act(
                    &p.token,
                    &table,
                    info.revision,
                    json!({"type": "raise", "to": 18_446_744_073_709_551_615u64}),
                )
                .await;
            expect(
                ctx,
                "out_of_turn_raise",
                &r,
                &[(409, "not_your_turn"), (409, "stale_revision")],
            );
            checked += 1;
        } else if info.my_turn() {
            let l = info.legal.clone().unwrap();
            let bad = [
                (json!({"type": "teleport"}), vec![INVALID_BODY]),
                (json!({"type": "raise"}), vec![INVALID_BODY]),
                (json!({"type": "raise", "to": -3}), vec![INVALID_BODY]),
                (json!({"type": "raise", "to": "ten"}), vec![INVALID_BODY]),
                (json!({"type": "fold", "x": 1}), vec![INVALID_BODY]),
                (json!("fold"), vec![INVALID_BODY]),
                // Well-formed but beyond the stack, or a rule violation: engine codes (422), or the
                // revision moved because a timeout fired meanwhile (409).
                (
                    json!({"type": "raise", "to": u64::MAX}),
                    vec![(422, "bet_exceeds_stack"), (409, "stale_revision")],
                ),
                (
                    json!({"type": "raise", "to": 0}),
                    vec![
                        (422, "raise_not_above_bet"),
                        (422, "raise_below_minimum"),
                        (409, "stale_revision"),
                    ],
                ),
            ];
            let (b, want) = bad[rng.random_range(0..bad.len())].clone();
            let r = a.act(&p.token, &table, info.revision, b).await;
            expect(ctx, "illegal_action", &r, &want);
            checked += 1;
            let (act, _) = view::choose_action(&l, rng);
            let _ = a.act(&p.token, &table, info.revision, act).await; // keep the hand moving
        }
        if checked >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    let _ = a.leave(&p.token, &table).await;
    wait_unseated(ctx, p, &table).await;
}

/// Waits (bounded) for the seat to disappear so we do not leak a seat into later sessions.
async fn wait_unseated(ctx: &Ctx, p: &Player, table: &str) {
    for _ in 0..180 {
        let r = ctx.api.table(&p.token, table).await;
        if r.status == 404 || view::parse_table(&r.body).my_seat.is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    ctx.stats.fail(
        "leave_stuck",
        format!("{} still seated at {table} 90s after leave", p.name),
    );
}

async fn huge_numbers(ctx: &Ctx, p: &Player, rng: &mut ChaCha8Rng) {
    let a = &ctx.api;
    let tables = list(&a.tables(&p.token).await.body);
    if tables.is_empty() {
        return;
    }
    let Some(id) = id_at(&tables[rng.random_range(0..tables.len())], &["id"]) else {
        return;
    };
    // Not representable as a u64 at all: rejected while decoding the body.
    let raw_numbers = [
        "18446744073709551616",
        "1e40",
        "-1",
        "9223372036854775808",
        "1.5",
        "\"12\"",
        "null",
        "99999999999999999999999999999999999999999",
    ];
    let n = raw_numbers[rng.random_range(0..raw_numbers.len())];
    let decodable = n == "9223372036854775808"; // a valid u64, but not a sane amount
    let r = a
        .raw(
            Method::POST,
            &format!("/v1/tables/{id}/join"),
            Some(&p.token),
            Body::Raw(
                format!("{{\"buy_in\":{n}}}").into_bytes(),
                "application/json",
            ),
            "fuzz_numbers",
        )
        .await;
    let want: &[(u16, &str)] = if decodable {
        &[(422, "buy_in_out_of_range"), (409, "table_full")]
    } else {
        &[INVALID_BODY]
    };
    expect(ctx, "huge_buy_in", &r, want);
    if r.ok() {
        let _ = a.leave(&p.token, &id).await;
    }
    let r = a
        .raw(
            Method::POST,
            &format!("/v1/tables/{id}/rebuy"),
            Some(&p.token),
            Body::Raw(
                format!("{{\"chips\":{n}}}").into_bytes(),
                "application/json",
            ),
            "fuzz_numbers",
        )
        .await;
    let want: &[(u16, &str)] = if decodable {
        &[(409, "not_seated")]
    } else {
        &[INVALID_BODY]
    };
    expect(ctx, "huge_rebuy", &r, want);
    let r = a
        .raw(
            Method::POST,
            "/v1/withdrawals",
            Some(&p.token),
            Body::Raw(
                format!("{{\"asset\":\"eth\",\"chips\":{n}}}").into_bytes(),
                "application/json",
            ),
            "fuzz_numbers",
        )
        .await;
    let want = if decodable {
        INVALID_REQUEST
    } else {
        INVALID_BODY
    };
    expect(ctx, "huge_withdraw", &r, &[want]);
}

/// Invalid table definitions are rejected; a valid one can be created and deleted exactly once.
async fn tables_crud(ctx: &Ctx, p: &Player, rng: &mut ChaCha8Rng) {
    let a = &ctx.api;
    let base = json!({"name": "fuzz table", "asset": "play", "seats": 6, "small_blind": 5, "big_blind": 10, "min_buy_in": 200, "max_buy_in": 1000});
    let cfg = (422, "invalid_config");
    let mutations: [(&str, &str, Value, (u16, &str)); 9] = [
        ("seats_low", "seats", json!(1), cfg),
        ("seats_high", "seats", json!(100), cfg),
        ("big_blind", "big_blind", json!(0), cfg),
        ("small_blind", "small_blind", json!(50), cfg),
        ("min_buy_in", "min_buy_in", json!(5000), cfg),
        ("asset", "asset", json!("nope"), INVALID_REQUEST),
        ("name", "name", json!(""), INVALID_REQUEST),
        ("type", "seats", json!("six"), INVALID_BODY),
        ("huge", "max_buy_in", json!("1e99"), INVALID_BODY),
    ];
    let (name, key, val, want) = &mutations[rng.random_range(0..mutations.len())];
    let mut bad = base.clone();
    bad[*key] = val.clone();
    let r = a.create_table(&p.token, bad).await;
    expect(ctx, &format!("create_table_invalid_{name}"), &r, &[*want]);

    if rng.random_bool(0.5) {
        let r = a.create_table(&p.token, base).await;
        if r.status == 201 || r.status == 200 {
            ctx.stats.count("fuzz.table_created");
            if let Some(id) = id_at(&r.body, &["id", "table_id"]) {
                let (d1, d2) =
                    tokio::join!(a.delete_table(&p.token, &id), a.delete_table(&p.token, &id));
                let wins = [&d1, &d2].iter().filter(|x| x.ok()).count();
                if wins != 1
                    || [&d1, &d2]
                        .iter()
                        .any(|x| !x.ok() && (x.status, x.code()) != NOT_FOUND)
                {
                    ctx.stats.fail(
                        "table_delete",
                        format!("concurrent delete of {id}: {} / {}", d1.brief(), d2.brief()),
                    );
                }
                let r = a.table(&p.token, &id).await;
                expect(ctx, "deleted_table_view", &r, &[NOT_FOUND]);
            }
        } else {
            expect(ctx, "create_table_valid", &r, &[(201, "")]);
        }
    }
}

async fn bad_tournaments(ctx: &Ctx, p: &Player, rng: &mut ChaCha8Rng) {
    let base = json!({"name": "fuzz sng", "asset": "play", "entry_fee": 10, "min_entrants": 2, "max_entrants": 4, "starting_stack": 1000, "level_secs": 60, "blinds": [[10, 20], [20, 40]], "payouts_bps": [10000]});
    let cfg = (422, "invalid_config");
    let mutations: [(&str, Value, (u16, &str)); 10] = [
        ("min_entrants", json!(1), cfg),
        ("max_entrants_low", json!(1), cfg),
        ("max_entrants_high", json!(100_000), INVALID_REQUEST),
        ("payouts_sum", json!([5000, 4000]), cfg),
        ("payouts_empty", json!([]), cfg),
        ("blinds_empty", json!([]), cfg),
        ("blinds_inverted", json!([[20, 10]]), cfg),
        ("starting_stack", json!(0), cfg),
        ("level_secs", json!(0), cfg),
        ("entry_fee", json!("lots"), INVALID_BODY),
    ];
    let (k, v, want) = &mutations[rng.random_range(0..mutations.len())];
    let field = match *k {
        "max_entrants_low" | "max_entrants_high" => "max_entrants",
        "payouts_sum" | "payouts_empty" => "payouts_bps",
        "blinds_empty" | "blinds_inverted" => "blinds",
        other => other,
    };
    let mut bad = base.clone();
    bad[field] = v.clone();
    let r = ctx.api.create_tournament(&p.token, bad).await;
    expect(ctx, &format!("create_tournament_invalid_{k}"), &r, &[*want]);
    let mut b2 = base;
    b2["asset"] = json!("nope");
    expect(
        ctx,
        "create_tournament_bad_asset",
        &ctx.api.create_tournament(&p.token, b2).await,
        &[INVALID_REQUEST],
    );
}

/// Two simultaneous joins to one table by the same player: at most one may succeed.
async fn concurrent_double_join(ctx: &Ctx, p: &Player, rng: &mut ChaCha8Rng) {
    let a = &ctx.api;
    let bal = super::player::balances(ctx, p)
        .await
        .get("play")
        .copied()
        .unwrap_or(0);
    let tables = list(&a.tables(&p.token).await.body);
    let cands: Vec<&Value> = tables
        .iter()
        .filter(|t| {
            str_at(t, &["asset"]) == Some("play")
                && u64_at(t, &["min_buy_in"]).is_some_and(|m| m <= bal)
        })
        .collect();
    if cands.is_empty() {
        return;
    }
    let t = cands[rng.random_range(0..cands.len())];
    let Some(id) = id_at(t, &["id"]) else { return };
    // The viewer's own range: anti-ratholing may raise the minimum for a
    // player who cashed out of this game; `null` while seated here.
    let view = a.table(&p.token, &id).await;
    let Some(buy) = view
        .ok()
        .then(|| u64_at(&view.body, &["buy_in", "min"]))
        .flatten()
    else {
        return;
    };
    if buy > bal {
        return;
    }
    let (r1, r2) = tokio::join!(
        a.join(&p.token, &id, buy, None),
        a.join(&p.token, &id, buy, None)
    );
    let wins = [&r1, &r2].iter().filter(|r| r.ok()).count();
    ctx.stats.count(&format!("fuzz.double_join.wins{wins}"));
    if wins > 1 {
        ctx.stats.fail(
            "double_join",
            format!("{} seated twice at {id}: {} / {}", p.name, r1.text, r2.text),
        );
    }
    for r in [&r1, &r2] {
        if !r.ok()
            && !matches!(
                (r.status, r.code()),
                (409, "already_seated" | "table_full" | "seat_unavailable")
                    | (422, "insufficient_funds")
            )
        {
            ctx.stats.fail("double_join", r.brief());
        }
    }
    if wins >= 1 {
        let _ = a.leave(&p.token, &id).await;
        wait_unseated(ctx, p, &id).await;
    }
}

/// (name, headers, body) of one forged webhook delivery.
type WebhookVariant<'a> = (&'a str, Vec<(&'a str, String)>, Vec<u8>);

/// The Payroof webhook endpoint must reject anything it cannot authenticate.
async fn webhook(ctx: &Ctx, rng: &mut ChaCha8Rng) {
    let a = &ctx.api;
    let body = br#"{"id":"evt_x","event":"confirmed","transfer":"t","project":"nlh-e2e","reference":"acct-00000000-0000-0000-0000-000000000000","chain":"eip155:31337","asset":"eip155:31337/slip44:60","address":"0x0000000000000000000000000000000000000001","transaction":"0x00","amount":"1000000000000000000","block":{"height":"1","hash":"0x00"}}"#.to_vec();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut variants: Vec<WebhookVariant> = vec![
        ("no_headers", vec![], body.clone()),
        (
            "bad_signature",
            vec![
                ("payroof-timestamp", ts.to_string()),
                ("payroof-signature", format!("v1={}", "00".repeat(32))),
            ],
            body.clone(),
        ),
        (
            "garbled_signature",
            vec![
                ("payroof-timestamp", ts.to_string()),
                ("payroof-signature", "v1=zz".into()),
            ],
            body.clone(),
        ),
        (
            "stale_timestamp",
            vec![
                ("payroof-timestamp", (ts - 100_000).to_string()),
                ("payroof-signature", format!("v1={}", "11".repeat(32))),
            ],
            body.clone(),
        ),
        (
            "garbage_body",
            vec![
                ("payroof-timestamp", ts.to_string()),
                ("payroof-signature", format!("v1={}", "22".repeat(32))),
            ],
            b"\xff\xfe not json".to_vec(),
        ),
        ("empty_body", vec![], vec![]),
    ];
    let (name, headers, b) = variants.swap_remove(rng.random_range(0..variants.len()));
    let mut rb = reqwest::Client::new()
        .post(format!("{}/v1/payroof/webhook", a.base()))
        .header("content-type", "application/json")
        .body(b);
    for (k, v) in headers {
        rb = rb.header(k, v);
    }
    match rb.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            let r = Resp {
                status,
                body: serde_json::from_str(&text).unwrap_or(Value::Null),
                text,
            };
            ctx.stats.status("fuzz_webhook", status);
            if status >= 500 {
                ctx.stats
                    .fail("http_5xx", format!("webhook {name}: {}", r.brief()));
            }
            expect(
                ctx,
                &format!("webhook_{name}"),
                &r,
                &[(401, "bad_signature")],
            );
        }
        Err(e) => ctx.stats.fail("transport", format!("webhook fuzz: {e}")),
    }
}
