//! Tournament operations: create, register, start, cancel and act.

use std::net::IpAddr;

use uuid::Uuid;

use super::{
    GameError,
    commit::{Move, Staged},
    model::{ActionRequest, Control, CreateTournament, TournamentDetail},
    registry::{Games, Registry, check_turn_deadline},
    views::tournament_detail,
};
use crate::{
    config::MAX_ENTRANTS_LIMIT,
    poker::{RuleError, tournament::Tournament},
};

impl Games {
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
                let current = e
                    .tournament
                    .table_revision(table)
                    .ok_or(RuleError::UnknownTable)?;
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
