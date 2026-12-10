//! `GET /authorize` and the consent page's endpoints.

use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{MAX_PENDING, Oauth, Pending, SCOPE, clients, found, request_not_found};
use crate::api::{
    auth::OwnerAuthed,
    error::{ApiError, ApiPath},
    state::AppState,
};

/// Longest `state` echoed back.
const MAX_STATE: usize = 2048;

/// Query of `GET /authorize`.
#[derive(Debug, Deserialize)]
pub(super) struct AuthorizeParams {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

fn oauth(state: &AppState) -> Result<&Oauth, ApiError> {
    state
        .oauth()
        .ok_or_else(|| ApiError::not_found("no such endpoint"))
}

/// A PKCE challenge or verifier alphabet check (RFC 7636 section 4.1/4.2).
pub(super) fn pkce_chars(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~'))
}

/// `GET /authorize`: checks the request and hands the person to the web
/// client's consent page.
///
/// The client and the redirect URI are checked first, and a failure there
/// sends the person to the web client's error page, never to the address the
/// request named. Any other failure is reported to the redirect URI.
pub(super) async fn authorize(
    State(state): State<AppState>,
    query: Result<Query<AuthorizeParams>, QueryRejection>,
) -> Response {
    let Some(oauth) = state.oauth() else {
        return ApiError::not_found("no such endpoint").into_response();
    };
    let web_error = |error: &str, description: &str| {
        found(oauth.web_redirect(&[
            ("error", Some(error)),
            ("error_description", Some(description)),
        ]))
    };
    let Ok(Query(p)) = query else {
        return web_error("invalid_request", "the request is malformed");
    };
    let Some(client_id) = p.client_id.as_deref().filter(|c| !c.is_empty()) else {
        return web_error("invalid_client", "client_id is required");
    };
    let client = match oauth.resolve_client(&state, client_id).await {
        Ok(client) => client,
        Err(reason) => return web_error("invalid_client", &reason),
    };
    let Some(redirect_uri) = p.redirect_uri.as_deref() else {
        return web_error("invalid_redirect_uri", "redirect_uri is required");
    };
    if !clients::redirect_matches(&client.redirect_uris, redirect_uri) {
        return web_error(
            "invalid_redirect_uri",
            "redirect_uri is not one the client registered",
        );
    }

    // From here on the redirect URI is trusted: errors go there.
    let state_param = p.state.as_deref();
    let fail = |error: &str, description: &str| {
        let location = oauth.error_redirect(redirect_uri, error, description, state_param);
        if location.is_none() {
            return web_error("invalid_redirect_uri", "redirect_uri cannot be used");
        }
        found(location)
    };
    if state_param.is_some_and(|s| s.len() > MAX_STATE) {
        return fail("invalid_request", "state is too long");
    }
    if p.response_type.as_deref() != Some("code") {
        return fail(
            "unsupported_response_type",
            "response_type must be \"code\"",
        );
    }
    let Some(challenge) = p.code_challenge.as_deref() else {
        return fail("invalid_request", "code_challenge is required (PKCE S256)");
    };
    if p.code_challenge_method.as_deref() != Some("S256") {
        return fail("invalid_request", "code_challenge_method must be \"S256\"");
    }
    if challenge.len() != 43 || !pkce_chars(challenge) {
        return fail(
            "invalid_request",
            "code_challenge must be the base64url SHA-256 of the verifier",
        );
    }
    // MCP clients must name the resource (RFC 8707); this server has one, so
    // a request that leaves it out means it, and the token is bound to it
    // either way. Naming any other resource is refused.
    if p.resource.as_deref().is_some_and(|r| r != oauth.resource) {
        return fail(
            "invalid_target",
            &format!("resource must be {}", oauth.resource),
        );
    }
    if p.scope
        .as_deref()
        .is_some_and(|s| s.split_ascii_whitespace().any(|s| s != SCOPE))
    {
        return fail("invalid_scope", &format!("the only scope is \"{SCOPE}\""));
    }

    let now = state.clock().now();
    let pending = Pending {
        client,
        redirect_uri: redirect_uri.to_owned(),
        code_challenge: challenge.to_owned(),
        state: p.state.clone(),
        expires_at: 0,
    };
    match oauth.put_request(pending, now) {
        Ok(Some(id)) => found(oauth.web_redirect(&[("request", Some(&id))])),
        Ok(None) => fail(
            "temporarily_unavailable",
            &format!("too many pending requests ({MAX_PENDING}), try again shortly"),
        ),
        Err(_) => fail("server_error", "internal error"),
    }
}

/// `GET /v1/oauth/requests/{id}`: what the consent page shows. The id is the
/// capability, so no authentication; 404 `oauth_request_not_found` once it is
/// unknown, expired or answered.
pub(super) async fn request(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Value>, ApiError> {
    let oauth = oauth(&state)?;
    let p = oauth
        .get_request(&id, state.clock().now())
        .ok_or_else(request_not_found)?;
    Ok(Json(json!({
        "id": id,
        "client": {
            "id": p.client.id,
            "name": p.client.name,
            "uri": p.client.uri,
            "logo_uri": p.client.logo_uri,
            "verified": p.client.verified,
        },
        "redirect_host": clients::redirect_host(&p.redirect_uri),
        "scope": SCOPE,
        "expires_at": p.expires_at,
    })))
}

/// `POST /v1/oauth/requests/{id}/approve`: the owner allows the app. Creates
/// (or replaces) the account's grant for the client and answers the address to
/// return to, with the authorization code. Owner only (an agent key may not
/// connect other apps). 409 `agent_keys_limit` when a new grant would exceed
/// `accounts.max_agent_keys`; the request then stays open so the owner can make
/// room and try again.
pub(super) async fn approve(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Value>, ApiError> {
    let oauth = oauth(&state)?;
    let now = state.clock().now();
    let pending = oauth.take_request(&id, now).ok_or_else(request_not_found)?;
    let account = auth.account.id.clone();
    let client = pending.client.clone();
    let granted = state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| {
                    let key = tx.create_oauth_grant(
                        &account,
                        &client.id,
                        &client.name,
                        &s.config().accounts,
                        now,
                    )?;
                    tx.touch_oauth_client(&client.id, now)?;
                    Ok(key)
                })
                .map_err(ApiError::from)
        })
        .await;
    let key = match granted {
        Ok(key) => key,
        Err(e) => {
            oauth.restore_request(id, pending);
            return Err(e);
        }
    };
    let code = oauth.put_code(&pending, key.clone(), now)?.ok_or_else(|| {
        ApiError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "capacity",
            "too many authorization codes are pending, try again shortly",
        )
        .retry_after(5)
    })?;
    let redirect_to = oauth
        .code_redirect(&pending.redirect_uri, &code, pending.state.as_deref())
        .ok_or_else(|| ApiError::internal("redirect uri cannot take a query"))?;
    Ok(Json(json!({"redirect_to": redirect_to})))
}

/// `POST /v1/oauth/requests/{id}/deny`: the person refuses. No authentication
/// (the id is the capability and refusing grants nothing); answers the address
/// to return to with `error=access_denied`.
pub(super) async fn deny(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Value>, ApiError> {
    let oauth = oauth(&state)?;
    let pending = oauth
        .take_request(&id, state.clock().now())
        .ok_or_else(request_not_found)?;
    let redirect_to = oauth
        .error_redirect(
            &pending.redirect_uri,
            "access_denied",
            "the owner denied the request",
            pending.state.as_deref(),
        )
        .ok_or_else(|| ApiError::internal("redirect uri cannot take a query"))?;
    Ok(Json(json!({"redirect_to": redirect_to})))
}
