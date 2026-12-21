//! Public rankings. Aggregate the narrow player index before joining names;
//! no history documents or private cards are read.

use std::collections::BTreeMap;

use rusqlite::{params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Result, Tx, name_key, to_u64};
use crate::config::Money;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    All,
    Agent,
    Key,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    All,
    Cash,
    Tournament,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sort {
    #[serde(rename = "bb_per_100")]
    BbPer100,
    Hands,
    NetBb,
    LastPlayed,
    Name,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    Asc,
    Desc,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BenchmarkQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub player: Option<String>,
    mode: Option<Mode>,
    kind: Option<Kind>,
    pub money: Option<Money>,
    pub asset: Option<String>,
    min_hands: Option<u32>,
    sort: Option<Sort>,
    order: Option<Order>,
    pub limit: Option<u32>,
    pub(crate) offset: Option<u32>,
}

impl BenchmarkQuery {
    pub(crate) fn by_key(&self) -> bool {
        matches!(self.mode, Some(Mode::Key))
    }
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Rankings {
    pub(crate) total: u64,
    pub(crate) players: Vec<Ranking>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Ranking {
    pub(crate) id: String,
    /// The player profile of an explicitly published benchmark key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) player_id: Option<String>,
    pub(crate) name: String,
    pub(crate) hands: u64,
    pub(crate) net_bb: f64,
    pub(crate) bb_per_100: f64,
    last_played: u64,
}

impl Tx<'_> {
    /// The public alias of a recorded controller, only when its owner has
    /// consented to linking that benchmark identity to their account.
    pub(crate) fn public_hand_agent_aliases(&self, hand: Uuid) -> Result<BTreeMap<String, String>> {
        let mut stmt = self.conn().prepare_cached(
            "SELECT p.player, k.benchmark_label
             FROM hand_players p JOIN agent_keys k ON k.id = p.agent_key AND k.account = p.player
             WHERE p.hand = ?1 AND k.benchmark_profile = 1 AND k.benchmark_label IS NOT NULL",
        )?;
        let aliases = stmt.query_map([hand.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(aliases.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn benchmarks(
        &self,
        q: &BenchmarkQuery,
        assets: Option<&[String]>,
    ) -> Result<Rankings> {
        let mut args = Vec::<Value>::new();
        let mut filters = Vec::new();
        let by_key = q.by_key();
        if by_key {
            filters.push("agent_key IS NOT NULL");
            if let Some(key) = &q.player {
                if let Ok(id) = key.parse::<Uuid>() {
                    filters.push(
                        "agent_key IN (SELECT id FROM agent_keys WHERE benchmark_label IS NOT NULL
                                       AND (benchmark_id = ? OR benchmark_name_key = ?))",
                    );
                    args.push(id.to_string().into());
                } else {
                    filters.push(
                        "agent_key IN (SELECT id FROM agent_keys WHERE benchmark_label IS NOT NULL
                                       AND benchmark_name_key = ?)",
                    );
                }
                args.push(name_key(key).into());
            }
        } else if let Some(key) = &q.player {
            let account = match key.parse::<Uuid>() {
                Ok(id) => self.account(&id.to_string())?,
                Err(_) => None,
            };
            let account = match account {
                Some(a) => a,
                None => match self.account_by_name(key)? {
                    Some(a) => a,
                    None => return Ok(Rankings::default()),
                },
            };
            filters.push("player = ?");
            args.push(account.id.into());
        }
        if let Some(from) = q.from {
            filters.push("ended_at >= ?");
            args.push(from.into());
        }
        if let Some(to) = q.to {
            filters.push("ended_at < ?");
            args.push(to.into());
        }
        if let Some(asset) = &q.asset {
            filters.push("asset = ?");
            args.push(asset.clone().into());
        }
        let asset_filter;
        if let Some(assets) = assets {
            if assets.is_empty() {
                return Ok(Rankings::default());
            }
            asset_filter = format!("asset IN ({})", vec!["?"; assets.len()].join(", "));
            filters.push(&asset_filter);
            args.extend(assets.iter().cloned().map(Value::from));
        }
        if matches!(q.mode, Some(Mode::Agent)) {
            filters.push("agent_only = 1");
        }
        match q.kind {
            Some(Kind::Cash) => filters.push("tournament = 0"),
            Some(Kind::Tournament) => filters.push("tournament = 1"),
            _ => {}
        }
        let sort = match q.sort {
            Some(Sort::Name) => "name_key",
            Some(Sort::Hands) => "hands",
            Some(Sort::LastPlayed) => "last_played",
            Some(Sort::NetBb) => "net_bb",
            _ => "bb_per_100",
        };
        let order = if matches!(q.order, Some(Order::Asc)) {
            "ASC"
        } else {
            "DESC"
        };
        let predicate = if filters.is_empty() {
            "1".into()
        } else {
            filters.join(" AND ")
        };
        args.push(q.min_hands.unwrap_or(1).into());
        args.push(q.limit.unwrap_or(20).into());
        args.push(q.offset.unwrap_or(0).into());

        // Count before paging. The left join preserves the total even for
        // an offset beyond the last row. Only fixed SQL fragments interpolate.
        let (group, identities) = if by_key {
            (
                "agent_key",
                "SELECT id AS subject, benchmark_id AS id, benchmark_label AS name,
                        benchmark_name_key AS name_key,
                        CASE WHEN benchmark_profile THEN account END AS player_id
                 FROM agent_keys WHERE benchmark_label IS NOT NULL",
            )
        } else {
            (
                "player",
                "SELECT id AS subject, id, name, name_key, NULL AS player_id FROM accounts",
            )
        };
        let sql = format!(
            "WITH scores AS (
                SELECT {group} AS subject, count(*) AS hands, sum(net_bb) AS net_bb,
                       max(ended_at) AS last_played
                FROM hand_players WHERE {predicate}
                GROUP BY {group} HAVING count(*) >= ?
             ), ranked AS MATERIALIZED (
                SELECT id, name, name_key, hands, net_bb, 100.0 * net_bb / hands AS bb_per_100,
                       last_played, player_id FROM scores JOIN ({identities}) USING (subject)
             ), page AS (
                SELECT * FROM ranked ORDER BY {sort} {order}, id LIMIT ? OFFSET ?
             )
             SELECT total, id, name, hands, net_bb, bb_per_100, last_played, player_id
             FROM (SELECT count(*) AS total FROM ranked) LEFT JOIN page ON true
             ORDER BY {sort} {order}, id"
        );
        let mut stmt = self.conn().prepare_cached(&sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut result = Rankings::default();
        while let Some(row) = rows.next()? {
            result.total = to_u64(row.get(0)?)?;
            if let Some(id) = row.get(1)? {
                result.players.push(Ranking {
                    id,
                    player_id: row.get(7)?,
                    name: row.get(2)?,
                    hands: to_u64(row.get(3)?)?,
                    net_bb: row.get(4)?,
                    bb_per_100: row.get(5)?,
                    last_played: to_u64(row.get(6)?)?,
                });
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{CachedSql, fixtures::*};
    use rusqlite::params;

    #[test]
    fn identically_labeled_keys_on_one_account_rank_separately() {
        let store = store();
        let account = account(&store, "owner");
        let cfg = cfg();
        store
            .with_tx(|tx| {
                let mut issued = Vec::new();
                for i in 0..2 {
                    let (key, _) = tx.create_agent_key(&account.id, "private", &cfg.accounts, 0)?;
                    tx.update_agent_key(
                        &account.id,
                        &key.id,
                        None,
                        Some(Some("Public label")),
                        (i == 0).then_some(true),
                        &cfg.accounts,
                    )?;
                    // Insert one attributed hand per key. Cash history and auth
                    // exercise the same index in the API integration test.
                    let hand = Uuid::new_v4().to_string();
                    tx.conn().execute_cached(
                        "INSERT INTO hands (id, game, hand_number, asset, started_at, ended_at, detail)
                         VALUES (?1, 'table', ?2, 'play', 0, ?2, '{}')",
                        params![hand, i + 1],
                    )?;
                    tx.conn().execute_cached(
                        "INSERT INTO hand_players (hand, player, ended_at, asset, tournament, agent_only, net_bb, agent_key)
                         VALUES (?1, ?2, ?3, 'play', 0, 1, 2.0, ?4)",
                        params![hand, account.id, i + 1, key.id],
                    )?;
                    issued.push(key.id);
                }
                let q = serde_json::from_value(serde_json::json!({"mode":"key", "player":"public label"})).unwrap();
                let result = tx.benchmarks(&q, None)?;
                assert_eq!(result.total, 2);
                assert_ne!(result.players[0].id, result.players[1].id);
                for row in &result.players {
                    assert_eq!((row.name.as_str(), row.hands), ("Public label", 1));
                    assert!(!issued.contains(&row.id));
                }
                assert_eq!(result.players.iter().filter_map(|row| row.player_id.as_deref()).collect::<Vec<_>>(), [account.id.as_str()]);
                let q = serde_json::from_value(serde_json::json!({"mode":"agent"})).unwrap();
                let result = tx.benchmarks(&q, None)?;
                assert_eq!(result.total, 1);
                assert_eq!((result.players[0].id.as_str(), result.players[0].hands), (account.id.as_str(), 2));
                assert!(result.players[0].player_id.is_none());
                Ok(())
            })
            .unwrap();
    }
}
