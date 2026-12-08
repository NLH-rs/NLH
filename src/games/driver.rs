//! The background driver: [`Games::tick`] advances every game (deals due
//! hands, expires turns, runs tournaments), maintains the lobby and closes
//! finished tournaments; [`run_driver`] calls it every `games.tick_ms`.

use std::{sync::Arc, time::Duration};

use tokio::{sync::watch, time::MissedTickBehavior};

use super::{
    GameError,
    service::{Games, Move, Staged},
};
use crate::{
    clock::Clock,
    poker::tournament::{Phase, Tournament},
};

/// What one [`Games::tick`] committed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickReport {
    /// Existing games whose new state was committed.
    pub changed: usize,
    /// Games opened (lobby tables and tournaments).
    pub opened: usize,
    /// Games removed (idle tables, retired tournaments).
    pub closed: usize,
    /// Changes that could not be committed and were dropped (retried next tick).
    pub failed: usize,
}

impl Games {
    /// Advances all games to `now` and commits what changed, in one database
    /// transaction (falling back to one transaction per game if that fails, so
    /// one broken game cannot stall the rest). Safe to call as often as
    /// desired: it persists nothing when nothing is due.
    pub fn tick(&self, now: u64) -> TickReport {
        let mut reg = self.lock();
        self.expire_cash_outs(&mut reg, now);
        let mut staged = Vec::new();
        // Empty tables are skipped, unless one still shows a finished hand that
        // is due to be cleared.
        for e in reg
            .cash
            .values()
            .filter(|e| !e.table.is_empty() || e.table.shows_hand())
        {
            let mut next = e.clone();
            let rake_before = next.table.rake_taken();
            let out = next.table.tick(now, &self.timing);
            if !(out.changed || !out.cash_outs.is_empty()) {
                continue;
            }
            match next.revision.checked_add(1) {
                Some(rev) => next.revision = rev,
                None => continue,
            }
            next.settle(now);
            let mut moves: Vec<Move> = Move::cash_outs(out.cash_outs).collect();
            moves.extend(Move::rake(rake_before, &next.table));
            staged.push(Staged::Cash(Box::new(next), moves));
        }
        let retention_ms = self.cfg.games.finished_retention_secs.saturating_mul(1000);
        for e in reg.tournaments.values() {
            if let Some(ended) = e.meta.ended_at {
                if now.saturating_sub(ended) >= retention_ms && !e.active() {
                    staged.push(Staged::CloseTournament(e.id));
                }
                continue;
            }
            if !e.active() {
                continue;
            }
            let mut next = e.clone();
            let fees_before = next.tournament.fees_collected();
            let update = next.tournament.tick(now, &self.timing);
            if !update.changed {
                continue;
            }
            let Some(rev) = next.revision.checked_add(1) else {
                continue;
            };
            next.revision = rev;
            next.settle(now);
            let mut moves: Vec<Move> = update
                .settlement
                .map(|p| Move::prizes(p).collect())
                .unwrap_or_default();
            moves.extend(Move::fees(fees_before, &next.tournament));
            staged.push(Staged::Tournament(Box::new(next), moves));
        }
        self.maintain_lobby(&reg, now, &mut staged);
        self.flush(&mut reg, staged, now)
    }

    /// Opens missing lobby games and retires idle empty tables.
    fn maintain_lobby(&self, reg: &super::service::Registry, now: u64, staged: &mut Vec<Staged>) {
        let idle_ms = self.cfg.games.idle_table_secs.saturating_mul(1000);
        let idle = |e: &super::model::CashEntry| {
            e.table.is_empty()
                && e.empty_since
                    .is_some_and(|t| now.saturating_sub(t) >= idle_ms)
        };
        let mut tables = reg.cash.len();
        for preset in &self.cfg.lobby.cash {
            let mine: Vec<_> = reg
                .cash
                .values()
                .filter(|e| e.meta.lobby.as_deref() == Some(preset.name.as_str()))
                .collect();
            let open = mine.iter().filter(|e| e.table.free_seats() > 0).count();
            let min_open = usize::try_from(preset.min_open).unwrap_or(usize::MAX);
            if open < min_open {
                for _ in 0..min_open - open {
                    if tables >= self.cfg.games.max_tables {
                        tracing::debug!(preset = %preset.name, "table capacity reached; lobby table not opened");
                        break;
                    }
                    match self.preset_entry(preset, now) {
                        Ok(entry) => {
                            staged.push(Staged::Cash(Box::new(entry), Vec::new()));
                            tables += 1;
                        }
                        Err(e) => {
                            tracing::error!(preset = %preset.name, error = %e, "cannot open lobby table")
                        }
                    }
                }
            } else if open > min_open {
                let mut surplus = open - min_open;
                let mut removable: Vec<_> = mine.iter().filter(|e| idle(e)).collect();
                removable.sort_by_key(|e| (e.empty_since, e.id));
                for e in removable {
                    if surplus == 0 {
                        break;
                    }
                    staged.push(Staged::CloseCash(e.id));
                    surplus -= 1;
                }
            }
        }
        // User-created tables, and lobby tables whose preset left the config.
        for e in reg.cash.values().filter(|e| idle(e)) {
            let managed = e
                .meta
                .lobby
                .as_ref()
                .is_some_and(|n| self.cfg.lobby.cash.iter().any(|c| &c.name == n));
            if !managed {
                staged.push(Staged::CloseCash(e.id));
            }
        }
        for template in &self.cfg.lobby.tournaments {
            let registering = reg.tournaments.values().any(|e| {
                e.meta.lobby.as_deref() == Some(template.name.as_str())
                    && e.tournament.phase() == Phase::Registering
            });
            if registering || self.check_tournament_capacity(reg).is_err() {
                continue;
            }
            let opened = super::tournament_config(template)
                .and_then(Tournament::new)
                .map_err(GameError::from)
                .map(|t| {
                    self.new_tournament_entry(
                        template.name.clone(),
                        &template.asset,
                        None,
                        Some(template.name.clone()),
                        t,
                        now,
                    )
                });
            match opened {
                Ok(entry) => staged.push(Staged::Tournament(Box::new(entry), Vec::new())),
                Err(e) => {
                    tracing::error!(template = %template.name, error = %e, "cannot open lobby tournament")
                }
            }
        }
    }

    /// Commits `staged` and publishes it; see [`Games::tick`].
    fn flush(
        &self,
        reg: &mut super::service::Registry,
        staged: Vec<Staged>,
        now: u64,
    ) -> TickReport {
        let mut report = TickReport::default();
        if staged.is_empty() {
            return report;
        }
        let count = |report: &mut TickReport, items: &[Staged]| {
            for item in items {
                match item {
                    Staged::Cash(e, _) if e.revision == 1 => report.opened += 1,
                    Staged::Tournament(e, _) if e.revision == 1 => report.opened += 1,
                    Staged::Cash(..) | Staged::Tournament(..) => report.changed += 1,
                    Staged::CloseCash(_) | Staged::CloseTournament(_) => report.closed += 1,
                }
            }
        };
        match self.commit(&staged, now) {
            Ok(()) => {
                count(&mut report, &staged);
                self.publish(reg, staged, now);
            }
            Err(batch_error) => {
                tracing::warn!(error = %batch_error, games = staged.len(), "tick commit failed; retrying one game at a time");
                for item in staged {
                    let items = vec![item];
                    match self.commit(&items, now) {
                        Ok(()) => {
                            count(&mut report, &items);
                            self.publish(reg, items, now);
                        }
                        Err(e) => {
                            report.failed += 1;
                            tracing::error!(error = %e, "game change dropped; keeping the previous state");
                        }
                    }
                }
            }
        }
        report
    }
}

/// Runs [`Games::tick`] every `games.tick_ms` on the blocking pool until
/// `shutdown` turns `true`. The tick in flight always completes first.
pub async fn run_driver(games: Arc<Games>, clock: Clock, mut shutdown: watch::Receiver<bool>) {
    let period = Duration::from_millis(games.cfg.games.tick_ms.max(1));
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tracing::info!(tick_ms = games.cfg.games.tick_ms, "game driver started");
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }
        let g = Arc::clone(&games);
        let now = clock.now();
        match tokio::task::spawn_blocking(move || g.tick(now)).await {
            Ok(report) if report != TickReport::default() => {
                tracing::debug!(?report, "driver tick");
            }
            Ok(_) => {}
            Err(e) => tracing::error!(error = %e, "driver tick panicked"),
        }
    }
    tracing::info!("game driver stopped");
}
