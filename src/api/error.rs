//! The uniform error type and request extractors that report through it.
//!
//! Every failure is `{"error": "<snake_code>", "message": "..."}` with a status
//! in the 4xx range for client mistakes. 5xx is reserved for server faults and
//! never carries internal detail (it is logged instead).

use axum::{
    Json,
    extract::{
        FromRequest, FromRequestParts, Request,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    games::GameError,
    payroof::{PayroofError, WebhookError},
    poker::RuleError,
    store::StoreError,
};

/// An API failure.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry_after: Option<u64>,
}

#[derive(Serialize)]
struct Body<'a> {
    error: &'a str,
    message: &'a str,
}

impl ApiError {
    /// An error with an explicit status and machine-readable code.
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
        }
    }

    /// Adds a `retry-after` header (seconds).
    pub fn retry_after(mut self, seconds: u64) -> Self {
        self.retry_after = Some(seconds.max(1));
        self
    }

    /// 401 for a missing or invalid bearer token.
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }

    /// 403 for an agent key used on an owner-only endpoint.
    pub fn agent_key_forbidden() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "agent_key_forbidden",
            "agent keys may play but cannot do this; use the account token",
        )
    }

    /// 404 for an unknown resource.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    /// 422 for a well-formed but unacceptable request.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_request", message)
    }

    /// 500; the detail is logged, the client sees a generic message.
    pub fn internal(detail: impl std::fmt::Display) -> Self {
        tracing::error!(%detail, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal server error",
        )
    }

    /// The HTTP status.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The machine-readable code.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// The human-readable message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {}: {}",
            self.status.as_u16(),
            self.code,
            self.message
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Body {
            error: self.code,
            message: &self.message,
        };
        let mut response = (self.status, Json(body)).into_response();
        let headers = response.headers_mut();
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        if let Some(seconds) = self.retry_after {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

impl From<RuleError> for ApiError {
    fn from(e: RuleError) -> Self {
        use RuleError::*;
        let status = match e {
            UnknownTable => StatusCode::NOT_FOUND,
            // Values the rules reject.
            InvalidConfig(_) | InvalidHand(_) | CannotCheck | NothingToCall | RaiseNotAboveBet
            | BetExceedsStack | BettingClosed | RaiseBelowMinimum | BuyInOutOfRange
            | RebuyOutOfRange | ChipOverflow => StatusCode::UNPROCESSABLE_ENTITY,
            // The request conflicts with the state of the game.
            HandFinished | NotYourTurn | NoHand | HandInProgress | NotEnoughPlayers
            | AlreadySeated | NotSeated | SeatUnavailable | TableFull | PlayerLeaving
            | WrongPhase | AlreadyRegistered | NotRegistered | TournamentFull | TooFewEntrants
            | NotAtTable | TableLimit | SameAddress => StatusCode::CONFLICT,
        };
        Self::new(status, e.code(), e.to_string())
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        let client = |status, code| Self::new(status, code, e.to_string());
        match &e {
            StoreError::NotFound => client(StatusCode::NOT_FOUND, "not_found"),
            StoreError::InsufficientFunds => {
                client(StatusCode::UNPROCESSABLE_ENTITY, "insufficient_funds")
            }
            StoreError::WithdrawalLocked { .. } => {
                client(StatusCode::UNPROCESSABLE_ENTITY, "withdrawal_locked")
            }
            StoreError::AmountTooLarge => {
                client(StatusCode::UNPROCESSABLE_ENTITY, "amount_too_large")
            }
            StoreError::Invalid(_) => client(StatusCode::UNPROCESSABLE_ENTITY, "invalid_request"),
            StoreError::Conflict(_) => client(StatusCode::CONFLICT, "conflict"),
            StoreError::NameTaken => client(StatusCode::CONFLICT, "name_taken"),
            StoreError::NotesLimit(_) => client(StatusCode::CONFLICT, "notes_limit"),
            StoreError::AgentKeysLimit(_) => client(StatusCode::CONFLICT, "agent_keys_limit"),
            StoreError::UnknownPlayer => client(StatusCode::NOT_FOUND, "player_not_found"),
            StoreError::UnknownBenchmarkKey => {
                client(StatusCode::NOT_FOUND, "benchmark_key_not_found")
            }
            StoreError::LimitReached(_) => client(StatusCode::SERVICE_UNAVAILABLE, "capacity"),
            _ if e.is_busy() => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "the database is busy, retry shortly",
            )
            .retry_after(1),
            _ => Self::internal(&e),
        }
    }
}

impl From<GameError> for ApiError {
    fn from(e: GameError) -> Self {
        match e {
            GameError::Draining => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, "draining", e.to_string())
            }
            GameError::Rule(r) => r.into(),
            GameError::Store(s) => s.into(),
            GameError::NotFound("game") => {
                Self::new(StatusCode::NOT_FOUND, "game_not_found", "game not found")
            }
            GameError::NotFound(what) => Self::not_found(format!("{what} not found")),
            GameError::Forbidden(m) => Self::new(StatusCode::FORBIDDEN, "forbidden", m),
            GameError::Stale { .. } => {
                Self::new(StatusCode::CONFLICT, "stale_revision", e.to_string())
            }
            GameError::TurnExpired => {
                Self::new(StatusCode::CONFLICT, "turn_expired", e.to_string())
            }
            GameError::Capacity(_) => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, "capacity", e.to_string())
            }
            GameError::BuyInOutOfRange(m) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                RuleError::BuyInOutOfRange.code(),
                m,
            ),
            GameError::Invalid(m) => Self::invalid(m),
            GameError::Conflict(m) => Self::new(StatusCode::CONFLICT, "conflict", m),
            GameError::Internal(_) => Self::internal(&e),
        }
    }
}

impl From<WebhookError> for ApiError {
    fn from(e: WebhookError) -> Self {
        match e {
            WebhookError::Malformed(_) => {
                Self::new(StatusCode::BAD_REQUEST, "malformed_event", e.to_string())
            }
            _ => Self::new(StatusCode::UNAUTHORIZED, "bad_signature", e.to_string()),
        }
    }
}

impl From<PayroofError> for ApiError {
    fn from(e: PayroofError) -> Self {
        tracing::warn!(error = %e, "payroof request failed");
        match e {
            PayroofError::Transport(_) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "upstream_unavailable",
                "the deposit provider is unreachable",
            )
            .retry_after(1),
            PayroofError::Capacity { .. } => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "upstream_unavailable",
                "the deposit provider takes no new addresses right now",
            )
            .retry_after(60),
            _ => Self::new(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                "the deposit provider returned an unusable answer",
            ),
        }
    }
}

/// JSON request body with uniform rejections: 400 malformed, 413 too large,
/// 415 wrong content type, 422 wrong shape (missing, unknown or mistyped field).
pub struct ApiJson<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for ApiJson<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, ApiError> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(json_rejection(&rejection)),
        }
    }
}

fn json_rejection(r: &JsonRejection) -> ApiError {
    let status = r.status();
    let code = match status {
        StatusCode::PAYLOAD_TOO_LARGE => "payload_too_large",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "unsupported_media_type",
        StatusCode::UNPROCESSABLE_ENTITY => "invalid_body",
        _ => "malformed_json",
    };
    ApiError::new(status, code, r.body_text())
}

/// Path parameters with uniform rejections (400).
pub struct ApiPath<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequestParts<S> for ApiPath<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Path(v)| Self(v))
            .map_err(|r: PathRejection| {
                ApiError::new(StatusCode::BAD_REQUEST, "invalid_path", r.body_text())
            })
    }
}

/// Query string with uniform rejections (400).
pub struct ApiQuery<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        axum::extract::Query::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Query(v)| Self(v))
            .map_err(|r: QueryRejection| {
                ApiError::new(StatusCode::BAD_REQUEST, "invalid_query", r.body_text())
            })
    }
}

/// 404 for unknown routes.
pub async fn fallback() -> ApiError {
    ApiError::not_found("no such endpoint")
}

/// 405 for known routes with the wrong method.
pub async fn method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "method not allowed for this endpoint",
    )
}
