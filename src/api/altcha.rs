//! The Altcha proof-of-work endpoint and the guard of the protected ones.
//!
//! `GET /v1/altcha` serves a challenge (the route exists only with
//! `[altcha] enabled`); `POST /v1/accounts`, `POST /v1/tables` and
//! `POST /v1/tournaments` take the solution in the `Altcha` header. See
//! [`crate::altcha`] for the protocol and its replay protection.

use axum::{
    Json,
    extract::{FromRequestParts, State},
    http::{StatusCode, request::Parts},
};

use super::{error::ApiError, guard::ClientIp, state::AppState};
use crate::altcha::{Challenge, HEADER, VerifyError};

/// `GET /v1/altcha`: a fresh challenge to solve. Public. The work it asks
/// grows with the number of challenges the client address fetched recently.
pub async fn challenge(
    State(state): State<AppState>,
    ClientIp(client): ClientIp,
) -> Result<Json<Challenge>, ApiError> {
    let altcha = state
        .altcha()
        .ok_or_else(|| ApiError::internal("the altcha route is mounted without altcha"))?;
    altcha
        .challenge_for(state.clock().now() / 1000, client)
        .map(Json)
        .map_err(ApiError::internal)
}

/// The `Altcha` header of a request, not yet checked.
///
/// Extracting it never fails; call [`Proof::require`] once the request's
/// cheaper checks (rate limit, authentication, body shape) have passed, so a
/// request that was going to be refused anyway does not spend the proof.
#[derive(Debug, Clone)]
pub struct Proof(Option<String>);

impl<S: Send + Sync> FromRequestParts<S> for Proof {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(parts.headers.get(HEADER).map(|value| {
            // Not valid UTF-8 can only be an invalid proof.
            String::from_utf8_lossy(value.as_bytes()).into_owned()
        })))
    }
}

impl Proof {
    /// Accepts the request when altcha is off or the header holds a valid,
    /// unused solution (which this call spends). 403 `altcha_required`
    /// without the header, 403 `altcha_invalid` for a bad, expired or used
    /// one, 503 `busy` while the replay set is full.
    pub fn require(self, state: &AppState) -> Result<(), ApiError> {
        let Some(altcha) = state.altcha() else {
            return Ok(());
        };
        let header = self.0.ok_or_else(|| {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "altcha_required",
                "solve a challenge from GET /v1/altcha and send it in the Altcha header",
            )
        })?;
        altcha
            .verify(&header, state.clock().now() / 1000)
            .map_err(|e| match e {
                VerifyError::Invalid => {
                    ApiError::new(StatusCode::FORBIDDEN, "altcha_invalid", e.to_string())
                }
                VerifyError::Busy => {
                    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "busy", e.to_string())
                        .retry_after(1)
                }
            })
    }
}
