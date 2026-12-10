//! The two discovery documents.

use axum::{Json, extract::State};
use serde_json::{Value, json};

use super::{SCOPE, json_ok};
use crate::api::{error::ApiError, state::AppState};

fn oauth(state: &AppState) -> Result<&super::Oauth, ApiError> {
    state
        .oauth()
        .ok_or_else(|| ApiError::not_found("no such endpoint"))
}

/// `GET /.well-known/oauth-protected-resource[/mcp]` (RFC 9728): the MCP
/// endpoint and the server that authorizes access to it.
pub(super) async fn resource(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let oauth = oauth(&state)?;
    Ok(json_ok(json!({
        "resource": oauth.resource,
        "authorization_servers": [oauth.issuer],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
        "resource_name": oauth.room_name,
        "resource_documentation": format!("{}/skill.md", oauth.issuer),
    })))
}

/// `GET /.well-known/oauth-authorization-server` (RFC 8414).
pub(super) async fn authorization_server(
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiError> {
    let oauth = oauth(&state)?;
    let issuer = &oauth.issuer;
    let mut doc = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "revocation_endpoint": format!("{issuer}/revoke"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": [SCOPE],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    });
    if oauth.cfg.registration
        && let Some(object) = doc.as_object_mut()
    {
        object.insert(
            "registration_endpoint".into(),
            json!(format!("{issuer}/register")),
        );
    }
    Ok(json_ok(doc))
}
