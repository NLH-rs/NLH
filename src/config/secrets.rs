//! Secrets read from the environment or from `NAME_FILE` (Docker secrets).

use std::{fmt, fs};

use sha2::{Digest, Sha256};

use super::{Config, ConfigErrors, Errs, LoadError};
use crate::payroof::WebhookKey;

/// Fewest bytes of `NLH_ALTCHA_HMAC_KEY`.
pub const ALTCHA_KEY_MIN_BYTES: usize = 32;
/// Minimum length of `NLH_ADMIN_TOKEN`: it guards the whole room.
pub const ADMIN_TOKEN_MIN_BYTES: usize = 32;

/// Secret: bearer token enabling `/v1/admin`.
pub const ENV_ADMIN_TOKEN: &str = "NLH_ADMIN_TOKEN";
/// Secret: Payroof API token.
pub const ENV_PAYROOF_TOKEN: &str = "NLH_PAYROOF_TOKEN";
/// Secret: Payroof webhook signing secret (`whsec_...`).
pub const ENV_PAYROOF_WEBHOOK_SECRET: &str = "NLH_PAYROOF_WEBHOOK_SECRET";
/// Secret: hot wallet private key (0x hex).
pub const ENV_PAYOUT_PRIVATE_KEY: &str = "NLH_PAYOUT_PRIVATE_KEY";
/// Secret: key signing Altcha challenges (at least 32 bytes).
pub const ENV_ALTCHA_HMAC_KEY: &str = "NLH_ALTCHA_HMAC_KEY";

/// A secret string. `Debug` is redacted and there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The raw value; handle with care and never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Constant-time (digest based) comparison with a candidate.
    pub fn matches(&self, candidate: &str) -> bool {
        let a = Sha256::digest(self.0.as_bytes());
        let b = Sha256::digest(candidate.as_bytes());
        a.iter()
            .zip(b.iter())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// All secrets loaded from the environment; each is optional.
#[derive(Debug, Clone, Default)]
pub struct Secrets {
    /// `NLH_ADMIN_TOKEN`.
    pub admin_token: Option<Secret>,
    /// `NLH_PAYROOF_TOKEN`.
    pub payroof_token: Option<Secret>,
    /// `NLH_PAYROOF_WEBHOOK_SECRET` (validated `whsec_...`).
    pub payroof_webhook_secret: Option<Secret>,
    /// `NLH_PAYOUT_PRIVATE_KEY` (validated 0x hex).
    pub payout_private_key: Option<Secret>,
    /// `NLH_ALTCHA_HMAC_KEY` (at least [`ALTCHA_KEY_MIN_BYTES`] bytes); without
    /// it every process signs challenges with a random key of its own.
    pub altcha_hmac_key: Option<Secret>,
}

/// Reads one secret: `name` directly or the file named by `name_FILE`.
/// Setting both is an error; surrounding whitespace is trimmed; empty is an error.
pub fn read_secret(
    name: &'static str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Secret>, LoadError> {
    let err = |message: String| LoadError::Secret { name, message };
    let direct = env(name);
    let file = env(&format!("{name}_FILE"));
    let raw = match (direct, file) {
        (None, None) => return Ok(None),
        (Some(_), Some(_)) => {
            return Err(err(format!("set either {name} or {name}_FILE, not both")));
        }
        (Some(v), None) => v,
        (None, Some(path)) => fs::read_to_string(&path)
            .map_err(|e| err(format!("cannot read {name}_FILE ({path}): {}", e.kind())))?,
    };
    let v = raw.trim();
    if v.is_empty() {
        return Err(err("is empty".into()));
    }
    Ok(Some(Secret::new(v)))
}

impl Secrets {
    /// Loads and format-checks all secrets.
    pub fn load(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, LoadError> {
        let webhook = read_secret(ENV_PAYROOF_WEBHOOK_SECRET, env)?;
        if let Some(w) = &webhook {
            WebhookKey::parse(w).map_err(|e| LoadError::Secret {
                name: ENV_PAYROOF_WEBHOOK_SECRET,
                message: e.to_string(),
            })?;
        }
        let key = read_secret(ENV_PAYOUT_PRIVATE_KEY, env)?;
        if let Some(k) = &key {
            crate::chain::tx::parse_private_key(k.expose()).map_err(|e| LoadError::Secret {
                name: ENV_PAYOUT_PRIVATE_KEY,
                message: e.to_string(),
            })?;
        }
        let altcha = read_secret(ENV_ALTCHA_HMAC_KEY, env)?;
        if altcha
            .as_ref()
            .is_some_and(|k| k.expose().len() < ALTCHA_KEY_MIN_BYTES)
        {
            return Err(LoadError::Secret {
                name: ENV_ALTCHA_HMAC_KEY,
                message: format!("must be at least {ALTCHA_KEY_MIN_BYTES} bytes"),
            });
        }
        let admin = read_secret(ENV_ADMIN_TOKEN, env)?;
        if admin
            .as_ref()
            .is_some_and(|k| k.expose().len() < ADMIN_TOKEN_MIN_BYTES)
        {
            return Err(LoadError::Secret {
                name: ENV_ADMIN_TOKEN,
                message: format!("must be at least {ADMIN_TOKEN_MIN_BYTES} bytes"),
            });
        }
        Ok(Self {
            altcha_hmac_key: altcha,
            admin_token: admin,
            payroof_token: read_secret(ENV_PAYROOF_TOKEN, env)?,
            payroof_webhook_secret: webhook,
            payout_private_key: key,
        })
    }

    /// Cross-checks secrets against the configuration: with on-chain assets the
    /// Payroof token and webhook secret are mandatory. A missing payout key only
    /// disables the payout worker (see [`Secrets::payout_active`]).
    pub fn check(&self, cfg: &Config) -> Result<(), ConfigErrors> {
        let mut e = Errs::default();
        if cfg.has_onchain_assets() {
            if self.payroof_token.is_none() {
                e.push(
                    ENV_PAYROOF_TOKEN,
                    "is required when a native or erc20 asset is configured",
                );
            }
            if self.payroof_webhook_secret.is_none() {
                e.push(
                    ENV_PAYROOF_WEBHOOK_SECRET,
                    "is required when a native or erc20 asset is configured",
                );
            }
        }
        e.into_result()
    }

    /// Whether the payout worker should run.
    pub fn payout_active(&self, cfg: &Config) -> bool {
        cfg.payout.enabled && !cfg.chains.is_empty() && self.payout_private_key.is_some()
    }
}
