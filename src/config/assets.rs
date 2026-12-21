//! `[[assets]]`: play chips, native coins and ERC-20 tokens.

use std::collections::HashSet;

use serde::Deserialize;

use super::{Config, DEFAULT_SLIP44, Errs, MAX_CHIPS};
use crate::chain::address;

/// Money mode for public game and hand statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Money {
    /// Play-money assets.
    Play,
    /// Real-money (on-chain) assets.
    Real,
}

impl Money {
    pub(crate) fn assets(self, config: &Config) -> Vec<String> {
        config
            .assets
            .iter()
            .filter(|a| (a.kind == AssetKind::Play) == (self == Self::Play))
            .map(|a| a.id.clone())
            .collect()
    }
}

/// Asset kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    /// Virtual chips, no chain.
    Play,
    /// Chain native coin (`slip44:<AssetConfig::slip44>`, 60 unless set).
    Native,
    /// ERC-20 token.
    Erc20,
}

impl AssetKind {
    /// Lowercase name as used in the config and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Native => "native",
            Self::Erc20 => "erc20",
        }
    }
}

/// `unit` may be written as a TOML integer or a decimal string (u128 range).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum UnitValue {
    /// TOML integer.
    Int(u64),
    /// Decimal string.
    Str(String),
}

impl UnitValue {
    /// Parses to a positive u128, or `None`.
    pub fn parse(&self) -> Option<u128> {
        let v = match self {
            Self::Int(n) => Some(u128::from(*n)),
            Self::Str(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
                s.parse::<u128>().ok()
            }
            Self::Str(_) => None,
        };
        v.filter(|v| *v > 0)
    }
}

/// One `[[assets]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetConfig {
    /// `[a-z0-9-]{1,16}`, unique.
    pub id: String,
    /// Asset kind.
    pub kind: AssetKind,
    /// Display symbol.
    pub symbol: String,
    /// Token decimals (native/erc20, informational for clients).
    #[serde(default)]
    pub decimals: Option<u8>,
    /// Base units per chip (native/erc20).
    #[serde(default)]
    pub unit: Option<UnitValue>,
    /// ERC-20 contract address.
    #[serde(default)]
    pub contract: Option<String>,
    /// EIP-155 id of the chain the asset lives on (required for native/erc20).
    #[serde(default)]
    pub chain: Option<u64>,
    /// SLIP-44 coin type of a native asset, used in its Payroof/CAIP-19 id
    /// (`eip155:<chain>/slip44:<n>`): 60 for ETH (the default), 966 for POL,
    /// 714 for BNB. Native assets only.
    #[serde(default)]
    pub slip44: Option<u32>,
    /// Chips credited once at account creation (play only).
    #[serde(default)]
    pub starting_balance: u64,
    /// Minimum chips per withdrawal.
    #[serde(default = "default_min_withdrawal")]
    pub min_withdrawal: u64,
    /// Maximum chips per withdrawal.
    #[serde(default = "default_max_withdrawal")]
    pub max_withdrawal: u64,
    /// Chips kept by the house per withdrawal.
    #[serde(default)]
    pub withdrawal_fee: u64,
}

fn default_min_withdrawal() -> u64 {
    1
}
fn default_max_withdrawal() -> u64 {
    MAX_CHIPS / 4
}

impl AssetConfig {
    /// Base units per chip; `0` for play assets or an invalid value.
    pub fn unit_value(&self) -> u128 {
        self.unit.as_ref().and_then(UnitValue::parse).unwrap_or(0)
    }

    /// Whether the asset lives on chain (can be deposited and withdrawn).
    pub fn is_onchain(&self) -> bool {
        matches!(self.kind, AssetKind::Native | AssetKind::Erc20)
    }

    /// Lowercase `0x` contract address for ERC-20 assets.
    pub fn contract_address(&self) -> Option<alloy_primitives::Address> {
        self.contract
            .as_deref()
            .and_then(|c| address::parse_address(c).ok())
    }

    /// SLIP-44 coin type of a native asset ([`DEFAULT_SLIP44`] unless set).
    pub fn slip44_code(&self) -> u32 {
        self.slip44.unwrap_or(DEFAULT_SLIP44)
    }

    /// Payroof/CAIP-19 asset identifier on the asset's chain.
    pub fn caip19(&self) -> Option<String> {
        let chain_id = self.chain?;
        match self.kind {
            AssetKind::Play => None,
            AssetKind::Native => Some(format!("eip155:{chain_id}/slip44:{}", self.slip44_code())),
            AssetKind::Erc20 => self
                .contract_address()
                .map(|a| format!("eip155:{chain_id}/erc20:{}", address::to_lower_hex(&a))),
        }
    }
}

pub(super) fn default_assets() -> Vec<AssetConfig> {
    vec![AssetConfig {
        id: "play".into(),
        kind: AssetKind::Play,
        symbol: "PLAY".into(),
        decimals: None,
        unit: None,
        contract: None,
        chain: None,
        slip44: None,
        starting_balance: 10_000,
        min_withdrawal: default_min_withdrawal(),
        max_withdrawal: default_max_withdrawal(),
        withdrawal_fee: 0,
    }]
}

pub(crate) fn valid_asset_id(id: &str) -> bool {
    (1..=16).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Config {
    pub(super) fn validate_assets(&self, e: &mut Errs) {
        if self.assets.is_empty() {
            e.push("assets", "at least one asset is required");
        }
        let mut ids = HashSet::new();
        let mut contracts = HashSet::new();
        let mut natives = HashSet::new();
        for (i, a) in self.assets.iter().enumerate() {
            let k = |f: &str| format!("assets[{i}].{f}");
            if !valid_asset_id(&a.id) {
                e.push(k("id"), "must match [a-z0-9-]{1,16}");
            } else if !ids.insert(a.id.as_str()) {
                e.push(k("id"), format!("duplicate asset id \"{}\"", a.id));
            }
            if a.symbol.is_empty() || a.symbol.len() > 12 || a.symbol.chars().any(char::is_control)
            {
                e.push(k("symbol"), "must be 1 to 12 printable characters");
            }
            match a.kind {
                AssetKind::Play => {
                    e.chips(&k("starting_balance"), a.starting_balance);
                    for (set, field) in [
                        (a.unit.is_some(), "unit"),
                        (a.contract.is_some(), "contract"),
                        (a.decimals.is_some(), "decimals"),
                        (a.chain.is_some(), "chain"),
                        (a.slip44.is_some(), "slip44"),
                    ] {
                        if set {
                            e.push(k(field), "not allowed for kind \"play\"");
                        }
                    }
                }
                AssetKind::Native | AssetKind::Erc20 => {
                    if a.starting_balance != 0 {
                        e.push(k("starting_balance"), "only allowed for kind \"play\"");
                    }
                    let unit = match &a.unit {
                        None => {
                            e.push(k("unit"), "is required (base units per chip)");
                            0
                        }
                        Some(u) => u.parse().unwrap_or_else(|| {
                            e.push(k("unit"), "must be a positive integer");
                            0
                        }),
                    };
                    match a.decimals {
                        None => e.push(k("decimals"), "is required"),
                        Some(d) if d > 36 => e.push(k("decimals"), "must be at most 36"),
                        Some(_) => {}
                    }
                    if a.min_withdrawal == 0 {
                        e.push(k("min_withdrawal"), "must be greater than 0");
                    }
                    e.chips(&k("max_withdrawal"), a.max_withdrawal);
                    if a.min_withdrawal > a.max_withdrawal {
                        e.push(k("min_withdrawal"), "must not exceed max_withdrawal");
                    }
                    e.chips(&k("withdrawal_fee"), a.withdrawal_fee);
                    if a.max_withdrawal
                        .checked_add(a.withdrawal_fee)
                        .is_none_or(|t| t > MAX_CHIPS)
                    {
                        e.push(
                            k("withdrawal_fee"),
                            "max_withdrawal + withdrawal_fee must not exceed i64::MAX",
                        );
                    }
                    if unit > 0 && u128::from(a.max_withdrawal).checked_mul(unit).is_none() {
                        e.push(k("unit"), "max_withdrawal * unit overflows 128 bits");
                    }
                    match a.chain {
                        None => e.push(k("chain"), "is required for kind \"native\" and \"erc20\""),
                        Some(id) if self.chain(id).is_none() => {
                            e.push(k("chain"), format!("unknown chain {id}"));
                        }
                        Some(_) => {}
                    }
                    if a.kind == AssetKind::Native {
                        if !natives.insert(a.chain) {
                            e.push(k("kind"), "only one native asset per chain is allowed");
                        }
                        if a.contract.is_some() {
                            e.push(k("contract"), "not allowed for kind \"native\"");
                        }
                    } else {
                        if a.slip44.is_some() {
                            e.push(k("slip44"), "only allowed for kind \"native\"");
                        }
                        match a.contract.as_deref().map(address::parse_address) {
                            None => e.push(k("contract"), "is required for kind \"erc20\""),
                            Some(Err(err)) => e.push(k("contract"), err.to_string()),
                            Some(Ok(addr)) => {
                                if !contracts.insert((a.chain, addr)) {
                                    e.push(k("contract"), "duplicate contract address");
                                }
                            }
                        }
                    }
                }
            }
        }
        if self.has_onchain_assets() {
            if self.chains.is_empty() {
                e.push(
                    "chains",
                    "at least one [[chains]] entry is required when a native or erc20 asset is configured",
                );
            }
            if self.payroof.is_none() {
                e.push(
                    "payroof",
                    "section is required when a native or erc20 asset is configured",
                );
            }
        }
    }
}
