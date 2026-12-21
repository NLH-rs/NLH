//! Read-only views: a player's games and turns, and table/tournament details.

use std::sync::atomic::Ordering;

use uuid::Uuid;

use super::registry::{Games, Registry};

use super::{
    GameError, ids,
    model::{
        BuyInRange, CashEntry, PlayerGames, PlayerTable, PlayerTournament, TableDetail, TableInfo,
        TournamentDetail, TournamentEntry, TournamentTableDetail, Turn, TurnKind, TurnView, Turns,
    },
};
use crate::{
    poker::{RuleError, TableTiming},
    store::Store,
};

impl Games {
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

    pub(super) fn detail_of(
        &self,
        reg: &Registry,
        id: Uuid,
        viewer: Option<Uuid>,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
        Ok(self.detail(reg, e, viewer, now))
    }

    pub(super) fn detail(
        &self,
        reg: &Registry,
        e: &CashEntry,
        viewer: Option<Uuid>,
        now: u64,
    ) -> TableDetail {
        let buy_in = viewer.filter(|v| !e.table.contains(*v)).map(|v| {
            let range = self.allowed_buy_in(reg, e, v, now);
            BuyInRange {
                min: *range.start(),
                max: *range.end(),
            }
        });
        table_detail(e, viewer, buy_in, &self.timing, &self.store)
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
        tournament_table_detail(e, table, viewer, &self.timing, &self.store)
    }

    /// Look up just this player's seats, in creation order within each list.
    pub fn player_games(&self, player: Uuid) -> PlayerGames {
        let reg = self.lock();
        let Some(mine) = reg.seats.of(player) else {
            return PlayerGames::default();
        };
        let mut tables: Vec<(u64, Uuid, PlayerTable)> = mine
            .cash
            .iter()
            .filter_map(|id| {
                let e = reg.cash.get(id)?;
                let seat = e.table.seat_of(player)?;
                Some((
                    e.meta.created_at,
                    e.id,
                    PlayerTable {
                        id: e.id,
                        game: ids::game_id(
                            e.meta.lobby.as_deref(),
                            &e.meta.asset,
                            e.table.config(),
                        ),
                        name: e.meta.name.clone(),
                        asset: e.meta.asset.clone(),
                        seat,
                        leaving: e.table.is_leaving(player),
                    },
                ))
            })
            .collect();
        let mut tournaments: Vec<(u64, Uuid, PlayerTournament)> = mine
            .tournaments
            .iter()
            .filter_map(|(id, &table)| {
                let e = reg.tournaments.get(id)?;
                Some((
                    e.meta.created_at,
                    e.id,
                    PlayerTournament {
                        id: e.id,
                        name: e.meta.name.clone(),
                        asset: e.meta.asset.clone(),
                        phase: e.tournament.phase(),
                        table,
                    },
                ))
            })
            .collect();
        drop(reg);
        tables.sort_unstable_by_key(|(created, id, _)| (*created, *id));
        tournaments.sort_unstable_by_key(|(created, id, _)| (*created, *id));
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
        for (id, &table) in &mine.tournaments {
            let (Some(no), Some(e)) = (table, reg.tournaments.get(id)) else {
                continue;
            };
            out.seats += 1;
            if !e
                .tournament
                .turn_mark_at(no)
                .is_some_and(|(actor, _)| actor == player)
            {
                continue;
            }
            let Ok(detail) =
                tournament_table_detail(e, no, Some(player), &self.timing, &self.store)
            else {
                continue;
            };
            if let Some(turn_deadline) = detail.turn_deadline {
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
}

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

pub(super) fn table_detail(
    e: &CashEntry,
    viewer: Option<Uuid>,
    buy_in: Option<BuyInRange>,
    timing: &TableTiming,
    store: &Store,
) -> TableDetail {
    let table = e.view(viewer, store);
    TableDetail {
        turn_deadline: turn_deadline(table.turn_started_at, timing),
        last_hand: e.table.last_hand(),
        id: e.id,
        name: e.meta.name.clone(),
        asset: e.meta.asset.clone(),
        owner: e.meta.owner,
        lobby: e.meta.lobby.clone(),
        game: ids::game_id(e.meta.lobby.as_deref(), &e.meta.asset, e.table.config()),
        revision: e.revision,
        names: e.meta.names.clone(),
        buy_in,
        table,
    }
}

/// One tournament table as `viewer` sees it, with its own revision.
pub(super) fn tournament_table_detail(
    e: &TournamentEntry,
    table: u32,
    viewer: Option<Uuid>,
    timing: &TableTiming,
    store: &Store,
) -> Result<TournamentTableDetail, GameError> {
    let view = e.table_view(table, viewer, store)?;
    let revision = e
        .tournament
        .table_revision(table)
        .ok_or(RuleError::UnknownTable)?;
    let names = view
        .seats
        .iter()
        .flatten()
        .filter_map(|seat| {
            e.meta
                .names
                .get(&seat.player)
                .map(|name| (seat.player, name.clone()))
        })
        .collect();
    Ok(TournamentTableDetail {
        tournament: e.id,
        turn_deadline: turn_deadline(view.turn_started_at, timing),
        revision,
        last_hand: e.tournament.last_hand(table),
        names,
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
