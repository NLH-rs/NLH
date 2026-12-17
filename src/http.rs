//! Shared outbound HTTP client: rustls with the `aws-lc-rs` provider and the
//! bundled webpki roots, no redirects, no proxies, bounded timeouts.
//!
//! The provider is rustls' current default (`aws-lc-rs`, which also offers the
//! hybrid post-quantum key exchange); the older `ring` constructor is
//! deprecated upstream. Roots are compiled in so the static `FROM scratch`
//! image needs no CA bundle.

use std::{sync::Arc, time::Duration};

/// Failure to construct the HTTP client.
#[derive(Debug, thiserror::Error)]
#[error("cannot initialize HTTP client: {0}")]
pub struct ClientError(String);

/// Builds a client with the given total request timeout.
pub fn build_client(timeout: Duration) -> Result<reqwest::Client, ClientError> {
    client_builder(timeout)?
        .build()
        .map_err(|e| ClientError(e.to_string()))
}

/// The builder behind [`build_client`], for callers that add settings of their
/// own (such as pinning a host to addresses they validated).
pub fn client_builder(timeout: Duration) -> Result<reqwest::ClientBuilder, ClientError> {
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(tls_config()?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(timeout.min(Duration::from_secs(5)))
        .timeout(timeout))
}

pub(crate) fn tls_config() -> Result<rustls::ClientConfig, ClientError> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Ok(rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| ClientError(e.to_string()))?
    .with_root_certificates(roots)
    .with_no_client_auth())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_builds_with_the_aws_lc_provider() {
        build_client(Duration::from_secs(1)).expect("client");
    }
}
