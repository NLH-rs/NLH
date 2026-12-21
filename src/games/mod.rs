//! Game runtime: the in-memory registry of cash tables and tournaments, kept
//! consistent with the database.
//!
//! # Atomic commit rule
//! Every mutation (a player request or a driver tick) follows one pattern:
//! 1. lock the registry (a plain mutex, never held across an `.await`);
//! 2. clone the affected game(s) and run the pure rules on the clones;
//! 3. in **one** `store.with_tx`: apply the ledger movements (buy-in debits,
//!    cash-outs through `game_cash_out` so auto-withdraw applies, refunds
//!    through `game_credit`, tournament prizes), upsert the snapshot with a
//!    bumped revision and verify `escrow == chips held by the game`;
//! 4. only after the commit succeeded, swap the clones into the registry.
//!
//! On any error the registry still holds the previous state, so memory never
//! runs ahead of the database.
//!
//! All methods are synchronous and may block on SQLite; async callers go
//! through `spawn_blocking` (see [`crate::api::AppState`]). Time is explicit
//! (`now` in Unix milliseconds, from [`crate::Clock`]) so tests can drive the
//! driver deterministically with [`Games::tick`].
//!
//! # Modules
//! * `model`: persisted documents and API view types.
//! * `registry`: [`Games`], its in-memory registry, loading and shared checks.
//! * `commit`: the atomic commit of ledger movements and snapshots.
//! * `cash`, `tournaments`: the player-facing operations of each game type.
//! * `views`: a player's games and turns, and table/tournament details.
//! * `seats`: the player -> games index behind `turns`.
//! * `ids`: stable URL-safe ids of the cash games.
//! * `fair_play`: in-memory state and rules of the `[fair_play]` measures.
//! * `driver`: [`Games::tick`], lobby maintenance and the background loop.

mod cash;
mod catalog;
mod commit;
mod discovery;
mod driver;
mod fair_play;
pub mod ids;
mod model;
mod registry;
mod seats;
mod tournaments;
mod views;
mod voice;

pub(crate) use discovery::{Discovery, DiscoveryPage, SpectatorMoney, TournamentWatch};
pub use driver::{TickReport, run_driver};
pub use model::{
    ActionRequest, BuyInRange, Control, CreateTable, CreateTournament, GameInfo, PlayerGames,
    PlayerTable, PlayerTournament, QuickSeat, Seating, TableDetail, TableInfo, TournamentDetail,
    TournamentInfo, TournamentTableDetail, Turn, TurnKind, TurnView, Turns,
};
pub use registry::Games;
pub use voice::VoiceRoom;

use crate::{
    config::{CashPreset, RakeConfig, TournamentTemplate},
    poker::{RuleError, cash::CashConfig, tournament::TournamentConfig},
    store::StoreError,
};

/// Why a game operation failed. The API layer maps these onto HTTP statuses.
#[derive(Debug, thiserror::Error)]
pub enum GameError {
    /// New play is paused for an operator-controlled deploy.
    #[error("the room is draining for maintenance")]
    Draining,
    /// The poker rules rejected the operation.
    #[error("{0}")]
    Rule(#[from] RuleError),
    /// The database rejected the operation (insufficient funds, I/O, ...).
    #[error("{0}")]
    Store(#[from] StoreError),
    /// No such table, tournament or preset.
    #[error("{0} not found")]
    NotFound(&'static str),
    /// The caller is not allowed to do this (not the owner, ...).
    #[error("{0}")]
    Forbidden(&'static str),
    /// The request was built from an outdated view of the game.
    #[error("stale revision: the game is at revision {current}, the request used {given}")]
    Stale {
        /// Revision the game has now.
        current: u64,
        /// Revision the caller sent.
        given: u64,
    },
    /// The driver has not yet advanced the expired turn.
    #[error("the turn deadline has passed")]
    TurnExpired,
    /// A configured capacity is exhausted.
    #[error("capacity reached: {0}")]
    Capacity(&'static str),
    /// The buy-in is outside what this player may bring; the text names the
    /// allowed range (it differs from the table's own for a player who
    /// recently cashed out, see `[fair_play] rathole_secs`).
    #[error("{0}")]
    BuyInOutOfRange(String),
    /// The request is well-formed but not acceptable.
    #[error("{0}")]
    Invalid(String),
    /// The request conflicts with the current state.
    #[error("{0}")]
    Conflict(String),
    /// Something that should not happen (serialization of own state, ...).
    #[error("internal error: {0}")]
    Internal(String),
}

/// Engine parameters of a `[[lobby.cash]]` preset; the preset's rake
/// overrides fall back to the `[rake]` defaults.
pub fn cash_config(preset: &CashPreset, rake: &RakeConfig) -> Result<CashConfig, RuleError> {
    let config = CashConfig {
        seats: usize::from(preset.seats),
        small_blind: preset.small_blind,
        big_blind: preset.big_blind,
        min_buy_in: preset.min_buy_in,
        max_buy_in: preset.max_buy_in,
        rake: rake.policy(
            preset.big_blind,
            preset.rake_bps,
            preset.rake_cap_big_blinds,
        )?,
    };
    config.validate()?;
    Ok(config)
}

/// Engine parameters of a `[[lobby.tournaments]]` template.
pub fn tournament_config(template: &TournamentTemplate) -> Result<TournamentConfig, RuleError> {
    let payouts_bps = template
        .payouts_bps
        .iter()
        .map(|&bps| u16::try_from(bps))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| RuleError::InvalidConfig("payouts_bps shares must be at most 10000"))?;
    let config = TournamentConfig {
        entry_fee: template.entry_fee,
        fee: template.fee,
        min_entrants: usize::try_from(template.min_entrants)
            .map_err(|_| RuleError::InvalidConfig("min_entrants out of range"))?,
        max_entrants: usize::try_from(template.max_entrants)
            .map_err(|_| RuleError::InvalidConfig("max_entrants out of range"))?,
        starting_stack: template.starting_stack,
        level_secs: template.level_secs,
        blinds: template.blinds.clone(),
        payouts_bps,
    };
    config.validate()?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn example_lobby_converts_to_valid_engine_configs() {
        let cfg = Config::from_toml_str(include_str!("../testdata/anvil.toml")).expect("example");
        for preset in &cfg.lobby.cash {
            let c = cash_config(preset, &cfg.rake).expect("preset");
            assert_eq!(c.seats, usize::from(preset.seats));
        }
        for template in &cfg.lobby.tournaments {
            let t = tournament_config(template).expect("template");
            assert_eq!(
                t.payouts_bps.iter().map(|&b| u32::from(b)).sum::<u32>(),
                10_000
            );
        }
    }

    #[test]
    fn conversions_reject_what_the_engine_rejects() {
        let cfg = Config::from_toml_str(include_str!("../testdata/anvil.toml")).expect("example");
        let mut preset = cfg.lobby.cash[0].clone();
        preset.big_blind = preset.small_blind;
        assert!(cash_config(&preset, &cfg.rake).is_err());
        let mut template = cfg.lobby.tournaments[0].clone();
        template.payouts_bps = vec![70_000];
        assert!(tournament_config(&template).is_err());
    }
}
