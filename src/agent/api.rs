//! The runner's HTTP and WebSocket transport.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use reqwest::{Method, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{
        client::IntoClientRequest, http::header::AUTHORIZATION, protocol::WebSocketConfig,
    },
};
use uuid::Uuid;

use crate::{http, poker::cash::CashView};

use super::Result;

pub(super) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("HTTP request failed: {0}")]
    Request(#[source] reqwest::Error),
    #[error("HTTP {status} ({code})", code = .body.code)]
    Status { status: StatusCode, body: Problem },
}

impl Error {
    pub(super) fn is(&self, code: &str) -> bool {
        matches!(self, Self::Status { body, .. } if body.code == code)
    }

    pub(super) fn status(&self, expected: StatusCode) -> bool {
        matches!(self, Self::Status { status, .. } if *status == expected)
    }

    pub(super) fn transient(&self) -> bool {
        match self {
            Self::Request(e) => !e.is_decode() && !e.is_builder(),
            Self::Status { status, .. } => {
                status.is_server_error() || *status == StatusCode::TOO_MANY_REQUESTS
            }
        }
    }

    pub(super) fn buy_in_range(&self) -> Option<(u64, u64)> {
        let Self::Status { body, .. } = self else {
            return None;
        };
        if !self.is("buy_in_out_of_range") {
            return None;
        }
        // The server reports a widened anti-ratholing range in this message.
        let (_, bounds) = body.message.split_once("between ")?;
        let (min, rest) = bounds.split_once(" and ")?;
        let max = rest.split_whitespace().next()?;
        let (min, max) = (min.parse().ok()?, max.parse().ok()?);
        (min <= max).then_some((min, max))
    }
}

#[derive(Deserialize)]
pub(super) struct Problem {
    #[serde(rename = "error")]
    code: String,
    #[serde(default)]
    message: String,
}

impl std::fmt::Debug for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Problem")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

pub(super) async fn json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, Error> {
    let response = request
        .send()
        .await
        .map_err(|e| Error::Request(e.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        let body = response
            .json::<Problem>()
            .await
            .ok()
            .filter(|b| {
                !b.code.is_empty()
                    && b.code.len() <= 48
                    && b.code.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
            })
            .unwrap_or_else(|| Problem {
                code: "request_failed".into(),
                message: String::new(),
            });
        return Err(Error::Status { status, body });
    }
    response
        .json()
        .await
        .map_err(|e| Error::Request(e.without_url()))
}

/// A server/provider base URL may have a path prefix but no embedded secrets.
pub(super) fn base_url(input: &str) -> Result<Url> {
    let Ok(mut url) = Url::parse(input) else {
        return Err("expected an absolute HTTP(S) base URL".into());
    };
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("expected an HTTP(S) base URL without credentials, query, or fragment".into());
    }
    // Bearer tokens and provider keys must not cross the internet in clear.
    if url.scheme() == "http" && !local_host(&url) {
        return Err(
            "use https:// for a remote host (http:// is for localhost and private networks)".into(),
        );
    }
    // Force directory semantics so a prefix such as /poker is preserved.
    url.path_segments_mut()
        .expect("HTTP(S) is hierarchical")
        .pop_if_empty()
        .push("");
    Ok(url)
}

/// Loopback, private (RFC 1918, ULA, link-local) or `localhost`/`*.local`.
fn local_host(url: &Url) -> bool {
    use std::net::IpAddr;
    let Some(host) = url.host_str() else {
        return false;
    };
    match host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_private())
        }
        Err(_) => {
            let d = host.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local")
        }
    }
}

pub(super) struct Api {
    pub(super) client: reqwest::Client,
    pub(super) base: Url,
    pub(super) token: Option<String>,
}

impl Api {
    pub(super) fn new(base: Url) -> Result<Self> {
        Ok(Self {
            client: http::build_client(TIMEOUT)?,
            base,
            token: None,
        })
    }

    pub(super) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let request = self
            .client
            .request(method, self.base.join(path).expect("known API path"));
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    pub(super) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        json(self.request(Method::GET, path)).await
    }

    pub(super) async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, Error> {
        json(self.request(Method::POST, path).json(body)).await
    }

    pub(super) async fn table(&self, id: Uuid) -> Result<Table, Error> {
        self.get(&format!("v1/tables/{id}")).await
    }

    pub(super) async fn connect(&self, tls: &Arc<rustls::ClientConfig>) -> Result<Socket> {
        let mut url = self.base.join("v1/ws")?;
        url.set_scheme(if self.base.scheme() == "https" {
            "wss"
        } else {
            "ws"
        })
        .map_err(|_| "invalid WebSocket URL")?;
        let mut request = url.as_str().into_client_request()?;
        if let Some(token) = &self.token {
            let mut value = format!("Bearer {token}").parse::<reqwest::header::HeaderValue>()?;
            value.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        let bounds = WebSocketConfig::default()
            .max_message_size(Some(256 * 1024))
            .max_frame_size(Some(256 * 1024));
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(2),
            connect_async_tls_with_config(
                request,
                Some(bounds),
                false,
                Some(Connector::Rustls(tls.clone())),
            ),
        )
        .await??;
        Ok(socket)
    }
}

#[derive(Deserialize)]
pub(super) struct Table {
    pub(super) id: Uuid,
    pub(super) asset: String,
    pub(super) game: String,
    pub(super) revision: u64,
    pub(super) turn_deadline: Option<u64>,
    pub(super) last_hand: Option<Uuid>,
    pub(super) names: BTreeMap<Uuid, String>,
    pub(super) table: CashView,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Frame {
    Snapshot {
        topic: String,
        data: Box<Table>,
    },
    Update {
        topic: String,
        data: Box<Table>,
    },
    #[serde(other)]
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_preserve_prefix_and_reject_credentials() {
        assert_eq!(
            base_url("http://localhost:8080/nlh")
                .unwrap()
                .join("v1/ws")
                .unwrap()
                .as_str(),
            "http://localhost:8080/nlh/v1/ws"
        );
        assert!(base_url("https://a:b@example.com/").is_err());
        assert!(base_url("https://example.com/?token=secret").is_err());
        assert!(base_url("http://example.com/").is_err(), "remote http");
        assert!(base_url("http://192.168.1.5:11434/v1").is_ok(), "LAN http");
        assert!(base_url("http://127.0.0.1:8080").is_ok());
    }
}
