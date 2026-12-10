//! Who is asking: redirect URI rules and client metadata documents.
//!
//! Two kinds of client reach the authorization endpoint:
//!
//! * **Metadata document clients (CIMD).** The `client_id` is an `https` URL
//!   with a path; the document published there says who the app is and where it
//!   may be sent back. The server fetches it ([`MetadataFetcher`]), checks that
//!   it names itself, and caches it for the time the HTTP caching headers say
//!   (clamped). Its identity is tied to the origin that serves it, so it is
//!   `verified`.
//! * **Registered clients (DCR, RFC 7591).** Anyone can `POST /register`, so
//!   such a client is `verified: false` and the approval page says only where
//!   it will return.
//!
//! # The fetch is a server-side request to an address the client chose
//!
//! That is the classic SSRF shape, so [`HttpFetcher`] only talks to the public
//! internet: `https` on port 443, a domain name (no IP literals), every resolved
//! address checked by [`ip_allowed`] (loopback, private, link-local, unique
//! local, multicast, carrier-grade NAT and the other special ranges are
//! refused), the connection pinned to the addresses it checked (a second DNS
//! answer cannot swap in an internal one), no redirects, a 5 second budget, a
//! 64 KiB body and a JSON content type. The guard is part of the fetcher, not of
//! the protocol code, so tests can replace the network without loosening it.

use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    time::Duration,
};

use reqwest::Url;
use serde_json::Value;

/// Longest redirect URI accepted.
const MAX_REDIRECT_URI: usize = 2048;
/// Most redirect URIs a client may have.
pub const MAX_REDIRECT_URIS: usize = 10;
/// Longest display name kept (characters).
pub const MAX_NAME_CHARS: usize = 100;
/// Longest `client_uri` and `logo_uri` kept.
const MAX_URL: usize = 2048;
/// Largest metadata document accepted.
const MAX_DOCUMENT_BYTES: usize = 64 * 1024;
/// Budget of one metadata fetch (DNS, connect, TLS, body).
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// Shortest and longest time a fetched document is cached.
pub const MIN_CACHE_SECS: u64 = 300;
/// See [`MIN_CACHE_SECS`].
pub const MAX_CACHE_SECS: u64 = 86_400;

/// A client as the authorization endpoint needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// The client id: a registered id or the metadata document URL.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Home page.
    pub uri: Option<String>,
    /// Logo.
    pub logo_uri: Option<String>,
    /// Redirect URIs it may use.
    pub redirect_uris: Vec<String>,
    /// Identity tied to the https origin that published its metadata.
    pub verified: bool,
}

// ---------------------------------------------------------------------------
// Redirect URIs (RFC 8252, OAuth 2.1 section 8.4.2)
// ---------------------------------------------------------------------------

/// Schemes that are never a place to send an authorization code, even though
/// they are syntactically URLs.
const FORBIDDEN_SCHEMES: &[&str] = &[
    "javascript",
    "data",
    "file",
    "vbscript",
    "blob",
    "about",
    "ftp",
    "ws",
    "wss",
    "chrome",
    "chrome-extension",
    "view-source",
    "intent",
    "content",
    "mailto",
    "tel",
    "sms",
];

/// Checks a redirect URI a client wants to use or register. `https` always;
/// `http` only on a loopback address (`127.0.0.1`, `[::1]`, `localhost`, for
/// apps that listen on a local port); a private-use scheme (`cursor://`,
/// `vscode://`, `com.example.app:/cb`) for native apps; nothing else. No
/// fragment and no credentials.
pub fn validate_redirect_uri(uri: &str) -> Result<Url, &'static str> {
    if uri.len() > MAX_REDIRECT_URI
        || uri
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err("redirect URI is too long or has whitespace or backslashes");
    }
    let url = Url::parse(uri).map_err(|_| "redirect URI is not a valid absolute URI")?;
    // The URL parser forgives `https:///host` and `https:host`; what the client
    // wrote is what it registered, so only the plain `scheme://host` form is
    // accepted for web URIs.
    if matches!(url.scheme(), "http" | "https") {
        let rest = &uri[url.scheme().len()..];
        if !rest.starts_with("://") || rest[3..].starts_with('/') {
            return Err("redirect URI must be written scheme://host/path");
        }
    }
    if url.fragment().is_some() {
        return Err("redirect URI must not have a fragment");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("redirect URI must not carry credentials");
    }
    match url.scheme() {
        "https" => {
            if url.host_str().is_none_or(str::is_empty) {
                return Err("redirect URI needs a host");
            }
        }
        "http" => {
            if !is_loopback_host(&url) {
                return Err(
                    "http redirect URIs are allowed only for 127.0.0.1, [::1] and localhost",
                );
            }
        }
        scheme if FORBIDDEN_SCHEMES.contains(&scheme) => {
            return Err("this redirect URI scheme is not allowed");
        }
        // The URL parser lowercases and restricts the scheme to
        // `[a-z][a-z0-9+.-]*`, which is the shape private-use schemes have.
        _ => {}
    }
    Ok(url)
}

/// `127.0.0.1`, `[::1]` or `localhost`. The URL parser has normalized the host
/// of an `http` URL, so other spellings of the address arrive in this form.
fn is_loopback_host(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Whether `given` is one of the `registered` URIs: exact string comparison,
/// except that for a loopback `http` URI the port is ignored (RFC 8252
/// section 7.3: the app learns its port only at run time).
pub fn redirect_matches(registered: &[String], given: &str) -> bool {
    let Ok(url) = validate_redirect_uri(given) else {
        return false;
    };
    if registered.iter().any(|r| r == given) {
        return true;
    }
    if url.scheme() != "http" {
        return false;
    }
    registered.iter().any(|r| {
        Url::parse(r).is_ok_and(|r| {
            r.scheme() == "http"
                && is_loopback_host(&r)
                && r.host_str() == url.host_str()
                && r.path() == url.path()
                && r.query() == url.query()
        })
    })
}

/// Where the app returns to, for the approval page: the host of a web URI, the
/// scheme and host of a private-use one.
pub fn redirect_host(uri: &str) -> String {
    match Url::parse(uri) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => {
            url.host_str().unwrap_or_default().to_owned()
        }
        Ok(url) => match url.host_str() {
            Some(host) if !host.is_empty() => format!("{}://{host}", url.scheme()),
            _ => format!("{}:", url.scheme()),
        },
        Err(_) => String::new(),
    }
}

/// A display name fit for the approval page: control characters dropped,
/// trimmed, at most [`MAX_NAME_CHARS`] characters; `None` when nothing is left.
pub fn clean_name(name: &str) -> Option<String> {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// An `https` URL kept as an optional display link (home page, logo); anything
/// else is dropped rather than shown.
pub fn clean_link(link: Option<&Value>) -> Option<String> {
    let link = link?.as_str()?;
    let url = Url::parse(link).ok()?;
    (link.len() <= MAX_URL && url.scheme() == "https" && url.host_str().is_some())
        .then(|| url.to_string())
}

// ---------------------------------------------------------------------------
// Metadata documents
// ---------------------------------------------------------------------------

/// Checks that `client_id` may name a metadata document: a canonical `https`
/// URL on port 443 with a domain host, a path other than `/`, no fragment and
/// no credentials.
pub fn parse_client_id_url(client_id: &str) -> Result<Url, &'static str> {
    if client_id.len() > MAX_URL {
        return Err("client_id is too long");
    }
    let url = Url::parse(client_id).map_err(|_| "client_id is not a valid URL")?;
    // Canonical form only: no dot segments, no odd escapes, nothing the
    // document could be compared against differently.
    if url.as_str() != client_id {
        return Err("client_id is not in canonical URL form");
    }
    if url.scheme() != "https" {
        return Err("client_id must be an https URL");
    }
    if url.path() == "/" || url.path().is_empty() {
        return Err("client_id needs a path");
    }
    if url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return Err("client_id must not have a fragment or credentials");
    }
    if url.port().is_some() {
        return Err("client_id must use the default https port");
    }
    // A domain name: IP literals (which the parser also produces from forms
    // such as `0x7f.1`) and dotless intranet names are refused.
    let domain = url.host_str().is_some_and(|h| {
        h.contains('.')
            && !h.starts_with('[')
            && h.parse::<Ipv4Addr>().is_err()
            && h != "localhost"
            && !h.ends_with(".localhost")
    });
    if domain {
        Ok(url)
    } else {
        Err("client_id needs a public domain name")
    }
}

/// Whether the server may connect to `ip` on behalf of a client. Only public
/// unicast addresses pass.
pub fn ip_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_allowed(v4),
        IpAddr::V6(v6) => ipv6_allowed(v6),
    }
}

fn ipv4_allowed(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        // Carrier-grade NAT, 100.64.0.0/10.
        || (a == 100 && (64..128).contains(&b))
        // IETF protocol assignments, 192.0.0.0/24.
        || (a == 192 && b == 0 && c == 0)
        // Benchmarking, 198.18.0.0/15.
        || (a == 198 && (b == 18 || b == 19))
        // Reserved, 240.0.0.0/4.
        || a >= 240)
}

fn ipv6_allowed(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return ipv4_allowed(v4);
    }
    let s = ip.segments();
    // NAT64 (64:ff9b::/96) and 6to4 (2002::/16) carry an IPv4 address.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return ipv4_allowed(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    if s[0] == 0x2002 {
        return ipv4_allowed(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        ));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // Unique local, fc00::/7.
        || (s[0] & 0xfe00) == 0xfc00
        // Link local, fe80::/10, and the deprecated site local, fec0::/10.
        || (s[0] & 0xffc0) == 0xfe80
        || (s[0] & 0xffc0) == 0xfec0
        // Documentation, 2001:db8::/32.
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        // IPv4-compatible (::/96), discard (100::/64).
        || s[..6] == [0; 6]
        || (s[0] == 0x0100 && s[1..4] == [0; 3]))
}

/// A fetched metadata document.
#[derive(Debug, Clone)]
pub struct Fetched {
    /// The response body (at most 64 KiB).
    pub body: Vec<u8>,
    /// `max-age` of its `Cache-Control`, in seconds.
    pub max_age: Option<u64>,
}

/// Why a document could not be fetched.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// The URL or the address it resolves to is not one the server will visit.
    #[error("{0}")]
    Refused(String),
    /// The request failed or the answer was unusable.
    #[error("{0}")]
    Failed(String),
}

/// The future of [`MetadataFetcher::fetch`].
pub type FetchFuture<'a> = Pin<Box<dyn Future<Output = Result<Fetched, FetchError>> + Send + 'a>>;

/// Fetches the metadata document at a client id URL. The production
/// implementation is [`HttpFetcher`]; tests install their own with
/// [`AppState::set_oauth_metadata_fetcher`](crate::api::AppState::set_oauth_metadata_fetcher)
/// so nothing touches the network. The caller has already checked the URL with
/// [`parse_client_id_url`] and checks the document itself.
pub trait MetadataFetcher: Send + Sync {
    /// Fetches `url`.
    fn fetch<'a>(&'a self, url: &'a str) -> FetchFuture<'a>;
}

/// Fetches over the public internet with the guards described in the module
/// documentation.
#[derive(Debug, Default, Clone, Copy)]
pub struct HttpFetcher;

impl MetadataFetcher for HttpFetcher {
    fn fetch<'a>(&'a self, url: &'a str) -> FetchFuture<'a> {
        Box::pin(fetch_public(url))
    }
}

async fn fetch_public(url: &str) -> Result<Fetched, FetchError> {
    let refused = |m: &str| FetchError::Refused(m.to_owned());
    let failed = |m: String| FetchError::Failed(m);
    let url = parse_client_id_url(url).map_err(refused)?;
    let host = url.host_str().ok_or_else(|| refused("no host"))?.to_owned();
    let addrs: Vec<SocketAddr> =
        tokio::time::timeout(FETCH_TIMEOUT, tokio::net::lookup_host((host.as_str(), 443)))
            .await
            .map_err(|_| failed("DNS lookup timed out".into()))?
            .map_err(|e| failed(format!("DNS lookup failed: {e}")))?
            .collect();
    // One internal answer among public ones is enough to refuse: the
    // connection must not be able to pick it.
    if addrs.is_empty() || addrs.iter().any(|a| !ip_allowed(a.ip())) {
        return Err(refused("the host does not resolve to a public address"));
    }
    let client = crate::http::client_builder(FETCH_TIMEOUT)
        .map_err(|e| failed(e.to_string()))?
        .resolve_to_addrs(&host, &addrs)
        .build()
        .map_err(|e| failed(e.to_string()))?;
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| failed(format!("request failed: {}", e.without_url())))?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(failed(format!("the server answered {}", response.status())));
    }
    let json = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("json"));
    if !json {
        return Err(failed("the document is not JSON".into()));
    }
    let max_age = response
        .headers()
        .get(reqwest::header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .and_then(max_age);
    if response
        .content_length()
        .is_some_and(|n| n > MAX_DOCUMENT_BYTES as u64)
    {
        return Err(failed("the document is too large".into()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| failed(format!("reading failed: {}", e.without_url())))?
    {
        if body.len() + chunk.len() > MAX_DOCUMENT_BYTES {
            return Err(failed("the document is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Fetched { body, max_age })
}

/// The `max-age` of a `Cache-Control` header value.
pub fn max_age(value: &str) -> Option<u64> {
    value.split(',').find_map(|directive| {
        let (name, seconds) = directive.trim().split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("max-age")
            .then(|| seconds.trim().trim_matches('"').parse().ok())
            .flatten()
    })
}

/// How long to keep a document: its `max-age`, clamped.
pub fn cache_secs(max_age: Option<u64>) -> u64 {
    max_age.unwrap_or(0).clamp(MIN_CACHE_SECS, MAX_CACHE_SECS)
}

/// Reads and checks a metadata document fetched for `client_id`.
pub fn parse_document(client_id: &str, body: &[u8]) -> Result<Client, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|_| "the document is not JSON")?;
    let doc = doc.as_object().ok_or("the document is not a JSON object")?;
    if doc.get("client_id").and_then(Value::as_str) != Some(client_id) {
        return Err("the document's client_id is not its own URL".into());
    }
    if let Some(method) = doc.get("token_endpoint_auth_method")
        && method.as_str() != Some("none")
    {
        return Err("only token_endpoint_auth_method \"none\" is supported".into());
    }
    let uris = doc
        .get("redirect_uris")
        .and_then(Value::as_array)
        .filter(|u| !u.is_empty() && u.len() <= MAX_REDIRECT_URIS)
        .ok_or("redirect_uris must be a list of 1 to 10 URIs")?;
    let redirect_uris = uris
        .iter()
        .map(|u| {
            let u = u.as_str().ok_or("a redirect URI is not a string")?;
            validate_redirect_uri(u).map_err(str::to_owned)?;
            Ok(u.to_owned())
        })
        .collect::<Result<Vec<_>, String>>()?;
    let host = Url::parse(client_id)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    Ok(Client {
        id: client_id.to_owned(),
        name: doc
            .get("client_name")
            .and_then(Value::as_str)
            .and_then(clean_name)
            .unwrap_or(host),
        uri: clean_link(doc.get("client_uri")),
        logo_uri: clean_link(doc.get("logo_uri")),
        redirect_uris,
        verified: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(registered: &[&str], given: &str) -> bool {
        let registered: Vec<String> = registered.iter().map(|s| (*s).to_owned()).collect();
        redirect_matches(&registered, given)
    }

    #[test]
    fn redirect_uri_rules() {
        for ok in [
            "https://claude.ai/api/mcp/auth_callback",
            "http://127.0.0.1:33418/callback",
            "http://localhost/callback",
            "http://[::1]:8080/cb",
            "cursor://anysphere.cursor-retrieval/oauth/user-mcp/callback",
            "vscode://ms-vscode.vscode-mcp/callback",
            "com.example.app:/oauth2redirect",
        ] {
            assert!(validate_redirect_uri(ok).is_ok(), "{ok}");
        }
        for bad in [
            "javascript:alert(1)",
            "data:text/html;base64,PHNjcmlwdD4=",
            "file:///etc/passwd",
            "http://example.com/cb",
            "http://127.0.0.2/cb",
            "http://localhost.evil.example/cb",
            "https://example.com/cb#frag",
            "https://user:pw@example.com/cb",
            "https:///cb",
            "https:\\\\example.com\\cb",
            "https:example.com/cb",
            "/relative",
            "example.com/cb",
            "ftp://example.com/cb",
            "https://example.com/a b",
            "",
        ] {
            assert!(validate_redirect_uri(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn matching_is_exact_but_loopback_ignores_the_port() {
        assert!(matches(&["https://a.example/cb"], "https://a.example/cb"));
        assert!(!matches(&["https://a.example/cb"], "https://a.example/cb/"));
        assert!(!matches(
            &["https://a.example/cb"],
            "https://a.example/cb?x=1"
        ));
        assert!(!matches(
            &["https://a.example/cb"],
            "https://a.example:8443/cb"
        ));
        assert!(!matches(
            &["https://a.example/cb"],
            "https://A.example/other"
        ));
        // Loopback: any port, same host and path.
        let loopback = ["http://127.0.0.1/callback"];
        assert!(matches(&loopback, "http://127.0.0.1:54321/callback"));
        assert!(!matches(&loopback, "http://127.0.0.1:54321/other"));
        assert!(!matches(&loopback, "http://localhost:54321/callback"));
        assert!(!matches(&loopback, "https://127.0.0.1:54321/callback"));
        assert!(matches(&["http://[::1]:1/cb"], "http://[::1]:9999/cb"));
        // Private-use schemes are exact.
        let app = ["cursor://anysphere.cursor-retrieval/oauth/callback"];
        assert!(matches(
            &app,
            "cursor://anysphere.cursor-retrieval/oauth/callback"
        ));
        assert!(!matches(&app, "cursor://evil/oauth/callback"));
        // An invalid URI never matches, even if registered verbatim.
        assert!(!matches(&["javascript:alert(1)"], "javascript:alert(1)"));
        assert!(!matches(&[], "https://a.example/cb"));
    }

    #[test]
    fn redirect_hosts_for_the_approval_page() {
        assert_eq!(
            redirect_host("https://claude.ai/api/mcp/auth_callback"),
            "claude.ai"
        );
        assert_eq!(redirect_host("http://127.0.0.1:5/cb"), "127.0.0.1");
        assert_eq!(
            redirect_host("cursor://anysphere.cursor-retrieval/x"),
            "cursor://anysphere.cursor-retrieval"
        );
        assert_eq!(redirect_host("com.example.app:/cb"), "com.example.app:");
    }

    #[test]
    fn client_id_urls() {
        for ok in [
            "https://app.example.com/oauth/client.json",
            "https://claude.ai/.well-known/oauth-client-metadata",
            "https://example.com/client?v=2",
        ] {
            assert!(parse_client_id_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://app.example.com/client.json",
            "https://app.example.com",
            "https://app.example.com/",
            "https://app.example.com:8443/client.json",
            "https://user@app.example.com/client.json",
            "https://app.example.com/client.json#x",
            "https://app.example.com/a/../client.json",
            "https://app.example.com/./client.json",
            "https://127.0.0.1/client.json",
            "https://[::1]/client.json",
            "https://localhost/client.json",
            "https://foo.localhost/client.json",
            "https://intranet/client.json",
            "https://App.Example.com/client.json",
            "not a url",
        ] {
            assert!(parse_client_id_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_public_addresses_are_visited() {
        let public = [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700:4700::1111",
            "2a00:1450:4001::200e",
        ];
        for ip in public {
            assert!(ip_allowed(ip.parse().expect("ip")), "{ip}");
        }
        let internal = [
            "127.0.0.1",
            "127.1.2.3",
            "0.0.0.0",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "192.0.2.1",
            "198.18.0.1",
            "240.0.0.1",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
            "::127.0.0.1",
        ];
        for ip in internal {
            assert!(!ip_allowed(ip.parse().expect("ip")), "{ip}");
        }
        assert!(ip_allowed("::ffff:8.8.8.8".parse().expect("ip")));
    }

    #[tokio::test]
    async fn the_production_fetcher_refuses_before_connecting() {
        for url in [
            "http://app.example.com/client.json",
            "https://127.0.0.1/client.json",
            "https://localhost/client.json",
            "https://app.example.com:8443/c",
        ] {
            let e = HttpFetcher.fetch(url).await.expect_err(url);
            assert!(matches!(e, FetchError::Refused(_)), "{url}: {e}");
        }
    }

    #[test]
    fn cache_headers() {
        assert_eq!(max_age("public, max-age=600"), Some(600));
        assert_eq!(max_age("Max-Age=\"90\""), Some(90));
        assert_eq!(max_age("no-store"), None);
        assert_eq!(cache_secs(None), MIN_CACHE_SECS);
        assert_eq!(cache_secs(Some(10)), MIN_CACHE_SECS);
        assert_eq!(cache_secs(Some(3600)), 3600);
        assert_eq!(cache_secs(Some(u64::MAX)), MAX_CACHE_SECS);
    }

    const ID: &str = "https://app.example.com/client.json";

    #[test]
    fn documents_must_name_themselves() {
        let ok = format!(
            r#"{{"client_id":"{ID}","client_name":"Example","redirect_uris":["https://app.example.com/cb"],
                 "client_uri":"https://app.example.com","logo_uri":"http://insecure/logo.png",
                 "token_endpoint_auth_method":"none"}}"#
        );
        let client = parse_document(ID, ok.as_bytes()).expect("valid");
        assert_eq!(client.name, "Example");
        assert!(client.verified);
        assert_eq!(client.uri.as_deref(), Some("https://app.example.com/"));
        assert_eq!(client.logo_uri, None, "non-https links are dropped");

        let bad = |doc: String| parse_document(ID, doc.as_bytes()).expect_err("rejected");
        bad(
            r#"{"client_id":"https://other.example/c","redirect_uris":["https://a.example/cb"]}"#
                .into(),
        );
        bad(format!(r#"{{"client_id":"{ID}"}}"#));
        bad(format!(r#"{{"client_id":"{ID}","redirect_uris":[]}}"#));
        bad(format!(
            r#"{{"client_id":"{ID}","redirect_uris":["javascript:alert(1)"]}}"#
        ));
        bad(format!(
            r#"{{"client_id":"{ID}","redirect_uris":["https://a.example/cb"],"token_endpoint_auth_method":"client_secret_basic"}}"#
        ));
        bad("[]".into());
        bad("nope".into());

        // The name falls back to the host.
        let nameless =
            format!(r#"{{"client_id":"{ID}","redirect_uris":["https://a.example/cb"]}}"#);
        assert_eq!(
            parse_document(ID, nameless.as_bytes()).expect("ok").name,
            "app.example.com"
        );
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(
            clean_name("  Claude\u{0007} Code ").as_deref(),
            Some("Claude Code")
        );
        assert_eq!(clean_name("\u{0007}  "), None);
        assert_eq!(
            clean_name(&"x".repeat(500)).map(|n| n.chars().count()),
            Some(MAX_NAME_CHARS)
        );
    }
}
