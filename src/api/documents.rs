//! Responses that depend only on the configuration, built once at startup as
//! shared bytes: `GET /v1/assets`, `GET /v1/room`, `GET /llms.txt` and
//! `GET /skill.md`. A request then costs one reference-count increment
//! instead of cloning the configuration, serializing it and rendering the
//! templates again.

use axum::{
    body::Bytes,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};

use serde::Serialize;

use super::{accounts, discovery, room};
use crate::config::Config;

/// The pre-built bodies; cheap to clone.
#[derive(Debug, Clone)]
pub(super) struct Documents {
    /// `GET /v1/assets` when no prices are available.
    pub assets: Bytes,
    /// `GET /v1/room`.
    pub room: Bytes,
    /// `GET /llms.txt` and `GET /`.
    pub llms: Bytes,
    /// `GET /skill.md`.
    pub skill: Bytes,
}

impl Documents {
    /// Renders every document. `voice` is whether table voice chat runs.
    pub(super) fn build(cfg: &Config, voice: bool) -> Self {
        let public_url = cfg.server.public_url.as_deref();
        Self {
            assets: accounts::assets_document(cfg, &Default::default()),
            room: room::document(cfg, voice),
            llms: discovery::llms_txt(&cfg.room.name, public_url.unwrap_or("")).into(),
            skill: discovery::skill_md(public_url).into(),
        }
    }
}

/// A `200` JSON response around pre-serialized `body`.
pub(super) fn json(body: Bytes) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body,
    )
        .into_response()
}

/// The JSON bytes of a response body.
pub(super) fn serialize<T: Serialize>(value: &T) -> Bytes {
    // Plain data structures: serialization cannot fail.
    serde_json::to_vec(value).unwrap_or_default().into()
}
