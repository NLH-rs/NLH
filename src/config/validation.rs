//! Shared helpers for semantic validation of `nlh.toml`.

use super::{ConfigError, ConfigErrors, MAX_CHIPS};

/// Collects every validation problem instead of stopping at the first one.
#[derive(Debug, Default)]
pub(super) struct Errs(Vec<ConfigError>);

impl Errs {
    pub(super) fn push(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.0.push(ConfigError {
            key: key.into(),
            message: message.into(),
        });
    }

    /// Requires `value >= 1` (key names the field).
    pub(super) fn positive(&mut self, key: &str, value: u64) {
        if value == 0 {
            self.push(key, "must be greater than 0");
        }
    }

    /// Requires `value` to fit a stored chip amount.
    pub(super) fn chips(&mut self, key: &str, value: u64) {
        if value > MAX_CHIPS {
            self.push(key, format!("must not exceed {MAX_CHIPS}"));
        }
    }

    /// Number of problems collected so far.
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    /// Every problem collected, in the order found.
    pub(super) fn into_vec(self) -> Vec<ConfigError> {
        self.0
    }

    pub(super) fn into_result(self) -> Result<(), ConfigErrors> {
        let errors = self.into_vec();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigErrors(errors))
        }
    }
}

/// Whether `s` looks like an absolute `http(s)://` URL without whitespace.
pub(super) fn valid_http_url(s: &str) -> bool {
    (s.starts_with("http://") || s.starts_with("https://"))
        && s.len() > 8
        && !s.contains(char::is_whitespace)
}

/// Whether `origin` is an https [origin](is_origin).
pub(super) fn is_https_origin(origin: &str) -> bool {
    origin.starts_with("https://") && is_origin(origin)
}

/// Whether `origin` is a serialized origin (`scheme://host[:port]`, http or
/// https, lowercase host, no path), as browsers send it in `Origin`.
pub(super) fn is_origin(origin: &str) -> bool {
    origin
        .split_once("://")
        .filter(|(scheme, _)| matches!(*scheme, "http" | "https"))
        .is_some_and(|(_, authority)| {
            !authority.is_empty()
                && !authority.ends_with(':')
                && authority.bytes().all(|b| {
                    b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
                })
        })
}
