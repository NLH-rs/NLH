//! State and rules of the `[fair_play]` measures.
//!
//! Everything here lives in memory next to the registry, under the same lock,
//! and is deliberately not persisted: a restart forgets recent cash-outs
//! (anti-ratholing) and seat addresses (one address per table). The ledger
//! and the game snapshots never depend on it.
//!
//! * **Table limit**: counted from the registry itself, a seat marked leaving
//!   counts until it is removed.
//! * **Anti-ratholing**: when a seat is cashed out, `(player, game)` maps to
//!   the chips taken and the time. A *game* is a lobby preset (all its tables)
//!   or a single user-created table. Rejoining the game within
//!   `fair_play.rathole_secs` needs at least those chips.
//! * **One address per table**: the client address of every seat and
//!   tournament registration, kept while the seat or registration exists.

use std::{collections::HashMap, net::IpAddr, ops::RangeInclusive};

use uuid::Uuid;

use super::{
    GameError,
    model::CashEntry,
    service::{Games, Registry},
};
use crate::{
    notify::Topic,
    poker::{RuleError, tournament::Phase},
};

/// What a "game" means for anti-ratholing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum GameRef {
    /// Every table of a lobby preset.
    Preset(String),
    /// One user-created table.
    Table(Uuid),
}

impl GameRef {
    pub fn of(e: &CashEntry) -> Self {
        match &e.meta.lobby {
            Some(preset) => Self::Preset(preset.clone()),
            None => Self::Table(e.id),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CashedOut {
    chips: u64,
    at: u64,
}

/// The in-memory fair-play bookkeeping.
#[derive(Default)]
pub(super) struct FairState {
    cashed_out: HashMap<(Uuid, GameRef), CashedOut>,
    /// Table id to (seated player to client address).
    seat_ips: HashMap<Uuid, HashMap<Uuid, IpAddr>>,
    /// Registering tournament id to (entrant to client address).
    entrant_ips: HashMap<Uuid, HashMap<Uuid, IpAddr>>,
}

fn taken_by_other(ips: Option<&HashMap<Uuid, IpAddr>>, player: Uuid, ip: IpAddr) -> bool {
    ips.is_some_and(|m| m.iter().any(|(p, i)| *p != player && *i == ip))
}

impl FairState {
    /// The buy-in range `player` may use for `game`, whose tables allow
    /// `table`: widened to the chips left with while the rathole window is open.
    fn allowed(
        &self,
        player: Uuid,
        game: &GameRef,
        table: RangeInclusive<u64>,
        window_ms: u64,
        now: u64,
    ) -> RangeInclusive<u64> {
        match self.cashed_out.get(&(player, game.clone())) {
            Some(c) if now.saturating_sub(c.at) < window_ms => {
                (*table.start()).max(c.chips)..=(*table.end()).max(c.chips)
            }
            _ => table,
        }
    }

    fn record(&mut self, player: Uuid, game: GameRef, chips: u64, now: u64) {
        if chips == 0 {
            self.cashed_out.remove(&(player, game));
        } else {
            self.cashed_out
                .insert((player, game), CashedOut { chips, at: now });
        }
    }

    /// Drops expired memories; returns the games that had one.
    fn prune(&mut self, window_ms: u64, now: u64) -> Vec<GameRef> {
        let mut expired = Vec::new();
        self.cashed_out.retain(|(_, game), c| {
            let keep = now.saturating_sub(c.at) < window_ms;
            if !keep && !expired.contains(game) {
                expired.push(game.clone());
            }
            keep
        });
        expired
    }

    pub fn seat_conflict(&self, table: Uuid, player: Uuid, ip: IpAddr) -> bool {
        taken_by_other(self.seat_ips.get(&table), player, ip)
    }

    pub fn note_seat(&mut self, table: Uuid, player: Uuid, ip: IpAddr) {
        self.seat_ips.entry(table).or_default().insert(player, ip);
    }

    /// Forgets the addresses of players no longer seated at `e`.
    pub fn sync_seats(&mut self, e: &CashEntry) {
        if let Some(ips) = self.seat_ips.get_mut(&e.id) {
            ips.retain(|player, _| e.table.contains(*player));
            if ips.is_empty() {
                self.seat_ips.remove(&e.id);
            }
        }
    }

    pub fn drop_table(&mut self, table: Uuid) {
        self.seat_ips.remove(&table);
    }

    pub fn entrant_conflict(&self, tournament: Uuid, player: Uuid, ip: IpAddr) -> bool {
        taken_by_other(self.entrant_ips.get(&tournament), player, ip)
    }

    pub fn note_entrant(&mut self, tournament: Uuid, player: Uuid, ip: IpAddr) {
        self.entrant_ips
            .entry(tournament)
            .or_default()
            .insert(player, ip);
    }

    /// Forgets the addresses of players who are no longer registered; once
    /// registration closed nobody can conflict any more.
    pub fn sync_entrants(
        &mut self,
        tournament: Uuid,
        registering: bool,
        still: impl Fn(Uuid) -> bool,
    ) {
        if !registering {
            self.entrant_ips.remove(&tournament);
        } else if let Some(ips) = self.entrant_ips.get_mut(&tournament) {
            ips.retain(|player, _| still(*player));
            if ips.is_empty() {
                self.entrant_ips.remove(&tournament);
            }
        }
    }

    pub fn drop_tournament(&mut self, tournament: Uuid) {
        self.entrant_ips.remove(&tournament);
    }
}

impl Games {
    fn rathole_window_ms(&self) -> u64 {
        self.cfg.fair_play.rathole_secs.saturating_mul(1000)
    }

    /// The buy-in range `player` may use at `e` right now.
    pub(super) fn allowed_buy_in(
        &self,
        reg: &Registry,
        e: &CashEntry,
        player: Uuid,
        now: u64,
    ) -> RangeInclusive<u64> {
        let config = e.table.config();
        reg.fair.allowed(
            player,
            &GameRef::of(e),
            config.min_buy_in..=config.max_buy_in,
            self.rathole_window_ms(),
            now,
        )
    }

    /// The buy-in range `player` may use at the tables of lobby preset `name`
    /// whose own limits are `table`.
    pub(super) fn allowed_preset_buy_in(
        &self,
        reg: &Registry,
        name: &str,
        table: RangeInclusive<u64>,
        player: Uuid,
        now: u64,
    ) -> RangeInclusive<u64> {
        reg.fair.allowed(
            player,
            &GameRef::Preset(name.to_owned()),
            table,
            self.rathole_window_ms(),
            now,
        )
    }

    /// 409 `table_limit` when `player` already sits at the most cash tables.
    pub(super) fn check_table_limit(&self, reg: &Registry, player: Uuid) -> Result<(), GameError> {
        let seated = reg
            .cash
            .values()
            .filter(|e| e.table.contains(player))
            .count();
        if seated >= self.cfg.fair_play.max_cash_tables as usize {
            return Err(RuleError::TableLimit.into());
        }
        Ok(())
    }

    /// Whether `player` joining table `id` from `ip` would sit next to another
    /// account from the same address (always `false` when the rule is off or
    /// the address is unknown).
    pub(super) fn seat_conflict(
        &self,
        reg: &Registry,
        id: Uuid,
        player: Uuid,
        ip: Option<IpAddr>,
    ) -> bool {
        self.cfg.fair_play.one_address_per_table
            && ip.is_some_and(|ip| reg.fair.seat_conflict(id, player, ip))
    }

    /// Remembers the address of a seat just taken.
    pub(super) fn note_seat(&self, reg: &mut Registry, id: Uuid, player: Uuid, ip: Option<IpAddr>) {
        if let (true, Some(ip)) = (self.cfg.fair_play.one_address_per_table, ip) {
            reg.fair.note_seat(id, player, ip);
        }
    }

    /// Whether `player` registering for tournament `id` from `ip` conflicts.
    pub(super) fn entrant_conflict(
        &self,
        reg: &Registry,
        id: Uuid,
        player: Uuid,
        ip: Option<IpAddr>,
    ) -> bool {
        self.cfg.fair_play.one_address_per_table
            && ip.is_some_and(|ip| reg.fair.entrant_conflict(id, player, ip))
    }

    /// Remembers the address of a registration just made.
    pub(super) fn note_entrant(
        &self,
        reg: &mut Registry,
        id: Uuid,
        player: Uuid,
        ip: Option<IpAddr>,
    ) {
        let registering = reg.tournaments.get(&id).is_some_and(|e| {
            e.tournament.phase() == Phase::Registering && e.tournament.contains(player)
        });
        if let (true, true, Some(ip)) = (registering, self.cfg.fair_play.one_address_per_table, ip)
        {
            reg.fair.note_entrant(id, player, ip);
        }
    }

    /// Records what a committed change cashed out of cash table `table`
    /// (anti-ratholing) and refreshes its seat addresses. Called by `publish`
    /// after the table entered the registry, so that viewers rendered afterwards see it.
    pub(super) fn record_cash_outs(
        &self,
        reg: &mut Registry,
        table: Uuid,
        cash_outs: impl Iterator<Item = (Uuid, u64)>,
        now: u64,
    ) {
        let Some(e) = reg.cash.get(&table) else {
            return;
        };
        reg.fair.sync_seats(e);
        if self.rathole_window_ms() == 0 {
            return;
        }
        let game = GameRef::of(e);
        let mut changed = false;
        for (player, chips) in cash_outs {
            reg.fair.record(player, game.clone(), chips, now);
            changed = true;
        }
        if changed {
            self.notify_game(reg, &game, Some(e.id));
        }
    }

    /// Forgets expired cash-outs; the driver calls this every tick.
    pub(super) fn expire_cash_outs(&self, reg: &mut Registry, now: u64) {
        let expired = reg.fair.prune(self.rathole_window_ms(), now);
        for game in expired {
            self.notify_game(reg, &game, None);
        }
    }

    /// The buy-in range shown to viewers depends on the cash-out memory, so
    /// tell everyone watching a table of `game` to look again (identical
    /// renderings are not sent twice, see the WebSocket module).
    fn notify_game(&self, reg: &Registry, game: &GameRef, except: Option<Uuid>) {
        let hub = self.store.hub();
        for e in reg.cash.values() {
            if Some(e.id) != except && GameRef::of(e) == *game {
                hub.publish(&Topic::Table(e.id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().expect("ip")
    }

    #[test]
    fn the_range_widens_to_the_chips_left_with_until_the_window_closes() {
        let mut fair = FairState::default();
        let (p, q) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let game = GameRef::Preset("g".into());
        let table = 40..=200;
        let allowed =
            |fair: &FairState, who, now| fair.allowed(who, &game, table.clone(), 1_000, now);
        assert_eq!(allowed(&fair, p, 0), 40..=200);

        fair.record(p, game.clone(), 150, 10);
        assert_eq!(allowed(&fair, p, 10), 150..=200);
        assert_eq!(allowed(&fair, q, 10), 40..=200, "per player");
        assert_eq!(allowed(&fair, p, 1_009), 150..=200);
        assert_eq!(
            allowed(&fair, p, 1_010),
            40..=200,
            "closed exactly at the window"
        );

        // Leaving with more than the maximum raises both ends.
        fair.record(p, game.clone(), 500, 20);
        assert_eq!(allowed(&fair, p, 20), 500..=500);
        // A window of 0 never applies.
        assert_eq!(fair.allowed(p, &game, table.clone(), 0, 20), 40..=200);
        // Leaving with nothing (a bust) clears the memory.
        fair.record(p, game.clone(), 0, 30);
        assert_eq!(allowed(&fair, p, 30), 40..=200);
        // Other games are separate.
        fair.record(p, game, 150, 40);
        let other = GameRef::Table(Uuid::from_u128(9));
        assert_eq!(fair.allowed(p, &other, table, 1_000, 40), 40..=200);
    }

    #[test]
    fn pruning_reports_each_expired_game_once() {
        let mut fair = FairState::default();
        let game = GameRef::Preset("g".into());
        for n in 1..=3 {
            fair.record(Uuid::from_u128(n), game.clone(), 100, 0);
        }
        fair.record(Uuid::from_u128(9), GameRef::Preset("h".into()), 100, 900);
        assert_eq!(fair.prune(1_000, 999), Vec::<GameRef>::new());
        assert_eq!(fair.prune(1_000, 1_000), vec![game]);
        assert_eq!(fair.cashed_out.len(), 1);
    }

    #[test]
    fn addresses_conflict_only_between_different_players() {
        let mut fair = FairState::default();
        let (table, a, b) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        fair.note_seat(table, a, ip("10.0.0.1"));
        assert!(!fair.seat_conflict(table, a, ip("10.0.0.1")), "own seat");
        assert!(fair.seat_conflict(table, b, ip("10.0.0.1")));
        assert!(!fair.seat_conflict(table, b, ip("10.0.0.2")));
        assert!(!fair.seat_conflict(Uuid::from_u128(7), b, ip("10.0.0.1")));

        fair.note_entrant(table, a, ip("10.0.0.1"));
        assert!(fair.entrant_conflict(table, b, ip("10.0.0.1")));
        fair.sync_entrants(table, true, |p| p != a);
        assert!(!fair.entrant_conflict(table, b, ip("10.0.0.1")));
        fair.note_entrant(table, a, ip("10.0.0.1"));
        fair.sync_entrants(table, false, |_| true);
        assert!(!fair.entrant_conflict(table, b, ip("10.0.0.1")), "started");
    }
}
