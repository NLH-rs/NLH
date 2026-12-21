//! `[[chains]]`, `[payroof]`, `[payout]` and `[withdrawals]`: on-chain money.

use std::{collections::HashSet, fmt};

use serde::Deserialize;

use super::{
    Errs,
    validation::{is_https_origin, valid_http_url},
};
use crate::poker::engine::BASIS_POINTS;

/// A gas price written in gwei: a TOML integer (`2`), float (`0.05`) or
/// decimal string (`"0.001"`), with at most 9 decimals. Stored in wei.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Gwei(pub u128);

impl Gwei {
    /// Wei per gwei.
    pub const WEI: u128 = 1_000_000_000;

    /// Whole gwei.
    pub const fn whole(gwei: u64) -> Self {
        Self(gwei as u128 * Self::WEI)
    }

    /// The value in wei.
    pub const fn wei(self) -> u128 {
        self.0
    }

    /// Parses a non-negative decimal number of gwei (at most 9 decimals).
    pub fn parse_decimal(s: &str) -> Option<Self> {
        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
        let digits = |d: &str| d.bytes().all(|b| b.is_ascii_digit());
        if int.is_empty() || !digits(int) || !digits(frac) || frac.len() > 9 {
            return None;
        }
        let int: u128 = int.parse().ok()?;
        let frac_wei: u128 = if frac.is_empty() {
            0
        } else {
            format!("{frac:0<9}").parse().ok()?
        };
        int.checked_mul(Self::WEI)?.checked_add(frac_wei).map(Self)
    }
}

impl fmt::Display for Gwei {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (int, frac) = (self.0 / Self::WEI, self.0 % Self::WEI);
        if frac == 0 {
            write!(f, "{int}")
        } else {
            let frac = format!("{frac:09}");
            write!(f, "{int}.{}", frac.trim_end_matches('0'))
        }
    }
}

impl<'de> Deserialize<'de> for Gwei {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Int(u64),
            Float(f64),
            Str(String),
        }
        let text = match Raw::deserialize(d)? {
            Raw::Int(n) => return Ok(Self::whole(n)),
            Raw::Float(f) if f.is_finite() && f >= 0.0 => format!("{f}"),
            Raw::Float(_) => String::new(),
            Raw::Str(s) => s,
        };
        Self::parse_decimal(&text).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid gwei amount {text:?}: expected a non-negative number with at most 9 decimals"
            ))
        })
    }
}

/// One `[[chains]]` entry: an EVM chain with its RPC node and payout fees.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChainConfig {
    /// EIP-155 chain id.
    pub id: u64,
    /// Display name (defaults to `eip155:<id>`).
    pub name: Option<String>,
    /// JSON-RPC endpoint.
    pub rpc_url: String,
    /// Confirmations (blocks including the one containing the tx) before payout is final.
    pub confirmations: u64,
    /// Timeout for RPC calls.
    pub rpc_timeout_secs: u64,
    /// Fee cap of payouts on this chain instead of `payout.max_fee_per_gas_gwei`.
    pub max_fee_per_gas_gwei: Option<Gwei>,
    /// Priority fee of payouts on this chain instead of `payout.priority_fee_gwei`.
    pub priority_fee_gwei: Option<Gwei>,
    /// Block explorer origin (`https://etherscan.io`), exposed to clients to
    /// link transactions as `<explorer_url>/tx/<hash>`.
    pub explorer_url: Option<String>,
}

impl Default for ChainConfig {
    fn default() -> Self {
        Self {
            id: 31337,
            name: None,
            rpc_url: "http://127.0.0.1:8545".into(),
            confirmations: 2,
            rpc_timeout_secs: 10,
            max_fee_per_gas_gwei: None,
            priority_fee_gwei: None,
            explorer_url: None,
        }
    }
}

impl ChainConfig {
    /// CAIP-2 identifier, `eip155:<id>`.
    pub fn caip2(&self) -> String {
        format!("eip155:{}", self.id)
    }

    /// Display name.
    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.caip2())
    }

    /// Payout fee cap in wei on this chain.
    pub fn max_fee_per_gas(&self, payout: &PayoutConfig) -> u128 {
        self.max_fee_per_gas_gwei
            .unwrap_or(payout.max_fee_per_gas_gwei)
            .wei()
    }

    /// Payout priority fee in wei on this chain.
    pub fn priority_fee(&self, payout: &PayoutConfig) -> u128 {
        self.priority_fee_gwei
            .unwrap_or(payout.priority_fee_gwei)
            .wei()
    }
}

/// `[payroof]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PayroofConfig {
    /// API origin, no trailing slash.
    pub origin: String,
    /// Payroof project name.
    pub project: String,
    /// HTTP timeout.
    pub timeout_secs: u64,
    /// Allowed clock skew for webhook timestamps.
    pub webhook_tolerance_secs: u64,
}

impl Default for PayroofConfig {
    fn default() -> Self {
        Self {
            origin: "https://api.payroof.top".into(),
            project: "my-poker".into(),
            timeout_secs: 10,
            webhook_tolerance_secs: 300,
        }
    }
}

/// `[payout]` section (hot wallet worker).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PayoutConfig {
    /// Run the worker when a key is present.
    pub enabled: bool,
    /// Worker poll period.
    pub poll_interval_ms: u64,
    /// Fee cap in gwei; payouts wait when the network is pricier.
    pub max_fee_per_gas_gwei: Gwei,
    /// Priority fee in gwei.
    pub priority_fee_gwei: Gwei,
    /// Smallest gas limit of a native transfer; a higher `eth_estimateGas`
    /// result (plus 25%) is used instead, as on Arbitrum.
    pub native_gas_limit: u64,
    /// Smallest gas limit of an ERC-20 transfer (see `native_gas_limit`).
    pub erc20_gas_limit: u64,
    /// Broadcast-but-unconfirmed transactions allowed at once.
    pub max_pending: u32,
}

impl Default for PayoutConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_ms: 2000,
            max_fee_per_gas_gwei: Gwei::whole(500),
            priority_fee_gwei: Gwei::whole(1),
            native_gas_limit: 21_000,
            erc20_gas_limit: 100_000,
            max_pending: 16,
        }
    }
}

/// Longest delay `[withdrawals]` accepts: 30 days.
pub const MAX_WITHDRAWAL_DELAY_SECS: u64 = 30 * 24 * 3600;

/// `[withdrawals]` section: safeguards between a deposit and its withdrawal.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WithdrawalsConfig {
    /// Share of the deposited chips an account must put into real-money pots
    /// before they become withdrawable, in basis points (10000 = 100%, the
    /// deposit must be played through once); 0 disables the lock.
    pub playthrough_bps: u16,
    /// Seconds a new withdrawal stays cancellable before the payout worker may
    /// take it; 0 pays out as soon as the worker runs.
    pub delay_secs: u64,
    /// Seconds a payout address has to be known to the account before it is
    /// trusted: the first withdrawal to an address (or saving it as payout
    /// address) starts the clock, and withdrawals to it wait until it ran out
    /// (never less than `delay_secs`). 0 disables the extra wait.
    pub new_address_delay_secs: u64,
}

impl Default for WithdrawalsConfig {
    fn default() -> Self {
        Self {
            playthrough_bps: 10_000,
            delay_secs: 600,
            new_address_delay_secs: 86_400,
        }
    }
}

impl WithdrawalsConfig {
    /// Both safeguards off: withdrawals are free and paid out at once.
    pub fn off() -> Self {
        Self {
            playthrough_bps: 0,
            delay_secs: 0,
            new_address_delay_secs: 0,
        }
    }
}

impl PayroofConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if !valid_http_url(&self.origin) || self.origin.ends_with('/') {
            e.push(
                "payroof.origin",
                "must be an http(s) URL without trailing slash",
            );
        }
        let ok = !self.project.is_empty()
            && self
                .project
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
        if !ok || self.project == "." || self.project == ".." {
            e.push(
                "payroof.project",
                "must be non-empty and contain only [A-Za-z0-9._~-]",
            );
        }
        e.positive("payroof.timeout_secs", self.timeout_secs);
        e.positive(
            "payroof.webhook_tolerance_secs",
            self.webhook_tolerance_secs,
        );
    }
}

impl PayoutConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        e.positive("payout.poll_interval_ms", self.poll_interval_ms);
        if self.max_fee_per_gas_gwei.wei() == 0 {
            e.push("payout.max_fee_per_gas_gwei", "must be greater than 0");
        }
        if self.priority_fee_gwei > self.max_fee_per_gas_gwei {
            e.push(
                "payout.priority_fee_gwei",
                "must not exceed max_fee_per_gas_gwei",
            );
        }
        if self.native_gas_limit < 21_000 {
            e.push("payout.native_gas_limit", "must be at least 21000");
        }
        if self.erc20_gas_limit < 21_000 {
            e.push("payout.erc20_gas_limit", "must be at least 21000");
        }
        e.positive("payout.max_pending", self.max_pending.into());
    }
}

impl WithdrawalsConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if u64::from(self.playthrough_bps) > BASIS_POINTS {
            e.push("withdrawals.playthrough_bps", "must be at most 10000");
        }
        for (key, secs) in [
            ("withdrawals.delay_secs", self.delay_secs),
            (
                "withdrawals.new_address_delay_secs",
                self.new_address_delay_secs,
            ),
        ] {
            if secs > MAX_WITHDRAWAL_DELAY_SECS {
                e.push(key, "must be at most 2592000 (30 days)");
            }
        }
    }
}

/// Validates `[[chains]]`; gas caps fall back to `[payout]` defaults.
pub(super) fn validate_chains(chains: &[ChainConfig], payout: &PayoutConfig, e: &mut Errs) {
    let mut chain_ids = HashSet::new();
    for (i, c) in chains.iter().enumerate() {
        let k = |f: &str| format!("chains[{i}].{f}");
        e.positive(&k("id"), c.id);
        if !chain_ids.insert(c.id) {
            e.push(k("id"), format!("duplicate chain id {}", c.id));
        }
        if c.name
            .as_deref()
            .is_some_and(|n| n.trim().is_empty() || n.len() > 32 || n.chars().any(char::is_control))
        {
            e.push(k("name"), "must be 1 to 32 printable characters");
        }
        if !valid_http_url(&c.rpc_url) {
            e.push(k("rpc_url"), "must be an http:// or https:// URL");
        }
        if let Some(url) = &c.explorer_url
            && !is_https_origin(url)
        {
            e.push(
                k("explorer_url"),
                "must be an https origin such as https://etherscan.io (no path or trailing slash)",
            );
        }
        e.positive(&k("confirmations"), c.confirmations);
        e.positive(&k("rpc_timeout_secs"), c.rpc_timeout_secs);
        let (cap, tip) = (c.max_fee_per_gas(payout), c.priority_fee(payout));
        if cap == 0 {
            e.push(k("max_fee_per_gas_gwei"), "must be greater than 0");
        }
        if tip > cap {
            e.push(
                k("priority_fee_gwei"),
                "must not exceed max_fee_per_gas_gwei",
            );
        }
    }
}
