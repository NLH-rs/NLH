//! Payroof integration: deposit address allocation and webhook handling.
//!
//! * [`PayroofClient::allocate`] gets the address of a reference on every configured
//!   chain via `PUT {origin}/v1/projects/{project}/references/{reference}`. Repeating
//!   the call extends the time Payroof watches an address that was never paid.
//! * [`WebhookVerifier`] checks `payroof-signature: v1=<hex>` =
//!   HMAC-SHA256(key, `timestamp + "." + raw_body`) in constant time, within a
//!   timestamp tolerance, and [`WebhookEvent`] maps deliveries to configured assets.

use std::time::Duration;

use alloy_primitives::Address;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use reqwest::header::AUTHORIZATION;
use serde::{Deserialize, Deserializer};
use sha2::Sha256;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    chain::address::{AddressError, parse_address},
    config::{AssetConfig, AssetKind, ChainConfig, PayroofConfig, Secret},
    http::build_client,
};

type HmacSha256 = Hmac<Sha256>;

/// Maximum accepted size of an allocation response.
const MAX_ALLOCATION_BYTES: usize = 64 * 1024;
/// Maximum length of a reference (single URL path segment).
const MAX_REFERENCE_LEN: usize = 128;

/// Errors of the Payroof API client.
#[derive(Debug, thiserror::Error)]
pub enum PayroofError {
    /// Client could not be constructed.
    #[error("{0}")]
    Client(#[from] crate::http::ClientError),
    /// Reference is not a safe single path segment.
    #[error("invalid payroof reference")]
    BadReference,
    /// Token cannot be used as an HTTP header value.
    #[error("payroof token is not a valid header value")]
    BadToken,
    /// Network failure or timeout.
    #[error("payroof request failed: {0}")]
    Transport(String),
    /// Payroof takes no new addresses for now: a rate limit, a quota or its disk space.
    #[error("payroof has no capacity: http status {status} {code}")]
    Capacity {
        /// HTTP status.
        status: u16,
        /// Payroof's error code.
        code: String,
    },
    /// Unexpected HTTP status.
    #[error("payroof returned http status {status} {code}")]
    Status {
        /// HTTP status.
        status: u16,
        /// Payroof's error code, empty when the body had none.
        code: String,
    },
    /// Response was malformed or did not match the request.
    #[error("payroof response invalid: {0}")]
    Response(String),
}

/// Whether `s` is usable as a Payroof reference (one URL path segment).
pub fn valid_reference(s: &str) -> bool {
    (1..=MAX_REFERENCE_LEN).contains(&s.len())
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}

/// Payroof API client.
#[derive(Debug, Clone)]
pub struct PayroofClient {
    http: reqwest::Client,
    origin: String,
    project: String,
    /// EIP-155 and CAIP-2 ids of the configured chains.
    chains: Vec<(u64, String)>,
    auth: reqwest::header::HeaderValue,
}

/// The addresses of a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allocation {
    /// Payroof's address index. A reference gets a new one, with new addresses, once
    /// its unpaid addresses are no longer watched.
    pub index: u32,
    /// Until when Payroof watches the addresses (Unix ms); `None` for good.
    pub watch_until: Option<u64>,
    /// `(EIP-155 chain id, address)` for the configured chains Payroof offers now.
    pub addresses: Vec<(u64, Address)>,
}

#[derive(Deserialize)]
struct Reply {
    project: String,
    reference: String,
    index: u32,
    watch_until: Option<String>,
    destinations: Vec<Destination>,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

#[derive(Deserialize)]
struct Destination {
    chain: String,
    address: String,
}

impl PayroofClient {
    /// Creates a client; the token is sent as `Authorization: Bearer`.
    pub fn new(
        cfg: &PayroofConfig,
        chains: &[ChainConfig],
        token: &Secret,
    ) -> Result<Self, PayroofError> {
        let mut auth =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| PayroofError::BadToken)?;
        auth.set_sensitive(true);
        Ok(Self {
            http: build_client(Duration::from_secs(cfg.timeout_secs))?,
            origin: cfg.origin.trim_end_matches('/').to_string(),
            project: cfg.project.clone(),
            chains: chains.iter().map(|c| (c.id, c.caip2())).collect(),
            auth,
        })
    }

    /// Allocates the addresses of `reference`, or fetches the ones it has and extends
    /// the time they are watched. Addresses may differ between chains.
    pub async fn allocate(&self, reference: &str) -> Result<Allocation, PayroofError> {
        if !valid_reference(reference) {
            return Err(PayroofError::BadReference);
        }
        let url = format!(
            "{}/v1/projects/{}/references/{}",
            self.origin, self.project, reference
        );
        let mut resp = self
            .http
            .put(url)
            .header(AUTHORIZATION, self.auth.clone())
            .send()
            .await
            .map_err(|e| PayroofError::Transport(e.without_url().to_string()))?;
        let status = resp.status();
        let mut body = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| PayroofError::Transport(e.without_url().to_string()))?
        {
            if chunk.len() > MAX_ALLOCATION_BYTES - body.len() {
                return Err(PayroofError::Response("response too large".into()));
            }
            body.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            return Err(refusal(status.as_u16(), &body));
        }
        let reply: Reply =
            serde_json::from_slice(&body).map_err(|e| PayroofError::Response(e.to_string()))?;
        self.check(reply, reference)
    }

    fn check(&self, reply: Reply, reference: &str) -> Result<Allocation, PayroofError> {
        if reply.project != self.project || reply.reference != reference {
            return Err(PayroofError::Response(
                "project or reference mismatch".into(),
            ));
        }
        let watch_until = reply.watch_until.as_deref().map(unix_ms).transpose()?;
        let mut addresses = Vec::with_capacity(self.chains.len());
        for (id, caip2) in &self.chains {
            let mut it = reply.destinations.iter().filter(|d| &d.chain == caip2);
            // Payroof leaves out a chain it cannot offer yet; the others still work.
            let Some(dest) = it.next() else {
                tracing::warn!(chain = %caip2, "payroof offers no address on this chain");
                continue;
            };
            if it.next().is_some() {
                return Err(PayroofError::Response(format!(
                    "several destinations for {caip2}"
                )));
            }
            let address = parse_address(&dest.address)
                .map_err(|e: AddressError| PayroofError::Response(e.to_string()))?;
            addresses.push((*id, address));
        }
        if addresses.is_empty() {
            return Err(PayroofError::Response(
                "no destination on a configured chain".into(),
            ));
        }
        Ok(Allocation {
            index: reply.index,
            watch_until,
            addresses,
        })
    }
}

/// Classifies a refused allocation by Payroof's status and error code.
fn refusal(status: u16, body: &[u8]) -> PayroofError {
    // Only a plain code is kept: the text ends up in the log.
    let code = serde_json::from_slice::<Refusal>(body)
        .map(|r| r.error)
        .ok()
        .filter(|c| c.len() <= 64 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        .unwrap_or_default();
    match status {
        429 | 503 | 507 => PayroofError::Capacity { status, code },
        409 if code == "address_quota_exceeded" => PayroofError::Capacity { status, code },
        _ => PayroofError::Status { status, code },
    }
}

/// Unix milliseconds of an RFC 3339 time.
fn unix_ms(s: &str) -> Result<u64, PayroofError> {
    OffsetDateTime::parse(s, &Rfc3339)
        .ok()
        .and_then(|t| u64::try_from(t.unix_timestamp_nanos() / 1_000_000).ok())
        .ok_or_else(|| PayroofError::Response("invalid watch_until".into()))
}

/// Webhook failures; map `Missing*`, `BadTimestamp`, `Stale`, `BadSignature`
/// and `IdMismatch` to 401 and `Malformed` to 400.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebhookError {
    /// A required header is absent.
    #[error("missing header {0}")]
    MissingHeader(&'static str),
    /// Timestamp is not a canonical unsigned integer.
    #[error("invalid timestamp")]
    BadTimestamp,
    /// Timestamp outside the tolerance window.
    #[error("timestamp outside tolerance")]
    Stale,
    /// No `v1=` signature matched.
    #[error("signature mismatch")]
    BadSignature,
    /// `payroof-id` header differs from the event id.
    #[error("event id does not match header")]
    IdMismatch,
    /// Body is not a valid event.
    #[error("malformed event: {0}")]
    Malformed(String),
}

/// The 32-byte HMAC key derived from a `whsec_...` secret.
#[derive(Clone)]
pub struct WebhookKey(HmacSha256);

impl std::fmt::Debug for WebhookKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookKey(<redacted>)")
    }
}

/// Webhook secret format problem (never echoes the secret).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("must be whsec_ followed by base64url of exactly 32 bytes")]
pub struct WebhookKeyError;

impl WebhookKey {
    /// Parses `whsec_` + base64url(32 bytes).
    pub fn parse(secret: &Secret) -> Result<Self, WebhookKeyError> {
        let b64 = secret
            .expose()
            .strip_prefix("whsec_")
            .ok_or(WebhookKeyError)?;
        let bytes = URL_SAFE_NO_PAD
            .decode(b64.trim_end_matches('='))
            .map_err(|_| WebhookKeyError)?;
        if bytes.len() != 32 {
            return Err(WebhookKeyError);
        }
        <HmacSha256 as KeyInit>::new_from_slice(&bytes)
            .map(Self)
            .map_err(|_| WebhookKeyError)
    }

    /// Hex signature of `timestamp + "." + body` (used by tests and tooling).
    pub fn sign(&self, timestamp: &str, body: &[u8]) -> String {
        hex::encode(self.mac(timestamp, body).finalize().into_bytes())
    }

    fn mac(&self, timestamp: &str, body: &[u8]) -> HmacSha256 {
        let mut mac = self.0.clone();
        mac.update(timestamp.as_bytes());
        mac.update(b".");
        mac.update(body);
        mac
    }
}

/// Raw header values of a webhook delivery.
#[derive(Debug, Clone, Copy, Default)]
pub struct WebhookHeaders<'a> {
    /// `payroof-id`.
    pub id: Option<&'a str>,
    /// `payroof-timestamp` (Unix seconds).
    pub timestamp: Option<&'a str>,
    /// `payroof-signature` (`v1=<hex>`; several space/comma separated allowed).
    pub signature: Option<&'a str>,
}

/// Verifies deliveries.
#[derive(Debug, Clone)]
pub struct WebhookVerifier {
    key: WebhookKey,
    tolerance_secs: u64,
}

impl WebhookVerifier {
    /// Creates a verifier.
    pub fn new(key: WebhookKey, tolerance_secs: u64) -> Self {
        Self {
            key,
            tolerance_secs,
        }
    }

    /// Verifies timestamp window and signature; `now_secs` is Unix seconds.
    pub fn verify(
        &self,
        h: &WebhookHeaders<'_>,
        body: &[u8],
        now_secs: u64,
    ) -> Result<(), WebhookError> {
        let ts = h
            .timestamp
            .ok_or(WebhookError::MissingHeader("payroof-timestamp"))?;
        let sig = h
            .signature
            .ok_or(WebhookError::MissingHeader("payroof-signature"))?;
        let ts_val = canonical_u64(ts).ok_or(WebhookError::BadTimestamp)?;
        if now_secs.abs_diff(ts_val) > self.tolerance_secs {
            return Err(WebhookError::Stale);
        }
        let mut matched = false;
        for part in sig.split([' ', ',']).filter(|p| !p.is_empty()) {
            let Some(hex_sig) = part.strip_prefix("v1=") else {
                continue;
            };
            let mut tag = [0u8; 32];
            if hex::decode_to_slice(hex_sig, &mut tag).is_err() {
                continue;
            }
            // `verify_slice` compares in constant time.
            matched |= self.key.mac(ts, body).verify_slice(&tag).is_ok();
        }
        if matched {
            Ok(())
        } else {
            Err(WebhookError::BadSignature)
        }
    }

    /// Verifies, parses the body and checks `payroof-id` equals the event id.
    pub fn verify_and_parse(
        &self,
        h: &WebhookHeaders<'_>,
        body: &[u8],
        now_secs: u64,
    ) -> Result<WebhookEvent, WebhookError> {
        self.verify(h, body, now_secs)?;
        let event = WebhookEvent::parse(body)?;
        if h.id != Some(event.id.as_str()) {
            return Err(WebhookError::IdMismatch);
        }
        Ok(event)
    }
}

fn canonical_u64(s: &str) -> Option<u64> {
    let ok =
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    ok.then(|| s.parse().ok()).flatten()
}

fn string_or_number<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        S(String),
        N(u64),
    }
    Ok(match V::deserialize(d)? {
        V::S(s) => s,
        V::N(n) => n.to_string(),
    })
}

/// Block info of an event.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EventBlock {
    /// Block height (decimal string or number).
    #[serde(deserialize_with = "string_or_number")]
    pub height: String,
    /// Block hash.
    pub hash: String,
}

/// A Payroof webhook event body. Unknown fields are ignored for forward compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WebhookEvent {
    /// Event id (equals the `payroof-id` header).
    pub id: String,
    /// `seen`, `confirmed`, ...
    pub event: String,
    /// Transfer id; the idempotency key of a credit.
    pub transfer: String,
    /// Project name.
    pub project: String,
    /// Reference (`acct-<uuid>`).
    pub reference: String,
    /// CAIP-2 chain, `eip155:<id>`.
    pub chain: String,
    /// CAIP-19 asset, e.g. `eip155:31337/slip44:60`.
    pub asset: String,
    /// Receiving address.
    pub address: String,
    /// Transaction hash.
    pub transaction: String,
    /// Amount in base units, decimal string.
    pub amount: String,
    /// Block.
    pub block: EventBlock,
}

/// Event kinds that matter to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// Transfer confirmed; credit it.
    Confirmed,
    /// Seen in the mempool/unconfirmed; ignore.
    Seen,
    /// Anything else; ignore.
    Other,
}

/// A confirmed event resolved against the configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDeposit {
    /// Transfer id (dedupe key).
    pub transfer: String,
    /// Reference (`acct-<uuid>`).
    pub reference: String,
    /// Configured asset id.
    pub asset_id: String,
    /// Amount in base units.
    pub amount: u128,
    /// Receiving address.
    pub address: Address,
    /// Transaction hash (lowercase `0x`).
    pub transaction: String,
    /// Block height.
    pub block_height: u64,
    /// Block hash (lowercase `0x`).
    pub block_hash: String,
}

/// Why an event cannot be credited (log and acknowledge, never retry forever).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// Event is for another project.
    #[error("event for unknown project")]
    UnknownProject,
    /// Event is for another chain.
    #[error("event for unknown chain {0}")]
    UnknownChain(String),
    /// Asset is not configured.
    #[error("event for unconfigured asset {0}")]
    UnknownAsset(String),
    /// A field is malformed.
    #[error("invalid event field {0}")]
    Invalid(&'static str),
}

fn hex_len(s: &str, bytes: usize) -> bool {
    s.strip_prefix("0x")
        .is_some_and(|d| d.len() == bytes * 2 && d.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl WebhookEvent {
    /// Parses a body.
    pub fn parse(body: &[u8]) -> Result<Self, WebhookError> {
        serde_json::from_slice(body).map_err(|e| WebhookError::Malformed(e.to_string()))
    }

    /// Event kind.
    pub fn kind(&self) -> EventKind {
        match self.event.as_str() {
            "confirmed" => EventKind::Confirmed,
            "seen" => EventKind::Seen,
            _ => EventKind::Other,
        }
    }

    /// Maps to a configured asset and validates fields.
    pub fn resolve(
        &self,
        payroof: &PayroofConfig,
        chains: &[ChainConfig],
        assets: &[AssetConfig],
    ) -> Result<ResolvedDeposit, ResolveError> {
        if self.project != payroof.project {
            return Err(ResolveError::UnknownProject);
        }
        let chain = chains
            .iter()
            .find(|c| c.caip2() == self.chain)
            .ok_or_else(|| ResolveError::UnknownChain(self.chain.clone()))?;
        let wanted = self.asset.to_ascii_lowercase();
        let asset = assets
            .iter()
            .filter(|a| a.kind != AssetKind::Play && a.chain == Some(chain.id))
            .find(|a| a.caip19().as_deref() == Some(wanted.as_str()))
            .ok_or_else(|| ResolveError::UnknownAsset(self.asset.clone()))?;
        if !valid_reference(&self.reference) {
            return Err(ResolveError::Invalid("reference"));
        }
        if self.transfer.is_empty() || self.transfer.len() > 128 {
            return Err(ResolveError::Invalid("transfer"));
        }
        let address = parse_address(&self.address).map_err(|_| ResolveError::Invalid("address"))?;
        if !hex_len(&self.transaction, 32) {
            return Err(ResolveError::Invalid("transaction"));
        }
        if !hex_len(&self.block.hash, 32) {
            return Err(ResolveError::Invalid("block.hash"));
        }
        let amount = (!self.amount.is_empty() && self.amount.bytes().all(|b| b.is_ascii_digit()))
            .then(|| self.amount.parse::<u128>().ok())
            .flatten()
            .ok_or(ResolveError::Invalid("amount"))?;
        let block_height =
            canonical_u64(&self.block.height).ok_or(ResolveError::Invalid("block.height"))?;
        Ok(ResolvedDeposit {
            transfer: self.transfer.clone(),
            reference: self.reference.clone(),
            asset_id: asset.id.clone(),
            amount,
            address,
            transaction: self.transaction.to_ascii_lowercase(),
            block_height,
            block_hash: self.block.hash.to_ascii_lowercase(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, testutil::serve};

    const NOW: u64 = 1_700_000_000;
    const ADDR: &str = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";

    fn key() -> WebhookKey {
        WebhookKey::parse(&Secret::new(format!(
            "whsec_{}",
            URL_SAFE_NO_PAD.encode([7u8; 32])
        )))
        .expect("key")
    }

    fn cfg() -> Config {
        Config::from_toml_str(include_str!("testdata/anvil.toml")).expect("example")
    }

    fn event_json(event: &str, asset: &str) -> String {
        serde_json::json!({
            "id": "evt_1", "event": event, "transfer": "trf_1", "project": "my-poker",
            "reference": "acct-1", "chain": "eip155:31337", "asset": asset, "address": ADDR,
            "transaction": format!("0x{}", "ab".repeat(32)), "amount": "2500000000000",
            "block": {"height": "12", "hash": format!("0x{}", "cd".repeat(32))}
        })
        .to_string()
    }

    #[test]
    fn webhook_key_format() {
        assert!(WebhookKey::parse(&Secret::new("whsec_abc")).is_err());
        assert!(WebhookKey::parse(&Secret::new("abc")).is_err());
        assert!(
            WebhookKey::parse(&Secret::new(format!(
                "whsec_{}",
                URL_SAFE_NO_PAD.encode([1u8; 31])
            )))
            .is_err()
        );
        assert!(!format!("{:?}", key()).contains('7'));
    }

    #[test]
    fn signature_known_answer() {
        // Checks that `sign` and `verify` agree on the `timestamp.body` format
        // (HMAC-SHA256, 32 bytes of 0x07 as the key). It is not an independent
        // known-answer vector: the expected digest is computed by the same code.
        let k = key();
        let sig = k.sign("1700000000", b"{}");
        assert_eq!(sig.len(), 64);
        let v = WebhookVerifier::new(k, 300);
        let h = WebhookHeaders {
            id: None,
            timestamp: Some("1700000000"),
            signature: Some(&format!("v1={sig}")),
        };
        assert_eq!(v.verify(&h, b"{}", NOW), Ok(()));
        assert_eq!(v.verify(&h, b"{ }", NOW), Err(WebhookError::BadSignature));
    }

    #[test]
    fn verification_rules() {
        let v = WebhookVerifier::new(key(), 300);
        let body = event_json("confirmed", "eip155:31337/slip44:60");
        let ts = NOW.to_string();
        let sig = format!("v1={}", key().sign(&ts, body.as_bytes()));
        let h = WebhookHeaders {
            id: Some("evt_1"),
            timestamp: Some(&ts),
            signature: Some(&sig),
        };
        assert!(v.verify_and_parse(&h, body.as_bytes(), NOW).is_ok());
        assert!(v.verify(&h, body.as_bytes(), NOW + 300).is_ok());
        assert!(v.verify(&h, body.as_bytes(), NOW - 300).is_ok());
        assert_eq!(
            v.verify(&h, body.as_bytes(), NOW + 301),
            Err(WebhookError::Stale)
        );
        assert_eq!(
            v.verify(&h, body.as_bytes(), NOW - 301),
            Err(WebhookError::Stale)
        );
        let wrong_id = WebhookHeaders {
            id: Some("evt_2"),
            ..h
        };
        assert_eq!(
            v.verify_and_parse(&wrong_id, body.as_bytes(), NOW),
            Err(WebhookError::IdMismatch)
        );
        let no_id = WebhookHeaders { id: None, ..h };
        assert_eq!(
            v.verify_and_parse(&no_id, body.as_bytes(), NOW),
            Err(WebhookError::IdMismatch)
        );
        let multi = format!("v1=00 {sig}");
        assert!(
            v.verify(
                &WebhookHeaders {
                    signature: Some(&multi),
                    ..h
                },
                body.as_bytes(),
                NOW
            )
            .is_ok()
        );
        for bad in [
            "",
            "v1=",
            "v2=ab",
            "v1=zz",
            &sig[..sig.len() - 2],
            &sig.to_uppercase().replace("V1=", "v1=")[..],
        ] {
            let hh = WebhookHeaders {
                signature: Some(bad),
                ..h
            };
            // uppercase hex of a valid signature decodes identically and is accepted
            let expect_ok = bad == sig.to_uppercase().replace("V1=", "v1=");
            assert_eq!(
                v.verify(&hh, body.as_bytes(), NOW).is_ok(),
                expect_ok,
                "{bad}"
            );
        }
        let other = WebhookVerifier::new(
            WebhookKey::parse(&Secret::new(format!(
                "whsec_{}",
                URL_SAFE_NO_PAD.encode([8u8; 32])
            )))
            .expect("k"),
            300,
        );
        assert_eq!(
            other.verify(&h, body.as_bytes(), NOW),
            Err(WebhookError::BadSignature)
        );
        assert_eq!(
            v.verify(
                &WebhookHeaders {
                    timestamp: Some("0170"),
                    ..h
                },
                b"",
                NOW
            ),
            Err(WebhookError::BadTimestamp)
        );
        assert_eq!(
            v.verify(
                &WebhookHeaders {
                    timestamp: None,
                    ..h
                },
                b"",
                NOW
            ),
            Err(WebhookError::MissingHeader("payroof-timestamp"))
        );
        assert_eq!(
            v.verify(
                &WebhookHeaders {
                    signature: None,
                    ..h
                },
                b"",
                NOW
            ),
            Err(WebhookError::MissingHeader("payroof-signature"))
        );
    }

    #[test]
    fn resolves_native_and_erc20_assets() {
        let c = cfg();
        let (chain, pr) = (c.chains.as_slice(), c.payroof.as_ref().expect("payroof"));
        let e = WebhookEvent::parse(event_json("confirmed", "eip155:31337/slip44:60").as_bytes())
            .expect("event");
        assert_eq!(e.kind(), EventKind::Confirmed);
        let r = e.resolve(pr, chain, &c.assets).expect("resolve");
        assert_eq!(
            (r.asset_id.as_str(), r.amount, r.block_height),
            ("eth", 2_500_000_000_000, 12)
        );
        let usdt = c.asset("usdt").and_then(|a| a.caip19()).expect("caip");
        let e = WebhookEvent::parse(
            event_json("confirmed", &usdt.to_uppercase().replace("0X", "0x")).as_bytes(),
        )
        .expect("event");
        assert_eq!(
            e.resolve(pr, chain, &c.assets).expect("usdt").asset_id,
            "usdt"
        );
        let e = WebhookEvent::parse(
            event_json(
                "seen",
                "eip155:31337/erc20:0x0000000000000000000000000000000000000001",
            )
            .as_bytes(),
        )
        .expect("event");
        assert_eq!(e.kind(), EventKind::Seen);
        assert!(matches!(
            e.resolve(pr, chain, &c.assets),
            Err(ResolveError::UnknownAsset(_))
        ));
    }

    #[test]
    fn native_assets_resolve_by_their_slip44_coin_type() {
        let mut c = cfg();
        c.chains[0].id = 137;
        let pol = AssetConfig {
            id: "pol".into(),
            kind: AssetKind::Native,
            symbol: "POL".into(),
            decimals: Some(18),
            unit: Some(crate::config::UnitValue::Int(1)),
            chain: Some(137),
            slip44: Some(966),
            ..c.asset("eth").expect("eth").clone()
        };
        c.assets = vec![pol];
        let (chain, pr) = (c.chains.as_slice(), c.payroof.as_ref().expect("payroof"));
        let event = |asset: &str| {
            let json = event_json("confirmed", asset).replace("eip155:31337\"", "eip155:137\"");
            WebhookEvent::parse(json.as_bytes()).expect("event")
        };
        assert_eq!(
            event("eip155:137/slip44:966")
                .resolve(pr, chain, &c.assets)
                .expect("pol")
                .asset_id,
            "pol"
        );
        // ETH's coin type is not POL's.
        assert!(matches!(
            event("eip155:137/slip44:60").resolve(pr, chain, &c.assets),
            Err(ResolveError::UnknownAsset(_))
        ));
    }

    #[test]
    fn resolve_rejects_foreign_and_malformed() {
        let c = cfg();
        let (chain, pr) = (c.chains.as_slice(), c.payroof.as_ref().expect("payroof"));
        let base =
            WebhookEvent::parse(event_json("confirmed", "eip155:31337/slip44:60").as_bytes())
                .expect("event");
        let mut e = base.clone();
        e.project = "other".into();
        assert_eq!(
            e.resolve(pr, chain, &c.assets),
            Err(ResolveError::UnknownProject)
        );
        let mut e = base.clone();
        e.chain = "eip155:1".into();
        assert!(matches!(
            e.resolve(pr, chain, &c.assets),
            Err(ResolveError::UnknownChain(_))
        ));
        for (field, mutate) in [
            (
                "amount",
                (|e: &mut WebhookEvent| e.amount = "-1".into()) as fn(&mut WebhookEvent),
            ),
            ("amount", |e| e.amount = "1e3".into()),
            ("address", |e| e.address = "0x12".into()),
            ("transaction", |e| e.transaction = "0x12".into()),
            ("reference", |e| e.reference = "a/b".into()),
            ("block.height", |e| e.block.height = "01".into()),
        ] {
            let mut e = base.clone();
            mutate(&mut e);
            assert_eq!(
                e.resolve(pr, chain, &c.assets),
                Err(ResolveError::Invalid(field))
            );
        }
        assert!(matches!(
            WebhookEvent::parse(b"{}"),
            Err(WebhookError::Malformed(_))
        ));
        let numeric = event_json("confirmed", "x").replace("\"12\"", "12");
        assert_eq!(
            WebhookEvent::parse(numeric.as_bytes())
                .expect("numeric height")
                .block
                .height,
            "12"
        );
    }

    fn client(origin: String, c: &Config) -> PayroofClient {
        let mut pr = c.payroof.clone().expect("payroof");
        pr.origin = origin;
        PayroofClient::new(&pr, &c.chains, &Secret::new("tok")).expect("client")
    }

    fn reply(destinations: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "project": "my-poker", "reference": "acct-abc", "index": 7,
            "watch_until": "2027-01-02T12:00:00Z", "destinations": destinations
        })
    }

    #[tokio::test]
    async fn allocates_addresses() {
        let (url, log) = serve(|_| {
            let body = reply(serde_json::json!([
                {"chain": "eip155:1", "address": "0x0000000000000000000000000000000000000001"},
                {"chain": "eip155:31337", "address": "0x70997970C51812dc3A010C7d01b50e0d17dc79C8"}
            ]));
            (201, body.to_string())
        })
        .await;
        let client = client(url, &cfg());
        let a = client.allocate("acct-abc").await.expect("allocate");
        assert_eq!(a.index, 7);
        assert_eq!(a.watch_until, Some(1_798_891_200_000));
        assert_eq!(
            a.addresses,
            [(31337, parse_address(ADDR).expect("address"))]
        );
        let req = log.lock().expect("log")[0].clone();
        assert_eq!(
            (req.method.as_str(), req.path.as_str()),
            ("PUT", "/v1/projects/my-poker/references/acct-abc")
        );
        assert_eq!(req.header("authorization"), Some("Bearer tok"));
        assert!(matches!(
            client.allocate("a/b").await,
            Err(PayroofError::BadReference)
        ));
    }

    #[tokio::test]
    async fn allocation_failures() {
        let here = serde_json::json!([{"chain": "eip155:31337", "address": ADDR}]);
        let good = reply(here.clone());
        let with = |key: &str, value: serde_json::Value| {
            let mut v = good.clone();
            v[key] = value;
            v.to_string()
        };
        let twice = serde_json::json!([here[0], here[0]]);
        for body in [
            "not json".to_string(),
            with("destinations", serde_json::json!([])),
            with("destinations", twice),
            with("project", "other".into()),
            with("reference", "acct-zzz".into()),
            with("watch_until", "tomorrow".into()),
            with("index", serde_json::json!(-1)),
        ] {
            let (url, _) = serve({
                let body = body.clone();
                move |_| (200, body.clone())
            })
            .await;
            assert!(
                matches!(
                    client(url, &cfg()).allocate("acct-abc").await,
                    Err(PayroofError::Response(_))
                ),
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn refusals_tell_a_full_server_from_a_broken_setup() {
        for (status, body, capacity) in [
            (429, r#"{"error":"rate_limited"}"#, true),
            (503, r#"{"error":"address_capacity"}"#, true),
            (507, r#"{"error":"storage_low"}"#, true),
            (409, r#"{"error":"address_quota_exceeded"}"#, true),
            (409, r#"{"error":"derivation_exhausted"}"#, false),
            (401, r#"{"error":"unauthorized"}"#, false),
            (500, "x", false),
        ] {
            let (url, _) = serve(move |_| (status, body.to_owned())).await;
            let e = client(url, &cfg())
                .allocate("acct-abc")
                .await
                .expect_err("refused");
            assert_eq!(matches!(e, PayroofError::Capacity { .. }), capacity, "{e}");
        }
    }

    #[tokio::test]
    async fn addresses_may_differ_and_chains_may_be_missing() {
        let mut c = cfg();
        let mut second = c.chains[0].clone();
        second.id = 8453;
        c.chains.push(second);
        const OTHER: &str = "0x70997970c51812dc3a010c7d01b50e0d17dc79c9";
        let both = serde_json::json!([
            {"chain": "eip155:31337", "address": ADDR}, {"chain": "eip155:8453", "address": OTHER}
        ]);
        let one = serde_json::json!([{"chain": "eip155:8453", "address": OTHER}]);
        for (destinations, chains) in [(both, vec![31337, 8453]), (one, vec![8453])] {
            let mut body = reply(destinations);
            body["watch_until"] = serde_json::Value::Null;
            let (url, _) = serve(move |_| (200, body.to_string())).await;
            let a = client(url, &c)
                .allocate("acct-abc")
                .await
                .expect("allocate");
            assert_eq!(a.watch_until, None, "paid addresses are kept for good");
            let got: Vec<u64> = a.addresses.iter().map(|(id, _)| *id).collect();
            assert_eq!(got, chains);
        }
    }
}
