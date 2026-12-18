//! Public rankings. Aggregate the narrow player index before joining names;
//! no history documents or private cards are read.

use rusqlite::{params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Result, Tx, to_u64};
use crate::config::Money;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    All,
    Agent,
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
    offset: Option<u32>,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Rankings {
    total: u64,
    players: Vec<Ranking>,
}

#[derive(Debug, Serialize)]
struct Ranking {
    id: String,
    name: String,
    hands: u64,
    net_bb: f64,
    bb_per_100: f64,
    last_played: u64,
}

impl Tx<'_> {
    pub(crate) fn benchmarks(
        &self,
        q: &BenchmarkQuery,
        assets: Option<&[String]>,
    ) -> Result<Rankings> {
        let mut args = Vec::<Value>::new();
        let mut filters = Vec::new();
        if let Some(key) = &q.player {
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
        let sql = format!(
            "WITH scores AS (
                SELECT player, count(*) AS hands, sum(net_bb) AS net_bb,
                       max(ended_at) AS last_played
                FROM hand_players WHERE {predicate}
                GROUP BY player HAVING count(*) >= ?
             ), ranked AS MATERIALIZED (
                SELECT id, name, name_key, hands, net_bb, 100.0 * net_bb / hands AS bb_per_100,
                       last_played FROM scores JOIN accounts ON id = player
             ), page AS (
                SELECT * FROM ranked ORDER BY {sort} {order}, id LIMIT ? OFFSET ?
             )
             SELECT total, id, name, hands, net_bb, bb_per_100, last_played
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
