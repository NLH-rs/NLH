//! The hand history tables: finished hands, who played them, and when
//! tournaments finished.

use rusqlite::{Connection, OptionalExtension, params, types::Value};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{CachedSql, Result, StoreError, Tx, to_i64, to_u64};
use crate::history::StoredHand;
use crate::poker::engine::{HandRecord, LoggedAction, LoggedKind, Street};

/// One dealt-in player's public contribution to the lifetime counters.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HandPlayer {
    pub(crate) agent_only: bool,
    pub(crate) agent_key: Option<uuid::Uuid>,
    player: String,
    vpip: bool,
    pfr: bool,
    aggressive: u64,
    decisions: u64,
    three_bet: Option<bool>,
    ats: Option<bool>,
    fold_to_three_bet: Option<bool>,
    flop_cbet: Option<bool>,
    saw_flop: bool,
    showdown: bool,
    won: bool,
    net: i128,
    small_blind: u64,
    big_blind: u64,
    ante: u64,
}

impl HandPlayer {
    /// Only public actions and results contribute, never hole cards.
    pub fn from_record(player: String, seat: usize, record: &HandRecord) -> Self {
        let mut result = Self::classify(
            player,
            seat,
            record.big_blind,
            &record.actions,
            Some(record),
        );
        result.small_blind = record.small_blind;
        result.ante = record.ante;
        result.saw_flop = record.board.len() >= 3
            && !record.actions.iter().any(|a| {
                a.seat == seat && a.street == Street::Preflop && a.kind == LoggedKind::Fold
            });
        result.showdown = record.seats.iter().any(|s| s.seat == seat && s.shown);
        for refund in &record.returns {
            if refund.seat == seat {
                result.net += i128::from(refund.amount);
            }
        }
        for winner in record.pots.iter().flat_map(|p| &p.winners) {
            if winner.seat == seat {
                result.won |= winner.amount > 0;
                result.net += i128::from(winner.amount);
            }
        }
        // Seats are ordered but can have gaps. The cutoff only exists
        // with at least four players; heads-up the button is the SB.
        let cutoff = record
            .seats
            .iter()
            .rev()
            .find(|s| s.seat < record.button)
            .or_else(|| record.seats.last());
        let sb = record
            .actions
            .iter()
            .any(|a| a.seat == seat && a.kind == LoggedKind::SmallBlind);
        if !(sb
            || seat == record.button
            || (record.seats.len() >= 4 && cutoff.is_some_and(|s| s.seat == seat)))
        {
            result.ats = None;
        }
        result
    }

    /// Classify all-ins by the street price *before* the action. Even a
    /// short raise increases the price; matching or falling short is a call.
    pub fn new(player: String, seat: usize, big_blind: u64, actions: &[LoggedAction]) -> Self {
        Self::classify(player, seat, big_blind, actions, None)
    }

    fn classify(
        player: String,
        seat: usize,
        big_blind: u64,
        actions: &[LoggedAction],
        record: Option<&HandRecord>,
    ) -> Self {
        let mut result = Self {
            player,
            big_blind,
            ..Self::default()
        };
        let mut street = Street::Preflop;
        let mut price = big_blind;
        let mut raises = 0;
        let mut unopened = true;
        let mut last_raiser = None;
        let mut opener = None;
        for (index, action) in actions.iter().enumerate() {
            if action.seat == seat {
                result.net -= i128::from(action.amount);
            }
            if street != action.street {
                street = action.street;
                price = 0;
            }
            let aggressive = match action.kind {
                LoggedKind::Bet | LoggedKind::Raise => true,
                LoggedKind::AllIn => action.to > price,
                LoggedKind::Call | LoggedKind::Fold | LoggedKind::Check => false,
                LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante => continue,
            };
            if street == Street::Preflop {
                if action.seat == seat {
                    result.vpip |= action.amount > 0 && action.kind != LoggedKind::Fold;
                    result.pfr |= aggressive;
                    let can_raise = || {
                        record.is_none_or(|r| can_raise_preflop(r, seat, price, &actions[..index]))
                    };
                    if unopened && can_raise() {
                        result.ats = Some(aggressive);
                    }
                    if raises == 1 && can_raise() {
                        result.three_bet = Some(aggressive);
                    }
                    if raises == 2 && opener == Some(seat) {
                        result.fold_to_three_bet = Some(action.kind == LoggedKind::Fold);
                    }
                }
                unopened &= action.kind == LoggedKind::Fold;
                if aggressive {
                    opener.get_or_insert(action.seat);
                    last_raiser = Some(action.seat);
                    raises += 1;
                }
            } else if action.seat == seat {
                if street == Street::Flop && last_raiser == Some(seat) && price == 0 {
                    result.flop_cbet = Some(aggressive);
                }
                if action.kind != LoggedKind::Check {
                    result.aggressive += u64::from(aggressive);
                    result.decisions += 1;
                }
            }
            price = price.max(action.to);
        }
        result
    }
}

// Only used before the first or second raise. A limper facing a short
// all-in needs a full blind increase to reopen betting (engine::may_raise).
fn can_raise_preflop(record: &HandRecord, seat: usize, price: u64, prior: &[LoggedAction]) -> bool {
    let has_chips = record
        .seats
        .iter()
        .any(|s| s.seat == seat && s.stack.saturating_sub(record.ante) > price);
    let limped = prior
        .iter()
        .any(|a| a.seat == seat && a.kind == LoggedKind::Call);
    has_chips
        && (!limped || price.saturating_sub(record.big_blind) >= record.big_blind)
        && record.seats.iter().any(|s| {
            s.seat != seat
                && !prior.iter().any(|a| {
                    a.seat == s.seat
                        && (a.kind == LoggedKind::Fold
                            || a.to >= s.stack.saturating_sub(record.ante))
                })
        })
}

/// Public lifetime counters over finished cash and tournament hands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerStats {
    /// Dealt hands, including walks.
    pub hands: u64,
    /// Hands with a voluntary preflop contribution.
    pub vpip: u64,
    /// Hands with a preflop raise.
    pub pfr: u64,
    /// Postflop bets and raises.
    pub aggressive: u64,
    /// Postflop bets, raises, calls and folds.
    pub decisions: u64,
    /// Re-raises and opportunities facing one raise.
    pub three_bet: (u64, u64),
    /// Steal attempts and opportunities.
    pub ats: (u64, u64),
    /// Folds and opportunities as opener facing a re-raise.
    pub fold_to_three_bet: (u64, u64),
    /// Flop continuation bets and opportunities.
    pub flop_cbet: (u64, u64),
    /// Flops seen.
    pub flops: u64,
    /// Showdowns reached.
    pub showdowns: u64,
    /// Showdowns winning any pot share.
    pub wins: u64,
    /// Signed chip result normalized at each hand's stakes.
    pub net_bb: f64,
}

impl PlayerStats {
    fn add(&mut self, p: &HandPlayer) {
        self.hands += 1;
        self.vpip += u64::from(p.vpip);
        self.pfr += u64::from(p.pfr);
        self.aggressive += p.aggressive;
        self.decisions += p.decisions;
        for (counts, outcome) in [
            (&mut self.three_bet, p.three_bet),
            (&mut self.ats, p.ats),
            (&mut self.fold_to_three_bet, p.fold_to_three_bet),
            (&mut self.flop_cbet, p.flop_cbet),
        ] {
            if let Some(hit) = outcome {
                counts.0 += u64::from(hit);
                counts.1 += 1;
            }
        }
        self.flops += u64::from(p.saw_flop);
        self.showdowns += u64::from(p.showdown);
        self.wins += u64::from(p.showdown && p.won);
        self.net_bb += p.net as f64 / p.big_blind as f64;
    }
}

/// Stable segment key, based on the finished hand, not current table settings.
#[derive(Debug, Serialize, Deserialize)]
pub struct StatsContext {
    pub table_id: Option<String>,
    pub tournament_id: Option<String>,
    pub table_number: Option<u32>,
    pub asset: String,
    pub small_blind: u64,
    pub big_blind: u64,
    pub ante: u64,
    pub dealt: usize,
}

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
    /// Accounts dealt in and their public action counts.
    pub players: Vec<HandPlayer>,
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
    /// Hands attributed to a consenting published benchmark key of one account.
    BenchmarkKey { player: String, public_id: Uuid },
}

/// The public identity of a key that can be linked to its owner's profile.
#[derive(Debug, Serialize)]
pub struct BenchmarkKeyProfile {
    pub id: Uuid,
    pub name: String,
}

pub(crate) struct BenchmarkPlayerStats {
    pub(crate) key: BenchmarkKeyProfile,
    pub(crate) totals: PlayerStats,
    pub(crate) segments: Vec<(StatsContext, PlayerStats)>,
}

fn invalid_stats(e: serde_json::Error) -> StoreError {
    StoreError::Invariant(format!("player stats: {e}"))
}

#[derive(Clone, Copy)]
struct StatsScope<'a> {
    player: &'a str,
    agent_key: Option<&'a str>,
}

impl StatsScope<'_> {
    fn counters(self, conn: &Connection, context: &str) -> Result<PlayerStats> {
        let json: Option<String> = match self.agent_key {
            Some(key) => conn.query_row_cached(
                "SELECT counters FROM benchmark_key_stats WHERE player = ?1 AND agent_key = ?2 AND context = ?3",
                params![self.player, key, context],
                |r| r.get(0),
            ),
            None => conn.query_row_cached(
                "SELECT counters FROM player_stats WHERE player = ?1 AND context = ?2",
                params![self.player, context],
                |r| r.get(0),
            ),
        }
        .optional()?;
        json.map(|s| serde_json::from_str(&s).map_err(invalid_stats))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    // The empty context is the lifetime rollup. Both updates run in the same
    // transaction as the hand (or the migration for backfilled key stats).
    fn record(self, conn: &Connection, context: &str, player: &HandPlayer) -> Result<()> {
        for context in ["", context] {
            let mut stats = self.counters(conn, context)?;
            stats.add(player);
            let json = serde_json::to_string(&stats).map_err(invalid_stats)?;
            match self.agent_key {
                Some(key) => conn.execute_cached(
                    "INSERT INTO benchmark_key_stats (player, agent_key, context, counters)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(player, agent_key, context) DO UPDATE SET counters = excluded.counters",
                    params![self.player, key, context, json],
                )?,
                None => conn.execute_cached(
                    "INSERT INTO player_stats (player, context, counters) VALUES (?1, ?2, ?3)
                     ON CONFLICT(player, context) DO UPDATE SET counters = excluded.counters",
                    params![self.player, context, json],
                )?,
            };
        }
        Ok(())
    }

    fn segments(self, conn: &Connection) -> Result<Vec<(StatsContext, PlayerStats)>> {
        let mut stmt = conn.prepare_cached(if self.agent_key.is_some() {
            "SELECT context, counters FROM benchmark_key_stats
             WHERE player = ?1 AND agent_key = ?2 AND context <> '' ORDER BY context"
        } else {
            "SELECT context, counters FROM player_stats WHERE player = ?1 AND context <> '' ORDER BY context"
        })?;
        let mut rows = match self.agent_key {
            Some(key) => stmt.query(params![self.player, key])?,
            None => stmt.query([self.player])?,
        };
        let mut segments: Vec<(StatsContext, PlayerStats)> = Vec::new();
        while let Some(row) = rows.next()? {
            segments.push((
                serde_json::from_str(&row.get::<_, String>(0)?).map_err(invalid_stats)?,
                serde_json::from_str(&row.get::<_, String>(1)?).map_err(invalid_stats)?,
            ));
        }
        segments.sort_by_key(|(_, stats)| std::cmp::Reverse(stats.hands));
        Ok(segments)
    }
}

fn record_players(conn: &Connection, hand: &HandRow) -> Result<()> {
    for p in &hand.players {
        if p.big_blind == 0 {
            return Err(StoreError::Invariant("zero big blind".into()));
        }
        let agent_key = p.agent_key.map(|key| key.to_string());
        let inserted = conn.execute_cached(
            "INSERT INTO hand_players (hand, player, ended_at, asset, tournament, agent_only, net_bb, agent_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT DO NOTHING",
            params![hand.id, p.player, to_i64(hand.ended_at)?, hand.asset,
                    hand.tournament.is_some(), p.agent_only, p.net as f64 / p.big_blind as f64,
                     agent_key],
        )?;
        if inserted != 0 {
            let context = serde_json::to_string(&StatsContext {
                table_id: hand.game.clone(),
                tournament_id: hand.tournament.clone(),
                table_number: hand.table_number,
                asset: hand.asset.clone(),
                small_blind: p.small_blind,
                big_blind: p.big_blind,
                ante: p.ante,
                dealt: hand.players.len(),
            })
            .map_err(invalid_stats)?;
            let scope = StatsScope {
                player: &p.player,
                agent_key: None,
            };
            scope.record(conn, &context, p)?;
            if let Some(key) = agent_key.as_deref() {
                StatsScope {
                    agent_key: Some(key),
                    ..scope
                }
                .record(conn, &context, p)?;
            }
        }
    }
    Ok(())
}

/// Backfill only historically attributed seats, streaming in the schema
/// transaction. Documents contain the public stat inputs but not the key:
/// attribution always comes from the existing player index.
pub(super) fn backfill_benchmark_key_stats(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT p.player, p.agent_key, h.detail
         FROM hand_players p JOIN hands h ON h.id = p.hand
         WHERE p.agent_key IS NOT NULL",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let player: String = row.get(0)?;
        let agent_key: String = row.get(1)?;
        let detail: String = row.get(2)?;
        let hand: StoredHand = serde_json::from_str(&detail)
            .map_err(|e| StoreError::Invariant(format!("unreadable historical hand: {e}")))?;
        let seat = hand
            .players
            .iter()
            .find(|p| p.player.to_string() == player)
            .ok_or_else(|| StoreError::Invariant("indexed player missing from hand".into()))?;
        let facts = HandPlayer::from_record(player, seat.seat, &hand.record);
        if facts.big_blind == 0 {
            return Err(StoreError::Invariant("zero big blind".into()));
        }
        let context = serde_json::to_string(&StatsContext {
            table_id: hand.table.map(|id| id.to_string()),
            tournament_id: hand.tournament.map(|id| id.to_string()),
            table_number: hand.table_number,
            asset: hand.asset,
            small_blind: facts.small_blind,
            big_blind: facts.big_blind,
            ante: facts.ante,
            dealt: hand.players.len(),
        })
        .map_err(invalid_stats)?;
        StatsScope {
            player: &facts.player,
            agent_key: Some(&agent_key),
        }
        .record(conn, &context, &facts)?;
    }
    Ok(())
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
        record_players(self.conn(), hand)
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
        self.list_hands_in(filter, None, before, limit)
    }

    /// [`Self::list_hands`] limited to hands played in one of `assets` (when
    /// given): the play-money or the real-money assets, so the two never mix.
    pub fn list_hands_in(
        &self,
        filter: &HandFilter,
        assets: Option<&[String]>,
        before: Option<(u64, &str)>,
        limit: usize,
    ) -> Result<Vec<String>> {
        let mut args: Vec<Value> = Vec::new();
        let mut conds: Vec<String> = Vec::new();
        let scoped = if let HandFilter::BenchmarkKey { player, public_id } = filter {
            // Resolve before any early return, even for an empty asset set.
            Some(self.resolve_benchmark_profile(player, *public_id)?.0)
        } else {
            None
        };
        if let Some(assets) = assets {
            if assets.is_empty() {
                return Ok(Vec::new());
            }
            let first = args.len() + 1;
            args.extend(assets.iter().map(|a| Value::from(a.clone())));
            let marks: Vec<String> = (first..=args.len()).map(|i| format!("?{i}")).collect();
            let asset = if scoped.is_some() {
                "p.asset"
            } else {
                "h.asset"
            };
            conds.push(format!("{asset} IN ({})", marks.join(", ")));
        }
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
            HandFilter::Player(id) | HandFilter::BenchmarkKey { player: id, .. } => {
                args.push(id.clone().into());
                conds.push(format!("p.player = ?{}", args.len()));
                if let Some(key) = scoped {
                    args.push(key.into());
                    conds.push(format!("p.agent_key = ?{}", args.len()));
                    // Keep sparse keys in their own cursor range, rather than
                    // scanning the owner's broader history in primary-key order.
                    "hand_players p INDEXED BY hand_players_owner_key_time JOIN hands h ON h.id = p.hand"
                } else {
                    "hand_players p JOIN hands h ON h.id = p.hand"
                }
            }
        };
        let (time, key) = if matches!(
            filter,
            HandFilter::Player(_) | HandFilter::BenchmarkKey { .. }
        ) {
            ("p.ended_at", "p.hand")
        } else {
            ("h.ended_at", "h.id")
        };
        if let Some((ended_at, id)) = before {
            args.push(Value::Integer(to_i64(ended_at)?));
            let t = args.len();
            args.push(id.to_owned().into());
            let k = args.len();
            conds.push(format!("({time}, {key}) < (?{t}, ?{k})"));
        }
        args.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        let wher = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT h.detail FROM {from} {wher} ORDER BY {time} DESC, {key} DESC LIMIT ?{}",
            args.len()
        );
        let mut stmt = self.conn().prepare_cached(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Hands `account` was dealt into since the history began.
    pub fn hands_played(&self, account: &str) -> Result<u64> {
        Ok(self.player_stats(account)?.hands)
    }

    /// Lifetime statistics, all zero for an account with no finished hands.
    pub fn player_stats(&self, account: &str) -> Result<PlayerStats> {
        StatsScope {
            player: account,
            agent_key: None,
        }
        .counters(self.conn(), "")
    }

    /// Public breakdown, largest samples first.
    pub fn player_segments(&self, account: &str) -> Result<Vec<(StatsContext, PlayerStats)>> {
        StatsScope {
            player: account,
            agent_key: None,
        }
        .segments(self.conn())
    }

    /// Resolve only an explicitly published UUID with profile consent for
    /// this exact account. Never fall back to names or internal credentials.
    fn resolve_benchmark_profile(
        &self,
        account: &str,
        public_id: Uuid,
    ) -> Result<(String, BenchmarkKeyProfile)> {
        self.conn()
            .query_row_cached(
                "SELECT id, benchmark_label FROM agent_keys
                 WHERE benchmark_id = ?1 AND account = ?2
                   AND benchmark_label IS NOT NULL AND benchmark_profile = 1",
                params![public_id.to_string(), account],
                |row| {
                    Ok((
                        row.get(0)?,
                        BenchmarkKeyProfile {
                            id: public_id,
                            name: row.get(1)?,
                        },
                    ))
                },
            )
            .optional()?
            .ok_or(StoreError::UnknownBenchmarkKey)
    }

    /// Lifetime and segment counters scoped to the published key, resolving
    /// current visibility in the same snapshot as the rollup reads.
    pub(crate) fn benchmark_player_stats(
        &self,
        account: &str,
        public_id: Uuid,
    ) -> Result<BenchmarkPlayerStats> {
        let (key, profile) = self.resolve_benchmark_profile(account, public_id)?;
        let scope = StatsScope {
            player: account,
            agent_key: Some(&key),
        };
        Ok(BenchmarkPlayerStats {
            key: profile,
            totals: scope.counters(self.conn(), "")?,
            segments: scope.segments(self.conn())?,
        })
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
            players: who
                .iter()
                .map(|w| HandPlayer::new((*w).into(), 0, 2, &[]))
                .collect(),
            detail: format!("{{\"id\":\"{id}\"}}"),
        }
    }

    #[test]
    fn public_stats_count_preflop_hands_and_postflop_actions_atomically() {
        use LoggedKind::*;
        use Street::*;

        let action = |street, seat, kind, amount, to| LoggedAction {
            street,
            seat,
            kind,
            amount,
            to,
            pot: 0,
            at: 0,
            timed_out: false,
        };
        let actions = [
            action(Preflop, 3, SmallBlind, 1, 1),
            action(Preflop, 7, BigBlind, 2, 2),
            action(Preflop, 3, Call, 1, 2),
            action(Preflop, 7, Raise, 4, 6),
            action(Preflop, 3, Raise, 10, 12),
            action(Preflop, 7, Raise, 20, 26),
            action(Preflop, 3, Call, 14, 26),
            action(Flop, 7, Check, 0, 0),
            action(Flop, 3, Bet, 6, 6),
            action(Flop, 7, Raise, 15, 15),
            action(Flop, 3, Call, 9, 15),
            action(Turn, 7, AllIn, 10, 10),
            action(Turn, 3, AllIn, 9, 9),
        ];
        let mut cash = row("cash", Some("t1"), None, 10, &[]);
        cash.players = vec![
            HandPlayer::new("a".into(), 3, 2, &actions),
            HandPlayer::new("b".into(), 7, 2, &actions),
        ];
        let second = [
            action(Preflop, 3, SmallBlind, 1, 1),
            action(Preflop, 7, BigBlind, 2, 2),
            action(Preflop, 3, Call, 1, 2),
            action(Preflop, 7, Check, 0, 2),
            action(Flop, 7, Bet, 4, 4),
            action(Flop, 3, Fold, 0, 0),
        ];
        let mut tournament = row("m", None, Some("tour"), 20, &[]);
        tournament.players = vec![
            HandPlayer::new("a".into(), 3, 2, &second),
            HandPlayer::new("b".into(), 7, 2, &second),
        ];
        let s = store();
        s.with_tx(|tx| tx.insert_hand(&cash)).unwrap();
        // Duplicate hand aborts the whole commit, including the first update.
        let failed = s.with_tx(|tx| {
            tx.insert_hand(&tournament)?;
            tx.insert_hand(&cash)
        });
        assert!(failed.is_err());
        s.with_tx(|tx| tx.insert_hand(&tournament)).unwrap();
        let stats = |id| s.with_read(|tx| tx.player_stats(id)).unwrap();
        assert_eq!(
            stats("a"),
            PlayerStats {
                hands: 2,
                vpip: 2,
                pfr: 1,
                aggressive: 1,
                decisions: 4,
                three_bet: (1, 1),
                ats: (0, 2),
                net_bb: -26.0,
                ..PlayerStats::default()
            }
        );
        assert_eq!(
            stats("b"),
            PlayerStats {
                hands: 2,
                vpip: 1,
                pfr: 1,
                aggressive: 3,
                decisions: 3,
                fold_to_three_bet: (0, 1),
                flop_cbet: (0, 1),
                net_bb: -28.5,
                ..PlayerStats::default()
            }
        );
        assert_eq!(stats("c"), PlayerStats::default());
    }

    #[test]
    fn preflop_all_ins_only_raise_when_the_price_increases() {
        let shove = |seat, to| LoggedAction {
            street: Street::Preflop,
            seat,
            kind: LoggedKind::AllIn,
            amount: to,
            to,
            pot: 0,
            at: 0,
            timed_out: false,
        };
        let actions = [shove(0, 3), shove(1, 3), shove(2, 2)];
        for seat in 0..3 {
            let player = HandPlayer::new(seat.to_string(), seat, 2, &actions);
            assert!(player.vpip);
            assert_eq!(player.pfr, seat == 0);
            assert_eq!(player.decisions, 0);
        }
    }

    #[test]
    fn segments_split_on_dealt_seats_table_and_blinds() {
        let s = store();
        let mut hand = row("1", Some("t1"), None, 10, &["a", "b"]);
        s.with_tx(|tx| {
            tx.insert_hand(&hand)?;
            hand.id = "2".into();
            hand.players.push(HandPlayer::new("c".into(), 4, 2, &[]));
            tx.insert_hand(&hand)?;
            hand.id = "3".into();
            hand.game = Some("t2".into());
            tx.insert_hand(&hand)?;
            hand.id = "4".into();
            for p in &mut hand.players {
                p.big_blind = 4;
            }
            tx.insert_hand(&hand)
        })
        .unwrap();
        let segments = s.with_read(|tx| tx.player_segments("a")).unwrap();
        assert_eq!(segments.len(), 4);
        assert_eq!(segments.iter().filter(|(c, _)| c.dealt == 2).count(), 1);
        assert!(segments.iter().all(|(_, stats)| stats.hands == 1));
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
        // Limited to some assets: the rows here are all play money.
        let only = |assets: &[&str]| -> Vec<String> {
            let assets: Vec<String> = assets.iter().map(|a| (*a).to_owned()).collect();
            s.with_read(|tx| {
                tx.list_hands_in(&HandFilter::Player("a".into()), Some(&assets), None, 10)
            })
            .unwrap()
            .iter()
            .map(|d| d[7..9].to_owned())
            .collect()
        };
        assert_eq!(only(&["play"]), ["h4", "h2", "h1"]);
        assert_eq!(only(&["usdc", "eth"]), Vec::<String>::new());
        assert_eq!(only(&[]), Vec::<String>::new());
        assert_eq!(
            s.with_read(|tx| tx.hand("h2")).unwrap().as_deref(),
            Some("{\"id\":\"h2\"}")
        );
        assert_eq!(s.with_read(|tx| tx.hand("zz")).unwrap(), None);
    }

    #[test]
    fn benchmark_key_rollup_backfills_attribution_then_keeps_updating() {
        use crate::{
            config::DatabaseConfig,
            history::StoredPlayer,
            store::{APPLICATION_ID, MIGRATIONS, Store},
        };

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.sqlite");
        let conn = Connection::open(&path).unwrap();
        for (_, sql) in &MIGRATIONS[..2] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 2).unwrap();
        conn.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();

        let owner = Uuid::from_u128(1);
        let key = Uuid::from_u128(2);
        let public_id = Uuid::from_u128(3);
        conn.execute(
            "INSERT INTO accounts (id, name, name_key, token_hash, created_at)
             VALUES (?1, 'Owner', 'owner', zeroblob(32), 0)",
            [owner.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_keys (id, account, name, token_hash, created_at, benchmark_id,
                                     benchmark_label, benchmark_name_key, benchmark_profile)
             VALUES (?1, ?2, 'Private', zeroblob(32), 0, ?3, 'Model', 'model', 1)",
            params![key.to_string(), owner.to_string(), public_id.to_string()],
        )
        .unwrap();
        let mut stored = StoredHand {
            id: Uuid::from_u128(5),
            table: Some(Uuid::from_u128(4)),
            tournament: None,
            table_number: None,
            hand_number: 1,
            asset: "play".into(),
            started_at: 1,
            ended_at: 2,
            players: vec![StoredPlayer {
                player: owner,
                seat: 0,
                name: "Owner".into(),
                agent_only: true,
                agent_key: Some(key),
            }],
            record: HandRecord {
                button: 0,
                small_blind: 1,
                big_blind: 2,
                ante: 0,
                seats: vec![],
                actions: vec![LoggedAction {
                    street: Street::Preflop,
                    seat: 0,
                    kind: LoggedKind::Raise,
                    amount: 4,
                    to: 4,
                    pot: 4,
                    at: 2,
                    timed_out: false,
                }],
                board: vec![],
                pots: vec![],
                returns: vec![],
                rake: 0,
                showdown: false,
            },
        };
        let hand = stored.to_row().unwrap();
        conn.execute(
            "INSERT INTO hands (id, game, hand_number, asset, started_at, ended_at, detail)
             VALUES (?1, ?2, 1, 'play', 1, 2, ?3), ('other', ?2, 2, 'play', 1, 2, '{}')",
            params![hand.id, hand.game, hand.detail],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO hand_players (hand, player, ended_at, asset, tournament, agent_only, net_bb, agent_key)
             VALUES (?1, ?2, 2, 'play', 0, 1, -2.0, ?3), ('other', ?2, 2, 'play', 0, 0, 0.0, NULL)",
            params![hand.id, owner.to_string(), key.to_string()],
        )
        .unwrap();
        drop(conn);

        let db_config = DatabaseConfig {
            path: path.to_string_lossy().into_owned(),
            busy_timeout_ms: 1_000,
        };
        let assert_rollup = |store: &Store, expected_hands| {
            let BenchmarkPlayerStats {
                key,
                totals: stats,
                segments,
            } = store
                .with_read(|tx| tx.benchmark_player_stats(&owner.to_string(), public_id))
                .unwrap();
            assert_eq!(key.name, "Model");
            assert_eq!(stats.hands, expected_hands);
            assert_eq!(stats.pfr, expected_hands);
            assert_eq!(stats.net_bb, -2.0 * expected_hands as f64);
            assert_eq!(segments.len(), 1);
            assert_eq!(segments[0].0.table_id, hand.game);
            assert_eq!(segments[0].1, stats);
        };
        let store = Store::open(&db_config).unwrap();
        assert_rollup(&store, 1);
        // Same end time: the key's hand pagination must break ties by ID.
        stored.id = Uuid::from_u128(6);
        let second = stored.to_row().unwrap();
        store.with_tx(|tx| tx.insert_hand(&second)).unwrap();
        assert_rollup(&store, 2);
        let filter = HandFilter::BenchmarkKey {
            player: owner.to_string(),
            public_id,
        };
        assert_eq!(
            store
                .with_read(|tx| tx.list_hands(&filter, Some((2, &second.id)), 1))
                .unwrap(),
            [hand.detail],
        );
        drop(store);
        assert_rollup(&Store::open(&db_config).unwrap(), 2);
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
