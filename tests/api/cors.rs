//! Cross-origin access: preflights and response headers follow
//! `server.cors_origins`, and nothing is added when it is empty.

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};

use crate::common::*;

fn app_with_origins(origins: &str) -> App {
    let toml = play_config("").replacen(
        "bind = \"127.0.0.1:0\"",
        &format!("bind = \"127.0.0.1:0\"\ncors_origins = {origins}"),
        1,
    );
    App::new(&toml, &secrets(false))
}

fn preflight(origin: &str) -> Request<Body> {
    Request::builder()
        .method(Method::OPTIONS)
        .uri("/v1/tables/seat")
        .header(header::ORIGIN, origin)
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .header(
            header::ACCESS_CONTROL_REQUEST_HEADERS,
            "authorization,content-type,altcha",
        )
        .body(Body::empty())
        .expect("request")
}

fn get_tables(origin: &str) -> Request<Body> {
    Request::builder()
        .uri("/v1/tables")
        .header(header::ORIGIN, origin)
        .body(Body::empty())
        .expect("request")
}

#[tokio::test]
async fn native_origins_require_explicit_allowlisting() {
    let app = app_with_origins(r#"["tauri://localhost","https://tauri.localhost"]"#);
    for origin in ["tauri://localhost", "https://tauri.localhost"] {
        let (_, headers, _) = app.send(preflight(origin)).await;
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], origin);
    }
    let (_, headers, _) = app.send(preflight("tauri://elsewhere")).await;
    assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
}

#[tokio::test]
async fn listed_origin_passes_preflight_and_reads() {
    let app = app_with_origins(r#"["https://play.example.com"]"#);
    let (status, headers, _) = app.send(preflight("https://play.example.com")).await;
    assert!(status.is_success(), "preflight status {status}");
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://play.example.com"
    );
    let methods = headers[header::ACCESS_CONTROL_ALLOW_METHODS]
        .to_str()
        .expect("ascii");
    assert!(methods.contains("POST"), "{methods}");
    // The proof-of-work header of sign-up and table creation may be sent.
    let allowed = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
        .to_str()
        .expect("ascii");
    assert!(allowed.contains("altcha"), "{allowed}");

    let (status, headers, _) = app.send(get_tables("https://play.example.com")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://play.example.com"
    );
}

#[tokio::test]
async fn unlisted_origin_gets_no_cors_headers() {
    let app = app_with_origins(r#"["https://play.example.com"]"#);
    let (_, headers, _) = app.send(get_tables("https://evil.example")).await;
    assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
}

#[tokio::test]
async fn wildcard_allows_any_origin() {
    let app = app_with_origins(r#"["*"]"#);
    let (_, headers, _) = app.send(get_tables("https://anywhere.example")).await;
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
}

#[tokio::test]
async fn disabled_by_default() {
    let app = App::play("");
    let (_, headers, _) = app.send(get_tables("https://play.example.com")).await;
    assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
}

#[test]
fn invalid_origins_are_rejected_with_their_key() {
    for (origins, key) in [
        (r#"["https://play.example.com/"]"#, "server.cors_origins[0]"),
        (r#"["play.example.com"]"#, "server.cors_origins[0]"),
        (r#"["*", "https://a.example"]"#, "server.cors_origins"),
        (
            r#"["https://a.example", "https://a.example"]"#,
            "server.cors_origins[1]",
        ),
    ] {
        let toml = play_config("").replacen(
            "bind = \"127.0.0.1:0\"",
            &format!("bind = \"127.0.0.1:0\"\ncors_origins = {origins}"),
            1,
        );
        let errors = nlh::config::Config::from_toml_str(&toml)
            .expect("parses")
            .validate()
            .expect_err("invalid origins");
        assert!(errors.to_string().contains(key), "{origins}: {errors}");
    }
}
