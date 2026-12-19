//! The registry and every player-facing operation. See the [module
//! documentation](super) for the commit rule all of them follow.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    ops::RangeInclusive,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use uuid::Uuid;

use super::{
    GameError,
    fair_play::FairState,
    ids,
    model::{
        ActionRequest, BuyInRange, CashDoc, CashDocRef, CashEntry, Control, CreateTable,
        CreateTournament, GameInfo, Membership, Meta, PlayerGames, PlayerTable, PlayerTournament,
        QuickSeat, TableDetail, TableInfo, TournamentDetail, TournamentDoc, TournamentDocRef,
        TournamentEntry, TournamentInfo, TournamentTableDetail, Turn, TurnKind, TurnView, Turns,
    },
    seats::{Kind, SeatIndex},
};
use crate::{
    config::{AssetConfig, CashPreset, Config, MAX_ENTRANTS_LIMIT},
    history::StoredHand,
    notify::Topic,
    poker::{
        RuleError, TableTiming, TurnMark,
        cash::{CashOut, CashTable},
        rng,
        tournament::{Payout, Phase, Tournament},
    },
    store::{HandRow, RevenueKind, Store, StoreError},
};

/// Snapshot kind of cash tables.
pub(super) const KIND_TABLE: &str = "table";
/// Snapshot kind of tournaments.
pub(super) const KIND_TOURNAMENT: &str = "tournament";

/// Every game in memory.
#[derive(Default)]
pub(super) struct Registry {
    pub cash: BTreeMap<Uuid, CashEntry>,
    pub tournaments: BTreeMap<Uuid, TournamentEntry>,
    pub draining: bool,
    /// Memory of the `[fair_play]` rules (not persisted).
    pub fair: FairState,
    /// Which games each player sits in (see [`super::seats`]); written only
    /// by [`Games::publish`] and the load.
    pub seats: SeatIndex,
}

impl Registry {
    fn admit(&self) -> Result<(), GameError> {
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

/// A ledger movement between a player's balance and a game's escrow.
#[derive(Clone, Copy, Debug)]
pub(super) enum Move {
    /// Balance to escrow (buy-in, rebuy, entry fee).
    Debit(Uuid, u64),
    /// Escrow to balance without auto-withdraw (refund of an entry fee).
    Refund(Uuid, u64),
    /// Escrow to balance, queueing an auto-withdrawal if enabled (cash-out, prize).
    CashOut(Uuid, u64),
    /// Escrow to house revenue (rake, tournament fees).
    Revenue(u64),
    /// Chips a player put at risk in real money when a tournament started
    /// (the whole entry, fee included): turnover for the deposit play-through.
    Entered(Uuid, u64),
}

impl Move {
    fn order(&self) -> u8 {
        match self {
            Self::Debit(..) | Self::Entered(..) => 0,
            Self::Refund(..) | Self::CashOut(..) | Self::Revenue(..) => 1,
        }
    }

    /// The house's share of what a cash table just did: the growth of its
    /// rake counter since `before`.
    pub(super) fn rake(before: u64, table: &CashTable) -> Option<Move> {
        let taken = table.rake_taken().saturating_sub(before);
        (taken > 0).then_some(Move::Revenue(taken))
    }

    /// The house's share of what a tournament just did: the fees moved out of
    /// escrow since `before` (at the start).
    pub(super) fn fees(before: u64, tournament: &Tournament) -> Option<Move> {
        let taken = tournament.fees_collected().saturating_sub(before);
        (taken > 0).then_some(Move::Revenue(taken))
    }

    /// The entries of a tournament that just started (its phase left
    /// `before`): every entrant staked `buy_in` chips.
    pub(super) fn entries(before: Phase, tournament: &Tournament) -> Vec<Move> {
        if before != Phase::Registering
            || !matches!(tournament.phase(), Phase::Running | Phase::Finished)
        {
            return Vec::new();
        }
        let buy_in = tournament.buy_in();
        tournament
            .entrants()
            .map(|p| Move::Entered(p, buy_in))
            .collect()
    }

    pub(super) fn cash_outs(outs: Vec<CashOut>) -> impl Iterator<Item = Move> {
        outs.into_iter().map(|o| Move::CashOut(o.player, o.chips))
    }

    pub(super) fn prizes(payouts: Vec<Payout>) -> impl Iterator<Item = Move> {
        payouts
            .into_iter()
            .map(|p| Move::CashOut(p.player, p.chips))
    }

    pub(super) fn refunds(payouts: Vec<Payout>) -> impl Iterator<Item = Move> {
        payouts.into_iter().map(|p| Move::Refund(p.player, p.chips))
    }
}

/// A prepared change: the new state of one game (or its removal) plus the
/// ledger movements that must be committed with it.
pub(super) enum Staged {
    Cash(Box<CashEntry>, Vec<Move>),
    Tournament(Box<TournamentEntry>, Vec<Move>),
    CloseCash(Uuid),
    CloseTournament(Uuid),
}

/// The rows the history stores for hands that finished with a change.
fn hand_rows(hands: &[StoredHand]) -> Result<Vec<HandRow>, GameError> {
    hands
        .iter()
        .map(|h| {
            h.to_row()
                .map_err(|e| GameError::Internal(format!("serialize hand: {e}")))
        })
        .collect()
}

/// The game runtime. Create it with [`Games::load`].
pub struct Games {
    pub(super) store: Store,
    pub(super) cfg: Arc<Config>,
    pub(super) timing: TableTiming,
    pub(super) reg: Mutex<Registry>,
    /// Calls of [`Games::turns`] so far (diagnostics and benchmarks).
    turn_lookups: AtomicU64,
}

impl std::fmt::Debug for Games {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Games")
    }
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String, GameError> {
    serde_json::to_string(value).map_err(|e| GameError::Internal(format!("serialize: {e}")))
}

fn next_revision(current: u64) -> Result<u64, GameError> {
    current
        .checked_add(1)
        .ok_or_else(|| GameError::Internal("revision overflow".into()))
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
                        tables: BTreeMap::new(),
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
                    entry.stamp_tables();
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

    // ---- commit machinery -------------------------------------------------

    /// Commits `items` in one database transaction (ledger movements,
    /// snapshots, escrow checks, closings). Does not touch the registry.
    pub(super) fn commit(&self, items: &[Staged], now: u64) -> Result<(), GameError> {
        struct Prepared<'a> {
            item: &'a Staged,
            json: String,
            asset: Option<&'a AssetConfig>,
            /// Hands that finished with this change.
            hands: Vec<HandRow>,
        }
        let mut prepared = Vec::with_capacity(items.len());
        for item in items {
            let (json, asset, hands) = match item {
                Staged::Cash(e, _) => (
                    to_json(&CashDocRef {
                        meta: &e.meta,
                        table: &e.table,
                    })?,
                    Some(self.asset(&e.meta.asset)?),
                    hand_rows(&e.pending_hands)?,
                ),
                Staged::Tournament(e, _) => (
                    to_json(&TournamentDocRef {
                        meta: &e.meta,
                        tournament: &e.tournament,
                    })?,
                    Some(self.asset(&e.meta.asset)?),
                    hand_rows(&e.pending_hands)?,
                ),
                Staged::CloseCash(_) | Staged::CloseTournament(_) => {
                    (String::new(), None, Vec::new())
                }
            };
            prepared.push(Prepared {
                item,
                json,
                asset,
                hands,
            });
        }
        self.store.with_tx(|tx| {
            for p in &prepared {
                match (p.item, p.asset) {
                    (Staged::Cash(e, moves), Some(asset)) => write_game(
                        tx,
                        &e.id.to_string(),
                        RevenueSource::Cash(&e.pending_hands),
                        &self.cfg,
                        &p.json,
                        e.revision,
                        asset,
                        moves,
                        e.table.chips_in_play(),
                        now,
                    )?,
                    (Staged::Tournament(e, moves), Some(asset)) => {
                        write_game(
                            tx,
                            &e.id.to_string(),
                            RevenueSource::Tournament(&e.tournament),
                            &self.cfg,
                            &p.json,
                            e.revision,
                            asset,
                            moves,
                            e.tournament.chips_in_escrow(),
                            now,
                        )?;
                        // When the tournament ended decides when its hands'
                        // hole cards become public.
                        if e.tournament.phase() == Phase::Finished
                            && let Some(finished) = e.meta.ended_at
                        {
                            tx.mark_tournament_finished(&e.id.to_string(), finished)?;
                        }
                    }
                    (Staged::CloseCash(id) | Staged::CloseTournament(id), _) => {
                        tx.close_game(&id.to_string())?;
                    }
                    _ => return Err(StoreError::Invariant("staged game without asset".into())),
                }
                for hand in &p.hands {
                    tx.insert_hand(hand)?;
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Makes committed changes visible: swaps them into the registry and
    /// tells the WebSocket listeners which topics changed. Notification only
    /// marks dirty sets (see [`crate::notify`]), so it never blocks.
    pub(super) fn publish(&self, reg: &mut Registry, items: Vec<Staged>, now: u64) {
        let hub = self.store.hub();
        for item in items {
            match item {
                Staged::Cash(e, moves) => {
                    hub.publish(&Topic::Table(e.id));
                    let old = reg.cash.get(&e.id);
                    let before = old.map(CashEntry::members).unwrap_or_default();
                    let after = e.members();
                    publish_membership(hub, &before, &after);
                    publish_turns(
                        hub,
                        old.and_then(|o| o.table.turn_mark()).as_slice(),
                        e.table.turn_mark().as_slice(),
                    );
                    reg.seats.change(Kind::Cash, e.id, &before, &after);
                    let mut e = *e;
                    // The hands are in the history now.
                    e.pending_hands.clear();
                    let id = e.id;
                    reg.cash.insert(id, e);
                    let cash_outs = moves.iter().filter_map(|m| match *m {
                        Move::CashOut(player, chips) => Some((player, chips)),
                        _ => None,
                    });
                    self.record_cash_outs(reg, id, cash_outs, now);
                }
                Staged::Tournament(e, _) => {
                    hub.publish(&Topic::Tournament(e.id));
                    let old = reg.tournaments.get(&e.id);
                    let before = old.map(TournamentEntry::members).unwrap_or_default();
                    let after = e.members();
                    publish_membership(hub, &before, &after);
                    let marks_before = old.map(|o| o.tournament.turn_marks()).unwrap_or_default();
                    publish_turns(hub, &marks_before, &e.tournament.turn_marks());
                    reg.seats.change(Kind::Tournament, e.id, &before, &after);
                    for table in e.tournament.tables() {
                        hub.publish(&Topic::TournamentTable(e.id, table.id));
                    }
                    let registering = e.tournament.phase() == Phase::Registering;
                    reg.fair
                        .sync_entrants(e.id, registering, |p| e.tournament.contains(p));
                    let mut e = *e;
                    e.pending_hands.clear();
                    reg.tournaments.insert(e.id, e);
                }
                Staged::CloseCash(id) => {
                    hub.publish(&Topic::Table(id));
                    if let Some(e) = reg.cash.remove(&id) {
                        let before = e.members();
                        publish_membership(hub, &before, &BTreeMap::new());
                        reg.seats.change(Kind::Cash, id, &before, &BTreeMap::new());
                    }
                    reg.fair.drop_table(id);
                }
                Staged::CloseTournament(id) => {
                    hub.publish(&Topic::Tournament(id));
                    reg.fair.drop_tournament(id);
                    if let Some(e) = reg.tournaments.remove(&id) {
                        let before = e.members();
                        publish_membership(hub, &before, &BTreeMap::new());
                        reg.seats
                            .change(Kind::Tournament, id, &before, &BTreeMap::new());
                        for table in e.tournament.tables() {
                            hub.publish(&Topic::TournamentTable(id, table.id));
                        }
                    }
                }
            }
        }
        // Every game change can alter the lobby lists.
        hub.publish(&Topic::Lobby);
    }

    /// Commit, then publish; on error the registry is untouched.
    fn apply(&self, reg: &mut Registry, item: Staged, now: u64) -> Result<(), GameError> {
        let items = vec![item];
        self.commit(&items, now)?;
        self.publish(reg, items, now);
        Ok(())
    }

    fn mutate_cash<R>(
        &self,
        reg: &mut Registry,
        id: Uuid,
        now: u64,
        f: impl FnOnce(&mut CashEntry, &mut Vec<Move>) -> Result<(), GameError>,
        out: impl FnOnce(&Registry, &CashEntry) -> R,
    ) -> Result<R, GameError> {
        let mut entry = reg
            .cash
            .get(&id)
            .ok_or(GameError::NotFound("table"))?
            .clone();
        let mut moves = Vec::new();
        let rake_before = entry.table.rake_taken();
        f(&mut entry, &mut moves)?;
        moves.extend(Move::rake(rake_before, &entry.table));
        entry.revision = next_revision(entry.revision)?;
        entry.settle(now);
        self.apply(reg, Staged::Cash(Box::new(entry), moves), now)?;
        // After the commit, so the result reflects what the change recorded
        // (a leave creates an anti-ratholing memory the viewer must see).
        let entry = reg
            .cash
            .get(&id)
            .ok_or_else(|| GameError::Internal("table vanished after commit".into()))?;
        Ok(out(reg, entry))
    }

    fn mutate_tournament<R>(
        &self,
        reg: &mut Registry,
        id: Uuid,
        now: u64,
        f: impl FnOnce(&mut TournamentEntry, &mut Vec<Move>) -> Result<(), GameError>,
        out: impl FnOnce(&TournamentEntry) -> R,
    ) -> Result<R, GameError> {
        let mut entry = reg
            .tournaments
            .get(&id)
            .ok_or(GameError::NotFound("tournament"))?
            .clone();
        let mut moves = Vec::new();
        let fees_before = entry.tournament.fees_collected();
        let phase_before = entry.tournament.phase();
        f(&mut entry, &mut moves)?;
        moves.extend(Move::fees(fees_before, &entry.tournament));
        moves.extend(Move::entries(phase_before, &entry.tournament));
        entry.revision = next_revision(entry.revision)?;
        entry.settle(now);
        let result = out(&entry);
        self.apply(reg, Staged::Tournament(Box::new(entry), moves), now)?;
        Ok(result)
    }

    // ---- validation helpers -----------------------------------------------

    fn game_name(&self, raw: &str) -> Result<String, GameError> {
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

    fn check_table_capacity(&self, reg: &Registry) -> Result<(), GameError> {
        if reg.cash.len() >= self.cfg.games.max_tables {
            return Err(GameError::Capacity("tables"));
        }
        Ok(())
    }

    fn check_owner_quota(&self, reg: &Registry, owner: Uuid) -> Result<(), GameError> {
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
                agent_only: Some(BTreeMap::new()),
                agent_keys: BTreeMap::new(),
            },
            tournament,
            revision: 1,
            tables: BTreeMap::new(),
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

    /// The cash seats and live tournaments of `player`, oldest first. One
    /// pass over the registry.
    pub fn player_games(&self, player: Uuid) -> PlayerGames {
        let reg = self.lock();
        let mut tables: Vec<(u64, Uuid, PlayerTable)> = reg
            .cash
            .values()
            .filter_map(|e| {
                let seat = e.table.seat_of(player)?;
                Some((
                    e.meta.created_at,
                    e.id,
                    PlayerTable {
                        id: e.id,
                        game: ids::game_id(
                            e.meta.lobby.as_deref(),
                            &e.meta.asset,
                            &e.table.summary().config,
                        ),
                        name: e.meta.name.clone(),
                        asset: e.meta.asset.clone(),
                        seat,
                        leaving: e.table.is_leaving(player),
                    },
                ))
            })
            .collect();
        tables.sort_by_key(|(created, id, _)| (*created, *id));
        let mut tournaments: Vec<(u64, Uuid, PlayerTournament)> = reg
            .tournaments
            .values()
            .filter(|e| e.active() && e.tournament.is_alive(player))
            .map(|e| {
                (
                    e.meta.created_at,
                    e.id,
                    PlayerTournament {
                        id: e.id,
                        name: e.meta.name.clone(),
                        asset: e.meta.asset.clone(),
                        phase: e.tournament.phase(),
                        table: e.tournament.table_of(player),
                    },
                )
            })
            .collect();
        tournaments.sort_by_key(|(created, id, _)| (*created, *id));
        PlayerGames {
            tables: tables.into_iter().map(|t| t.2).collect(),
            tournaments: tournaments.into_iter().map(|t| t.2).collect(),
        }
    }

    /// Every seat of `player`, cash tables and running tournament tables, that
    /// is to act right now, each with the view the table endpoints give that
    /// player. The work is proportional to the player's own seats (the seat
    /// index), not to the number of games.
    pub fn turns(&self, player: Uuid, now: u64) -> Turns {
        self.turn_lookups.fetch_add(1, Ordering::Relaxed);
        let reg = self.lock();
        let mut out = Turns {
            turns: Vec::new(),
            seats: 0,
        };
        let Some(mine) = reg.seats.of(player) else {
            return out;
        };
        for e in mine.cash.iter().filter_map(|id| reg.cash.get(id)) {
            out.seats += 1;
            if e.table.actor() != Some(player) {
                continue;
            }
            let detail = self.detail(&reg, e, Some(player), now);
            if let Some(turn_deadline) = detail.turn_deadline {
                out.turns.push(Turn {
                    kind: TurnKind::Cash,
                    table: Some(e.id),
                    tournament: None,
                    table_no: None,
                    revision: detail.revision,
                    turn_deadline,
                    view: TurnView::Cash(Box::new(detail)),
                });
            }
        }
        for e in mine
            .tournaments
            .iter()
            .filter_map(|id| reg.tournaments.get(id))
            .filter(|e| e.tournament.phase() == Phase::Running)
        {
            let Some(no) = e.tournament.table_of(player) else {
                continue;
            };
            out.seats += 1;
            let Ok(detail) = tournament_table_detail(e, no, Some(player), &self.timing) else {
                continue;
            };
            let view = &detail.table;
            let acting = view.hand_live
                && view.you.is_some()
                && view.hand.as_ref().and_then(|h| h.actor) == view.you;
            if let (true, Some(turn_deadline)) = (acting, detail.turn_deadline) {
                out.turns.push(Turn {
                    kind: TurnKind::Tournament,
                    table: None,
                    tournament: Some(e.id),
                    table_no: Some(no),
                    revision: detail.revision,
                    turn_deadline,
                    view: TurnView::Tournament(Box::new(detail)),
                });
            }
        }
        out
    }

    /// How many times [`Games::turns`] has run (diagnostics and benchmarks).
    pub fn turn_lookups(&self) -> u64 {
        self.turn_lookups.load(Ordering::Relaxed)
    }

    /// Checks the seat index against the games (tests and diagnostics): `Ok`
    /// when it equals what a scan of every game gives.
    pub fn verify_seat_index(&self) -> Result<(), String> {
        let reg = self.lock();
        reg.seats
            .verify(reg.cash.values(), reg.tournaments.values())
    }

    // ---- cash tables ------------------------------------------------------

    /// Lobby list of cash tables (lobby tables first, then oldest first).
    pub fn list_tables(&self, asset: Option<&str>, limit: usize) -> Vec<TableInfo> {
        let reg = self.lock();
        let mut entries: Vec<&CashEntry> = reg
            .cash
            .values()
            .filter(|e| asset.is_none_or(|a| e.meta.asset == a))
            .collect();
        entries.sort_by_key(|e| (e.meta.lobby.is_none(), e.meta.created_at, e.id));
        entries.into_iter().take(limit).map(table_info).collect()
    }

    /// The cash games: tables grouped by asset, preset, size and stakes, with
    /// counts, ordered by asset, big blind and size. At most `limit` games.
    pub fn list_games(&self, asset: Option<&str>, limit: usize) -> Vec<GameInfo> {
        let reg = self.lock();
        let mut games: BTreeMap<GameKey, (GameInfo, usize)> = BTreeMap::new();
        for e in reg
            .cash
            .values()
            .filter(|e| asset.is_none_or(|a| e.meta.asset == a))
        {
            let s = e.table.summary();
            let c = s.config;
            let key = (
                e.meta.asset.clone(),
                c.big_blind,
                c.seats,
                c.small_blind,
                c.min_buy_in,
                c.max_buy_in,
                e.meta.lobby.clone(),
            );
            let (game, busiest) = games.entry(key).or_insert_with(|| {
                let asset = self.cfg.asset(&e.meta.asset);
                (
                    GameInfo {
                        id: ids::game_id(e.meta.lobby.as_deref(), &e.meta.asset, &c),
                        asset: e.meta.asset.clone(),
                        symbol: asset.map_or_else(|| e.meta.asset.clone(), |a| a.symbol.clone()),
                        real_money: asset.is_some_and(|a| a.kind != crate::config::AssetKind::Play),
                        preset: e.meta.lobby.clone(),
                        seats: c.seats,
                        small_blind: c.small_blind,
                        big_blind: c.big_blind,
                        min_buy_in: c.min_buy_in,
                        max_buy_in: c.max_buy_in,
                        tables: 0,
                        players: 0,
                        free_seats: 0,
                        watch_table: e.id,
                    },
                    0,
                )
            });
            // Stable across registry iteration orders, including empty tables.
            if (s.occupied, e.id) > (*busiest, game.watch_table) {
                *busiest = s.occupied;
                game.watch_table = e.id;
            }
            game.tables += 1;
            game.players += s.occupied;
            game.free_seats += s.free;
        }
        games
            .into_values()
            .take(limit)
            .map(|(game, _)| game)
            .collect()
    }

    /// One cash game by id (see [`GameInfo::id`]).
    pub fn game(&self, id: &str) -> Result<GameInfo, GameError> {
        self.list_games(None, usize::MAX)
            .into_iter()
            .find(|g| g.id == id)
            .ok_or(GameError::NotFound("game"))
    }

    /// One table as seen by `viewer` (hole cards only for the viewer; the
    /// buy-in range only for a signed-in viewer who is not seated).
    pub fn table(
        &self,
        id: Uuid,
        viewer: Option<Uuid>,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let reg = self.lock();
        self.detail_of(&reg, id, viewer, now)
    }

    fn detail_of(
        &self,
        reg: &Registry,
        id: Uuid,
        viewer: Option<Uuid>,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
        Ok(self.detail(reg, e, viewer, now))
    }

    fn detail(&self, reg: &Registry, e: &CashEntry, viewer: Option<Uuid>, now: u64) -> TableDetail {
        let buy_in = viewer.filter(|v| !e.table.contains(*v)).map(|v| {
            let range = self.allowed_buy_in(reg, e, v, now);
            BuyInRange {
                min: *range.start(),
                max: *range.end(),
            }
        });
        table_detail(e, viewer, buy_in, &self.timing)
    }

    /// Opens a user-owned table.
    pub fn create_table(
        &self,
        owner: Uuid,
        req: &CreateTable,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let name = self.game_name(&req.name)?;
        self.asset(&req.asset)?;
        // The rake is house policy: user-created tables always get the defaults.
        let rake = self.cfg.rake.policy(req.big_blind, None, None)?;
        let table = CashTable::new(req.config(rake))?;
        let mut reg = self.lock();
        reg.admit()?;
        self.check_table_capacity(&reg)?;
        self.check_owner_quota(&reg, owner)?;
        let mut entry = self.new_cash_entry(name, &req.asset, Some(owner), None, table, now);
        entry.settle(now);
        let id = entry.id;
        self.apply(&mut reg, Staged::Cash(Box::new(entry), Vec::new()), now)?;
        self.detail_of(&reg, id, Some(owner), now)
    }

    /// Removes an empty table; only its owner may.
    pub fn delete_table(&self, id: Uuid, player: Uuid, now: u64) -> Result<(), GameError> {
        let mut reg = self.lock();
        let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
        if e.meta.owner != Some(player) {
            return Err(GameError::Forbidden("only the owner can delete a table"));
        }
        if !e.table.is_empty() {
            return Err(GameError::Conflict("the table is not empty".into()));
        }
        self.apply(&mut reg, Staged::CloseCash(id), now)
    }

    /// Takes a seat with `buy_in` chips (random seat unless `seat` is given).
    /// `ip` is the client address, used by `fair_play.one_address_per_table`.
    #[allow(clippy::too_many_arguments)]
    pub fn join(
        &self,
        id: Uuid,
        player: Uuid,
        name: &str,
        buy_in: u64,
        seat: Option<usize>,
        ip: Option<IpAddr>,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        reg.admit()?;
        let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
        let allowed = self.allowed_buy_in(&reg, e, player, now);
        if !e.table.contains(player) {
            self.check_table_limit(&reg, player)?;
            if self.seat_conflict(&reg, id, player, ip) {
                return Err(RuleError::SameAddress.into());
            }
        }
        let detail = self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                join_seat(e, player, buy_in, seat, allowed)?;
                moves.push(Move::Debit(player, buy_in));
                e.meta.names.insert(player, name.to_owned());
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )?;
        self.note_seat(&mut reg, id, player, ip);
        Ok(detail)
    }

    /// Adds chips to the player's stack.
    pub fn rebuy(
        &self,
        id: Uuid,
        player: Uuid,
        chips: u64,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        reg.admit()?;
        self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                e.table.rebuy(player, chips)?;
                moves.push(Move::Debit(player, chips));
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )
    }

    /// Leaves the table: immediately between hands, otherwise the seat folds
    /// and is cashed out when the hand ends.
    pub fn leave(&self, id: Uuid, player: Uuid, now: u64) -> Result<TableDetail, GameError> {
        self.request_leave(id, player, now, false)
    }

    /// Cashes out after the current hand without forfeiting participation.
    pub fn leave_after_hand(
        &self,
        id: Uuid,
        player: Uuid,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        self.request_leave(id, player, now, true)
    }

    fn request_leave(
        &self,
        id: Uuid,
        player: Uuid,
        now: u64,
        after_hand: bool,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                let outs = if after_hand {
                    e.table.leave_after_hand(player, now)?
                } else {
                    let outs = e.table.leave(player, now)?;
                    // The fold a leave may cause is the server's, not the agent's.
                    e.meta.set_control(player, Control::Owner);
                    outs
                };
                moves.extend(Move::cash_outs(outs));
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )
    }

    /// Plays an action at a cash table. `by` says whether the owner or an
    /// agent key acted; the seat is marked accordingly (`agent` in the view).
    pub fn act(
        &self,
        id: Uuid,
        player: Uuid,
        by: Control,
        req: &ActionRequest,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                if e.revision != req.revision {
                    return Err(GameError::Stale {
                        current: e.revision,
                        given: req.revision,
                    });
                }
                check_turn_deadline(e.table.turn_mark(), player, now, &self.timing)?;
                let outs = e.table.act(player, req.action.clone(), now)?;
                moves.extend(Move::cash_outs(outs));
                e.meta.accepted_action(player, by);
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )
    }

    /// Random matching: seats the player at a uniformly random table with a
    /// free seat that matches, opening a lobby preset table if none does.
    /// Tables the player may not join (already seated, the buy-in outside
    /// their range, an account from the same address, see `ip`) are skipped.
    pub fn quick_seat(
        &self,
        player: Uuid,
        name: &str,
        req: &QuickSeat,
        ip: Option<IpAddr>,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        reg.admit()?;
        let target = self.quick_seat_target(&reg, req)?;
        let presets: Vec<&CashPreset> = match target {
            Target::Preset(name) => self
                .cfg
                .lobby
                .cash
                .iter()
                .filter(|c| c.name == name)
                .collect(),
            Target::Asset { asset, big_blind } => self
                .cfg
                .lobby
                .cash
                .iter()
                .filter(|c| c.asset == asset && big_blind.is_none_or(|bb| c.big_blind == bb))
                .collect(),
            // Tables users opened have no preset to open more of.
            Target::UserGame(_) => Vec::new(),
        };
        let matches = |e: &CashEntry| match target {
            Target::Preset(name) => e.meta.lobby.as_deref() == Some(name),
            Target::Asset { asset, big_blind } => {
                e.meta.asset == asset && big_blind.is_none_or(|bb| e.table.config().big_blind == bb)
            }
            Target::UserGame(id) => {
                e.meta.lobby.is_none() && ids::table_game_id(&e.meta.asset, e.table.config()) == id
            }
        };
        let buy_in = req.buy_in;
        self.check_table_limit(&reg, player)?;
        let in_range = |reg: &Registry, e: &CashEntry| {
            self.allowed_buy_in(reg, e, player, now).contains(&buy_in)
        };
        let matching = reg.cash.values().filter(|e| matches(e)).count();
        let candidates: Vec<Uuid> = reg
            .cash
            .values()
            .filter(|e| {
                matches(e)
                    && e.table.free_seats() > 0
                    && !e.table.contains(player)
                    && in_range(&reg, e)
                    && !self.seat_conflict(&reg, e.id, player, ip)
            })
            .map(|e| e.id)
            .collect();
        if !candidates.is_empty() {
            let id = candidates[rng::below(candidates.len())];
            let allowed = {
                let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
                self.allowed_buy_in(&reg, e, player, now)
            };
            let detail = self.mutate_cash(
                &mut reg,
                id,
                now,
                |e, moves| {
                    join_seat(e, player, buy_in, None, allowed)?;
                    moves.push(Move::Debit(player, buy_in));
                    e.meta.names.insert(player, name.to_owned());
                    Ok(())
                },
                |reg, e| self.detail(reg, e, Some(player), now),
            )?;
            self.note_seat(&mut reg, id, player, ip);
            return Ok(detail);
        }
        if reg
            .cash
            .values()
            .any(|e| matches(e) && e.table.contains(player))
        {
            // One seat per game: never open another table for a player who
            // already sits at a matching one, full or not.
            return Err(GameError::Rule(RuleError::AlreadySeated));
        }
        let preset_range = |reg: &Registry, c: &CashPreset| {
            self.allowed_preset_buy_in(reg, &c.name, c.min_buy_in..=c.max_buy_in, player, now)
        };
        let eligible: Vec<&CashPreset> = presets
            .iter()
            .copied()
            .filter(|c| preset_range(&reg, c).contains(&buy_in))
            .collect();
        if eligible.is_empty() {
            if presets.is_empty() && matching == 0 {
                return Err(GameError::NotFound("table or preset"));
            }
            let ranges: Vec<RangeInclusive<u64>> = if presets.is_empty() {
                reg.cash
                    .values()
                    .filter(|e| matches(e))
                    .map(|e| self.allowed_buy_in(&reg, e, player, now))
                    .collect()
            } else {
                presets.iter().map(|c| preset_range(&reg, c)).collect()
            };
            if presets.is_empty() && ranges.iter().any(|r| r.contains(&buy_in)) {
                // Tables of this game exist and take the buy-in: either the
                // free seats are barred by the address rule, or all are full.
                let barred = reg.cash.values().any(|e| {
                    matches(e)
                        && e.table.free_seats() > 0
                        && in_range(&reg, e)
                        && self.seat_conflict(&reg, e.id, player, ip)
                });
                return Err(if barred {
                    RuleError::SameAddress
                } else {
                    RuleError::TableFull
                }
                .into());
            }
            return Err(buy_in_error(&ranges));
        }
        let preset = eligible[rng::below(eligible.len())];
        self.check_table_capacity(&reg)?;
        let mut entry = self.preset_entry(preset, now)?;
        join_seat(&mut entry, player, buy_in, None, preset_range(&reg, preset))?;
        entry.meta.names.insert(player, name.to_owned());
        entry.settle(now);
        let id = entry.id;
        self.apply(
            &mut reg,
            Staged::Cash(Box::new(entry), vec![Move::Debit(player, buy_in)]),
            now,
        )?;
        self.note_seat(&mut reg, id, player, ip);
        self.detail_of(&reg, id, Some(player), now)
    }

    /// Resolves what a quick seat request asks for, checking that it names
    /// exactly one of `game`, `preset` or `asset`.
    fn quick_seat_target<'a>(
        &'a self,
        reg: &Registry,
        req: &'a QuickSeat,
    ) -> Result<Target<'a>, GameError> {
        match (&req.game, &req.preset, &req.asset) {
            (Some(game), None, None) => {
                if req.big_blind.is_some() {
                    return Err(GameError::Invalid(
                        "big_blind can only be combined with asset".into(),
                    ));
                }
                if let Some(preset) = self
                    .cfg
                    .lobby
                    .cash
                    .iter()
                    .find(|c| ids::slug(&c.name) == *game)
                {
                    return Ok(Target::Preset(&preset.name));
                }
                let exists = reg.cash.values().any(|e| {
                    e.meta.lobby.is_none()
                        && ids::table_game_id(&e.meta.asset, e.table.config()) == *game
                });
                if exists {
                    Ok(Target::UserGame(game))
                } else {
                    Err(GameError::NotFound("game"))
                }
            }
            (None, Some(preset), None) => {
                if req.big_blind.is_some() {
                    return Err(GameError::Invalid(
                        "big_blind can only be combined with asset".into(),
                    ));
                }
                let preset = self
                    .cfg
                    .lobby
                    .cash
                    .iter()
                    .find(|c| c.name == *preset)
                    .ok_or(GameError::NotFound("preset"))?;
                Ok(Target::Preset(&preset.name))
            }
            (None, None, Some(asset)) => {
                self.asset(asset)?;
                Ok(Target::Asset {
                    asset,
                    big_blind: req.big_blind,
                })
            }
            _ => Err(GameError::Invalid(
                "give exactly one of game, preset or asset".into(),
            )),
        }
    }

    // ---- tournaments ------------------------------------------------------

    /// Lobby list of tournaments. Keep joinable and live events ahead of
    /// history, even when a client only requests the first page.
    pub fn list_tournaments(&self, asset: Option<&str>, limit: usize) -> Vec<TournamentInfo> {
        let reg = self.lock();
        let mut entries: Vec<&TournamentEntry> = reg
            .tournaments
            .values()
            .filter(|e| asset.is_none_or(|a| e.meta.asset == a))
            .collect();
        entries.sort_by_key(|e| {
            let phase = match e.tournament.phase() {
                Phase::Registering => 0,
                Phase::Running => 1,
                Phase::Finished | Phase::Cancelled => 2,
            };
            (phase, e.meta.lobby.is_none(), e.meta.created_at, e.id)
        });
        entries
            .into_iter()
            .take(limit)
            .map(|e| TournamentInfo {
                id: e.id,
                name: e.meta.name.clone(),
                asset: e.meta.asset.clone(),
                owner: e.meta.owner,
                lobby: e.meta.lobby.clone(),
                revision: e.revision,
                summary: e.tournament.summary(),
            })
            .collect()
    }

    /// A tournament overview as seen by `viewer`.
    pub fn tournament(
        &self,
        id: Uuid,
        viewer: Option<Uuid>,
        now: u64,
    ) -> Result<TournamentDetail, GameError> {
        let reg = self.lock();
        let e = reg
            .tournaments
            .get(&id)
            .ok_or(GameError::NotFound("tournament"))?;
        Ok(tournament_detail(e, viewer, now))
    }

    /// One table of a running tournament.
    pub fn tournament_table(
        &self,
        id: Uuid,
        table: u32,
        viewer: Option<Uuid>,
    ) -> Result<TournamentTableDetail, GameError> {
        let reg = self.lock();
        let e = reg
            .tournaments
            .get(&id)
            .ok_or(GameError::NotFound("tournament"))?;
        tournament_table_detail(e, table, viewer, &self.timing)
    }

    /// Opens a user-owned tournament.
    pub fn create_tournament(
        &self,
        owner: Uuid,
        req: &CreateTournament,
        now: u64,
    ) -> Result<TournamentDetail, GameError> {
        let name = self.game_name(&req.name)?;
        self.asset(&req.asset)?;
        if req.max_entrants > MAX_ENTRANTS_LIMIT as usize {
            return Err(GameError::Invalid(format!(
                "max_entrants must not exceed {MAX_ENTRANTS_LIMIT}"
            )));
        }
        // The house fee is server policy, derived from the entry fee.
        let fee = self.cfg.tournaments.fee_for(req.entry_fee);
        let tournament = Tournament::new(req.config(fee))?;
        let mut reg = self.lock();
        reg.admit()?;
        self.check_tournament_capacity(&reg)?;
        self.check_owner_quota(&reg, owner)?;
        let entry = self.new_tournament_entry(name, &req.asset, Some(owner), None, tournament, now);
        let detail = tournament_detail(&entry, Some(owner), now);
        self.apply(
            &mut reg,
            Staged::Tournament(Box::new(entry), Vec::new()),
            now,
        )?;
        Ok(detail)
    }

    pub(super) fn check_tournament_capacity(&self, reg: &Registry) -> Result<(), GameError> {
        if reg.tournaments.values().filter(|e| e.active()).count() >= self.cfg.games.max_tournaments
        {
            return Err(GameError::Capacity("tournaments"));
        }
        Ok(())
    }

    /// Registers the player, debiting the entry fee. Play starts as soon as
    /// the tournament is full.
    pub fn register(
        &self,
        id: Uuid,
        player: Uuid,
        name: &str,
        ip: Option<IpAddr>,
        now: u64,
    ) -> Result<TournamentDetail, GameError> {
        let mut reg = self.lock();
        reg.admit()?;
        if self.entrant_conflict(&reg, id, player, ip) {
            return Err(RuleError::SameAddress.into());
        }
        let detail = self.mutate_tournament(
            &mut reg,
            id,
            now,
            |e, moves| {
                e.tournament.register(player)?;
                moves.push(Move::Debit(player, e.tournament.buy_in()));
                e.meta.names.insert(player, name.to_owned());
                if e.tournament.is_full() {
                    e.tournament.start(now)?;
                }
                Ok(())
            },
            |e| tournament_detail(e, Some(player), now),
        )?;
        self.note_entrant(&mut reg, id, player, ip);
        Ok(detail)
    }

    /// Withdraws the registration and refunds the entry fee.
    pub fn unregister(
        &self,
        id: Uuid,
        player: Uuid,
        now: u64,
    ) -> Result<TournamentDetail, GameError> {
        let mut reg = self.lock();
        self.mutate_tournament(
            &mut reg,
            id,
            now,
            |e, moves| {
                let refund = e.tournament.unregister(player)?;
                moves.push(Move::Refund(refund.player, refund.chips));
                e.meta.names.remove(&player);
                Ok(())
            },
            |e| tournament_detail(e, Some(player), now),
        )
    }

    /// Starts the tournament early (owner only, at least `min_entrants`).
    pub fn start_tournament(
        &self,
        id: Uuid,
        player: Uuid,
        now: u64,
    ) -> Result<TournamentDetail, GameError> {
        let mut reg = self.lock();
        reg.admit()?;
        self.mutate_tournament(
            &mut reg,
            id,
            now,
            |e, _| {
                if e.meta.owner != Some(player) {
                    return Err(GameError::Forbidden(
                        "only the owner can start the tournament",
                    ));
                }
                e.tournament.start(now)?;
                Ok(())
            },
            |e| tournament_detail(e, Some(player), now),
        )
    }

    /// Cancels a tournament that has not started (owner only) and refunds everyone.
    pub fn cancel_tournament(
        &self,
        id: Uuid,
        player: Uuid,
        now: u64,
    ) -> Result<TournamentDetail, GameError> {
        let mut reg = self.lock();
        self.mutate_tournament(
            &mut reg,
            id,
            now,
            |e, moves| {
                if e.meta.owner != Some(player) {
                    return Err(GameError::Forbidden(
                        "only the owner can cancel the tournament",
                    ));
                }
                moves.extend(Move::refunds(e.tournament.cancel()?));
                Ok(())
            },
            |e| tournament_detail(e, Some(player), now),
        )
    }

    /// Plays an action at a tournament table. `req.revision` is the table's
    /// revision (see [`TournamentTableDetail::revision`]). `by` as for
    /// [`Games::act`].
    pub fn tournament_act(
        &self,
        id: Uuid,
        table: u32,
        player: Uuid,
        by: Control,
        req: &ActionRequest,
        now: u64,
    ) -> Result<TournamentDetail, GameError> {
        let mut reg = self.lock();
        self.mutate_tournament(
            &mut reg,
            id,
            now,
            |e, moves| {
                let current = e.table_revision(table).ok_or(RuleError::UnknownTable)?;
                if current != req.revision {
                    return Err(GameError::Stale {
                        current,
                        given: req.revision,
                    });
                }
                check_turn_deadline(e.tournament.turn_mark_at(table), player, now, &self.timing)?;
                let update = e.tournament.act(table, player, req.action.clone(), now)?;
                e.meta.accepted_action(player, by);
                if let Some(prizes) = update.settlement {
                    moves.extend(Move::prizes(prizes));
                }
                Ok(())
            },
            |e| tournament_detail(e, Some(player), now),
        )
    }
}

fn check_turn_deadline(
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

/// Publishes `Topic::Account` for every player whose membership differs
/// between `before` and `after` (joined, left, moved, flagged leaving...).
fn publish_membership(
    hub: &crate::notify::Hub,
    before: &BTreeMap<Uuid, Membership>,
    after: &BTreeMap<Uuid, Membership>,
) {
    for (player, m) in after {
        if before.get(player) != Some(m) {
            hub.publish(&Topic::Account(*player));
        }
    }
    for player in before.keys().filter(|p| !after.contains_key(p)) {
        hub.publish(&Topic::Account(*player));
    }
}

/// Publishes `Topic::Turn` for every player whose turn in `after` is new:
/// not already in `before` with the same mark. A player who was to act before
/// and still is, with the same clock, is not woken again.
fn publish_turns(
    hub: &crate::notify::Hub,
    before: &[(Uuid, TurnMark)],
    after: &[(Uuid, TurnMark)],
) {
    for turn in after.iter().filter(|t| !before.contains(t)) {
        hub.publish(&Topic::Turn(turn.0));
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

#[derive(Clone, Copy)]
enum RevenueSource<'a> {
    Cash(&'a [StoredHand]),
    Tournament(&'a Tournament),
}

/// Blinds and folded wagers count; chips handed back uncalled do not.
fn cash_weights(hand: &StoredHand) -> Result<Vec<(Uuid, u64)>, StoreError> {
    let mut chips = BTreeMap::<usize, u64>::new();
    for action in &hand.record.actions {
        let amount = chips.entry(action.seat).or_default();
        *amount = amount
            .checked_add(action.amount)
            .ok_or(StoreError::AmountTooLarge)?;
    }
    for returned in &hand.record.returns {
        let amount = chips.entry(returned.seat).or_default();
        *amount = amount
            .checked_sub(returned.amount)
            .ok_or_else(|| StoreError::Invariant("uncalled return exceeds contribution".into()))?;
    }
    Ok(hand
        .players
        .iter()
        .map(|p| (p.player, chips.get(&p.seat).copied().unwrap_or_default()))
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn write_game(
    tx: &crate::store::Tx<'_>,
    game: &str,
    source: RevenueSource<'_>,
    cfg: &Config,
    json: &str,
    revision: u64,
    asset: &AssetConfig,
    moves: &[Move],
    escrow: u64,
    now: u64,
) -> Result<(), StoreError> {
    let wt = &cfg.withdrawals;
    if let (RevenueSource::Cash(hands), true) = (source, asset.is_onchain()) {
        // What every player put into the pots of the finished hands counts
        // before anything is cashed out, so an automatic withdrawal sees it.
        for hand in hands {
            for (player, chips) in cash_weights(hand)? {
                tx.add_turnover(&player.to_string(), &asset.id, chips, wt.playthrough_bps)?;
            }
        }
    }
    let mut ordered: Vec<&Move> = moves.iter().collect();
    ordered.sort_by_key(|m| m.order());
    for mv in ordered {
        match *mv {
            Move::Debit(p, n) => tx.game_debit(&p.to_string(), &asset.id, game, n, now)?,
            Move::Refund(p, n) => tx.game_credit(&p.to_string(), &asset.id, game, n, now)?,
            Move::CashOut(p, n) => {
                if let Some(w) = tx.game_cash_out(&p.to_string(), asset, game, n, wt, now)? {
                    tracing::info!(withdrawal = %w.id, asset = %asset.id, chips = w.chips, "auto-withdrawal queued");
                }
            }
            Move::Entered(p, n) => {
                if asset.is_onchain() {
                    tx.add_turnover(&p.to_string(), &asset.id, n, wt.playthrough_bps)?;
                }
            }
            Move::Revenue(n) => match source {
                RevenueSource::Cash(hands) => {
                    let mut remaining = n;
                    for hand in hands.iter().filter(|h| h.record.rake > 0) {
                        let rake = hand.record.rake;
                        remaining = remaining.checked_sub(rake).ok_or_else(|| {
                            StoreError::Invariant("hand rake exceeds table rake".into())
                        })?;
                        tx.share_game_revenue(
                            game,
                            asset,
                            RevenueKind::Rake,
                            rake,
                            &cash_weights(hand)?,
                            &cfg.referrals,
                            now,
                        )?;
                    }
                    if remaining != 0 {
                        return Err(StoreError::Invariant("missing raked hand".into()));
                    }
                }
                RevenueSource::Tournament(t) => {
                    let weights: Vec<_> = t.entrants().map(|p| (p, t.fee())).collect();
                    tx.share_game_revenue(
                        game,
                        asset,
                        RevenueKind::TournamentFee,
                        n,
                        &weights,
                        &cfg.referrals,
                        now,
                    )?;
                }
            },
        }
    }
    let kind = match source {
        RevenueSource::Cash(_) => KIND_TABLE,
        RevenueSource::Tournament(_) => KIND_TOURNAMENT,
    };
    tx.upsert_snapshot(game, kind, json, revision, now)?;
    tx.check_escrow(game, escrow)
}

/// What a quick seat request is for.
#[derive(Clone, Copy)]
enum Target<'a> {
    /// The tables of the lobby preset with this name.
    Preset(&'a str),
    /// Any table of an asset, optionally of one big blind.
    Asset {
        asset: &'a str,
        big_blind: Option<u64>,
    },
    /// The tables users opened with the stakes of this game id.
    UserGame(&'a str),
}

/// Groups the lobby's cash games: asset, big blind, seats, small blind,
/// buy-in range and preset (the order of the game list).
type GameKey = (String, u64, usize, u64, u64, u64, Option<String>);

pub(super) fn table_info(e: &CashEntry) -> TableInfo {
    let s = e.table.summary();
    TableInfo {
        id: e.id,
        name: e.meta.name.clone(),
        asset: e.meta.asset.clone(),
        owner: e.meta.owner,
        lobby: e.meta.lobby.clone(),
        revision: e.revision,
        config: s.config,
        occupied: s.occupied,
        free: s.free,
        hand_live: s.hand_live,
    }
}

/// Seats `player` at `e` within the buy-in range `allowed` for them. An
/// out-of-range buy-in is reported with that range in the message.
fn join_seat(
    e: &mut CashEntry,
    player: Uuid,
    buy_in: u64,
    seat: Option<usize>,
    allowed: RangeInclusive<u64>,
) -> Result<(), GameError> {
    match e.table.join_within(player, buy_in, seat, allowed.clone()) {
        Ok(_) => Ok(()),
        Err(RuleError::BuyInOutOfRange) => Err(buy_in_error(&[allowed])),
        Err(other) => Err(other.into()),
    }
}

/// `buy_in_out_of_range` naming what this player may bring.
fn buy_in_error(ranges: &[RangeInclusive<u64>]) -> GameError {
    let mut texts: Vec<String> = ranges
        .iter()
        .map(|r| format!("between {} and {} chips", r.start(), r.end()))
        .collect();
    texts.dedup();
    GameError::BuyInOutOfRange(format!("the buy-in must be {}", texts.join(" or ")))
}

pub(super) fn table_detail(
    e: &CashEntry,
    viewer: Option<Uuid>,
    buy_in: Option<BuyInRange>,
    timing: &TableTiming,
) -> TableDetail {
    let table = e.view(viewer);
    TableDetail {
        turn_deadline: turn_deadline(table.turn_started_at, timing),
        last_hand: e.table.last_hand(),
        id: e.id,
        name: e.meta.name.clone(),
        asset: e.meta.asset.clone(),
        owner: e.meta.owner,
        lobby: e.meta.lobby.clone(),
        game: ids::game_id(
            e.meta.lobby.as_deref(),
            &e.meta.asset,
            &e.table.summary().config,
        ),
        revision: e.revision,
        names: e.meta.names.clone(),
        buy_in,
        table,
    }
}

/// One tournament table as `viewer` sees it, with its own revision.
fn tournament_table_detail(
    e: &TournamentEntry,
    table: u32,
    viewer: Option<Uuid>,
    timing: &TableTiming,
) -> Result<TournamentTableDetail, GameError> {
    let view = e.table_view(table, viewer)?;
    let revision = e.table_revision(table).ok_or(RuleError::UnknownTable)?;
    Ok(TournamentTableDetail {
        tournament: e.id,
        turn_deadline: turn_deadline(view.turn_started_at, timing),
        revision,
        last_hand: e.tournament.last_hand(table),
        names: e.meta.names.clone(),
        table: view,
    })
}

/// When the actor whose clock started at `started` times out (Unix ms).
pub(super) fn turn_deadline(started: Option<u64>, timing: &TableTiming) -> Option<u64> {
    started.map(|t| t.saturating_add(timing.turn_timeout_ms))
}

pub(super) fn tournament_detail(
    e: &TournamentEntry,
    viewer: Option<Uuid>,
    now: u64,
) -> TournamentDetail {
    TournamentDetail {
        id: e.id,
        name: e.meta.name.clone(),
        asset: e.meta.asset.clone(),
        owner: e.meta.owner,
        lobby: e.meta.lobby.clone(),
        revision: e.revision,
        names: e.meta.names.clone(),
        tournament: e.tournament.view(viewer, now),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        history::HandOrigin,
        poker::{
            CompletedHand,
            engine::{Action, Hand},
        },
    };

    #[test]
    fn rake_weights_include_folded_blinds_but_not_uncalled_raises() {
        let mut hand = Hand::new(&[1000; 3], 0, 5, 10).unwrap();
        hand.act(0, Action::Raise { to: 300 }).unwrap();
        hand.act(1, Action::Fold).unwrap();
        hand.act(2, Action::Fold).unwrap();
        let players = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let stored = StoredHand::new(
            HandOrigin {
                table: Some(Uuid::new_v4()),
                tournament: None,
                asset: "eth",
            },
            CompletedHand {
                id: Uuid::new_v4(),
                number: 1,
                table: None,
                started_at: 1,
                ended_at: 2,
                players: players.into_iter().map(Some).collect(),
                record: hand.record().unwrap(),
            },
            &BTreeMap::new(),
        );
        assert_eq!(
            cash_weights(&stored).unwrap(),
            [(players[0], 10), (players[1], 5), (players[2], 10)]
        );
    }
}
