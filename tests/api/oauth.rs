//! OAuth 2.1 for the MCP server: metadata, registration, the authorization
//! code flow with PKCE, tokens, refresh rotation, revocation and the resource
//! server behaviour of `/mcp`.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use nlh::api::oauth::{FetchError, FetchFuture, Fetched, MetadataFetcher};
use reqwest::Url;
use serde_json::{Value, json};

use crate::{agents::agent_key, common::*};

const PUBLIC: &str = "https://api.example";
const WEB: &str = "https://web.example";
const RESOURCE: &str = "https://api.example/mcp";
const REDIRECT: &str = "https://client.example/callback";
/// The verifier and challenge of RFC 7636 appendix B.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn oauth_app(server_extra: &str, oauth_section: &str) -> App {
    let config = play_config(&format!("[oauth]\n{oauth_section}")).replace(
        "trusted_proxies = [\"127.0.0.1\"]",
        &format!(
            "trusted_proxies = [\"127.0.0.1\"]\npublic_url = \"{PUBLIC}\"\nweb_url = \"{WEB}\"\ncors_origins = [\"{WEB}\"]\n{server_extra}"
        ),
    );
    App::new(&config, &secrets(false))
}

fn app() -> App {
    oauth_app("", "")
}

/// Percent-encodes everything but the unreserved characters.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn query(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

async fn form(app: &App, path: &str, pairs: &[(&str, &str)]) -> (StatusCode, HeaderMap, Value) {
    let req = Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(query(pairs)))
        .expect("request");
    app.send(req).await
}

async fn get(app: &App, uri: &str) -> (StatusCode, HeaderMap, Value) {
    app.send(Request::get(uri).body(Body::empty()).expect("request"))
        .await
}

/// `POST /register` with this document.
async fn register_with(app: &App, doc: Value) -> (StatusCode, HeaderMap, Value) {
    let req = Request::post("/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(doc.to_string()))
        .expect("request");
    app.send(req).await
}

async fn register(app: &App) -> String {
    let (s, _, v) = register_with(
        app,
        json!({"client_name": "Test Agent", "redirect_uris": [REDIRECT], "token_endpoint_auth_method": "none"}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v["client_id"].as_str().expect("client_id").to_owned()
}

fn authorize_uri(client_id: &str, extra: &[(&str, &str)]) -> String {
    let mut pairs = vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", REDIRECT),
        ("code_challenge", CHALLENGE),
        ("code_challenge_method", "S256"),
        ("state", "xyz"),
        ("scope", "play"),
        ("resource", RESOURCE),
    ];
    for (k, v) in extra {
        pairs.retain(|(name, _)| name != k);
        if !v.is_empty() {
            pairs.push((k, v));
        }
    }
    format!("/authorize?{}", query(&pairs))
}

fn location(headers: &HeaderMap) -> Url {
    Url::parse(headers[header::LOCATION].to_str().expect("location")).expect("absolute location")
}

fn param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

/// Runs `GET /authorize` and returns the pending request id.
async fn start(app: &App, client_id: &str) -> String {
    let (s, h, v) = get(app, &authorize_uri(client_id, &[])).await;
    assert_eq!(s, StatusCode::FOUND, "{v}");
    let to = location(&h);
    assert_eq!(
        format!(
            "{}://{}{}",
            to.scheme(),
            to.host_str().unwrap_or(""),
            to.path()
        ),
        format!("{WEB}/authorize")
    );
    assert_eq!(param(&to, "server").as_deref(), Some(PUBLIC));
    param(&to, "request").expect("request id")
}

#[tokio::test]
async fn authorize_redirects_to_a_standalone_client() {
    let app = oauth_app("web_routing = \"hash\"", "");
    let client = register(&app).await;
    let (status, headers, body) = get(&app, &authorize_uri(&client, &[])).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    let to = location(&headers);
    assert_eq!(to.origin().ascii_serialization(), WEB);
    assert_eq!(to.path(), "/");
    assert_eq!(param(&to, "server").as_deref(), Some(PUBLIC));
    let fragment = to.fragment().expect("client route");
    assert!(fragment.starts_with("/authorize?request="), "{fragment}");
}

/// Approves as `owner` with a new agent; returns the code.
async fn approve(app: &App, request: &str, owner: &Player) -> String {
    approve_as(app, request, owner, json!({"new_agent": "Test Agent"})).await
}

/// Approves as `owner` with the agent in `body`; returns the code.
async fn approve_as(app: &App, request: &str, owner: &Player, body: Value) -> String {
    let (s, v) = answer(app, request, &owner.token, body).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let to = Url::parse(v["redirect_to"].as_str().expect("redirect_to")).expect("url");
    assert_eq!(param(&to, "state").as_deref(), Some("xyz"));
    assert_eq!(param(&to, "iss").as_deref(), Some(PUBLIC));
    assert_eq!(to.host_str(), Some("client.example"));
    param(&to, "code").expect("code")
}

async fn answer(app: &App, request: &str, token: &str, body: Value) -> (StatusCode, Value) {
    app.post(
        &format!("/v1/oauth/requests/{request}/approve"),
        token,
        body,
    )
    .await
}

/// The account's keys that have apps connected.
async fn connected(app: &App, owner: &Player) -> Vec<Value> {
    let (s, v) = app.get("/v1/me/agent-keys", Some(&owner.token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let keys = v["keys"].as_array().expect("keys").iter();
    keys.filter(|k| !k["apps"].as_array().expect("apps").is_empty())
        .cloned()
        .collect()
}

async fn delete(app: &App, owner: &Player, path: &str) -> StatusCode {
    app.call("DELETE", path, Some(&owner.token), None).await.0
}

async fn exchange(app: &App, client_id: &str, code: &str) -> (StatusCode, Value) {
    let (s, _, v) = form(
        app,
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", VERIFIER),
            ("redirect_uri", REDIRECT),
            ("client_id", client_id),
            ("resource", RESOURCE),
        ],
    )
    .await;
    (s, v)
}

/// Registers a client, runs the whole flow for `owner`; returns client id and tokens.
async fn connect(app: &App, owner: &Player) -> (String, Value) {
    let client = register(app).await;
    let request = start(app, &client).await;
    let code = approve(app, &request, owner).await;
    let (s, tokens) = exchange(app, &client, &code).await;
    assert_eq!(s, StatusCode::OK, "{tokens}");
    (client, tokens)
}

async fn mcp(
    app: &App,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::post("/mcp").header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    app.send(req.body(Body::from(body.to_string())).expect("request"))
        .await
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_else(|| panic!("{key} in {v}"))
}

#[tokio::test]
async fn metadata_documents() {
    let app = app();
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let (s, _, v) = get(&app, path).await;
        assert_eq!(s, StatusCode::OK, "{path}");
        assert_eq!(v["resource"], RESOURCE);
        assert_eq!(v["authorization_servers"], json!([PUBLIC]));
        assert_eq!(v["scopes_supported"], json!(["play"]));
        assert_eq!(v["bearer_methods_supported"], json!(["header"]));
        assert_eq!(v["resource_documentation"], format!("{PUBLIC}/skill.md"));
        assert!(v["resource_name"].is_string());
    }
    let (s, _, v) = get(&app, "/.well-known/oauth-authorization-server").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["issuer"], PUBLIC);
    for (key, path) in [
        ("authorization_endpoint", "authorize"),
        ("token_endpoint", "token"),
        ("registration_endpoint", "register"),
        ("revocation_endpoint", "revoke"),
    ] {
        assert_eq!(v[key], format!("{PUBLIC}/{path}"), "{key}");
    }
    assert_eq!(v["response_types_supported"], json!(["code"]));
    assert_eq!(
        v["grant_types_supported"],
        json!(["authorization_code", "refresh_token"])
    );
    assert_eq!(v["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(v["token_endpoint_auth_methods_supported"], json!(["none"]));
    assert_eq!(v["scopes_supported"], json!(["play"]));
    assert_eq!(v["client_id_metadata_document_supported"], true);
    assert_eq!(v["authorization_response_iss_parameter_supported"], true);

    // Without registration the endpoint is neither advertised nor served.
    let app = oauth_app("", "registration = false");
    let (_, _, v) = get(&app, "/.well-known/oauth-authorization-server").await;
    assert!(v.get("registration_endpoint").is_none(), "{v}");
    let (s, _, _) = register_with(&app, json!({"redirect_uris": [REDIRECT]})).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn everything_is_off_without_the_urls_or_when_disabled() {
    for app in [
        App::play(""),
        oauth_app("", "enabled = false"),
        App::new(
            &play_config("").replace(
                "trusted_proxies = [\"127.0.0.1\"]",
                &format!("trusted_proxies = [\"127.0.0.1\"]\npublic_url = \"{PUBLIC}\""),
            ),
            &secrets(false),
        ),
    ] {
        for path in [
            "/.well-known/oauth-protected-resource",
            "/.well-known/oauth-authorization-server",
            "/authorize",
            "/v1/oauth/requests/abc",
        ] {
            let (s, _, _) = get(&app, path).await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
        }
        let (s, _, _) = form(&app, "/token", &[("grant_type", "refresh_token")]).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        // MCP keeps today's behaviour: discovery is open.
        let (s, _, v) = mcp(&app, None, "tools/list", json!({})).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let (s, h, _) = mcp(&app, None, "tools/call", json!({"name": "get_account"})).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(h[header::WWW_AUTHENTICATE], "Bearer");
    }
}

#[tokio::test]
async fn mcp_demands_a_credential_and_points_at_the_metadata() {
    let app = app();
    let challenge = format!(
        "Bearer resource_metadata=\"{PUBLIC}/.well-known/oauth-protected-resource/mcp\", scope=\"play\""
    );
    // Every method and message: no token, no service.
    for (method, params) in [
        ("tools/list", json!({})),
        ("initialize", json!({"protocolVersion": "2025-11-25"})),
        ("ping", json!({})),
        ("server/discover", json!({})),
        ("tools/call", json!({"name": "get_account"})),
    ] {
        let (s, h, v) = mcp(&app, None, method, params).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{method}: {v}");
        assert_eq!(h[header::WWW_AUTHENTICATE], challenge.as_str(), "{method}");
        assert_eq!(v["error"]["code"], -32001);
    }
    for method in [Method::GET, Method::DELETE] {
        let req = Request::builder()
            .method(method.clone())
            .uri("/mcp")
            .body(Body::empty())
            .expect("request");
        let (s, h, _) = app.send(req).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{method}");
        assert_eq!(h[header::WWW_AUTHENTICATE], challenge.as_str());
    }
    // A token that is not valid says so.
    let (s, h, _) = mcp(&app, Some("nlh_oat_nope"), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let value = h[header::WWW_AUTHENTICATE].to_str().expect("header");
    assert!(
        value.contains("error=\"invalid_token\"") && value.contains("resource_metadata="),
        "{value}"
    );
    let bogus = format!("nlh_oat_{}", "A".repeat(43));
    let (s, _, _) = mcp(&app, Some(&bogus), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Manual setups keep working: an agent key and the account token.
    let alice = app.signup("alice").await;
    let (_, key) = agent_key(&app, &alice, "manual").await;
    for token in [key.as_str(), alice.token.as_str()] {
        let (s, _, v) = mcp(&app, Some(token), "tools/list", json!({})).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    // The agent key still plays under the agent scope: GET is still 405.
    let req = Request::get("/mcp")
        .header(header::AUTHORIZATION, format!("Bearer {key}"))
        .body(Body::empty())
        .expect("request");
    let (s, h, _) = app.send(req).await;
    assert_eq!(
        (s, h[header::ALLOW].to_str().expect("allow")),
        (StatusCode::METHOD_NOT_ALLOWED, "POST")
    );
}

#[tokio::test]
async fn the_full_flow_from_registration_to_revocation() {
    let app = app();
    let alice = app.signup("alice").await;

    // Dynamic registration.
    let (s, _, reg) = register_with(
        &app,
        json!({"client_name": "Test Agent", "redirect_uris": [REDIRECT],
               "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
               "token_endpoint_auth_method": "none", "client_uri": "https://client.example"}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{reg}");
    let client = str_of(&reg, "client_id").to_owned();
    assert!(reg.get("client_secret").is_none());
    assert_eq!(reg["token_endpoint_auth_method"], "none");
    assert_eq!(reg["redirect_uris"], json!([REDIRECT]));

    // Authorization: the person is sent to the web client with a request id.
    let request = start(&app, &client).await;
    assert!(request.len() >= 43);

    // What the consent page shows (no authentication).
    let (s, v) = app
        .get(&format!("/v1/oauth/requests/{request}"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["id"], request);
    assert_eq!(v["client"]["id"], client);
    assert_eq!(v["client"]["name"], "Test Agent");
    assert_eq!(v["client"]["uri"], "https://client.example/");
    assert_eq!(v["client"]["logo_uri"], Value::Null);
    assert_eq!(v["client"]["verified"], false);
    assert_eq!(v["redirect_host"], "client.example");
    assert_eq!(v["scope"], "play");
    assert_eq!(v["expires_at"], START + 600_000);

    // The owner allows; the request is used up.
    let code = approve(&app, &request, &alice).await;
    let (s, v) = app
        .get(&format!("/v1/oauth/requests/{request}"), None)
        .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("oauth_request_not_found"))
    );
    let (s, v) = answer(&app, &request, &alice.token, json!({"new_agent": "x"})).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("oauth_request_not_found"))
    );

    // Token exchange with PKCE.
    let (s, h, tokens) = form(
        &app,
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", VERIFIER),
            ("redirect_uri", REDIRECT),
            ("client_id", &client),
            ("resource", RESOURCE),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{tokens}");
    assert_eq!(h[header::CACHE_CONTROL], "no-store");
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 3600);
    assert_eq!(tokens["scope"], "play");
    let access = str_of(&tokens, "access_token").to_owned();
    let refresh = str_of(&tokens, "refresh_token").to_owned();
    assert!(access.starts_with("nlh_oat_") && refresh.starts_with("nlh_ort_"));

    // The access token works at /mcp.
    let (s, _, v) = mcp(&app, Some(&access), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _, v) = mcp(
        &app,
        Some(&access),
        "tools/call",
        json!({"name": "get_account", "arguments": {}}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["result"]["isError"], false, "{v}");
    assert!(
        v["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("alice")
    );

    // The code is single use, and replaying it takes the grant back.
    let (s, v) = exchange(&app, &client, &code).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_grant"))
    );
    let (s, _, _) = mcp(&app, Some(&access), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "replay revoked the grant");

    // Start over for the refresh behaviour.
    let (client, tokens) = connect(&app, &alice).await;
    let refresh1 = str_of(&tokens, "refresh_token").to_owned();
    let (s, _, second) = form(
        &app,
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh1),
            ("client_id", &client),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{second}");
    let access2 = str_of(&second, "access_token").to_owned();
    let refresh2 = str_of(&second, "refresh_token").to_owned();
    assert_ne!(refresh1, refresh2);
    assert_eq!(
        mcp(&app, Some(&access2), "tools/list", json!({})).await.0,
        StatusCode::OK
    );

    // Reusing the rotated token revokes the grant, new tokens included.
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh1),
        ],
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_grant"))
    );
    let (s, _, _) = form(
        &app,
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh2),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "the whole connection is gone");
    assert_eq!(
        mcp(&app, Some(&access2), "tools/list", json!({})).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert!(connected(&app, &alice).await.is_empty());

    // Revocation: an access token alone, a refresh token with its connection.
    let (client, tokens) = connect(&app, &alice).await;
    let (access, refresh) = (
        str_of(&tokens, "access_token"),
        str_of(&tokens, "refresh_token"),
    );
    let (s, _, _) = form(
        &app,
        "/revoke",
        &[("token", access), ("token_type_hint", "access_token")],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        mcp(&app, Some(access), "tools/list", json!({})).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (s, _, third) = form(
        &app,
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", &client),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::OK, "the refresh token survives: {third}");
    let (s, _, _) = form(
        &app,
        "/revoke",
        &[("token", str_of(&third, "refresh_token"))],
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        mcp(
            &app,
            Some(str_of(&third, "access_token")),
            "tools/list",
            json!({})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    // Unknown tokens are accepted silently (RFC 7009).
    let (s, _, _) = form(&app, "/revoke", &[("token", "whatever")]).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, v) = form(&app, "/revoke", &[]).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_request"))
    );
}

#[tokio::test]
async fn denying_returns_access_denied() {
    let app = app();
    let client = register(&app).await;
    let request = start(&app, &client).await;
    let (s, v) = app
        .call(
            "POST",
            &format!("/v1/oauth/requests/{request}/deny"),
            None,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let to = Url::parse(v["redirect_to"].as_str().expect("redirect_to")).expect("url");
    assert_eq!(to.host_str(), Some("client.example"));
    assert_eq!(param(&to, "error").as_deref(), Some("access_denied"));
    assert_eq!(param(&to, "state").as_deref(), Some("xyz"));
    assert_eq!(param(&to, "iss").as_deref(), Some(PUBLIC));
    assert!(param(&to, "code").is_none());
    let (s, _) = app
        .call(
            "POST",
            &format!("/v1/oauth/requests/{request}/deny"),
            None,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "consumed");
}

#[tokio::test]
async fn a_bad_client_or_redirect_never_reaches_the_redirect_uri() {
    let app = app();
    let client = register(&app).await;
    let to_web = |h: &HeaderMap| {
        let to = location(h);
        assert_eq!(to.host_str(), Some("web.example"), "{to}");
        assert_eq!(to.path(), "/authorize");
        to
    };
    // Unknown client id.
    let (s, h, _) = get(&app, &authorize_uri("no-such-client", &[])).await;
    assert_eq!(s, StatusCode::FOUND);
    let to = to_web(&h);
    assert_eq!(param(&to, "error").as_deref(), Some("invalid_client"));
    assert!(param(&to, "error_description").is_some());
    // No client id at all.
    let (_, h, _) = get(&app, "/authorize?response_type=code").await;
    assert_eq!(
        param(&to_web(&h), "error").as_deref(),
        Some("invalid_client")
    );
    // A redirect URI the client did not register, however valid it looks.
    for bad in [
        "https://evil.example/callback",
        "https://client.example/callback/",
        "http://client.example/callback",
        "javascript:alert(1)",
    ] {
        let (s, h, _) = get(&app, &authorize_uri(&client, &[("redirect_uri", bad)])).await;
        assert_eq!(s, StatusCode::FOUND, "{bad}");
        let to = to_web(&h);
        assert_eq!(
            param(&to, "error").as_deref(),
            Some("invalid_redirect_uri"),
            "{bad}"
        );
        assert!(param(&to, "state").is_none());
    }
    let (_, h, _) = get(&app, &authorize_uri(&client, &[("redirect_uri", "")])).await;
    assert_eq!(
        param(&to_web(&h), "error").as_deref(),
        Some("invalid_redirect_uri")
    );
    // Even an error that is the client's own (bad PKCE) is not sent anywhere
    // when the redirect is unknown.
    let (_, h, _) = get(
        &app,
        &authorize_uri(
            &client,
            &[
                ("redirect_uri", "https://evil.example/cb"),
                ("code_challenge", ""),
            ],
        ),
    )
    .await;
    assert_eq!(
        param(&to_web(&h), "error").as_deref(),
        Some("invalid_redirect_uri")
    );
}

#[tokio::test]
async fn request_errors_go_to_the_redirect_uri_with_state_and_issuer() {
    let app = app();
    let client = register(&app).await;
    // A request that leaves out `resource` means the only one there is.
    let (s, h, _) = get(&app, &authorize_uri(&client, &[("resource", "")])).await;
    assert_eq!(s, StatusCode::FOUND);
    assert!(
        param(&location(&h), "request").is_some(),
        "{:?}",
        location(&h)
    );
    let cases: [(&[(&str, &str)], &str); 8] = [
        (&[("code_challenge_method", "plain")], "invalid_request"),
        (&[("code_challenge_method", "")], "invalid_request"),
        (&[("code_challenge", "")], "invalid_request"),
        (&[("code_challenge", "short")], "invalid_request"),
        (&[("response_type", "token")], "unsupported_response_type"),
        (
            &[("resource", "https://api.example/other")],
            "invalid_target",
        ),
        (&[("scope", "play admin")], "invalid_scope"),
        (&[("response_type", "")], "unsupported_response_type"),
    ];
    for (extra, error) in cases {
        let (s, h, _) = get(&app, &authorize_uri(&client, extra)).await;
        assert_eq!(s, StatusCode::FOUND, "{extra:?}");
        let to = location(&h);
        assert_eq!(to.host_str(), Some("client.example"), "{extra:?}: {to}");
        assert_eq!(param(&to, "error").as_deref(), Some(error), "{extra:?}");
        assert!(param(&to, "error_description").is_some());
        assert_eq!(param(&to, "state").as_deref(), Some("xyz"));
        assert_eq!(param(&to, "iss").as_deref(), Some(PUBLIC));
        assert!(param(&to, "request").is_none() && param(&to, "code").is_none());
    }
}

#[tokio::test]
async fn token_requests_are_checked() {
    let app = app();
    let alice = app.signup("alice").await;
    let client = register(&app).await;
    let bad = |(s, v): (StatusCode, Value), error: &str| {
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(error)),
            "{v}"
        );
    };
    let code_for = |request: String| {
        let app = &app;
        let alice = &alice;
        // One agent for all of them: an account has only so many keys.
        async move {
            let (_, key) = app
                .get("/v1/me/agent-keys/default", Some(&alice.token))
                .await;
            approve_as(app, &request, alice, json!({"agent_key": key["id"]})).await
        }
    };

    // A wrong verifier spends the code.
    let code = code_for(start(&app, &client).await).await;
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &"a".repeat(43)),
            ("redirect_uri", REDIRECT),
            ("client_id", &client),
        ],
    )
    .await;
    bad((s, v), "invalid_grant");
    bad(exchange(&app, &client, &code).await, "invalid_grant");

    // Wrong client, wrong redirect URI.
    let code = code_for(start(&app, &client).await).await;
    bad(exchange(&app, "someone-else", &code).await, "invalid_grant");
    let code = code_for(start(&app, &client).await).await;
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", VERIFIER),
            ("redirect_uri", "https://client.example/other"),
            ("client_id", &client),
        ],
    )
    .await;
    bad((s, v), "invalid_grant");

    // Wrong resource, missing verifier, odd grant types.
    let code = code_for(start(&app, &client).await).await;
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", VERIFIER),
            ("redirect_uri", REDIRECT),
            ("client_id", &client),
            ("resource", "https://api.example/elsewhere"),
        ],
    )
    .await;
    bad((s, v), "invalid_target");
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", REDIRECT),
            ("client_id", &client),
        ],
    )
    .await;
    bad((s, v), "invalid_request");
    let (s, _, v) = form(&app, "/token", &[("grant_type", "password")]).await;
    bad((s, v), "unsupported_grant_type");
    let (s, _, v) = form(&app, "/token", &[]).await;
    bad((s, v), "invalid_request");
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", "nlh_ort_nope"),
        ],
    )
    .await;
    bad((s, v), "invalid_grant");

    // A refresh token belongs to its client.
    let (client, tokens) = connect(&app, &alice).await;
    let refresh = str_of(&tokens, "refresh_token");
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", "impostor"),
        ],
    )
    .await;
    bad((s, v), "invalid_grant");
    let (s, _, v) = form(
        &app,
        "/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", &client),
        ],
    )
    .await;
    assert_eq!(
        s,
        StatusCode::OK,
        "a refused attempt does not spend it: {v}"
    );

    // Codes and requests expire.
    let request = start(&app, &client).await;
    app.clock.advance(601_000);
    let (s, _) = app
        .get(&format!("/v1/oauth/requests/{request}"), None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let request = start(&app, &client).await;
    let code = approve(&app, &request, &alice).await;
    app.clock.advance(601_000);
    bad(exchange(&app, &client, &code).await, "invalid_grant");
}

#[tokio::test]
async fn access_tokens_expire_and_are_for_mcp_only() {
    let app = app();
    let alice = app.signup("alice").await;
    let (_, tokens) = connect(&app, &alice).await;
    let access = str_of(&tokens, "access_token");
    let refresh = str_of(&tokens, "refresh_token");

    // Not a credential for the rest of the API.
    for path in ["/v1/me", "/v1/me/agent-keys", "/v1/me/turns"] {
        let (s, v) = app.get(path, Some(access)).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{path}: {v}");
    }
    let (s, v) = app.post_empty("/v1/tables/seat", access).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    // A refresh token is no credential anywhere.
    let (s, _, _) = mcp(&app, Some(refresh), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // It expires.
    assert_eq!(
        mcp(&app, Some(access), "tools/list", json!({})).await.0,
        StatusCode::OK
    );
    app.clock.advance(3_601_000);
    let (s, h, _) = mcp(&app, Some(access), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert!(
        h[header::WWW_AUTHENTICATE]
            .to_str()
            .expect("header")
            .contains("invalid_token")
    );
    // The refresh token is good for 90 days: a new pair works.
    let (s, _, v) = form(
        &app,
        "/token",
        &[("grant_type", "refresh_token"), ("refresh_token", refresh)],
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        mcp(
            &app,
            Some(str_of(&v, "access_token")),
            "tools/list",
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn only_the_owner_approves() {
    let app = app();
    let alice = app.signup("alice").await;
    let (_, key) = agent_key(&app, &alice, "agent").await;
    let client = register(&app).await;
    let request = start(&app, &client).await;
    let path = format!("/v1/oauth/requests/{request}/approve");
    let body = json!({"new_agent": "mine"});
    let (s, v) = app.post(&path, &key, body.clone()).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("agent_key_forbidden"))
    );
    let (s, _) = app.call("POST", &path, None, Some(body.clone())).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = app.post(&path, "nlh_oat_nope", body.clone()).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // The refusals did not use the request up.
    let (s, _) = app
        .get(&format!("/v1/oauth/requests/{request}"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = app.post(&path, &alice.token, body).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn the_owner_picks_the_agent_an_app_plays_as() {
    let app = app();
    let alice = app.signup("alice").await;
    let (key, secret) = agent_key(&app, &alice, "laptop").await;
    let client = register(&app).await;
    let pick = json!({"agent_key": key});

    // The same app signs in on two computers as the same agent.
    let mut access = Vec::new();
    for _ in 0..2 {
        let request = start(&app, &client).await;
        let code = approve_as(&app, &request, &alice, pick.clone()).await;
        let (s, tokens) = exchange(&app, &client, &code).await;
        assert_eq!(s, StatusCode::OK, "{tokens}");
        access.push(str_of(&tokens, "access_token").to_owned());
    }
    let whoami = json!({"name": "get_account", "arguments": {}});
    for token in access.iter().chain([&secret]) {
        let (s, _, v) = mcp(&app, Some(token), "tools/call", whoami.clone()).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["result"]["structuredContent"]["agent"], "laptop", "{v}");
    }
    let keys = connected(&app, &alice).await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["id"], key.as_str());
    let apps = keys[0]["apps"].as_array().expect("apps");
    assert_eq!(apps.len(), 2);
    assert_eq!(apps[0]["client_id"], client.as_str());
    assert_eq!(apps[0]["name"], "Test Agent");
    assert_eq!(apps[0]["created_at"], START);

    // Disconnecting one leaves the other, and the key, alone.
    let bob = app.signup("bob").await;
    let path = format!("/v1/me/agent-keys/{key}/apps/{}", str_of(&apps[0], "id"));
    assert_eq!(delete(&app, &bob, &path).await, StatusCode::NOT_FOUND);
    assert_eq!(delete(&app, &alice, &path).await, StatusCode::NO_CONTENT);
    assert_eq!(delete(&app, &alice, &path).await, StatusCode::NOT_FOUND);
    let mut live = 0;
    for token in &access {
        let (s, ..) = mcp(&app, Some(token), "tools/list", json!({})).await;
        live += usize::from(s == StatusCode::OK);
    }
    assert_eq!(live, 1);

    // Revoking the key ends every connection, refresh included.
    let path = format!("/v1/me/agent-keys/{key}");
    assert_eq!(delete(&app, &alice, &path).await, StatusCode::NO_CONTENT);
    for token in access.iter().chain([&secret]) {
        let (s, ..) = mcp(&app, Some(token), "tools/list", json!({})).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn an_approval_names_one_agent_of_the_account() {
    let app = app();
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let (bobs, _) = agent_key(&app, &bob, "bob's").await;
    let (own, _) = agent_key(&app, &alice, "own").await;
    let client = register(&app).await;
    let request = start(&app, &client).await;
    for (body, status) in [
        (json!({}), StatusCode::UNPROCESSABLE_ENTITY),
        (
            json!({"agent_key": own, "new_agent": "both"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (json!({"new_agent": "  "}), StatusCode::UNPROCESSABLE_ENTITY),
        (json!({"agent_key": bobs}), StatusCode::NOT_FOUND),
    ] {
        let (s, v) = answer(&app, &request, &alice.token, body).await;
        assert_eq!(s, status, "{v}");
    }
    assert!(connected(&app, &alice).await.is_empty());
    // The request is still open, and the default key can be picked too.
    let (_, default) = app
        .get("/v1/me/agent-keys/default", Some(&alice.token))
        .await;
    approve_as(&app, &request, &alice, json!({"agent_key": default["id"]})).await;
    assert_eq!(connected(&app, &alice).await[0]["default"], true);
}

#[tokio::test]
async fn only_new_agents_count_toward_the_limit() {
    let app = App::new(
        &play_config("[oauth]\n")
            .replace(
                "trusted_proxies = [\"127.0.0.1\"]",
                &format!("trusted_proxies = [\"127.0.0.1\"]\npublic_url = \"{PUBLIC}\"\nweb_url = \"{WEB}\""),
            )
            .replace("[altcha]", "[accounts]\nmax_agent_keys = 1\n[altcha]"),
        &secrets(false),
    );
    let alice = app.signup("alice").await;
    connect(&app, &alice).await;
    let client = register(&app).await;
    let request = start(&app, &client).await;
    let (s, v) = answer(&app, &request, &alice.token, json!({"new_agent": "two"})).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("agent_keys_limit")),
        "{v}"
    );
    // The request stays open, and an existing agent needs no room.
    let key = connected(&app, &alice).await[0]["id"].clone();
    approve_as(&app, &request, &alice, json!({"agent_key": key})).await;
    let keys = connected(&app, &alice).await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["apps"].as_array().expect("apps").len(), 2);
}

#[tokio::test]
async fn registration_is_validated() {
    let app = app();
    let bad = |(s, _, v): (StatusCode, HeaderMap, Value), error: &str| {
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(error)),
            "{v}"
        );
    };
    bad(register_with(&app, json!({})).await, "invalid_redirect_uri");
    bad(
        register_with(&app, json!({"redirect_uris": []})).await,
        "invalid_redirect_uri",
    );
    for uri in [
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "http://example.com/cb",
        "https://a.example/cb#f",
        "nonsense",
    ] {
        bad(
            register_with(&app, json!({"redirect_uris": [uri]})).await,
            "invalid_redirect_uri",
        );
    }
    bad(register_with(&app, json!({"redirect_uris": [REDIRECT], "token_endpoint_auth_method": "client_secret_basic"})).await, "invalid_client_metadata");
    bad(
        register_with(
            &app,
            json!({"redirect_uris": [REDIRECT], "grant_types": ["password"]}),
        )
        .await,
        "invalid_client_metadata",
    );
    bad(
        register_with(
            &app,
            json!({"redirect_uris": [REDIRECT], "response_types": ["token"]}),
        )
        .await,
        "invalid_client_metadata",
    );
    bad(
        register_with(&app, json!({"redirect_uris": [REDIRECT], "scope": "admin"})).await,
        "invalid_client_metadata",
    );
    let req = Request::post("/register")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("nope"))
        .expect("request");
    bad(app.send(req).await, "invalid_client_metadata");
    // Loopback, private-use schemes: fine.
    for uri in [
        "http://127.0.0.1:8123/callback",
        "http://localhost/cb",
        "http://[::1]:4/cb",
        "cursor://anysphere.cursor-retrieval/oauth/user-mcp/callback",
        "vscode://ms.example/cb",
    ] {
        let (s, _, v) = register_with(&app, json!({"redirect_uris": [uri]})).await;
        assert_eq!(s, StatusCode::CREATED, "{uri}: {v}");
        assert_eq!(v["client_name"], "Unnamed app");
    }
}

#[tokio::test]
async fn loopback_clients_may_pick_their_port_at_run_time() {
    let app = app();
    let alice = app.signup("alice").await;
    let (_, _, v) = register_with(
        &app,
        json!({"client_name": "CLI", "redirect_uris": ["http://127.0.0.1/callback"]}),
    )
    .await;
    let client = str_of(&v, "client_id").to_owned();
    let redirect = "http://127.0.0.1:54321/callback";
    let (s, h, _) = get(&app, &authorize_uri(&client, &[("redirect_uri", redirect)])).await;
    assert_eq!(s, StatusCode::FOUND);
    let request = param(&location(&h), "request").expect("request");
    let (_, v) = app
        .get(&format!("/v1/oauth/requests/{request}"), None)
        .await;
    assert_eq!(v["redirect_host"], "127.0.0.1");
    let (_, v) = answer(&app, &request, &alice.token, json!({"new_agent": "Test"})).await;
    let to = Url::parse(str_of(&v, "redirect_to")).expect("url");
    assert_eq!(
        (to.host_str(), to.port(), to.path()),
        (Some("127.0.0.1"), Some(54321), "/callback")
    );
    // Another path is another URI.
    let (_, h, _) = get(
        &app,
        &authorize_uri(&client, &[("redirect_uri", "http://127.0.0.1:54321/other")]),
    )
    .await;
    assert_eq!(location(&h).host_str(), Some("web.example"));
}

#[tokio::test]
async fn cors_is_open_for_the_oauth_endpoints_only() {
    let app = app();
    let preflight = |path: &str, origin: &str| {
        Request::builder()
            .method(Method::OPTIONS)
            .uri(path)
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
            .body(Body::empty())
            .expect("request")
    };
    for path in [
        "/token",
        "/register",
        "/revoke",
        "/.well-known/oauth-authorization-server",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let (s, h, _) = app.send(preflight(path, "https://anywhere.example")).await;
        assert!(s.is_success(), "{path}: {s}");
        assert_eq!(
            h[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "https://anywhere.example",
            "{path}"
        );
    }
    let req = Request::get("/.well-known/oauth-authorization-server")
        .header(header::ORIGIN, "https://anywhere.example")
        .body(Body::empty())
        .expect("request");
    let (_, h, _) = app.send(req).await;
    assert_eq!(
        h[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://anywhere.example"
    );
    // The consent endpoints and the rest of the API follow cors_origins.
    for path in ["/v1/oauth/requests/x/approve", "/v1/tables"] {
        let (_, h, _) = app.send(preflight(path, "https://anywhere.example")).await;
        assert!(
            h.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
            "{path}"
        );
        let (_, h, _) = app.send(preflight(path, WEB)).await;
        assert_eq!(h[header::ACCESS_CONTROL_ALLOW_ORIGIN], WEB, "{path}");
    }
}

#[tokio::test]
async fn token_and_registration_endpoints_are_rate_limited_per_address() {
    let app = oauth_app("signups_per_minute = 2\nrequests_per_minute = 20", "");
    let from = |ip: &str, path: &str, body: String, content_type: &str| {
        Request::post(path)
            .header(header::CONTENT_TYPE, content_type.to_owned())
            .header("x-forwarded-for", ip.to_owned())
            .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))))
            .body(Body::from(body))
            .expect("request")
    };
    let doc = json!({"redirect_uris": [REDIRECT]}).to_string();
    for _ in 0..2 {
        let (s, _, _) = app
            .send(from(
                "198.51.100.1",
                "/register",
                doc.clone(),
                "application/json",
            ))
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let (s, h, _) = app
        .send(from(
            "198.51.100.1",
            "/register",
            doc.clone(),
            "application/json",
        ))
        .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert!(h.contains_key(header::RETRY_AFTER));
    let (s, _, _) = app
        .send(from("198.51.100.2", "/register", doc, "application/json"))
        .await;
    assert_eq!(s, StatusCode::CREATED, "another address has its own budget");
    // Tokens: a tenth of requests_per_minute, here 2.
    let body = query(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", "nlh_ort_x"),
    ]);
    let mut statuses = Vec::new();
    for _ in 0..3 {
        let (s, _, _) = app
            .send(from(
                "198.51.100.3",
                "/token",
                body.clone(),
                "application/x-www-form-urlencoded",
            ))
            .await;
        statuses.push(s);
    }
    assert_eq!(
        statuses,
        [
            StatusCode::BAD_REQUEST,
            StatusCode::BAD_REQUEST,
            StatusCode::TOO_MANY_REQUESTS
        ]
    );
}

#[tokio::test]
async fn the_client_cap_drops_the_oldest_unused_registration() {
    let app = oauth_app("", "max_clients = 2");
    let alice = app.signup("alice").await;
    let first = register(&app).await;
    let request = start(&app, &first).await;
    approve(&app, &request, &alice).await;
    let second = register(&app).await;
    let third = register(&app).await;
    let (_, h, _) = get(&app, &authorize_uri(&first, &[])).await;
    assert!(
        param(&location(&h), "request").is_some(),
        "an approved client stays"
    );
    let (_, h, _) = get(&app, &authorize_uri(&second, &[])).await;
    assert_eq!(
        param(&location(&h), "error").as_deref(),
        Some("invalid_client"),
        "the oldest unused one went"
    );
    let (_, h, _) = get(&app, &authorize_uri(&third, &[])).await;
    assert!(param(&location(&h), "request").is_some());
}

// -- Client metadata documents (CIMD), with the network replaced --------------

const CIMD: &str = "https://app.example.com/oauth/client.json";

/// What the stub fetcher answers for a URL.
type Reply = fn(&str) -> Result<Fetched, FetchError>;

struct Stub {
    hits: std::sync::atomic::AtomicUsize,
    result: Reply,
}

impl MetadataFetcher for Stub {
    fn fetch<'a>(&'a self, url: &'a str) -> FetchFuture<'a> {
        self.hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let result = (self.result)(url);
        Box::pin(async move { result })
    }
}

fn document(url: &str) -> Result<Fetched, FetchError> {
    let doc = json!({
        "client_id": url,
        "client_name": "Hosted Agent",
        "client_uri": "https://app.example.com",
        "logo_uri": "https://app.example.com/logo.png",
        "redirect_uris": ["https://app.example.com/callback"],
        "token_endpoint_auth_method": "none",
    });
    Ok(Fetched {
        body: doc.to_string().into_bytes(),
        max_age: Some(60),
    })
}

fn install(app: &App, result: Reply) -> Arc<Stub> {
    let stub = Arc::new(Stub {
        hits: 0.into(),
        result,
    });
    app.state.set_oauth_metadata_fetcher(stub.clone());
    stub
}

#[tokio::test]
async fn metadata_document_clients_need_no_registration() {
    let app = app();
    let stub = install(&app, document);
    let alice = app.signup("alice").await;
    let redirect = "https://app.example.com/callback";
    let uri = format!(
        "/authorize?{}",
        query(&[
            ("response_type", "code"),
            ("client_id", CIMD),
            ("redirect_uri", redirect),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
            ("state", "s1"),
            ("resource", RESOURCE),
        ])
    );
    let (s, h, _) = get(&app, &uri).await;
    assert_eq!(s, StatusCode::FOUND);
    let request = param(&location(&h), "request").expect("request");
    let (_, v) = app
        .get(&format!("/v1/oauth/requests/{request}"), None)
        .await;
    assert_eq!(v["client"]["id"], CIMD);
    assert_eq!(v["client"]["name"], "Hosted Agent");
    assert_eq!(v["client"]["verified"], true);
    assert_eq!(v["client"]["logo_uri"], "https://app.example.com/logo.png");
    assert_eq!(v["redirect_host"], "app.example.com");

    let (s, v) = answer(&app, &request, &alice.token, json!({"new_agent": "Test"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let to = Url::parse(str_of(&v, "redirect_to")).expect("url");
    let code = param(&to, "code").expect("code");
    let (s, _, tokens) = form(
        &app,
        "/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", VERIFIER),
            ("redirect_uri", redirect),
            ("client_id", CIMD),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{tokens}");
    assert_eq!(
        mcp(
            &app,
            Some(str_of(&tokens, "access_token")),
            "tools/list",
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, keys) = app.get("/v1/me/agent-keys", Some(&alice.token)).await;
    assert!(
        keys["keys"]
            .as_array()
            .expect("keys")
            .iter()
            .any(|k| k["apps"][0]["client_id"] == CIMD && k["apps"][0]["name"] == "Hosted Agent"),
        "{keys}"
    );

    // The document is cached (at least five minutes, whatever max-age says) ...
    assert_eq!(stub.hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    app.clock.advance(4 * 60_000);
    get(&app, &uri).await;
    assert_eq!(
        stub.hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "still cached"
    );
    // ... and fetched again afterwards.
    app.clock.advance(2 * 60_000);
    get(&app, &uri).await;
    assert_eq!(stub.hits.load(std::sync::atomic::Ordering::SeqCst), 2);

    // Its redirect URIs are the only ones it may use.
    let other = uri.replace(&enc(redirect), &enc("https://evil.example/cb"));
    let (_, h, _) = get(&app, &other).await;
    assert_eq!(
        param(&location(&h), "error").as_deref(),
        Some("invalid_redirect_uri")
    );
    assert_eq!(location(&h).host_str(), Some("web.example"));
}

#[tokio::test]
async fn bad_metadata_documents_are_refused() {
    let app = app();
    let cases: [(&str, Reply); 5] = [
        (CIMD, |_| Err(FetchError::Failed("down".into()))),
        (CIMD, |_| Err(FetchError::Refused("private address".into()))),
        (CIMD, |_| {
            Ok(Fetched {
                body: b"nope".to_vec(),
                max_age: None,
            })
        }),
        (CIMD, |_| {
            let doc = json!({"client_id": "https://other.example/c.json", "redirect_uris": ["https://app.example.com/cb"]});
            Ok(Fetched {
                body: doc.to_string().into_bytes(),
                max_age: None,
            })
        }),
        (CIMD, |url| {
            let doc = json!({"client_id": url, "redirect_uris": ["javascript:alert(1)"]});
            Ok(Fetched {
                body: doc.to_string().into_bytes(),
                max_age: None,
            })
        }),
    ];
    for (client, result) in cases {
        install(&app, result);
        let (s, h, _) = get(
            &app,
            &authorize_uri(client, &[("redirect_uri", "https://app.example.com/cb")]),
        )
        .await;
        assert_eq!(s, StatusCode::FOUND);
        let to = location(&h);
        assert_eq!(to.host_str(), Some("web.example"));
        assert_eq!(param(&to, "error").as_deref(), Some("invalid_client"));
    }
    // URLs the fetcher is never asked about.
    let stub = install(&app, document);
    for client in [
        "https://app.example.com",
        "https://app.example.com/",
        "https://127.0.0.1/client.json",
        "https://localhost/client.json",
        "https://app.example.com:8443/client.json",
        "https://app.example.com/a/../client.json",
        "https://user@app.example.com/client.json",
    ] {
        let (_, h, _) = get(
            &app,
            &authorize_uri(client, &[("redirect_uri", "https://app.example.com/cb")]),
        )
        .await;
        assert_eq!(
            param(&location(&h), "error").as_deref(),
            Some("invalid_client"),
            "{client}"
        );
    }
    assert_eq!(stub.hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    // Plain http is not a metadata URL either (it is just an unknown id).
    let (_, h, _) = get(
        &app,
        &authorize_uri("http://app.example.com/client.json", &[]),
    )
    .await;
    assert_eq!(
        param(&location(&h), "error").as_deref(),
        Some("invalid_client")
    );
}
