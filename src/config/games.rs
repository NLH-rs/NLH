//! `[games]`, `[fair_play]`, `[rake]`, `[tournaments]` and `[history]`.

use serde::Deserialize;

use super::Errs;
use crate::poker::{
    RuleError,
    engine::{BASIS_POINTS, Rake},
    tournament::DEFAULT_INACTIVITY_TIMEOUT_SECS,
};

/// Smallest `history.reveal_after_secs`.
pub const MIN_REVEAL_AFTER_SECS: u64 = 60;

/// `[history]` section: who may see the hole cards of finished hands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    /// Seconds after a hand (a tournament hand: after its tournament
    /// finished) before its folded and mucked cards become public.
    pub reveal_after_secs: u64,
    /// `false` keeps folded and mucked cards private for good: only the
    /// player and cards shown at showdown are ever visible.
    pub reveal_hole_cards: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            reveal_after_secs: 86_400,
            reveal_hole_cards: true,
        }
    }
}

/// `[games]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GamesConfig {
    /// Maximum cash tables (user created and lobby).
    pub max_tables: usize,
    /// Maximum tournaments.
    pub max_tournaments: usize,
    /// Seconds a player has to act.
    pub turn_timeout_secs: u64,
    /// Pause between hands when the finished hand had no showdown (everybody
    /// else folded). The result stays on show for this long.
    pub hand_delay_ms: u64,
    /// The same pause after a hand that went to a showdown, so the players can
    /// see who won with what. Not shorter than `hand_delay_ms`.
    pub showdown_delay_ms: u64,
    /// Added to `showdown_delay_ms` for every awarded pot beyond the first.
    pub showdown_pot_delay_ms: u64,
    /// Consecutive timeouts before a cash seat is removed.
    pub max_missed_turns: u32,
    /// Background driver period.
    pub tick_ms: u64,
    /// Seconds an empty user-created or surplus lobby table lingers before it is removed.
    pub idle_table_secs: u64,
    /// Seconds a finished or cancelled tournament stays visible before it is closed.
    pub finished_retention_secs: u64,
    /// Most tables plus active tournaments one account may own at a time.
    pub max_games_per_account: usize,
}

impl Default for GamesConfig {
    fn default() -> Self {
        Self {
            max_tables: 1000,
            max_tournaments: 200,
            turn_timeout_secs: 30,
            hand_delay_ms: 1500,
            showdown_delay_ms: 5000,
            showdown_pot_delay_ms: 1000,
            max_missed_turns: 2,
            tick_ms: 250,
            idle_table_secs: 600,
            finished_retention_secs: 3600,
            max_games_per_account: 5,
        }
    }
}

/// `[fair_play]` section: server-side measures against collusion and abuse.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FairPlayConfig {
    /// Most cash tables one account may be seated at concurrently.
    pub max_cash_tables: u32,
    /// Seconds after cashing out of a game during which rejoining it requires
    /// at least the chips left with (anti-ratholing); 0 disables.
    pub rathole_secs: u64,
    /// Refuse two accounts from the same client address at one cash table or
    /// tournament.
    pub one_address_per_table: bool,
}

impl Default for FairPlayConfig {
    fn default() -> Self {
        Self {
            max_cash_tables: 4,
            rathole_secs: 3600,
            one_address_per_table: false,
        }
    }
}

/// `[rake]` section: the house policy for cash games. Lobby presets may
/// override `bps` and the cap; user-created tables always get these values.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RakeConfig {
    /// Share of the pot taken, in basis points (500 = 5%); 0 disables the rake.
    pub bps: u16,
    /// Most the house takes from one hand, in big blinds (cap = this times the
    /// table's big blind); 0 means no cap.
    pub cap_big_blinds: u64,
    /// Take nothing from hands that end before the flop.
    pub no_flop_no_drop: bool,
}

impl Default for RakeConfig {
    fn default() -> Self {
        Self {
            bps: 500,
            cap_big_blinds: 3,
            no_flop_no_drop: true,
        }
    }
}

impl RakeConfig {
    /// The engine policy for a table with `big_blind`; `bps` and
    /// `cap_big_blinds` replace the defaults when given (lobby presets).
    pub fn policy(
        &self,
        big_blind: u64,
        bps: Option<u16>,
        cap_big_blinds: Option<u64>,
    ) -> Result<Rake, RuleError> {
        let cap = cap_big_blinds
            .unwrap_or(self.cap_big_blinds)
            .checked_mul(big_blind)
            .ok_or(RuleError::InvalidConfig(
                "rake cap (cap_big_blinds * big_blind) must fit i64",
            ))?;
        let rake = Rake {
            bps: bps.unwrap_or(self.bps),
            cap,
            no_flop_no_drop: self.no_flop_no_drop,
        };
        rake.validate()?;
        Ok(rake)
    }
}

/// `[tournaments]` section: house policy. Lobby templates state their own fee.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TournamentsConfig {
    /// House fee as basis points of the entry fee (1000 = "100+10"); the fee is
    /// rounded down and charged on top of the entry fee.
    pub fee_bps: u32,
    /// Seconds without an accepted player action before new deals pause and
    /// the remaining prizes are split once there are no live hands.
    pub inactivity_timeout_secs: u64,
}

impl Default for TournamentsConfig {
    fn default() -> Self {
        Self {
            fee_bps: 1000,
            inactivity_timeout_secs: DEFAULT_INACTIVITY_TIMEOUT_SECS,
        }
    }
}

impl TournamentsConfig {
    /// House fee for an API-created tournament: `floor(entry_fee * fee_bps / 10000)`.
    pub fn fee_for(&self, entry_fee: u64) -> u64 {
        let fee = u128::from(entry_fee) * u128::from(self.fee_bps) / u128::from(BASIS_POINTS);
        // fee_bps is validated to be at most 10000, so the fee never exceeds the entry fee.
        u64::try_from(fee).unwrap_or(u64::MAX)
    }
}

impl GamesConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        e.positive("games.max_tables", self.max_tables as u64);
        e.positive("games.max_tournaments", self.max_tournaments as u64);
        e.positive("games.turn_timeout_secs", self.turn_timeout_secs);
        if self.showdown_delay_ms < self.hand_delay_ms {
            e.push(
                "games.showdown_delay_ms",
                "must not be shorter than games.hand_delay_ms",
            );
        }
        e.positive("games.max_missed_turns", self.max_missed_turns.into());
        e.positive("games.tick_ms", self.tick_ms);
        e.positive("games.idle_table_secs", self.idle_table_secs);
        e.positive(
            "games.finished_retention_secs",
            self.finished_retention_secs,
        );
        e.positive(
            "games.max_games_per_account",
            self.max_games_per_account as u64,
        );
    }
}

impl FairPlayConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        e.positive("fair_play.max_cash_tables", self.max_cash_tables.into());
    }
}

impl RakeConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if u64::from(self.bps) > BASIS_POINTS {
            e.push("rake.bps", "must be at most 10000");
        }
    }
}

impl TournamentsConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if u64::from(self.fee_bps) > BASIS_POINTS {
            e.push("tournaments.fee_bps", "must be at most 10000");
        }
        e.positive(
            "tournaments.inactivity_timeout_secs",
            self.inactivity_timeout_secs,
        );
    }
}

impl HistoryConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if self.reveal_after_secs < MIN_REVEAL_AFTER_SECS {
            e.push(
                "history.reveal_after_secs",
                format!("must be at least {MIN_REVEAL_AFTER_SECS}"),
            );
        }
    }
}
