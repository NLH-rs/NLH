//! Bearer authentication: user tokens (`nlh_...`, looked up by SHA-256) and
//! the optional admin token (`NLH_ADMIN_TOKEN`, constant-time comparison).

use axum::{
    extract::FromRequestParts,
    http::{StatusCode, header::AUTHORIZATION, request::Parts},
};
use uuid::Uuid;

use super::{error::ApiError, state::AppState};
use crate::store::{Account, token_well_formed};

/// Extracts the bearer token, if the header is present.
fn bearer(parts: &Parts) -> Result<Option<&str>, ApiError> {
    let Some(value) = parts.headers.get(AUTHORIZATION) else {
        return Ok(None);
    };
    let text = value
        .to_str()
        .map_err(|_| ApiError::unauthorized("malformed authorization header"))?;
    let (scheme, token) = text
        .split_once(' ')
        .ok_or_else(|| ApiError::unauthorized("expected \"Authorization: Bearer <token>\""))?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return Err(ApiError::unauthorized(
            "expected \"Authorization: Bearer <token>\"",
        ));
    }
    Ok(Some(token.trim()))
}

async fn authenticate(state: &AppState, token: &str) -> Result<Authed, ApiError> {
    if !token_well_formed(token) {
        return Err(ApiError::unauthorized("invalid token"));
    }
    let token = token.to_owned();
    let account = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.account_by_token(&token))
                .map_err(ApiError::from)
        })
        .await?
        .ok_or_else(|| ApiError::unauthorized("invalid token"))?;
    let id = account
        .id
        .parse::<Uuid>()
        .map_err(|_| ApiError::internal("account id is not a uuid"))?;
    Ok(Authed { account, id })
}

/// A request authenticated with a user token.
#[derive(Debug, Clone)]
pub struct Authed {
    /// The account.
    pub account: Account,
    /// The account id as a UUID.
    pub id: Uuid,
}

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts)?
            .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?
            .to_owned();
        authenticate(state, &token).await
    }
}

/// Optional authentication: no header means a spectator, but a header that is
/// present must be valid.
#[derive(Debug, Clone)]
pub struct MaybeAuthed(pub Option<Authed>);

impl MaybeAuthed {
    /// The viewing account, if any.
    pub fn viewer(&self) -> Option<Uuid> {
        self.0.as_ref().map(|a| a.id)
    }
}

impl FromRequestParts<AppState> for MaybeAuthed {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match bearer(parts)? {
            None => Ok(Self(None)),
            Some(token) => {
                let token = token.to_owned();
                Ok(Self(Some(authenticate(state, &token).await?)))
            }
        }
    }
}

/// A request carrying the admin token.
#[derive(Debug, Clone, Copy)]
pub struct AdminAuth;

impl FromRequestParts<AppState> for AdminAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let Some(secret) = state.admin_secret() else {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "admin_disabled",
                "the admin API is disabled (NLH_ADMIN_TOKEN is not set)",
            ));
        };
        let token = bearer(parts)?.ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
        if secret.matches(token) {
            Ok(Self)
        } else {
            Err(ApiError::unauthorized("invalid admin token"))
        }
    }
}
