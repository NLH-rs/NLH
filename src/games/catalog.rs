//! Public lobby projections. A cash game's counts and best table to watch
//! change only on table creation, closure or an occupancy change. Ordinary
//! actions must not regroup the entire room for every HTTP or push reader.

use std::collections::{BTreeMap, HashMap};

use super::{
    GameError, ids,
    model::{CashEntry, GameInfo, TableInfo, TournamentInfo},
    registry::{Games, Registry},
    views::table_info,
};
use crate::{
    config::{AssetKind, Config},
    poker::tournament::Phase,
};

/// Asset, big blind, seats, small blind, buy-in range and optional preset.
/// Borrow keys for grouping; only the final rows need to own their strings.
type GameKey<'a> = (&'a str, u64, usize, u64, u64, u64, Option<&'a str>);

pub(super) struct CashCatalog {
    games: Vec<GameInfo>,
    by_id: HashMap<String, usize>,
}

impl CashCatalog {
    fn build<'a>(entries: impl Iterator<Item = &'a CashEntry>, cfg: &Config) -> Self {
        let mut groups: BTreeMap<GameKey<'_>, (GameInfo, usize)> = BTreeMap::new();
        for e in entries {
            let c = e.table.config();
            let key = (
                e.meta.asset.as_str(),
                c.big_blind,
                c.seats,
                c.small_blind,
                c.min_buy_in,
                c.max_buy_in,
                e.meta.lobby.as_deref(),
            );
            let (game, busiest) = groups.entry(key).or_insert_with(|| {
                let asset = cfg.asset(&e.meta.asset);
                (
                    GameInfo {
                        id: ids::game_id(e.meta.lobby.as_deref(), &e.meta.asset, c),
                        asset: e.meta.asset.clone(),
                        symbol: asset.map_or_else(|| e.meta.asset.clone(), |a| a.symbol.clone()),
                        real_money: asset.is_some_and(|a| a.kind != AssetKind::Play),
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
            let occupied = e.table.occupied();
            if (occupied, e.id) > (*busiest, game.watch_table) {
                *busiest = occupied;
                game.watch_table = e.id;
            }
            game.tables += 1;
            game.players += occupied;
            game.free_seats += c.seats - occupied;
        }
        let games: Vec<_> = groups.into_values().map(|(game, _)| game).collect();
        let by_id = games
            .iter()
            .enumerate()
            .map(|(i, g)| (g.id.clone(), i))
            .collect();
        Self { games, by_id }
    }
}

impl Registry {
    fn cash_catalog(&self, cfg: &Config) -> &CashCatalog {
        self.catalog
            .get_or_init(|| CashCatalog::build(self.cash.values(), cfg))
    }
}

// Only the page needs sorting. Each key ends in a unique game id, so the
// result is deterministic even when many games opened on the same tick.
fn first_page<T, K: Ord>(mut entries: Vec<T>, limit: usize, key: impl Fn(&T) -> K) -> Vec<T> {
    if entries.len() > limit {
        entries.select_nth_unstable_by_key(limit, &key);
        entries.truncate(limit);
    }
    entries.sort_unstable_by_key(key);
    entries
}

impl Games {
    /// Lobby tables first, then oldest first.
    pub fn list_tables(&self, asset: Option<&str>, limit: usize) -> Vec<TableInfo> {
        let reg = self.lock();
        let entries = reg
            .cash
            .values()
            .filter(|e| asset.is_none_or(|a| e.meta.asset == a))
            .collect();
        first_page(entries, limit, |e| {
            (e.meta.lobby.is_none(), e.meta.created_at, e.id)
        })
        .into_iter()
        .map(table_info)
        .collect()
    }

    /// Tables grouped by asset, preset, size and stakes, in lobby order.
    pub fn list_games(&self, asset: Option<&str>, limit: usize) -> Vec<GameInfo> {
        let reg = self.lock();
        reg.cash_catalog(&self.cfg)
            .games
            .iter()
            .filter(|game| asset.is_none_or(|a| game.asset == a))
            .take(limit)
            .cloned()
            .collect()
    }

    /// One cash game by id (see [`GameInfo::id`]).
    pub fn game(&self, id: &str) -> Result<GameInfo, GameError> {
        let reg = self.lock();
        let catalog = reg.cash_catalog(&self.cfg);
        catalog
            .by_id
            .get(id)
            .map(|&i| catalog.games[i].clone())
            .ok_or(GameError::NotFound("game"))
    }

    /// Keep joinable and live events ahead of history even on a short page.
    pub fn list_tournaments(&self, asset: Option<&str>, limit: usize) -> Vec<TournamentInfo> {
        let reg = self.lock();
        let entries = reg
            .tournaments
            .values()
            .filter(|e| asset.is_none_or(|a| e.meta.asset == a))
            .collect();
        first_page(entries, limit, |e| {
            let phase = match e.tournament.phase() {
                Phase::Registering => 0,
                Phase::Running => 1,
                Phase::Finished | Phase::Cancelled => 2,
            };
            (phase, e.meta.lobby.is_none(), e.meta.created_at, e.id)
        })
        .into_iter()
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_selection_matches_full_order_at_every_page_boundary() {
        let items = (0..97).map(|n| (n % 3, n % 7, 96 - n)).collect::<Vec<_>>();
        let mut sorted = items.clone();
        sorted.sort_unstable();
        for limit in 0..=items.len() + 1 {
            assert_eq!(
                first_page(items.clone(), limit, |v| *v),
                sorted[..limit.min(items.len())]
            );
        }
    }
}
