//! `[oauth]`: OAuth 2.1 for MCP clients (see `api::oauth`).

use serde::Deserialize;

use super::{Errs, ServerConfig};

/// Longest access token lifetime `oauth.access_token_secs` may set (one day).
const MAX_ACCESS_TOKEN_SECS: u64 = 86_400;
/// Longest refresh token lifetime `oauth.refresh_token_days` may set.
const MAX_REFRESH_TOKEN_DAYS: u64 = 3650;
/// Longest `oauth.request_secs` (one day).
const MAX_REQUEST_SECS: u64 = 86_400;

/// `[oauth]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OauthConfig {
    /// Serve the OAuth endpoints and require a credential at `POST /mcp`.
    /// Unset (the default) means on as soon as both `server.public_url` (the
    /// issuer) and `server.web_url` (the consent page) are set; `false` turns
    /// it off even then, `true` makes a missing URL a config error. When off
    /// the routes are not registered (plain 404) and MCP discovery stays open.
    pub enabled: Option<bool>,
    /// Lifetime of an access token.
    pub access_token_secs: u64,
    /// Lifetime of a refresh token, renewed with every rotation: an app unused
    /// for this long has to be approved again.
    pub refresh_token_days: u64,
    /// How long a pending authorization request and an authorization code stay
    /// valid.
    pub request_secs: u64,
    /// Dynamically registered clients (RFC 7591) kept; beyond it the oldest
    /// never-approved ones are dropped.
    pub max_clients: u64,
    /// Offer `POST /register` (dynamic client registration, deprecated in MCP
    /// but still what Cursor and older clients use). Clients that publish a
    /// metadata document at their `client_id` URL need no registration.
    pub registration: bool,
}

impl Default for OauthConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            access_token_secs: 3600,
            refresh_token_days: 90,
            request_secs: 600,
            max_clients: 10_000,
            registration: true,
        }
    }
}

impl OauthConfig {
    /// Whether the OAuth endpoints run for this `[server]`.
    pub fn is_on(&self, server: &ServerConfig) -> bool {
        self.enabled
            .unwrap_or(server.public_url.is_some() && server.web_url.is_some())
    }

    pub(super) fn validate(&self, server: &ServerConfig, e: &mut Errs) {
        if self.enabled == Some(true) {
            if server.public_url.is_none() {
                e.push(
                    "oauth.enabled",
                    "needs server.public_url (the issuer, e.g. https://api.example.com)",
                );
            }
            if server.web_url.is_none() {
                e.push(
                    "oauth.enabled",
                    "needs server.web_url (the consent page's origin, e.g. https://play.example.com)",
                );
            }
        }
        if !self.is_on(server) {
            return;
        }
        let range = |e: &mut Errs, key: &str, value: u64, max: u64| {
            if !(1..=max).contains(&value) {
                e.push(key, format!("must be between 1 and {max}"));
            }
        };
        range(
            e,
            "oauth.access_token_secs",
            self.access_token_secs,
            MAX_ACCESS_TOKEN_SECS,
        );
        range(
            e,
            "oauth.refresh_token_days",
            self.refresh_token_days,
            MAX_REFRESH_TOKEN_DAYS,
        );
        range(e, "oauth.request_secs", self.request_secs, MAX_REQUEST_SECS);
        e.positive("oauth.max_clients", self.max_clients);
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    fn errors(toml: &str) -> Vec<String> {
        Config::from_toml_str(toml)
            .expect("parses")
            .validate()
            .err()
            .map(|e| e.0.iter().map(|c| c.to_string()).collect())
            .unwrap_or_default()
    }

    const URLS: &str = "[server]\npublic_url = \"https://api.example.com\"\nweb_url = \"https://play.example.com\"\n";

    #[test]
    fn on_once_both_urls_are_set() {
        let cfg = Config::default();
        assert!(!cfg.oauth.is_on(&cfg.server));
        let on = Config::from_toml_str(URLS).expect("parses");
        assert!(on.oauth.is_on(&on.server) && on.validate().is_ok());
        let only_public =
            Config::from_toml_str("[server]\npublic_url = \"https://api.example.com\"")
                .expect("parses");
        assert!(!only_public.oauth.is_on(&only_public.server));
        let off =
            Config::from_toml_str(&format!("{URLS}[oauth]\nenabled = false")).expect("parses");
        assert!(!off.oauth.is_on(&off.server));
    }

    #[test]
    fn enabled_needs_both_urls() {
        let e = errors("[oauth]\nenabled = true");
        assert!(e.iter().any(|m| m.contains("server.public_url")), "{e:?}");
        assert!(e.iter().any(|m| m.contains("server.web_url")), "{e:?}");
        assert!(errors(&format!("{URLS}[oauth]\nenabled = true")).is_empty());
    }

    #[test]
    fn lifetimes_are_checked_only_when_on() {
        assert!(errors("[oauth]\naccess_token_secs = 0").is_empty());
        let e = errors(&format!(
            "{URLS}[oauth]\naccess_token_secs = 0\nrefresh_token_days = 0\nrequest_secs = 0\nmax_clients = 0"
        ));
        for key in [
            "oauth.access_token_secs",
            "oauth.refresh_token_days",
            "oauth.request_secs",
            "oauth.max_clients",
        ] {
            assert!(e.iter().any(|m| m.contains(key)), "{key}: {e:?}");
        }
    }

    #[test]
    fn web_url_is_an_origin() {
        let e = errors("[server]\nweb_url = \"https://play.example.com/app\"");
        assert!(e.iter().any(|m| m.contains("server.web_url")), "{e:?}");
    }
}
