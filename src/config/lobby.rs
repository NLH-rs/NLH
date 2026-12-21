//! `[lobby]`: preset cash games and tournament templates.

use std::collections::HashSet;

use serde::Deserialize;

use super::{AssetConfig, AssetKind, Config, Errs, MAX_CHIPS, MAX_ENTRANTS_LIMIT};
use crate::{
    games::ids,
    poker::{MAX_SEATS, engine::BASIS_POINTS, tournament::check_blind_schedule},
};

/// `start` mode of a tournament template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartMode {
    /// Start when `max_entrants` are registered.
    #[default]
    Full,
}

/// One `[[lobby.cash]]` preset.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CashPreset {
    /// Unique display name.
    pub name: String,
    /// Asset id.
    pub asset: String,
    /// Seats per table.
    pub seats: u8,
    /// Small blind in chips.
    pub small_blind: u64,
    /// Big blind in chips.
    pub big_blind: u64,
    /// Minimum buy-in.
    pub min_buy_in: u64,
    /// Maximum buy-in.
    pub max_buy_in: u64,
    /// Keep at least this many tables with a free seat.
    #[serde(default = "default_min_open")]
    pub min_open: u32,
    /// Rake in basis points for this preset instead of `rake.bps`.
    #[serde(default)]
    pub rake_bps: Option<u16>,
    /// Rake cap in big blinds for this preset instead of `rake.cap_big_blinds`
    /// (0 = no cap).
    #[serde(default)]
    pub rake_cap_big_blinds: Option<u64>,
}

fn default_min_open() -> u32 {
    1
}

/// One `[[lobby.tournaments]]` template.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TournamentTemplate {
    /// Unique display name.
    pub name: String,
    /// Asset id.
    pub asset: String,
    /// Entry fee in chips (the whole fee goes to the prize pool).
    pub entry_fee: u64,
    /// House fee in chips, charged on top of `entry_fee` ("100+10"); it
    /// becomes house revenue when the tournament starts.
    #[serde(default)]
    pub fee: u64,
    /// Fewest entrants the tournament needs (at least 2, at most
    /// `max_entrants`). Lobby tournaments have no owner and start only when
    /// full, so it does not change when they start; it is the lower bound that
    /// the engine configuration is validated against.
    pub min_entrants: u32,
    /// Maximum entrants; above 9 the tournament is multi-table.
    pub max_entrants: u32,
    /// Starting stack in chips.
    pub starting_stack: u64,
    /// Seconds per blind level.
    pub level_secs: u64,
    /// `[small, big]` pairs, one per level.
    pub blinds: Vec<[u64; 2]>,
    /// Prize shares in basis points, first place first; must sum to 10000.
    pub payouts_bps: Vec<u32>,
    /// Start rule.
    #[serde(default)]
    pub start: StartMode,
}

/// `[lobby]` section.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LobbyConfig {
    /// Cash table presets.
    pub cash: Vec<CashPreset>,
    /// Recurring tournament templates.
    pub tournaments: Vec<TournamentTemplate>,
}

impl LobbyConfig {
    /// The lobby of a config without `[lobby]`: one rake-free 6-max play-chip
    /// table when the room has the `play` asset, otherwise nothing.
    pub fn starter(assets: &[AssetConfig]) -> Self {
        let play = assets
            .iter()
            .any(|a| a.id == "play" && a.kind == AssetKind::Play);
        let cash = play.then(|| CashPreset {
            name: "Play 6-max 5/10".into(),
            asset: "play".into(),
            seats: 6,
            small_blind: 5,
            big_blind: 10,
            min_buy_in: 200,
            max_buy_in: 1000,
            min_open: default_min_open(),
            rake_bps: Some(0),
            rake_cap_big_blinds: Some(0),
        });
        Self {
            cash: cash.into_iter().collect(),
            tournaments: Vec::new(),
        }
    }
}

impl Config {
    pub(super) fn validate_lobby(&self, e: &mut Errs) {
        let mut names = HashSet::new();
        let mut game_ids = HashSet::new();
        for (i, c) in self.lobby.cash.iter().enumerate() {
            let before = e.len();
            let k = |f: &str| format!("lobby.cash[{i}].{f}");
            if c.name.trim().is_empty() {
                e.push(k("name"), "must not be empty");
            } else if !names.insert(c.name.as_str()) {
                e.push(k("name"), "duplicate name");
            } else {
                // The name doubles as the game's URL id (GET /v1/games/{id}).
                let id = ids::slug(&c.name);
                if id.is_empty() {
                    e.push(k("name"), "must contain a letter or digit");
                } else if ids::is_table_game_id(&id) {
                    e.push(
                        k("name"),
                        format!(
                            "its game id \"{id}\" looks like the id of a user-created game \
                             (…-N-N-Nmax-N-N); rename the preset"
                        ),
                    );
                } else if !game_ids.insert(id.clone()) {
                    e.push(
                        k("name"),
                        format!("its game id \"{id}\" is already taken by another preset"),
                    );
                }
            }
            if self.asset(&c.asset).is_none() {
                e.push(k("asset"), format!("unknown asset \"{}\"", c.asset));
            }
            if !(2..=MAX_SEATS).contains(&usize::from(c.seats)) {
                e.push(k("seats"), format!("must be between 2 and {MAX_SEATS}"));
            }
            e.positive(&k("small_blind"), c.small_blind);
            if c.big_blind <= c.small_blind {
                e.push(k("big_blind"), "must be greater than small_blind");
            }
            e.chips(&k("big_blind"), c.big_blind);
            if c.min_buy_in < c.big_blind {
                e.push(k("min_buy_in"), "must be at least big_blind");
            }
            if c.min_buy_in > c.max_buy_in {
                e.push(k("min_buy_in"), "must not exceed max_buy_in");
            }
            e.chips(&k("max_buy_in"), c.max_buy_in);
            if let Some(bps) = c.rake_bps
                && u64::from(bps) > BASIS_POINTS
            {
                e.push(k("rake_bps"), "must be at most 10000");
            }
            if e.len() == before
                && let Err(err) = crate::games::cash_config(c, &self.rake)
            {
                e.push(format!("lobby.cash[{i}]"), err.to_string());
            }
        }
        let open: u64 = self.lobby.cash.iter().map(|c| u64::from(c.min_open)).sum();
        if open > self.games.max_tables as u64 {
            e.push(
                "lobby.cash",
                "the sum of min_open must not exceed games.max_tables",
            );
        }
        if self.lobby.tournaments.len() > self.games.max_tournaments {
            e.push(
                "lobby.tournaments",
                "the number of templates must not exceed games.max_tournaments",
            );
        }
        let mut names = HashSet::new();
        for (i, t) in self.lobby.tournaments.iter().enumerate() {
            let before = e.len();
            let k = |f: &str| format!("lobby.tournaments[{i}].{f}");
            if t.name.trim().is_empty() {
                e.push(k("name"), "must not be empty");
            } else if !names.insert(t.name.as_str()) {
                e.push(k("name"), "duplicate name");
            }
            if self.asset(&t.asset).is_none() {
                e.push(k("asset"), format!("unknown asset \"{}\"", t.asset));
            }
            if t.min_entrants < 2 {
                e.push(k("min_entrants"), "must be at least 2");
            }
            if t.min_entrants > t.max_entrants {
                e.push(k("min_entrants"), "must not exceed max_entrants");
            }
            if t.max_entrants > MAX_ENTRANTS_LIMIT {
                e.push(
                    k("max_entrants"),
                    format!("must not exceed {MAX_ENTRANTS_LIMIT}"),
                );
            }
            e.positive(&k("starting_stack"), t.starting_stack);
            e.chips(&k("starting_stack"), t.starting_stack);
            e.positive(&k("level_secs"), t.level_secs);
            let pool = u128::from(t.entry_fee) * u128::from(t.max_entrants);
            if pool > u128::from(MAX_CHIPS) {
                e.push(
                    k("entry_fee"),
                    "entry_fee * max_entrants must not exceed i64::MAX",
                );
            }
            let buy_ins =
                (u128::from(t.entry_fee) + u128::from(t.fee)) * u128::from(t.max_entrants);
            if buy_ins > u128::from(MAX_CHIPS) {
                e.push(
                    k("fee"),
                    "(entry_fee + fee) * max_entrants must not exceed i64::MAX",
                );
            }
            let stacks = u128::from(t.starting_stack) * u128::from(t.max_entrants);
            if stacks > u128::from(MAX_CHIPS) {
                e.push(
                    k("starting_stack"),
                    "starting_stack * max_entrants must not exceed i64::MAX",
                );
            }
            // One validator for templates and API-created tournaments.
            if t.blinds.is_empty() {
                e.push(k("blinds"), "must contain at least one level");
            } else if let Err((level, reason)) = check_blind_schedule(&t.blinds) {
                e.push(format!("lobby.tournaments[{i}].blinds[{level}]"), reason);
            }
            if t.payouts_bps.is_empty() {
                e.push(k("payouts_bps"), "must contain at least one place");
            }
            if t.payouts_bps.contains(&0) {
                e.push(k("payouts_bps"), "every share must be greater than 0");
            }
            let sum: u64 = t.payouts_bps.iter().map(|b| u64::from(*b)).sum();
            if sum != 10_000 {
                e.push(k("payouts_bps"), format!("must sum to 10000 (got {sum})"));
            }
            if t.payouts_bps.len() as u64 > u64::from(t.max_entrants) {
                e.push(
                    k("payouts_bps"),
                    "must not have more places than max_entrants",
                );
            }
            if e.len() == before
                && let Err(err) = crate::games::tournament_config(t)
            {
                e.push(format!("lobby.tournaments[{i}]"), err.to_string());
            }
        }
    }
}
