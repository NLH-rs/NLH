//! `POST /token`, `POST /revoke` and `POST /register`.

use axum::{
    Form, Json,
    body::Bytes,
    extract::{State, rejection::FormRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{CodeError, MAX_REDIRECT_URIS_NOTE, OauthError, SCOPE, authorize::pkce_chars, clients};
use crate::{
    api::{error::ApiError, state::AppState},
    store::{IssuedTokens, OauthClient, Refresh, StoreError},
};

/// Form of `POST /token`.
#[derive(Debug, Deserialize)]
pub(super) struct TokenParams {
    grant_type: Option<String>,
    code: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
    client_id: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
    scope: Option<String>,
}

fn required<'a>(value: &'a Option<String>, name: &str) -> Result<&'a str, OauthError> {
    value
        .as_deref()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| OauthError::bad("invalid_request", format!("{name} is required")))
}

/// `POST /token`: the authorization code and refresh token grants (public
/// clients: no secret, PKCE instead).
pub(super) async fn token(
    State(state): State<AppState>,
    form: Result<Form<TokenParams>, FormRejection>,
) -> Result<Response, OauthError> {
    let oauth = state
        .oauth()
        .ok_or_else(|| OauthError::new(StatusCode::NOT_FOUND, "invalid_request", "not found"))?;
    let Form(p) = form.map_err(|e| OauthError::bad("invalid_request", e.body_text()))?;
    if p.resource.as_deref().is_some_and(|r| r != oauth.resource) {
        return Err(OauthError::bad(
            "invalid_target",
            format!("resource must be {}", oauth.resource),
        ));
    }
    if p.scope
        .as_deref()
        .is_some_and(|s| s.split_ascii_whitespace().any(|s| s != SCOPE))
    {
        return Err(OauthError::bad(
            "invalid_scope",
            format!("the only scope is \"{SCOPE}\""),
        ));
    }
    let now = state.clock().now();
    let (access_secs, refresh_days) = (oauth.cfg.access_token_secs, oauth.cfg.refresh_token_days);
    let issued: IssuedTokens = match p.grant_type.as_deref() {
        Some("authorization_code") => {
            let client_id = required(&p.client_id, "client_id")?;
            let code = required(&p.code, "code")?;
            let redirect_uri = required(&p.redirect_uri, "redirect_uri")?;
            let verifier = required(&p.code_verifier, "code_verifier")?;
            if !(43..=128).contains(&verifier.len()) || !pkce_chars(verifier) {
                return Err(OauthError::bad(
                    "invalid_grant",
                    "code_verifier is not a valid PKCE verifier",
                ));
            }
            let invalid = || {
                OauthError::bad(
                    "invalid_grant",
                    "the authorization code is invalid, expired or already used",
                )
            };
            let connection = match oauth.redeem_code(code, client_id, redirect_uri, verifier, now) {
                Ok(connection) => connection,
                Err(CodeError::Invalid) => return Err(invalid()),
                Err(CodeError::Reuse(connection)) => {
                    // A replayed code: whoever redeemed it first, one of the two
                    // is not the client. Take back what it produced.
                    state
                        .blocking(move |s| {
                            s.store()
                                .with_tx(|tx| tx.end_oauth_connection(&connection))
                                .map_err(ApiError::from)
                        })
                        .await?;
                    return Err(invalid());
                }
            };
            let issued = state
                .blocking(move |s| {
                    match s.store().with_tx(|tx| {
                        tx.issue_oauth_tokens(&connection, now, access_secs, refresh_days)
                    }) {
                        Ok(tokens) => Ok(Some(tokens)),
                        // The owner disconnected the app between approving and now.
                        Err(StoreError::NotFound) => Ok(None),
                        Err(e) => Err(ApiError::from(e)),
                    }
                })
                .await?;
            issued.ok_or_else(|| OauthError::bad("invalid_grant", "the app was disconnected"))?
        }
        Some("refresh_token") => {
            let refresh = required(&p.refresh_token, "refresh_token")?.to_owned();
            let client = p.client_id.clone();
            let outcome = state
                .blocking(move |s| {
                    s.store()
                        .with_tx(|tx| {
                            tx.rotate_oauth_refresh(
                                &refresh,
                                client.as_deref(),
                                now,
                                access_secs,
                                refresh_days,
                            )
                        })
                        .map_err(ApiError::from)
                })
                .await?;
            match outcome {
                Refresh::Issued(tokens) => tokens,
                Refresh::Invalid => {
                    return Err(OauthError::bad(
                        "invalid_grant",
                        "the refresh token is invalid or expired",
                    ));
                }
                Refresh::Reuse => {
                    return Err(OauthError::bad(
                        "invalid_grant",
                        "the refresh token was already used; the app is disconnected, authorize again",
                    ));
                }
            }
        }
        Some(_) => {
            return Err(OauthError::bad(
                "unsupported_grant_type",
                "grant_type must be authorization_code or refresh_token",
            ));
        }
        None => return Err(OauthError::bad("invalid_request", "grant_type is required")),
    };
    Ok((
        [(header::PRAGMA, HeaderValue::from_static("no-cache"))],
        Json(json!({
            "access_token": issued.access,
            "token_type": "Bearer",
            "expires_in": access_secs,
            "refresh_token": issued.refresh,
            "scope": SCOPE,
        })),
    )
        .into_response())
}

/// Form of `POST /revoke`.
#[derive(Debug, Deserialize)]
pub(super) struct RevokeParams {
    token: Option<String>,
}

/// `POST /revoke` (RFC 7009). Answers 200 for any token, known or not, so it
/// cannot be used to test tokens. Revoking an access token ends it; revoking a
/// refresh token ends the connection.
pub(super) async fn revoke(
    State(state): State<AppState>,
    form: Result<Form<RevokeParams>, FormRejection>,
) -> Result<Json<Value>, OauthError> {
    state
        .oauth()
        .ok_or_else(|| OauthError::new(StatusCode::NOT_FOUND, "invalid_request", "not found"))?;
    let Form(p) = form.map_err(|e| OauthError::bad("invalid_request", e.body_text()))?;
    let token = required(&p.token, "token")?.to_owned();
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.revoke_oauth_token(&token))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(json!({})))
}

/// `POST /register` (RFC 7591): registers a public client. The client gets a
/// random id and no secret; it counts as unverified, so the approval page shows
/// only where it returns to.
pub(super) async fn register(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, OauthError> {
    let oauth = state
        .oauth()
        .filter(|o| o.cfg.registration)
        .ok_or_else(|| {
            OauthError::new(
                StatusCode::NOT_FOUND,
                "invalid_request",
                "client registration is disabled",
            )
        })?;
    let bad = |m: &str| OauthError::bad("invalid_client_metadata", m);
    let doc: Value =
        serde_json::from_slice(&body).map_err(|_| bad("the body must be a JSON object"))?;
    let doc = doc
        .as_object()
        .ok_or_else(|| bad("the body must be a JSON object"))?;

    let uris = doc
        .get("redirect_uris")
        .and_then(Value::as_array)
        .filter(|u| !u.is_empty() && u.len() <= clients::MAX_REDIRECT_URIS)
        .ok_or_else(|| OauthError::bad("invalid_redirect_uri", MAX_REDIRECT_URIS_NOTE))?;
    let redirect_uris = uris
        .iter()
        .map(|u| {
            let u = u.as_str().ok_or("a redirect URI is not a string")?;
            clients::validate_redirect_uri(u)?;
            Ok(u.to_owned())
        })
        .collect::<Result<Vec<_>, &str>>()
        .map_err(|m| OauthError::bad("invalid_redirect_uri", m))?;

    // Only public clients that use the code flow are served.
    let subset = |key: &str, allowed: &[&str]| -> Result<(), OauthError> {
        match doc.get(key) {
            None => Ok(()),
            Some(v) => v
                .as_array()
                .filter(|a| {
                    a.iter()
                        .all(|x| x.as_str().is_some_and(|x| allowed.contains(&x)))
                })
                .map(|_| ())
                .ok_or_else(|| bad(&format!("{key} must be a subset of {allowed:?}"))),
        }
    };
    subset("grant_types", &["authorization_code", "refresh_token"])?;
    subset("response_types", &["code"])?;
    if let Some(method) = doc.get("token_endpoint_auth_method")
        && method.as_str() != Some("none")
    {
        return Err(bad(
            "token_endpoint_auth_method must be \"none\": clients are public",
        ));
    }
    if let Some(scope) = doc.get("scope").and_then(Value::as_str)
        && scope.split_ascii_whitespace().any(|s| s != SCOPE)
    {
        return Err(OauthError::bad(
            "invalid_client_metadata",
            format!("the only scope is \"{SCOPE}\""),
        ));
    }
    let name = doc
        .get("client_name")
        .and_then(Value::as_str)
        .and_then(clients::clean_name)
        .unwrap_or_else(|| "Unnamed app".to_owned());
    let client = OauthClient {
        id: super::random_id()?,
        name,
        redirect_uris,
        client_uri: clients::clean_link(doc.get("client_uri")),
        logo_uri: clients::clean_link(doc.get("logo_uri")),
        created_at: state.clock().now(),
    };
    let max = oauth.cfg.max_clients;
    let stored = client.clone();
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.register_oauth_client(&stored, max))
                .map_err(ApiError::from)
        })
        .await?;
    let mut doc = json!({
        "client_id": client.id,
        "client_id_issued_at": client.created_at / 1000,
        "client_name": client.name,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "scope": SCOPE,
    });
    if let Some(object) = doc.as_object_mut() {
        if let Some(uri) = &client.client_uri {
            object.insert("client_uri".into(), json!(uri));
        }
        if let Some(uri) = &client.logo_uri {
            object.insert("logo_uri".into(), json!(uri));
        }
    }
    Ok((StatusCode::CREATED, Json(doc)).into_response())
}
