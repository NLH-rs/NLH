//! The in-memory [`Registry`] behind [`Games`], its loading from the store, and
//! the checks shared by every operation. See the [module documentation](super)
//! for the commit rule all operations follow.

use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicU64},
};

use uuid::Uuid;

use super::{
    GameError,
    fair_play::FairState,
    model::{CashDoc, CashEntry, Meta, TournamentDoc, TournamentEntry},
    seats::SeatIndex,
};
use crate::{
    config::{AssetConfig, CashPreset, Config},
    notify::Topic,
    poker::{
        TableTiming, TurnMark,
        cash::CashTable,
        tournament::{Phase, Tournament},
    },
    store::Store,
};

/// Snapshot kind of cash tables.
pub(super) const KIND_TABLE: &str = "table";
/// Snapshot kind of tournaments.
pub(super) const KIND_TOURNAMENT: &str = "tournament";

/// Every game in memory.
#[derive(Default)]
pub(super) struct Registry {
    pub cash: BTreeMap<Uuid, CashEntry>,
    /// Lazy public projection; the registry mutex also protects its initialization.
    pub catalog: OnceCell<super::catalog::CashCatalog>,
    pub tournaments: BTreeMap<Uuid, TournamentEntry>,
    pub draining: bool,
    /// Memory of the `[fair_play]` rules (not persisted).
    pub fair: FairState,
    /// Which games each player sits in (see [`super::seats`]); written only
    /// by [`Games::publish`] and the load.
    pub seats: SeatIndex,
}

impl Registry {
    pub(super) fn admit(&self) -> Result<(), GameError> {
        if self.draining {
            Err(GameError::Draining)
        } else {
            Ok(())
        }
    }

    fn active_play(&self) -> (usize, usize) {
        let cash_hands = self.cash.values().filter(|e| e.table.hand_live()).count();
        let tournaments = self
            .tournaments
            .values()
            .filter(|e| e.tournament.phase() == Phase::Running)
            .count();
        (cash_hands, tournaments)
    }
}

/// The game runtime. Create it with [`Games::load`].
pub struct Games {
    pub(super) store: Store,
    pub(super) cfg: Arc<Config>,
    pub(super) timing: TableTiming,
    pub(super) reg: Mutex<Registry>,
    /// Calls of [`Games::turns`] so far (diagnostics and benchmarks).
    pub(super) turn_lookups: AtomicU64,
}

impl std::fmt::Debug for Games {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Games")
    }
}

impl Games {
    /// Restores every game from its snapshot and verifies that each game's
    /// escrow equals the chips it holds (refusing to start otherwise). `now`
    /// starts the idle clock of empty tables.
    pub fn load(store: Store, cfg: Arc<Config>, now: u64) -> Result<Self, GameError> {
        let timing = timing_of(&cfg)?;
        let snapshots = store.with_read(|tx| tx.load_snapshots(None))?;
        let mut reg = Registry::default();
        for snap in snapshots {
            let id: Uuid = snap.id.parse().map_err(|_| {
                GameError::Internal(format!("snapshot id {:?} is not a uuid", snap.id))
            })?;
            let bad = |e: serde_json::Error| {
                GameError::Internal(format!("snapshot {} is unreadable: {e}", snap.id))
            };
            match snap.kind.as_str() {
                KIND_TABLE => {
                    let doc: CashDoc = serde_json::from_str(&snap.json).map_err(bad)?;
                    let mut entry = CashEntry {
                        id,
                        meta: doc.meta,
                        table: doc.table,
                        revision: snap.revision,
                        empty_since: None,
                        pending_hands: Vec::new(),
                    };
                    // Nothing has been played since the restart, so the table
                    // shows no result of the previous run.
                    entry.table.clear_finished_hand();
                    // An old snapshot cannot rule out prior owner decisions.
                    // Exclude only hands already in flight at the upgrade.
                    entry.meta.agent_only.get_or_insert_with(|| {
                        entry.table.live_players().map(|id| (id, false)).collect()
                    });
                    entry.settle(now);
                    reg.cash.insert(id, entry);
                }
                KIND_TOURNAMENT => {
                    let doc: TournamentDoc = serde_json::from_str(&snap.json).map_err(bad)?;
                    let mut entry = TournamentEntry {
                        id,
                        meta: doc.meta,
                        tournament: doc.tournament,
                        revision: snap.revision,
                        pending_hands: Vec::new(),
                    };
                    entry.tournament.clear_finished_hands();
                    entry.meta.agent_only.get_or_insert_with(|| {
                        entry
                            .tournament
                            .live_players()
                            .map(|id| (id, false))
                            .collect()
                    });
                    entry.tournament.stamp_tables(entry.revision);
                    reg.tournaments.insert(id, entry);
                }
                other => {
                    return Err(GameError::Internal(format!(
                        "snapshot {} has unknown kind {other:?}",
                        snap.id
                    )));
                }
            }
        }
        reg.seats = SeatIndex::build(reg.cash.values(), reg.tournaments.values());
        let games = Self {
            store,
            cfg,
            timing,
            reg: Mutex::new(reg),
            turn_lookups: AtomicU64::new(0),
        };
        games.verify_loaded()?;
        Ok(games)
    }

    fn verify_loaded(&self) -> Result<(), GameError> {
        let reg = self.lock();
        for e in reg.cash.values() {
            self.asset(&e.meta.asset).map_err(|_| {
                GameError::Internal(format!(
                    "table {} uses unconfigured asset {:?}",
                    e.id, e.meta.asset
                ))
            })?;
        }
        for e in reg.tournaments.values() {
            self.asset(&e.meta.asset).map_err(|_| {
                GameError::Internal(format!(
                    "tournament {} uses unconfigured asset {:?}",
                    e.id, e.meta.asset
                ))
            })?;
        }
        self.store.with_read(|tx| {
            for e in reg.cash.values() {
                tx.check_escrow(&e.id.to_string(), e.table.chips_in_play())?;
            }
            for e in reg.tournaments.values() {
                tx.check_escrow(&e.id.to_string(), e.tournament.chips_in_escrow())?;
            }
            Ok(())
        })?;
        Ok(())
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Registry> {
        // Mutations work on clones, so a panic never leaves a half-applied game.
        self.reg.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn asset(&self, id: &str) -> Result<&AssetConfig, GameError> {
        self.cfg
            .asset(id)
            .ok_or_else(|| GameError::Invalid(format!("unknown asset {id:?}")))
    }

    /// `(cash tables, tournaments)` currently in memory.
    pub fn counts(&self) -> (usize, usize) {
        let reg = self.lock();
        (reg.cash.len(), reg.tournaments.len())
    }

    /// Turns game admission and cash dealing off or on, serialized with all
    /// game mutations. Returns live cash hands and running tournaments.
    pub(crate) fn set_draining(&self, draining: bool) -> (usize, usize) {
        let mut reg = self.lock();
        reg.draining = draining;
        reg.active_play()
    }

    /// Live cash hands and running tournaments, from one registry snapshot.
    pub(crate) fn active_play(&self) -> (usize, usize) {
        self.lock().active_play()
    }

    // ---- validation helpers -----------------------------------------------

    pub(super) fn game_name(&self, raw: &str) -> Result<String, GameError> {
        let name = raw.trim();
        if name.is_empty()
            || name.len() > self.cfg.accounts.max_name_bytes
            || name.chars().any(char::is_control)
        {
            return Err(GameError::Invalid(format!(
                "name must be 1 to {} bytes without control characters",
                self.cfg.accounts.max_name_bytes
            )));
        }
        Ok(name.to_owned())
    }

    pub(super) fn check_table_capacity(&self, reg: &Registry) -> Result<(), GameError> {
        if reg.cash.len() >= self.cfg.games.max_tables {
            return Err(GameError::Capacity("tables"));
        }
        Ok(())
    }

    pub(super) fn check_owner_quota(&self, reg: &Registry, owner: Uuid) -> Result<(), GameError> {
        let tables = reg
            .cash
            .values()
            .filter(|e| e.meta.owner == Some(owner))
            .count();
        let tournaments = reg
            .tournaments
            .values()
            .filter(|e| e.meta.owner == Some(owner) && e.active())
            .count();
        if tables + tournaments >= self.cfg.games.max_games_per_account {
            return Err(GameError::Capacity("games per account"));
        }
        Ok(())
    }

    pub(super) fn new_cash_entry(
        &self,
        name: String,
        asset: &str,
        owner: Option<Uuid>,
        lobby: Option<String>,
        table: CashTable,
        now: u64,
    ) -> CashEntry {
        CashEntry {
            id: Uuid::new_v4(),
            meta: Meta {
                name,
                asset: asset.to_owned(),
                owner,
                lobby,
                created_at: now,
                names: BTreeMap::new(),
                ended_at: None,
                agents: BTreeSet::new(),
                latest_agent_keys: BTreeMap::new(),
                agent_only: Some(BTreeMap::new()),
                agent_keys: BTreeMap::new(),
            },
            table,
            revision: 1,
            empty_since: Some(now),
            pending_hands: Vec::new(),
        }
    }

    pub(super) fn new_tournament_entry(
        &self,
        name: String,
        asset: &str,
        owner: Option<Uuid>,
        lobby: Option<String>,
        mut tournament: Tournament,
        now: u64,
    ) -> TournamentEntry {
        set_tournament_inactivity_policy(&mut tournament, &self.cfg, &self.timing);
        TournamentEntry {
            id: Uuid::new_v4(),
            meta: Meta {
                name,
                asset: asset.to_owned(),
                owner,
                lobby,
                created_at: now,
                names: BTreeMap::new(),
                ended_at: None,
                agents: BTreeSet::new(),
                latest_agent_keys: BTreeMap::new(),
                agent_only: Some(BTreeMap::new()),
                agent_keys: BTreeMap::new(),
            },
            tournament,
            revision: 1,
            pending_hands: Vec::new(),
        }
    }

    pub(super) fn preset_entry(
        &self,
        preset: &CashPreset,
        now: u64,
    ) -> Result<CashEntry, GameError> {
        let table = CashTable::new(super::cash_config(preset, &self.cfg.rake)?)?;
        Ok(self.new_cash_entry(
            preset.name.clone(),
            &preset.asset,
            None,
            Some(preset.name.clone()),
            table,
            now,
        ))
    }
}

pub(super) fn check_turn_deadline(
    mark: Option<(Uuid, TurnMark)>,
    player: Uuid,
    now: u64,
    timing: &TableTiming,
) -> Result<(), GameError> {
    if let Some((actor, mark)) = mark
        && actor == player
        && now >= mark.since.saturating_add(timing.turn_timeout_ms)
    {
        return Err(GameError::TurnExpired);
    }
    Ok(())
}

/// Allow at least the normal wait for the next deal and its first turn.
fn set_tournament_inactivity_policy(
    tournament: &mut Tournament,
    cfg: &Config,
    timing: &TableTiming,
) {
    let next_turn_secs = timing
        .longest_pause(crate::poker::MAX_SEATS)
        .saturating_add(timing.turn_timeout_ms)
        .div_ceil(1000);
    tournament.set_inactivity_policy(cfg.tournaments.inactivity_timeout_secs.max(next_turn_secs));
}

/// Wake just the actor whose turn changed on this table.
pub(super) fn publish_turn(
    hub: &crate::notify::Hub,
    before: Option<(Uuid, TurnMark)>,
    after: Option<(Uuid, TurnMark)>,
) {
    if let Some((player, _)) = after
        && after != before
    {
        hub.publish(&Topic::Turn(player));
    }
}

/// Derives the pacing parameters from the configuration.
pub(super) fn timing_of(cfg: &Config) -> Result<TableTiming, GameError> {
    let turn_timeout_ms = cfg
        .games
        .turn_timeout_secs
        .checked_mul(1000)
        .ok_or_else(|| GameError::Invalid("games.turn_timeout_secs is too large".into()))?;
    let timing = TableTiming {
        turn_timeout_ms,
        hand_delay_ms: cfg.games.hand_delay_ms,
        showdown_delay_ms: cfg.games.showdown_delay_ms,
        showdown_pot_delay_ms: cfg.games.showdown_pot_delay_ms,
        max_missed_turns: cfg.games.max_missed_turns,
    };
    timing.validate()?;
    Ok(timing)
}
