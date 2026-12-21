//! Persisted documents, in-memory entries and the JSON shapes of the API.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    history::{HandOrigin, StoredHand},
    poker::{
        RuleError,
        cash::{CashConfig, CashTable, CashView},
        engine::{Action, Rake},
        tournament::{
            Phase, Tournament, TournamentConfig, TournamentSummary, TournamentTableView,
            TournamentView,
        },
    },
    store::Store,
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
    /// Players whose latest accepted action came from an agent key (shown as
    /// `agent: true` on their seat). Persisted with the snapshot.
    #[serde(default)]
    pub agents: BTreeSet<Uuid>,
    /// Exact key behind the latest accepted action, for live aliases only.
    /// Old snapshots may have an agent mark without a known latest key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub latest_agent_keys: BTreeMap<Uuid, Uuid>,
    /// One live hand per player, even in a multi-table tournament. Absent
    /// until a decision; false once the owner has acted in this hand.
    #[serde(default)]
    pub agent_only: Option<BTreeMap<Uuid, bool>>,
    /// Only players whose accepted decisions all came from one known key.
    /// Old snapshots lack this, so an in-flight hand with earlier decisions
    /// will not be attributed to a key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_keys: BTreeMap<Uuid, Uuid>,
}

/// Who is behind an action: the account owner (full token) or an AI agent
/// holding one of the owner's agent keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// The full account token.
    Owner,
    /// An agent key, by its stable internal id.
    Agent(Uuid),
}

impl Meta {
    pub fn accepted_action(&mut self, player: Uuid, by: Control) {
        self.set_control(player, by);
        let decisions = self.agent_only.get_or_insert_default();
        let first = !decisions.contains_key(&player);
        let agent = matches!(by, Control::Agent(_));
        *decisions.entry(player).or_insert(true) &= agent;
        match by {
            Control::Agent(key) if first => {
                self.agent_keys.insert(player, key);
            }
            Control::Agent(key) if self.agent_keys.get(&player) == Some(&key) => {}
            _ => {
                self.agent_keys.remove(&player);
            }
        }
    }

    /// Records who made a player's latest action.
    pub fn set_control(&mut self, player: Uuid, by: Control) {
        match by {
            Control::Agent(key) => {
                self.agents.insert(player);
                self.latest_agent_keys.insert(player, key);
            }
            Control::Owner => {
                self.agents.remove(&player);
                self.latest_agent_keys.remove(&player);
            }
        }
    }

    fn seat_control<'a>(
        &'a self,
        store: &'a Store,
    ) -> impl Fn(Uuid) -> (bool, Option<String>) + 'a {
        // One in-memory read per projection, and none for seats from games
        // with no known agent control. This never acquires SQLite's lock.
        let aliases = (!self.latest_agent_keys.is_empty()).then(|| store.live_agent_aliases());
        move |player| {
            let agent = self.agents.contains(&player);
            let alias = if agent {
                aliases.as_ref().and_then(|aliases| {
                    let key = self.latest_agent_keys.get(&player)?;
                    aliases.get(&(player, *key)).cloned()
                })
            } else {
                None
            };
            (agent, alias)
        }
    }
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
    /// Hands that finished with the change being prepared, to be stored in
    /// the transaction that commits it (see [`CashEntry::settle`]). Empty in
    /// the registry: publishing clears it.
    pub pending_hands: Vec<StoredHand>,
}

/// A tournament in the registry.
#[derive(Clone, Debug)]
pub(super) struct TournamentEntry {
    pub id: Uuid,
    pub meta: Meta,
    pub tournament: Tournament,
    pub revision: u64,
    /// Like [`CashEntry::pending_hands`].
    pub pending_hands: Vec<StoredHand>,
}

impl CashEntry {
    /// Queues the hands that finished (with the names their players had) for
    /// the history, forgets the names of players who left and refreshes the
    /// idle marker.
    pub fn settle(&mut self, now: u64) {
        let origin = HandOrigin {
            table: Some(self.id),
            tournament: None,
            asset: &self.meta.asset,
        };
        for hand in self.table.take_completed() {
            let mut stored = StoredHand::new(origin, hand, &self.meta.names);
            stored.take_decisions(
                self.meta.agent_only.get_or_insert_default(),
                &mut self.meta.agent_keys,
            );
            self.pending_hands.push(stored);
        }
        let table = &self.table;
        self.meta.names.retain(|player, _| table.contains(*player));
        self.meta.agents.retain(|player| table.contains(*player));
        self.meta
            .latest_agent_keys
            .retain(|player, _| table.contains(*player));
        self.empty_since = if self.table.is_empty() {
            self.empty_since.or(Some(now))
        } else {
            None
        };
    }
}

impl TournamentEntry {
    /// Marks the end time once the tournament is over and re-stamps the
    /// tables' revisions.
    pub fn settle(&mut self, now: u64) {
        let origin = HandOrigin {
            table: None,
            tournament: Some(self.id),
            asset: &self.meta.asset,
        };
        for hand in self.tournament.take_completed() {
            let mut stored = StoredHand::new(origin, hand, &self.meta.names);
            stored.take_decisions(
                self.meta.agent_only.get_or_insert_default(),
                &mut self.meta.agent_keys,
            );
            self.pending_hands.push(stored);
        }
        self.tournament.stamp_tables(self.revision);
        if !self.active() {
            self.meta.agents.clear();
            self.meta.latest_agent_keys.clear();
            self.meta.ended_at.get_or_insert(now);
        } else if !self.meta.agents.is_empty() {
            self.meta.agents = self
                .tournament
                .table_summaries_with_players()
                .flat_map(|(_, players)| players)
                .filter(|p| self.meta.agents.contains(p))
                .collect();
            self.meta
                .latest_agent_keys
                .retain(|player, _| self.meta.agents.contains(player));
        }
    }

    /// Whether the tournament still counts against capacity.
    pub fn active(&self) -> bool {
        matches!(self.tournament.phase(), Phase::Registering | Phase::Running)
    }
}

/// A cash table where an account holds a seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlayerTable {
    pub id: Uuid,
    /// The cash game the table belongs to (see [`GameInfo::id`]): one seat per game.
    pub game: String,
    pub name: String,
    pub asset: String,
    /// Seat index at the table.
    pub seat: usize,
    /// The seat is marked to leave after the current hand.
    pub leaving: bool,
}

/// A tournament an account is registered in and has not been eliminated from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlayerTournament {
    pub id: Uuid,
    pub name: String,
    pub asset: String,
    /// `registering` or `running`.
    pub phase: Phase,
    /// Current tournament table number; `None` before the start.
    pub table: Option<u32>,
}

/// The games an account is playing right now (`games` of `GET /v1/me`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PlayerGames {
    /// Occupied seats, oldest table first.
    pub tables: Vec<PlayerTable>,
    /// Live tournaments, oldest first.
    pub tournaments: Vec<PlayerTournament>,
}

/// What a game shows an account about its own membership; a change of this
/// value is what makes the account's `games` list change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Membership {
    Seat { seat: usize, leaving: bool },
    Entrant { phase: Phase, table: Option<u32> },
}

impl CashEntry {
    /// The table as `viewer` sees it, with the agent marks and public aliases.
    pub fn view(&self, viewer: Option<Uuid>, store: &Store) -> CashView {
        let mut view = self.table.view(viewer);
        let control = self.meta.seat_control(store);
        for seat in view.seats.iter_mut().flatten() {
            (seat.agent, seat.agent_alias) = control(seat.player);
        }
        view
    }

    /// Every seated player with their membership.
    pub fn members(&self) -> BTreeMap<Uuid, Membership> {
        self.table
            .players()
            .filter_map(|p| {
                let seat = self.table.seat_of(p)?;
                let leaving = self.table.is_leaving(p);
                Some((p, Membership::Seat { seat, leaving }))
            })
            .collect()
    }
}

impl TournamentEntry {
    /// One table as `viewer` sees it, with the agent marks and public aliases.
    pub fn table_view(
        &self,
        table: u32,
        viewer: Option<Uuid>,
        store: &Store,
    ) -> Result<TournamentTableView, RuleError> {
        let mut view = self.tournament.table_view(table, viewer)?;
        let control = self.meta.seat_control(store);
        for seat in view.seats.iter_mut().flatten() {
            (seat.agent, seat.agent_alias) = control(seat.player);
        }
        Ok(view)
    }

    /// Every live entrant of a registering or running tournament.
    pub fn members(&self) -> BTreeMap<Uuid, Membership> {
        let phase = self.tournament.phase();
        match phase {
            Phase::Registering => self
                .tournament
                .entrants()
                .map(|p| (p, Membership::Entrant { phase, table: None }))
                .collect(),
            // Between updates every surviving entrant has exactly one seat.
            Phase::Running => self
                .tournament
                .table_summaries_with_players()
                .flat_map(|(summary, players)| {
                    let table = Some(summary.id);
                    players.map(move |p| (p, Membership::Entrant { phase, table }))
                })
                .collect(),
            Phase::Finished | Phase::Cancelled => BTreeMap::new(),
        }
    }
}

/// One cash game of the lobby: every table with the same asset, stakes, size
/// and lobby preset, counted together. The list stays short however many
/// tables are open, so clients browse games and quick-seat into them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameInfo {
    /// URL-safe id (`[a-z0-9-]+`) of the game, for `GET /v1/games/{id}` and
    /// quick seat: the slugified preset name (`play-5-10`), or for the games
    /// of user-created tables the stakes spelled out
    /// (`usdc-base-1-2-6max-40-200`, see [`super::ids`]).
    pub id: String,
    /// Asset id the chips are denominated in.
    pub asset: String,
    /// The asset's display symbol (`PLAY`, `ETH`, `USDC`, ...).
    pub symbol: String,
    /// Whether the chips are backed by crypto (`native`/`erc20` asset), not
    /// play chips.
    pub real_money: bool,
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
    /// Most occupied table in this exact game, for spectators.
    pub watch_table: Uuid,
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

/// The buy-in a viewer may bring to a table (see `[fair_play] rathole_secs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BuyInRange {
    /// Smallest buy-in.
    pub min: u64,
    /// Largest buy-in.
    pub max: u64,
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
    /// The cash game the table belongs to (see [`GameInfo::id`]); a player
    /// sits at one table per game.
    pub game: String,
    /// Revision to send with actions.
    pub revision: u64,
    /// When the current actor times out (Unix ms); `None` between hands.
    pub turn_deadline: Option<u64>,
    /// The latest finished hand of this table, as stored in the hand history
    /// (`GET /v1/hands/{id}`); `None` before the first.
    pub last_hand: Option<Uuid>,
    /// Display names of the seated players.
    pub names: BTreeMap<Uuid, String>,
    /// What the viewer may bring when joining: the table's limits, widened
    /// to the chips they cashed out with recently (anti-ratholing). `None`
    /// for anonymous viewers and for players seated at the table.
    pub buy_in: Option<BuyInRange>,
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
    /// The latest finished hand of this table, as stored in the hand history
    /// (`GET /v1/hands/{id}`); `None` before the first.
    pub last_hand: Option<Uuid>,
    /// Display names of the players currently seated at this table.
    pub names: BTreeMap<Uuid, String>,
    /// Seats, hand and (for the viewer only) hole cards.
    pub table: TournamentTableView,
}

/// Kind of table a [`Turn`] is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnKind {
    /// A cash table.
    Cash,
    /// A table of a running tournament.
    Tournament,
}

/// The view of the table a [`Turn`] is at: exactly what the table endpoint
/// returns for this viewer.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum TurnView {
    /// `GET /v1/tables/{id}`.
    Cash(Box<TableDetail>),
    /// `GET /v1/tournaments/{id}/tables/{table}`.
    Tournament(Box<TournamentTableDetail>),
}

/// A seat that is to act now.
#[derive(Debug, Clone, Serialize)]
pub struct Turn {
    /// Cash table or tournament table.
    pub kind: TurnKind,
    /// The cash table (cash turns only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Uuid>,
    /// The tournament (tournament turns only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tournament: Option<Uuid>,
    /// The table number within the tournament (tournament turns only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_no: Option<u32>,
    /// Revision to send with the action.
    pub revision: u64,
    /// When the shot clock runs out (Unix ms).
    pub turn_deadline: u64,
    /// The table as the account sees it.
    pub view: TurnView,
}

/// Every pending turn of an account (`GET /v1/me/turns`).
#[derive(Debug, Clone, Serialize)]
pub struct Turns {
    /// Seats to act now.
    pub turns: Vec<Turn>,
    /// Seats the account holds: cash seats and running tournament tables.
    pub seats: usize,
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

/// Body of `POST /v1/tables/seat` (random matching): name a `game` by its id
/// (see [`GameInfo::id`]), or a lobby `preset`, or an `asset` (optionally
/// narrowed by `big_blind`). Exactly one of the three.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuickSeat {
    /// Game id from `GET /v1/games`.
    #[serde(default)]
    pub game: Option<String>,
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

/// The account taking a seat at a cash table.
#[derive(Debug, Clone, Copy)]
pub struct Seating<'a> {
    /// The player's account id.
    pub player: Uuid,
    /// The display name shown at the table.
    pub name: &'a str,
    /// The client address, used by `fair_play.one_address_per_table`.
    pub ip: Option<IpAddr>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_attribution_requires_known_matching_decisions_across_restart() {
        let old = Uuid::new_v4();
        let player = Uuid::new_v4();
        let owner_first = Uuid::new_v4();
        let key = Uuid::new_v4();
        let different = Uuid::new_v4();
        let mut meta: Meta = serde_json::from_value(serde_json::json!({
            "name": "table", "asset": "play", "created_at": 0,
            "agent_only": { (old.to_string()): true }, "agents": [old]
        }))
        .unwrap();
        assert!(meta.agents.contains(&old));
        assert!(
            meta.latest_agent_keys.is_empty(),
            "legacy mark alone cannot identify a key"
        );
        meta.accepted_action(old, Control::Agent(key));
        meta.accepted_action(player, Control::Agent(key));
        meta.accepted_action(owner_first, Control::Owner);
        let mut restored: Meta =
            serde_json::from_value(serde_json::to_value(meta).unwrap()).unwrap();
        restored.accepted_action(player, Control::Agent(key));
        assert_eq!(restored.agent_keys, BTreeMap::from([(player, key)]));
        restored.accepted_action(player, Control::Agent(different));
        assert_eq!(restored.latest_agent_keys[&player], different);
        restored.accepted_action(player, Control::Agent(key));
        restored.accepted_action(owner_first, Control::Agent(key));
        assert!(restored.agent_keys.is_empty());
        assert_eq!(restored.latest_agent_keys[&player], key);
        let account_agent = restored.agent_only.unwrap();
        assert!(account_agent[&old] && account_agent[&player]);
        assert!(!account_agent[&owner_first]);
    }
}
