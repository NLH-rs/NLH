//! Time series for the operator dashboard: revenue, deposits, withdrawals
//! and player counts, aggregated into equal buckets by indexed SQL.
//!
//! A [`Window`] is `buckets` consecutive buckets of `bucket_ms` that end just
//! after `now`. A bounded window also has a previous window of the same
//! length right before it, whose totals serve as the baseline for deltas.
//! Amounts are `u128` chips, decimal strings in JSON; counts are numbers.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{
    CachedSql, Result, StoreError, Tx, deposits::ser_u128, revenue::RevenueKind, to_i64, to_u64,
};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
/// The most days an all-time window buckets by day; longer ones use weeks.
const DAILY_LIMIT: u64 = 90;

/// How far back a report reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    /// The last 24 hours, hourly.
    Day,
    /// The last 7 days, daily.
    Week,
    /// The last 30 days, daily.
    Month,
    /// Since the first account, daily (weekly beyond 90 days); no baseline.
    All,
}

impl Period {
    /// Parses `24h`, `7d`, `30d` or `all`.
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "24h" => Self::Day,
            "7d" => Self::Week,
            "30d" => Self::Month,
            "all" => Self::All,
            _ => {
                return Err(StoreError::Invalid(format!(
                    "unknown period {s:?} (24h, 7d, 30d or all)"
                )));
            }
        })
    }

    /// The value accepted by [`Period::parse`].
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Day => "24h",
            Self::Week => "7d",
            Self::Month => "30d",
            Self::All => "all",
        }
    }
}

/// The buckets of one report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Window {
    /// Start of the first bucket (Unix ms).
    pub from: u64,
    /// End of the last bucket (exclusive, Unix ms): just after `now`.
    pub to: u64,
    /// Length of every bucket.
    pub bucket_ms: u64,
    /// Number of buckets.
    pub buckets: usize,
    /// Whether the window before this one (same length) is a baseline.
    pub has_previous: bool,
}

impl Window {
    /// The window of `period` ending at `now`; `earliest` (the first
    /// account's time) bounds [`Period::All`].
    pub fn new(period: Period, now: u64, earliest: Option<u64>) -> Self {
        let to = now.saturating_add(1);
        let (bucket_ms, buckets, has_previous) = match period {
            Period::Day => (HOUR, 24, true),
            Period::Week => (DAY, 7, true),
            Period::Month => (DAY, 30, true),
            Period::All => {
                let span = to.saturating_sub(earliest.unwrap_or(now)).max(1);
                let bucket = if span.div_ceil(DAY) <= DAILY_LIMIT {
                    DAY
                } else {
                    7 * DAY
                };
                (bucket, span.div_ceil(bucket), false)
            }
        };
        let buckets = usize::try_from(buckets).unwrap_or(1);
        let length = bucket_ms * buckets as u64;
        Self {
            from: to.saturating_sub(length),
            to,
            bucket_ms,
            buckets,
            has_previous,
        }
    }

    fn length(&self) -> u64 {
        self.to - self.from
    }

    /// Start of the baseline window (equal to `from` without one).
    pub fn previous_from(&self) -> u64 {
        if self.has_previous {
            self.from.saturating_sub(self.length())
        } else {
            self.from
        }
    }
}

/// Amounts per bucket with the totals of this and the previous window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AmountSeries {
    /// Sum over the window.
    #[serde(serialize_with = "ser_u128")]
    pub total: u128,
    /// Sum over the previous window (absent without a baseline).
    #[serde(serialize_with = "ser_opt_u128")]
    pub previous: Option<u128>,
    /// One sum per bucket, oldest first.
    #[serde(serialize_with = "ser_vec_u128")]
    pub buckets: Vec<u128>,
}

/// Counts per bucket with the totals of this and the previous window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CountSeries {
    /// Count over the window (distinct accounts for activity).
    pub total: u64,
    /// Count over the previous window (absent without a baseline).
    pub previous: Option<u64>,
    /// One count per bucket, oldest first.
    pub buckets: Vec<u64>,
}

fn ser_opt_u128<S: serde::Serializer>(
    v: &Option<u128>,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    match v {
        Some(v) => s.collect_str(v),
        None => s.serialize_none(),
    }
}

fn ser_vec_u128<S: serde::Serializer>(v: &[u128], s: S) -> std::result::Result<S::Ok, S::Error> {
    s.collect_seq(v.iter().map(ToString::to_string))
}

/// Everything money-related of one asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssetSeries {
    /// Asset id.
    pub asset: String,
    /// Rake plus tournament and withdrawal fees.
    pub revenue: AmountSeries,
    /// Revenue of the window by kind: rake.
    #[serde(serialize_with = "ser_u128")]
    pub rake: u128,
    /// Revenue of the window by kind: tournament fees.
    #[serde(serialize_with = "ser_u128")]
    pub tournament_fee: u128,
    /// Revenue of the window by kind: withdrawal fees.
    #[serde(serialize_with = "ser_u128")]
    pub withdrawal_fee: u128,
    /// Credited deposits, in chips.
    pub deposits: AmountSeries,
    /// Confirmed withdrawals (chips sent, without fees), by confirmation time.
    pub withdrawals: AmountSeries,
}

/// Player counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlayerSeries {
    /// All registered accounts.
    pub registered: u64,
    /// Accounts created per bucket.
    pub new: CountSeries,
    /// Accounts that bought into a game, distinct per bucket and overall.
    pub active: CountSeries,
}

/// A row of a bucketed aggregation.
struct Cell {
    asset: String,
    tag: String,
    /// `-1` is the previous window.
    bucket: i64,
    amount: u128,
}

impl Tx<'_> {
    /// Time of the first account, if any.
    pub fn first_account_at(&self) -> Result<Option<u64>> {
        let at: Option<i64> =
            self.conn()
                .query_row_cached("SELECT MIN(created_at) FROM accounts", [], |r| r.get(0))?;
        at.map(to_u64).transpose()
    }

    /// Money series of every asset in `assets` plus every other asset with
    /// bookings in the window (unless `only` restricts to `assets`).
    pub fn asset_series(
        &self,
        window: &Window,
        assets: &[&str],
        only: bool,
    ) -> Result<Vec<AssetSeries>> {
        let revenue = self.cells("revenue", "created_at", "chips", "kind", "1", window)?;
        let deposits = self.cells(
            "receipts",
            "created_at",
            "chips",
            "''",
            "status = 'credited'",
            window,
        )?;
        let withdrawals = self.cells(
            "withdrawals",
            "updated_at",
            "chips",
            "''",
            "status = 'confirmed'",
            window,
        )?;

        let mut out: BTreeMap<String, AssetSeries> = BTreeMap::new();
        for id in assets {
            slot(&mut out, window, id);
        }
        let keep = |asset: &str| !only || assets.contains(&asset);
        for cell in revenue.iter().filter(|c| keep(&c.asset)) {
            let row = slot(&mut out, window, &cell.asset);
            add(&mut row.revenue, cell);
            if cell.bucket >= 0 {
                match cell.tag.as_str() {
                    k if k == RevenueKind::Rake.as_str() => row.rake += cell.amount,
                    k if k == RevenueKind::TournamentFee.as_str() => {
                        row.tournament_fee += cell.amount;
                    }
                    _ => row.withdrawal_fee += cell.amount,
                }
            }
        }
        for cell in deposits.iter().filter(|c| keep(&c.asset)) {
            add(&mut slot(&mut out, window, &cell.asset).deposits, cell);
        }
        for cell in withdrawals.iter().filter(|c| keep(&c.asset)) {
            add(&mut slot(&mut out, window, &cell.asset).withdrawals, cell);
        }
        Ok(out.into_values().collect())
    }

    /// Registered, new and active accounts.
    pub fn player_series(&self, window: &Window) -> Result<PlayerSeries> {
        let registered: i64 =
            self.conn()
                .query_row_cached("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?;
        let new = self.counts("accounts", "created_at", "COUNT(*)", "1", window)?;
        let active = self.counts(
            "journal",
            "created_at",
            "COUNT(DISTINCT account)",
            "kind = 'game_debit'",
            window,
        )?;
        let distinct = |from: u64, to: u64| -> Result<u64> {
            let n: i64 = self.conn().query_row_cached(
                "SELECT COUNT(DISTINCT account) FROM journal \
                 WHERE kind = 'game_debit' AND created_at >= ?1 AND created_at < ?2",
                [to_i64(from)?, to_i64(to)?],
                |r| r.get(0),
            )?;
            to_u64(n)
        };
        let active_total = distinct(window.from, window.to)?;
        let active_previous = window
            .has_previous
            .then(|| distinct(window.previous_from(), window.from))
            .transpose()?;
        Ok(PlayerSeries {
            registered: to_u64(registered)?,
            new: new.finish(window),
            active: CountSeries {
                total: active_total,
                previous: active_previous,
                ..active.finish(window)
            },
        })
    }

    /// Sums of `amount` per asset, `tag` and bucket (`-1`: previous window).
    fn cells(
        &self,
        table: &str,
        time: &str,
        amount: &str,
        tag: &str,
        filter: &str,
        w: &Window,
    ) -> Result<Vec<Cell>> {
        let sql = format!(
            "SELECT asset, {tag}, CASE WHEN {time} < ?1 THEN -1 ELSE ({time} - ?1) / ?2 END AS b, \
                    COALESCE(SUM({amount} >> 32), 0), COALESCE(SUM({amount} & 4294967295), 0) \
             FROM {table} WHERE {filter} AND {time} >= ?3 AND {time} < ?4 \
             GROUP BY asset, {tag}, b"
        );
        let mut st = self.conn().prepare_cached(&sql)?;
        let rows = st.query_map(
            [
                to_i64(w.from)?,
                to_i64(w.bucket_ms)?,
                to_i64(w.previous_from())?,
                to_i64(w.to)?,
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )?;
        rows.map(|row| {
            let (asset, tag, bucket, hi, lo) = row?;
            Ok(Cell {
                asset,
                tag,
                bucket,
                amount: (u128::from(to_u64(hi)?) << 32) + u128::from(to_u64(lo)?),
            })
        })
        .collect()
    }

    /// Counts per bucket (`-1`: previous window), by `expr`.
    fn counts(
        &self,
        table: &str,
        time: &str,
        expr: &str,
        filter: &str,
        w: &Window,
    ) -> Result<Counts> {
        let sql = format!(
            "SELECT CASE WHEN {time} < ?1 THEN -1 ELSE ({time} - ?1) / ?2 END AS b, {expr} \
             FROM {table} WHERE {filter} AND {time} >= ?3 AND {time} < ?4 GROUP BY b"
        );
        let mut st = self.conn().prepare_cached(&sql)?;
        let rows = st.query_map(
            [
                to_i64(w.from)?,
                to_i64(w.bucket_ms)?,
                to_i64(w.previous_from())?,
                to_i64(w.to)?,
            ],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        let mut counts = Counts {
            buckets: vec![0; w.buckets],
            previous: 0,
        };
        for row in rows {
            let (bucket, n) = row?;
            let n = to_u64(n)?;
            match usize::try_from(bucket) {
                Ok(i) if i < w.buckets => counts.buckets[i] = n,
                Ok(_) => {}
                Err(_) => counts.previous = n,
            }
        }
        Ok(counts)
    }
}

struct Counts {
    buckets: Vec<u64>,
    previous: u64,
}

impl Counts {
    /// Totals are the bucket sums (exact for additive counts).
    fn finish(self, w: &Window) -> CountSeries {
        CountSeries {
            total: self.buckets.iter().sum(),
            previous: w.has_previous.then_some(self.previous),
            buckets: self.buckets,
        }
    }
}

fn slot<'a>(
    out: &'a mut BTreeMap<String, AssetSeries>,
    w: &Window,
    asset: &str,
) -> &'a mut AssetSeries {
    out.entry(asset.to_owned()).or_insert_with(|| AssetSeries {
        asset: asset.to_owned(),
        revenue: empty(w),
        rake: 0,
        tournament_fee: 0,
        withdrawal_fee: 0,
        deposits: empty(w),
        withdrawals: empty(w),
    })
}

fn empty(w: &Window) -> AmountSeries {
    AmountSeries {
        total: 0,
        previous: w.has_previous.then_some(0),
        buckets: vec![0; w.buckets],
    }
}

fn add(series: &mut AmountSeries, cell: &Cell) {
    match usize::try_from(cell.bucket) {
        Ok(i) if i < series.buckets.len() => {
            series.buckets[i] += cell.amount;
            series.total += cell.amount;
        }
        Ok(_) => {}
        Err(_) => {
            if let Some(previous) = series.previous.as_mut() {
                *previous += cell.amount;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    #[test]
    fn windows_pick_bucket_sizes() {
        let now = 400 * DAY;
        let week = Window::new(Period::Week, now, None);
        assert_eq!((week.bucket_ms, week.buckets, week.to), (DAY, 7, now + 1));
        assert_eq!(week.from, now + 1 - 7 * DAY);
        assert_eq!(week.previous_from(), now + 1 - 14 * DAY);
        let day = Window::new(Period::Day, now, None);
        assert_eq!((day.bucket_ms, day.buckets), (HOUR, 24));
        let young = Window::new(Period::All, now, Some(now - 10 * DAY));
        assert_eq!(
            (young.bucket_ms, young.buckets, young.has_previous),
            (DAY, 11, false)
        );
        assert!(young.from <= now - 10 * DAY);
        let old = Window::new(Period::All, now, Some(1));
        assert_eq!((old.bucket_ms, old.has_previous), (7 * DAY, false));
        assert!(old.from <= 1 && old.from + 7 * DAY > 1);
        let empty = Window::new(Period::All, now, None);
        assert_eq!(empty.buckets, 1);
        assert!(Period::parse("1y").is_err());
        assert_eq!(Period::parse("30d").unwrap().as_str(), "30d");
    }

    #[test]
    fn money_and_players_land_in_their_buckets() {
        let s = store();
        let day = DAY;
        let now = 100 * day;
        let window = Window::new(Period::Week, now, None);
        let bucket = |k: u64| window.from + k * day + 5;
        let previous = window.from - 3 * day;
        let a = s
            .with_tx(|tx| {
                let cfg = cfg();
                let a = tx.create_account("alice", &cfg.accounts, &cfg.assets, previous)?;
                tx.create_account("bob", &cfg.accounts, &cfg.assets, bucket(2))?;
                tx.create_account("carol", &cfg.accounts, &cfg.assets, bucket(2) + 1)?;
                Ok(a.account)
            })
            .unwrap();
        let eth = asset("eth");
        for (id, at) in [("t-prev", previous), ("t-1", bucket(1)), ("t-6", bucket(6))] {
            s.with_tx(|tx| {
                tx.credit_deposit(
                    &eth,
                    &crate::store::DepositInput {
                        transfer: id,
                        account: &a.id,
                        amount: 70 * eth.unit_value(),
                        tx: "0xaa",
                        block_height: 1,
                        block_hash: "0xbb",
                    },
                    at,
                )
            })
            .unwrap();
        }
        s.with_tx(|tx| {
            tx.game_debit(&a.id, "eth", "g1", 120, bucket(1))?;
            tx.game_revenue("g1", "eth", RevenueKind::Rake, 5, bucket(1))?;
            tx.game_revenue("g1", "eth", RevenueKind::TournamentFee, 2, bucket(3))?;
            tx.game_revenue("g1", "eth", RevenueKind::Rake, 1, previous)?;
            // Outside every window.
            tx.game_revenue("g1", "eth", RevenueKind::Rake, 100, window.to + 1)
        })
        .unwrap();

        let (assets, players) = s
            .with_read(|tx| {
                Ok((
                    tx.asset_series(&window, &["eth", "play"], false)?,
                    tx.player_series(&window)?,
                ))
            })
            .unwrap();
        let eth_row = assets.iter().find(|r| r.asset == "eth").unwrap();
        assert_eq!(eth_row.revenue.buckets, [0, 5, 0, 2, 0, 0, 0]);
        assert_eq!(
            (eth_row.revenue.total, eth_row.revenue.previous),
            (7, Some(1))
        );
        assert_eq!(
            (eth_row.rake, eth_row.tournament_fee, eth_row.withdrawal_fee),
            (5, 2, 0)
        );
        assert_eq!(eth_row.deposits.buckets, [0, 70, 0, 0, 0, 0, 70]);
        assert_eq!(
            (eth_row.deposits.total, eth_row.deposits.previous),
            (140, Some(70))
        );
        assert_eq!(eth_row.withdrawals.total, 0);
        let play = assets.iter().find(|r| r.asset == "play").unwrap();
        assert_eq!(play.revenue.total, 0);
        assert_eq!(play.revenue.buckets.len(), 7);

        assert_eq!(players.registered, 3);
        assert_eq!(players.new.buckets, [0, 0, 2, 0, 0, 0, 0]);
        assert_eq!((players.new.total, players.new.previous), (2, Some(1)));
        assert_eq!(players.active.buckets, [0, 1, 0, 0, 0, 0, 0]);
        assert_eq!(
            (players.active.total, players.active.previous),
            (1, Some(0))
        );

        // `only` drops assets outside the list, even with bookings.
        let only = s
            .with_read(|tx| tx.asset_series(&window, &["play"], true))
            .unwrap();
        assert_eq!(only.len(), 1);
    }

    #[test]
    fn all_time_has_no_baseline_and_sums_past_u64() {
        let s = store();
        let window = Window::new(Period::All, 10 * DAY, Some(0));
        assert!(window.previous_from() == window.from);
        let rows = s
            .with_read(|tx| tx.asset_series(&window, &["eth"], true))
            .unwrap();
        assert_eq!(rows[0].revenue.previous, None);
        assert_eq!(rows[0].revenue.buckets.len(), window.buckets);
        let json = serde_json::to_value(&rows[0]).unwrap();
        assert!(json["revenue"]["previous"].is_null());
        assert_eq!(json["revenue"]["total"], "0");
    }
}
