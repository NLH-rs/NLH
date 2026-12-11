//! The hand history tables: finished hands, who played them, and when
//! tournaments finished.

use rusqlite::{OptionalExtension, params, types::Value};

use super::{CachedSql, Result, Tx, to_i64, to_u64};

/// A finished hand ready to store. `detail` is the JSON of
/// `history::StoredHand`; the other fields are what queries filter and order
/// by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandRow {
    /// Hand id.
    pub id: String,
    /// Cash table id (`None` for tournament hands).
    pub game: Option<String>,
    /// Tournament id (`None` for cash hands).
    pub tournament: Option<String>,
    /// Tournament table number.
    pub table_number: Option<u32>,
    /// Hand number at its table.
    pub hand_number: u64,
    /// Asset id.
    pub asset: String,
    /// When the hand was dealt (Unix ms).
    pub started_at: u64,
    /// When the hand ended (Unix ms).
    pub ended_at: u64,
    /// Account ids dealt in.
    pub players: Vec<String>,
    /// The JSON document.
    pub detail: String,
}

/// Which hands a list covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandFilter {
    /// Every hand.
    All,
    /// Hands of one cash table.
    Table(String),
    /// Hands of one tournament, all its tables.
    Tournament(String),
    /// Hands one account was dealt into.
    Player(String),
}

impl Tx<'_> {
    /// Stores a finished hand and its player index rows.
    pub fn insert_hand(&self, hand: &HandRow) -> Result<()> {
        self.conn().execute_cached(
            "INSERT INTO hands
                 (id, game, tournament, table_number, hand_number, asset, started_at, ended_at, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                hand.id,
                hand.game,
                hand.tournament,
                hand.table_number,
                to_i64(hand.hand_number)?,
                hand.asset,
                to_i64(hand.started_at)?,
                to_i64(hand.ended_at)?,
                hand.detail,
            ],
        )?;
        for player in &hand.players {
            self.conn().execute_cached(
                "INSERT OR IGNORE INTO hand_players (hand, player, ended_at) VALUES (?1, ?2, ?3)",
                params![hand.id, player, to_i64(hand.ended_at)?],
            )?;
        }
        Ok(())
    }

    /// The JSON document of one hand.
    pub fn hand(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row_cached("SELECT detail FROM hands WHERE id = ?1", [id], |r| r.get(0))
            .optional()?)
    }

    /// The JSON documents of up to `limit` hands of `filter`, newest first
    /// (by end time, then id). With `before = (ended_at, id)` only hands
    /// strictly older than that position are returned.
    pub fn list_hands(
        &self,
        filter: &HandFilter,
        before: Option<(u64, &str)>,
        limit: usize,
    ) -> Result<Vec<String>> {
        let mut args: Vec<Value> = Vec::new();
        let mut conds: Vec<String> = Vec::new();
        let from = match filter {
            HandFilter::All => "hands h",
            HandFilter::Table(id) => {
                args.push(id.clone().into());
                conds.push(format!("h.game = ?{}", args.len()));
                "hands h"
            }
            HandFilter::Tournament(id) => {
                args.push(id.clone().into());
                conds.push(format!("h.tournament = ?{}", args.len()));
                "hands h"
            }
            HandFilter::Player(id) => {
                args.push(id.clone().into());
                conds.push(format!("p.player = ?{}", args.len()));
                "hand_players p JOIN hands h ON h.id = p.hand"
            }
        };
        let order = if matches!(filter, HandFilter::Player(_)) {
            "p.ended_at DESC, p.hand DESC"
        } else {
            "h.ended_at DESC, h.id DESC"
        };
        if let Some((ended_at, id)) = before {
            let (time, key) = if matches!(filter, HandFilter::Player(_)) {
                ("p.ended_at", "p.hand")
            } else {
                ("h.ended_at", "h.id")
            };
            args.push(Value::Integer(to_i64(ended_at)?));
            let t = args.len();
            args.push(id.to_owned().into());
            let k = args.len();
            conds.push(format!(
                "({time} < ?{t} OR ({time} = ?{t} AND {key} < ?{k}))"
            ));
        }
        args.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        let wher = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT h.detail FROM {from} {wher} ORDER BY {order} LIMIT ?{}",
            args.len()
        );
        let mut stmt = self.conn().prepare_cached(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Hands `account` was dealt into since the history began.
    pub fn hands_played(&self, account: &str) -> Result<u64> {
        let n: i64 = self.conn().query_row_cached(
            "SELECT COUNT(*) FROM hand_players WHERE player = ?1",
            [account],
            |r| r.get(0),
        )?;
        to_u64(n)
    }

    /// Records when a tournament finished (once; later calls keep the first
    /// time).
    pub fn mark_tournament_finished(&self, tournament: &str, finished_at: u64) -> Result<()> {
        self.conn().execute_cached(
            "INSERT OR IGNORE INTO tournament_results (tournament, finished_at) VALUES (?1, ?2)",
            params![tournament, to_i64(finished_at)?],
        )?;
        Ok(())
    }

    /// When a tournament finished, if it did.
    pub fn tournament_finished_at(&self, tournament: &str) -> Result<Option<u64>> {
        self.conn()
            .query_row_cached(
                "SELECT finished_at FROM tournament_results WHERE tournament = ?1",
                [tournament],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(to_u64)
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    fn row(
        id: &str,
        game: Option<&str>,
        tournament: Option<&str>,
        ended: u64,
        who: &[&str],
    ) -> HandRow {
        HandRow {
            id: id.into(),
            game: game.map(Into::into),
            tournament: tournament.map(Into::into),
            table_number: tournament.map(|_| 1),
            hand_number: 1,
            asset: "play".into(),
            started_at: ended - 1,
            ended_at: ended,
            players: who.iter().map(|w| (*w).into()).collect(),
            detail: format!("{{\"id\":\"{id}\"}}"),
        }
    }

    #[test]
    fn lists_filter_order_and_page() {
        let s = store();
        s.with_tx(|tx| {
            tx.insert_hand(&row("h1", Some("t1"), None, 10, &["a", "b"]))?;
            tx.insert_hand(&row("h2", Some("t1"), None, 20, &["a", "c"]))?;
            tx.insert_hand(&row("h3", Some("t2"), None, 20, &["b"]))?;
            tx.insert_hand(&row("h4", None, Some("m1"), 30, &["a"]))?;
            Ok(())
        })
        .unwrap();
        let ids = |filter: &HandFilter, before: Option<(u64, &str)>, limit| -> Vec<String> {
            s.with_read(|tx| tx.list_hands(filter, before, limit))
                .unwrap()
                .iter()
                .map(|d| d[7..9].to_owned())
                .collect()
        };
        assert_eq!(ids(&HandFilter::All, None, 10), ["h4", "h3", "h2", "h1"]);
        assert_eq!(ids(&HandFilter::Table("t1".into()), None, 10), ["h2", "h1"]);
        assert_eq!(ids(&HandFilter::Tournament("m1".into()), None, 10), ["h4"]);
        assert_eq!(
            ids(&HandFilter::Player("a".into()), None, 10),
            ["h4", "h2", "h1"]
        );
        assert_eq!(ids(&HandFilter::Player("b".into()), None, 1), ["h3"]);
        // Paging by (ended_at, id): equal end times are split by id.
        assert_eq!(ids(&HandFilter::All, Some((20, "h3")), 10), ["h2", "h1"]);
        assert_eq!(
            ids(&HandFilter::Player("a".into()), Some((30, "h4")), 1),
            ["h2"]
        );
        assert_eq!(s.with_read(|tx| tx.hands_played("a")).unwrap(), 3);
        assert_eq!(
            s.with_read(|tx| tx.hand("h2")).unwrap().as_deref(),
            Some("{\"id\":\"h2\"}")
        );
        assert_eq!(s.with_read(|tx| tx.hand("zz")).unwrap(), None);
    }

    #[test]
    fn a_hand_is_stored_once_and_belongs_to_one_kind_of_game() {
        let s = store();
        s.with_tx(|tx| tx.insert_hand(&row("h1", Some("t1"), None, 10, &["a"])))
            .unwrap();
        assert!(
            s.with_tx(|tx| tx.insert_hand(&row("h1", Some("t1"), None, 10, &["a"])))
                .is_err()
        );
        assert!(
            s.with_tx(|tx| tx.insert_hand(&row("h2", Some("t1"), Some("m1"), 10, &["a"])))
                .is_err()
        );
        assert!(
            s.with_tx(|tx| tx.insert_hand(&row("h3", None, None, 10, &["a"])))
                .is_err()
        );
    }

    #[test]
    fn the_first_finish_time_of_a_tournament_stands() {
        let s = store();
        assert_eq!(
            s.with_read(|tx| tx.tournament_finished_at("m1")).unwrap(),
            None
        );
        s.with_tx(|tx| tx.mark_tournament_finished("m1", 50))
            .unwrap();
        s.with_tx(|tx| tx.mark_tournament_finished("m1", 99))
            .unwrap();
        assert_eq!(
            s.with_read(|tx| tx.tournament_finished_at("m1")).unwrap(),
            Some(50)
        );
    }
}
