//! Persisted documents, in-memory entries and the JSON shapes of the API.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::poker::{
    cash::{CashConfig, CashTable, CashView},
    engine::{Action, Rake},
    tournament::{
        Phase, Tournament, TournamentConfig, TournamentSummary, TournamentTableView, TournamentView,
    },
};

/// Descriptive data shared by cash tables and tournaments; stored inside the
/// snapshot next to the rules state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Meta {
    pub name: String,
    pub asset: String,
    /// Creating account; `None` for tables the lobby opened.
    pub owner: Option<Uuid>,
    /// Name of the `[[lobby.cash]]` preset / `[[lobby.tournaments]]` template
    /// that opened this game.
    pub lobby: Option<String>,
    pub created_at: u64,
    /// Display names of the players in the game (for clients).
    #[serde(default)]
    pub names: BTreeMap<Uuid, String>,
    /// When a tournament finished or was cancelled (Unix ms).
    #[serde(default)]
    pub ended_at: Option<u64>,
}

/// Snapshot document of a cash table (written by reference).
#[derive(Serialize)]
pub(super) struct CashDocRef<'a> {
    pub meta: &'a Meta,
    pub table: &'a CashTable,
}

/// Snapshot document of a cash table (read back at startup).
#[derive(Deserialize)]
pub(super) struct CashDoc {
    pub meta: Meta,
    pub table: CashTable,
}

/// Snapshot document of a tournament (written by reference).
#[derive(Serialize)]
pub(super) struct TournamentDocRef<'a> {
    pub meta: &'a Meta,
    pub tournament: &'a Tournament,
}

/// Snapshot document of a tournament (read back at startup).
#[derive(Deserialize)]
pub(super) struct TournamentDoc {
    pub meta: Meta,
    pub tournament: Tournament,
}

/// A cash table in the registry.
#[derive(Clone, Debug)]
pub(super) struct CashEntry {
    pub id: Uuid,
    pub meta: Meta,
    pub table: CashTable,
    /// Committed revision (the snapshot's).
    pub revision: u64,
    /// Since when nobody sits here (runtime only; reset on restart).
    pub empty_since: Option<u64>,
}

/// A tournament in the registry.
#[derive(Clone, Debug)]
pub(super) struct TournamentEntry {
    pub id: Uuid,
    pub meta: Meta,
    pub tournament: Tournament,
    pub revision: u64,
}

impl CashEntry {
    /// Forgets the names of players who left and refreshes the idle marker.
    pub fn settle(&mut self, now: u64) {
        let table = &self.table;
        self.meta.names.retain(|player, _| table.contains(*player));
        self.empty_since = if self.table.is_empty() {
            self.empty_since.or(Some(now))
        } else {
            None
        };
    }
}

impl TournamentEntry {
    /// Marks the end time once the tournament is over.
    pub fn settle(&mut self, now: u64) {
        if matches!(self.tournament.phase(), Phase::Finished | Phase::Cancelled) {
            self.meta.ended_at.get_or_insert(now);
        }
    }

    /// Whether the tournament still counts against capacity.
    pub fn active(&self) -> bool {
        matches!(self.tournament.phase(), Phase::Registering | Phase::Running)
    }

    /// Opaque revision of one table: it changes exactly when what spectators
    /// see of that table changes, so that play at other tables does not make
    /// an action request stale. Truncated to 48 bits to stay exact in JSON
    /// numbers of JavaScript clients.
    pub fn table_revision(&self, table: u32) -> Option<u64> {
        let view = self.tournament.table_view(table, None).ok()?;
        let bytes = serde_json::to_vec(&view).ok()?;
        let digest = Sha256::digest(&bytes);
        let mut raw = [0u8; 8];
        raw[..6].copy_from_slice(&digest[..6]);
        // Never 0, so "revision": 0 is always stale.
        Some(u64::from_le_bytes(raw) | 1)
    }
}

/// One cash game of the lobby: every table with the same asset, stakes, size
/// and lobby preset, counted together. The list stays short however many
/// tables are open, so clients browse games and quick-seat into them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameInfo {
    /// Asset id the chips are denominated in.
    pub asset: String,
    /// Lobby preset that opens these tables; `None` for user-created tables.
    pub preset: Option<String>,
    /// Seats per table.
    pub seats: usize,
    /// Small blind.
    pub small_blind: u64,
    /// Big blind.
    pub big_blind: u64,
    /// Smallest buy-in.
    pub min_buy_in: u64,
    /// Largest buy-in.
    pub max_buy_in: u64,
    /// Open tables.
    pub tables: usize,
    /// Seated players over all tables.
    pub players: usize,
    /// Free seats over all tables.
    pub free_seats: usize,
}

/// Lobby line of a cash table.
#[derive(Debug, Clone, Serialize)]
pub struct TableInfo {
    /// Table id.
    pub id: Uuid,
    /// Display name.
    pub name: String,
    /// Asset id the chips are denominated in.
    pub asset: String,
    /// Creating account; absent for lobby tables.
    pub owner: Option<Uuid>,
    /// Lobby preset that opened the table.
    pub lobby: Option<String>,
    /// Current revision.
    pub revision: u64,
    /// Seats, blinds and buy-in limits.
    #[serde(flatten)]
    pub config: CashConfig,
    /// Occupied seats.
    pub occupied: usize,
    /// Free seats.
    pub free: usize,
    /// A hand is being played.
    pub hand_live: bool,
}

/// A cash table as seen by one viewer.
#[derive(Debug, Clone, Serialize)]
pub struct TableDetail {
    /// Table id.
    pub id: Uuid,
    /// Display name.
    pub name: String,
    /// Asset id.
    pub asset: String,
    /// Creating account; absent for lobby tables.
    pub owner: Option<Uuid>,
    /// Lobby preset that opened the table.
    pub lobby: Option<String>,
    /// Revision to send with actions.
    pub revision: u64,
    /// When the current actor times out (Unix ms); `None` between hands.
    pub turn_deadline: Option<u64>,
    /// Display names of the seated players.
    pub names: BTreeMap<Uuid, String>,
    /// Seats, hand and (for the viewer only) hole cards.
    pub table: CashView,
}

/// Lobby line of a tournament.
#[derive(Debug, Clone, Serialize)]
pub struct TournamentInfo {
    /// Tournament id.
    pub id: Uuid,
    /// Display name.
    pub name: String,
    /// Asset id of entry fees and prizes.
    pub asset: String,
    /// Creating account; absent for lobby tournaments.
    pub owner: Option<Uuid>,
    /// Lobby template that opened it.
    pub lobby: Option<String>,
    /// Current revision.
    pub revision: u64,
    /// Phase, entrants, fee, pool, ...
    #[serde(flatten)]
    pub summary: TournamentSummary,
}

/// A tournament overview as seen by one viewer.
#[derive(Debug, Clone, Serialize)]
pub struct TournamentDetail {
    /// Tournament id.
    pub id: Uuid,
    /// Display name.
    pub name: String,
    /// Asset id.
    pub asset: String,
    /// Creating account; absent for lobby tournaments.
    pub owner: Option<Uuid>,
    /// Lobby template that opened it.
    pub lobby: Option<String>,
    /// Revision of the tournament document.
    pub revision: u64,
    /// Display names of the entrants.
    pub names: BTreeMap<Uuid, String>,
    /// Phase, config, entrants, standings, tables, blind level.
    pub tournament: TournamentView,
}

/// One tournament table as seen by one viewer.
#[derive(Debug, Clone, Serialize)]
pub struct TournamentTableDetail {
    /// Tournament id.
    pub tournament: Uuid,
    /// Revision of this table, to send with actions (independent of other tables).
    pub revision: u64,
    /// When the current actor times out (Unix ms); `None` between hands.
    pub turn_deadline: Option<u64>,
    /// Display names of the entrants.
    pub names: BTreeMap<Uuid, String>,
    /// Seats, hand and (for the viewer only) hole cards.
    pub table: TournamentTableView,
}

/// Body of `POST /v1/tables`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTable {
    /// Display name.
    pub name: String,
    /// Asset id.
    pub asset: String,
    /// Seats (2 to 9).
    pub seats: usize,
    /// Small blind in chips.
    pub small_blind: u64,
    /// Big blind in chips.
    pub big_blind: u64,
    /// Smallest buy-in.
    pub min_buy_in: u64,
    /// Largest stack.
    pub max_buy_in: u64,
}

impl CreateTable {
    /// Engine parameters; the rake is house policy, never client-settable.
    pub(super) fn config(&self, rake: Rake) -> CashConfig {
        CashConfig {
            seats: self.seats,
            small_blind: self.small_blind,
            big_blind: self.big_blind,
            min_buy_in: self.min_buy_in,
            max_buy_in: self.max_buy_in,
            rake,
        }
    }
}

/// Body of `POST /v1/tournaments`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTournament {
    /// Display name.
    pub name: String,
    /// Asset id of entry fees and prizes.
    pub asset: String,
    /// Entry fee in chips (may be 0).
    pub entry_fee: u64,
    /// Fewest entrants to start (at least 2).
    pub min_entrants: usize,
    /// Registration closes (and play starts) at this many entrants.
    pub max_entrants: usize,
    /// Tournament chips per entrant.
    pub starting_stack: u64,
    /// Seconds per blind level.
    pub level_secs: u64,
    /// `[small, big]` per level.
    pub blinds: Vec<[u64; 2]>,
    /// Prize shares in basis points, first place first, summing to 10000.
    pub payouts_bps: Vec<u16>,
}

impl CreateTournament {
    /// Engine parameters; the house `fee` is server policy, never client-settable.
    pub(super) fn config(&self, fee: u64) -> TournamentConfig {
        TournamentConfig {
            entry_fee: self.entry_fee,
            fee,
            min_entrants: self.min_entrants,
            max_entrants: self.max_entrants,
            starting_stack: self.starting_stack,
            level_secs: self.level_secs,
            blinds: self.blinds.clone(),
            payouts_bps: self.payouts_bps.clone(),
        }
    }
}

/// Body of `POST /v1/tables/seat` (random matching): name a lobby `preset`
/// or an `asset` (optionally narrowed by `big_blind`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuickSeat {
    /// Lobby preset name.
    #[serde(default)]
    pub preset: Option<String>,
    /// Asset id.
    #[serde(default)]
    pub asset: Option<String>,
    /// Required big blind (only with `asset`).
    #[serde(default)]
    pub big_blind: Option<u64>,
    /// Chips to bring.
    pub buy_in: u64,
}

/// Body of the action endpoints.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRequest {
    /// The revision the client last saw; stale revisions are rejected with 409.
    pub revision: u64,
    /// `{"type":"fold"|"check"|"call"|"all_in"}` or `{"type":"raise","to":N}`.
    pub action: Action,
}
