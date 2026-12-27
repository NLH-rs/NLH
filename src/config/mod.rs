//! Server configuration (`nlh.toml`) and secrets.
//!
//! The schema is documented key by key in `nlh.example.toml`. Parsing is strict
//! (`deny_unknown_fields` everywhere); [`Config::validate`] performs semantic and
//! cross-section checks and reports every problem with the offending key, e.g.
//! `assets[1].unit: must be a positive integer`.
//!
//! Secrets never live in the file: [`Secrets::load`] reads them from the
//! environment (`NAME`) or from a file named by `NAME_FILE` (Docker secrets).
//!
//! # Modules
//! Each `nlh.toml` section lives in its own module next to its validation:
//! * `server`: `[server]`, `[database]`, `[websocket]` and origin checks.
//! * `accounts`: `[accounts]`, `[altcha]`, `[referrals]`.
//! * `games`: `[games]`, `[fair_play]`, `[rake]`, `[tournaments]`, `[history]`.
//! * `chain`: `[[chains]]`, `[payroof]`, `[payout]`, `[withdrawals]`.
//! * `assets`, `lobby`, `prices`, `room`, `voice`, `oauth`: the remaining sections.
//! * `secrets`: environment and file-based secrets.
//! * `error` and `validation`: error types and the shared validation helpers.

mod accounts;
mod assets;
mod chain;
mod error;
mod games;
mod lobby;
mod oauth;
mod prices;
mod room;
mod secrets;
mod server;
#[cfg(test)]
mod tests;
mod validation;
mod voice;

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::chain::address;
pub use accounts::{
    ALTCHA_EXPIRES_SECS, ALTCHA_MAX_NUMBER, ALTCHA_MAX_PENDING_LIMIT, ALTCHA_MIN_NUMBER,
    AccountsConfig, AltchaConfig, ReferralsConfig,
};
use assets::default_assets;
pub(crate) use assets::valid_asset_id;
pub use assets::{AssetConfig, AssetKind, Money, UnitValue};
pub use chain::{
    ChainConfig, Gwei, MAX_WITHDRAWAL_DELAY_SECS, PayoutConfig, PayroofConfig, WithdrawalsConfig,
};
pub use error::{ConfigError, ConfigErrors, LoadError};
pub use games::{
    FairPlayConfig, GamesConfig, HistoryConfig, MIN_REVEAL_AFTER_SECS, RakeConfig,
    TournamentsConfig,
};
pub use lobby::{CashPreset, LobbyConfig, StartMode, TournamentTemplate};
pub use oauth::OauthConfig;
pub use prices::{PriceSource, PricesConfig};
pub(crate) use room::FELTS;
pub use room::{
    ASSET_PREFIX, Avatars, Color, Paint, RoomArt, RoomAsset, RoomAssets, RoomAvatars, RoomConfig,
    RoomFont, RoomLayout, RoomLink, RoomLocale, RoomPrints, RoomTheme, Table,
};
pub use secrets::{
    ADMIN_TOKEN_MIN_BYTES, ALTCHA_KEY_MIN_BYTES, ENV_ADMIN_TOKEN, ENV_ALTCHA_HMAC_KEY,
    ENV_PAYOUT_PRIVATE_KEY, ENV_PAYROOF_TOKEN, ENV_PAYROOF_WEBHOOK_SECRET, Secret, Secrets,
    read_secret,
};
pub use server::{
    DatabaseConfig, IpNet, LogFormat, OFFICIAL_CLIENT_ORIGINS, ServerConfig, WebRouting,
    WebsocketConfig,
};
use validation::Errs;
pub use voice::VoiceConfig;

/// Largest value stored in a SQLite `INTEGER` column; every chip amount obeys it.
pub const MAX_CHIPS: u64 = i64::MAX as u64;
/// SLIP-44 coin type of ETH, the default of a native asset.
pub const DEFAULT_SLIP44: u32 = 60;
/// Upper bound for tournament entrants.
pub const MAX_ENTRANTS_LIMIT: u32 = 10_000;
/// Default config file name used when no path is given and the file exists.
pub const DEFAULT_CONFIG_FILE: &str = "nlh.toml";

/// Environment variable naming the config file.
pub const ENV_CONFIG: &str = "NLH_CONFIG";
/// Environment variable overriding `server.bind`.
pub const ENV_BIND: &str = "NLH_BIND";
/// Environment variable overriding `voice.public_addr` (which turns voice on).
pub const ENV_VOICE_PUBLIC_ADDR: &str = "NLH_VOICE_PUBLIC_ADDR";

/// Whole `nlh.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// `[server]`.
    pub server: ServerConfig,
    /// `[database]`.
    pub database: DatabaseConfig,
    /// `[accounts]`.
    pub accounts: AccountsConfig,
    /// `[referrals]`.
    pub referrals: ReferralsConfig,
    /// `[games]`.
    pub games: GamesConfig,
    /// `[fair_play]`.
    pub fair_play: FairPlayConfig,
    /// `[rake]`.
    pub rake: RakeConfig,
    /// `[tournaments]`.
    pub tournaments: TournamentsConfig,
    /// `[websocket]`.
    pub websocket: WebsocketConfig,
    /// `[altcha]`.
    pub altcha: AltchaConfig,
    /// `[history]`.
    pub history: HistoryConfig,
    /// `[[chains]]`, at least one with native/erc20 assets.
    pub chains: Vec<ChainConfig>,
    /// `[payroof]`, required with native/erc20 assets.
    pub payroof: Option<PayroofConfig>,
    /// `[payout]`.
    pub payout: PayoutConfig,
    /// `[withdrawals]`.
    pub withdrawals: WithdrawalsConfig,
    /// `[[assets]]`; defaults to a single `play` asset when absent.
    #[serde(default = "default_assets")]
    pub assets: Vec<AssetConfig>,
    /// `[prices]`: optional display-only USD quotes.
    pub prices: PricesConfig,
    /// `[lobby]`.
    pub lobby: LobbyConfig,
    /// `[room]`: the room's name, logo and look in the web client.
    pub room: RoomConfig,
    /// `[voice]`: table voice and video chat through the SFU.
    pub voice: VoiceConfig,
    /// `[oauth]`: OAuth 2.1 for MCP clients.
    pub oauth: OauthConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            database: DatabaseConfig::default(),
            accounts: AccountsConfig::default(),
            referrals: ReferralsConfig::default(),
            games: GamesConfig::default(),
            fair_play: FairPlayConfig::default(),
            rake: RakeConfig::default(),
            tournaments: TournamentsConfig::default(),
            websocket: WebsocketConfig::default(),
            altcha: AltchaConfig::default(),
            history: HistoryConfig::default(),
            chains: Vec::new(),
            payroof: None,
            payout: PayoutConfig::default(),
            withdrawals: WithdrawalsConfig::default(),
            assets: default_assets(),
            prices: PricesConfig::default(),
            lobby: LobbyConfig::starter(&default_assets()),
            room: RoomConfig::default(),
            voice: VoiceConfig::default(),
            oauth: OauthConfig::default(),
        }
    }
}

impl Config {
    /// Parses TOML (strict) and normalizes contract addresses to lowercase.
    /// Does not validate; call [`Config::validate`].
    ///
    /// Without a `[lobby]` table the room gets [`LobbyConfig::starter`], so a
    /// fresh server has a table to sit at; any `[lobby]` (even empty) opts out.
    pub fn from_toml_str(text: &str) -> Result<Self, LoadError> {
        let parse = |e: toml::de::Error| LoadError::Parse(e.to_string());
        let mut table: toml::Table = toml::from_str(text).map_err(parse)?;
        let has_lobby = table.contains_key("lobby");
        let mut cfg: Self = toml::from_str(text).map_err(parse)?;
        // Parsed once more over its look; the first pass places errors in the text.
        if cfg.room.look.is_some()
            && let Some(toml::Value::Table(room)) = table.remove("room")
        {
            cfg.room = RoomConfig::from_table(room).map_err(parse)?;
        }
        if !has_lobby {
            cfg.lobby = LobbyConfig::starter(&cfg.assets);
        }
        cfg.normalize();
        Ok(cfg)
    }

    fn normalize(&mut self) {
        for a in &mut self.assets {
            if let Some(c) = a.contract.as_mut()
                && let Ok(addr) = address::parse_address(c)
            {
                *c = address::to_lower_hex(&addr);
            }
        }
    }

    /// Resolves and loads the configuration.
    ///
    /// Precedence for the file: `cli_path`, env `NLH_CONFIG`, `nlh.toml` if it
    /// exists, else built-in defaults. `NLH_BIND` overrides `server.bind` and
    /// `NLH_VOICE_PUBLIC_ADDR` overrides `voice.public_addr`.
    /// The result is validated.
    pub fn load(
        cli_path: Option<&Path>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, LoadError> {
        let path = cli_path
            .map(Path::to_path_buf)
            .or_else(|| env(ENV_CONFIG).filter(|s| !s.is_empty()).map(PathBuf::from))
            .or_else(|| {
                let p = PathBuf::from(DEFAULT_CONFIG_FILE);
                p.exists().then_some(p)
            });
        let mut cfg = match path {
            Some(p) => {
                let text = fs::read_to_string(&p).map_err(|source| LoadError::Read {
                    path: p.clone(),
                    source,
                })?;
                let mut cfg = Self::from_toml_str(&text)?;
                cfg.room
                    .load_assets(p.parent().unwrap_or(Path::new("")))
                    .map_err(|message| {
                        ConfigErrors(vec![ConfigError {
                            key: "room.assets".into(),
                            message,
                        }])
                    })?;
                cfg
            }
            None => Self::default(),
        };
        if let Some(bind) = env(ENV_BIND).filter(|s| !s.is_empty()) {
            cfg.server.bind = bind;
        }
        if let Some(addr) = env(ENV_VOICE_PUBLIC_ADDR).filter(|s| !s.trim().is_empty()) {
            cfg.voice.public_addr = Some(addr.trim().parse().map_err(|_| {
                LoadError::Parse(format!(
                    "{ENV_VOICE_PUBLIC_ADDR} must be an IP address and UDP port such as 203.0.113.7:3478"
                ))
            })?);
        }
        cfg.validate()?;
        Ok(cfg)
    }

    /// Looks an asset up by id.
    pub fn asset(&self, id: &str) -> Option<&AssetConfig> {
        self.assets.iter().find(|a| a.id == id)
    }

    /// A configured chain by EIP-155 id.
    pub fn chain(&self, id: u64) -> Option<&ChainConfig> {
        self.chains.iter().find(|c| c.id == id)
    }

    /// A configured chain by CAIP-2 id (`eip155:<id>`).
    pub fn chain_by_caip2(&self, caip2: &str) -> Option<&ChainConfig> {
        self.chains.iter().find(|c| c.caip2() == caip2)
    }

    /// The chain of an on-chain asset.
    pub fn asset_chain(&self, asset: &AssetConfig) -> Option<&ChainConfig> {
        asset.chain.and_then(|id| self.chain(id))
    }

    /// Whether any native/erc20 asset is configured.
    pub fn has_onchain_assets(&self) -> bool {
        self.assets.iter().any(AssetConfig::is_onchain)
    }

    /// Checks every key and cross-section constraint; collects all problems.
    pub fn validate(&self) -> Result<(), ConfigErrors> {
        let mut e = Errs::default();
        self.server.validate(&mut e);
        self.database.validate(&mut e);
        self.accounts.validate(&mut e);
        self.games.validate(&mut e);
        self.fair_play.validate(&mut e);
        self.referrals.validate(&mut e);
        self.rake.validate(&mut e);
        self.tournaments.validate(&mut e);
        self.altcha.validate(&mut e);
        self.history.validate(&mut e);
        self.websocket.validate(&mut e);
        chain::validate_chains(&self.chains, &self.payout, &mut e);
        if let Some(payroof) = &self.payroof {
            payroof.validate(&mut e);
        }
        self.payout.validate(&mut e);
        self.withdrawals.validate(&mut e);
        self.validate_assets(&mut e);
        self.prices.validate(self, &mut e);
        self.validate_lobby(&mut e);
        self.room.validate(&mut e);
        self.voice.validate(&mut e);
        self.oauth.validate(&self.server, &mut e);
        e.into_result()
    }
}
