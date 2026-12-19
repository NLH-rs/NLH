//! Bounded public discovery over the live registries, in stable ID order.

use std::ops::Bound::{Excluded, Included, Unbounded};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Games, TableInfo, ids, service::table_info};
use crate::{
    config::AssetKind,
    poker::tournament::{Phase, TableSummary},
};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SpectatorMoney {
    Play,
    Real,
}

pub(crate) struct Discovery {
    pub asset: Option<String>,
    pub money: Option<SpectatorMoney>,
    pub text: String,
    pub terms: Vec<String>,
    pub limit: usize,
}

impl Discovery {
    fn matches(&self, fields: &[&str]) -> bool {
        if self.terms.is_empty() {
            return true;
        }
        let text = fields.join(" ").to_lowercase();
        self.terms.iter().all(|term| text.contains(term))
    }
}

#[derive(Serialize)]
pub(crate) struct DiscoveryPage<T> {
    items: Vec<T>,
    next: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct TournamentWatch {
    tournament: Uuid,
    name: String,
    asset: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    matched_players: Vec<String>,
    #[serde(flatten)]
    table: TableSummary,
}

fn page<T>(
    items: impl Iterator<Item = T>,
    limit: usize,
    cursor: impl Fn(&T) -> String,
) -> DiscoveryPage<T> {
    let mut items = items.take(limit + 1).collect::<Vec<_>>();
    let next = if items.len() > limit {
        items.pop();
        items.last().map(cursor)
    } else {
        None
    };
    DiscoveryPage { items, next }
}

impl Games {
    fn discovery_asset(&self, query: &Discovery, id: &str) -> Option<&str> {
        if query.asset.as_deref().is_some_and(|asset| asset != id) {
            return None;
        }
        let asset = self.cfg.asset(id)?;
        let play = asset.kind == AssetKind::Play;
        match query.money {
            Some(SpectatorMoney::Play) if !play => None,
            Some(SpectatorMoney::Real) if play => None,
            _ => Some(&asset.symbol),
        }
    }

    pub(crate) fn discover_cash(
        &self,
        query: &Discovery,
        game: Option<&str>,
        after: Option<Uuid>,
    ) -> DiscoveryPage<TableInfo> {
        let reg = self.lock();
        let exact_id = query.text.parse::<Uuid>().ok();
        let entries = reg
            .cash
            .range((after.map_or(Unbounded, Excluded), Unbounded));
        let matches = entries.filter_map(|(_, entry)| {
            let symbol = self.discovery_asset(query, &entry.meta.asset)?;
            let summary = entry.table.summary();
            if let Some(game) = game {
                let id = ids::game_id(
                    entry.meta.lobby.as_deref(),
                    &entry.meta.asset,
                    &summary.config,
                );
                if id != game {
                    return None;
                }
            } else if summary.occupied == 0
                && query.text != entry.meta.name.to_lowercase()
                && exact_id != Some(entry.id)
            {
                // Don't bury active games under empty tables, but honor an exact search.
                return None;
            }
            if !query.terms.is_empty() {
                let stakes = format!(
                    "{}/{}",
                    summary.config.small_blind, summary.config.big_blind
                );
                if !query.matches(&[
                    &entry.meta.name,
                    &entry.meta.asset,
                    symbol,
                    &stakes,
                    &entry.id.to_string(),
                ]) {
                    return None;
                }
            }
            Some(table_info(entry))
        });
        page(matches, query.limit, |row| row.id.to_string())
    }

    pub(crate) fn discover_tournaments(
        &self,
        query: &Discovery,
        tournament: Option<Uuid>,
        after: Option<(Uuid, u32)>,
    ) -> DiscoveryPage<TournamentWatch> {
        let reg = self.lock();
        let lower = match (tournament, after) {
            (Some(id), _) | (None, Some((id, _))) => Included(id),
            (None, None) => Unbounded,
        };
        let entries = reg
            .tournaments
            .range((lower, tournament.map_or(Unbounded, Included)));
        let matches = entries
            .filter_map(|(&id, entry)| {
                if entry.tournament.phase() != Phase::Running {
                    return None;
                }
                Some((id, entry, self.discovery_asset(query, &entry.meta.asset)?))
            })
            .flat_map(|(id, entry, symbol)| {
                entry.tournament.table_summaries_with_players().filter_map(
                    move |(table, players)| {
                        if after.is_some_and(|key| (id, table.id) <= key) || table.players == 0 {
                            return None;
                        }
                        let mut matched_players = Vec::new();
                        if !query.terms.is_empty() {
                            let number = format!("table {}", table.id + 1);
                            let fields = [&entry.meta.name[..], &entry.meta.asset, symbol, &number];
                            if !query.matches(&fields) {
                                // Match a whole query against a single player, not fragments
                                // across different players or a player and a table number.
                                matched_players = players
                                    .filter_map(|player| entry.meta.names.get(&player))
                                    .filter(|name| query.matches(&[name]))
                                    .cloned()
                                    .collect();
                                if matched_players.is_empty() {
                                    return None;
                                }
                            }
                        }
                        Some(TournamentWatch {
                            tournament: id,
                            name: entry.meta.name.clone(),
                            asset: entry.meta.asset.clone(),
                            matched_players,
                            table,
                        })
                    },
                )
            });
        page(matches, query.limit, |row| {
            format!("{}:{}", row.tournament, row.table.id)
        })
    }
}
