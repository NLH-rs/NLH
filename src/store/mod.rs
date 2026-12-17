//! SQLite persistence: accounts, balances, an append-only ledger, deposits,
//! withdrawals, the payout nonce, game escrow and game snapshots.
//!
//! # Atomic game commits
//!
//! All operations are methods of [`Tx`], an open `BEGIN IMMEDIATE` transaction.
//! [`Store::with_tx`] runs a closure inside one and commits only when it returns
//! `Ok`; on `Err` (or panic) everything rolls back, so the runtime can commit a
//! game mutation and its ledger entries atomically and restore its in-memory
//! state on failure:
//!
//! ```ignore
//! store.with_tx(|tx| {
//!     tx.game_debit(&account, "eth", &table_id, buy_in, now)?;          // balance -> escrow
//!     tx.upsert_snapshot(&table_id, "table", &json, revision, now)?;    // new state
//!     tx.check_escrow(&table_id, chips_held_by_game)?;                  // invariant
//!     Ok(())
//! })?;
//! ```
//!
//! The connection is guarded by a mutex; calls block, so async code should use
//! `spawn_blocking` (or accept the short blocking time).

mod accounts;
mod agent_keys;
pub(crate) mod benchmarks;
mod deposits;
mod hands;
mod ledger;
mod notes;
mod oauth;
mod playthrough;
mod revenue;
mod series;
mod treasury;
mod withdrawals;

use std::{
    cell::RefCell,
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::{
    config::DatabaseConfig,
    notify::{Hub, Topic},
};

pub use accounts::{
    Account, NewAccount, TOKEN_PREFIX, generate_token, hash_token, name_key, token_well_formed,
    validate_name,
};
pub use agent_keys::{AGENT_TOKEN_PREFIX, AgentApp, AgentKey, AgentLogin, agent_token_well_formed};
pub use deposits::{
    DepositAddress, DepositInput, DepositOutcome, DepositReceipt, ReceiptStatus,
    account_id_from_reference, reference_for_account,
};
pub use hands::{HandFilter, HandPlayer, HandRow, PlayerStats, StatsContext};
pub use ledger::Snapshot;
pub use notes::{Note, NoteLabel};
pub use oauth::{
    ACCESS_TOKEN_PREFIX, IssuedTokens, OauthClient, REFRESH_TOKEN_PREFIX, Refresh,
    access_token_well_formed,
};
pub use playthrough::PlayThrough;
pub use revenue::{AssetRevenue, RevenueKind, RevenueTotals};
pub use series::{AmountSeries, AssetSeries, CountSeries, Period, PlayerSeries, Window};
pub use treasury::{AssetTreasury, TreasuryReport};
pub use withdrawals::{Withdrawal, WithdrawalStatus};

/// Embedded migrations, applied in order; `PRAGMA user_version` is the number applied.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_accounts",
        include_str!("../../migrations/0001_accounts.sql"),
    ),
    (
        "0002_payments",
        include_str!("../../migrations/0002_payments.sql"),
    ),
    (
        "0003_games",
        include_str!("../../migrations/0003_games.sql"),
    ),
    (
        "0004_player_segments",
        include_str!("../../migrations/0004_player_segments.sql"),
    ),
    (
        "0005_benchmarks",
        include_str!("../../migrations/0005_benchmarks.sql"),
    ),
    (
        "0006_withdrawal_safeguards",
        include_str!("../../migrations/0006_withdrawal_safeguards.sql"),
    ),
];

/// Store failures. The API maps them onto HTTP statuses: `NotFound` 404,
/// `UnknownPlayer` 404 `player_not_found`, `Invalid`, `InsufficientFunds` and
/// `AmountTooLarge` 422, `Conflict` 409, `NameTaken` 409 `name_taken`,
/// `NotesLimit` 409 `notes_limit`, `AgentKeysLimit` 409 `agent_keys_limit`,
/// `LimitReached` 503, and lock contention (`Db` busy or locked) 503 with
/// `Retry-After`. Everything else (`Db`, `InsufficientEscrow`, `Invariant`,
/// `Setup`, `Random`) is a server fault and answers 500: an escrow shortfall
/// can only come from a bug in the runtime, never from a client request.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite error.
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    /// Row does not exist (or belongs to someone else).
    #[error("not found")]
    NotFound,
    /// The balance is too small.
    #[error("insufficient funds")]
    InsufficientFunds,
    /// The game's escrow is too small.
    #[error("insufficient game escrow")]
    InsufficientEscrow,
    /// An amount exceeds the supported range (`i64::MAX` chips).
    #[error("amount out of range")]
    AmountTooLarge,
    /// Request fails validation.
    #[error("{0}")]
    Invalid(String),
    /// Request conflicts with the current state.
    #[error("{0}")]
    Conflict(String),
    /// A configured capacity is exhausted.
    #[error("limit reached: {0}")]
    LimitReached(&'static str),
    /// Another account already has this name (compared case-insensitively).
    #[error("this name is already taken")]
    NameTaken,
    /// The account already keeps as many player notes as allowed.
    #[error("the account already has {0} notes, the most it may keep")]
    NotesLimit(u64),
    /// The account already has as many agent keys as allowed.
    #[error("the account already has {0} agent keys, the most it may have")]
    AgentKeysLimit(u64),
    /// No account has this id or name.
    #[error("player not found")]
    UnknownPlayer,
    /// The deposits the account has not played through yet are locked: the
    /// request exceeds what it may withdraw now.
    #[error(
        "only {max_chips} chips can be withdrawn right now, the rest of your deposits unlocks as you play: {to_play} more chips played in real-money games releases the {locked} locked chips"
    )]
    WithdrawalLocked {
        /// Most chips a withdrawal may send now (fee already deducted).
        max_chips: u64,
        /// Deposited chips still locked.
        locked: u64,
        /// Chips of play that release the lock.
        to_play: u64,
    },
    /// An accounting invariant does not hold.
    #[error("invariant violated: {0}")]
    Invariant(String),
    /// The database is unusable (schema from the future, bad pragma, ...).
    #[error("database setup failed: {0}")]
    Setup(String),
    /// Randomness unavailable.
    #[error("random generator failed")]
    Random,
}

impl StoreError {
    /// True for lock contention / busy errors worth retrying (HTTP 503).
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Db(rusqlite::Error::SqliteFailure(e, _))
                if matches!(e.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        )
    }
}

/// Convenience alias.
pub type Result<T> = std::result::Result<T, StoreError>;

/// Checked `u64 -> i64` for SQLite integers.
pub(crate) fn to_i64(v: u64) -> Result<i64> {
    i64::try_from(v).map_err(|_| StoreError::AmountTooLarge)
}

/// Checked `i64 -> u64` for values read from SQLite.
pub(crate) fn to_u64(v: i64) -> Result<u64> {
    u64::try_from(v).map_err(|_| StoreError::Invariant(format!("negative value {v} in database")))
}

/// Statements that are prepared once per connection and reused.
///
/// Every statement of the store goes through rusqlite's prepared-statement
/// cache (an LRU of [`STATEMENT_CACHE`] entries, keyed by the SQL text), so
/// parsing and planning a query happens once, not on every call. The few
/// statements assembled with `format!` have a bounded number of shapes.
pub(crate) trait CachedSql {
    /// [`Connection::execute`] through the statement cache.
    fn execute_cached<P: rusqlite::Params>(&self, sql: &str, params: P) -> rusqlite::Result<usize>;

    /// [`Connection::query_row`] through the statement cache.
    fn query_row_cached<T, P, F>(&self, sql: &str, params: P, f: F) -> rusqlite::Result<T>
    where
        P: rusqlite::Params,
        F: FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>;
}

impl CachedSql for Connection {
    fn execute_cached<P: rusqlite::Params>(&self, sql: &str, params: P) -> rusqlite::Result<usize> {
        self.prepare_cached(sql)?.execute(params)
    }

    fn query_row_cached<T, P, F>(&self, sql: &str, params: P, f: F) -> rusqlite::Result<T>
    where
        P: rusqlite::Params,
        F: FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    {
        self.prepare_cached(sql)?.query_row(params, f)
    }
}

/// Prepared statements kept per connection (the store has about 100 distinct
/// statements; rusqlite's default of 16 would thrash).
const STATEMENT_CACHE: usize = 128;
/// Page cache of the connection in KiB (SQLite's own default is 2 MiB).
const PAGE_CACHE_KIB: i64 = 8 * 1024;
/// The WAL file is truncated to at most this size after a checkpoint.
const WAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

/// Handle to the database; cheap to clone.
#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    hub: Arc<Hub>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Store")
    }
}

impl Store {
    /// Opens (creating if needed) the database, sets the pragmas (WAL,
    /// `synchronous=FULL`, foreign keys, busy timeout) and applies pending
    /// migrations in a single immediate transaction.
    pub fn open(cfg: &DatabaseConfig) -> Result<Self> {
        let mut conn = Connection::open(&cfg.path)?;
        conn.busy_timeout(Duration::from_millis(cfg.busy_timeout_ms))?;
        let mode: String =
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") && cfg.path != ":memory:" {
            return Err(StoreError::Setup(format!(
                "cannot enable WAL (journal_mode={mode})"
            )));
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        // Small, predictable memory on a weak host: a modest page cache,
        // temporary tables in RAM, no memory map, and a bounded WAL file.
        conn.pragma_update(None, "cache_size", -PAGE_CACHE_KIB)?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "journal_size_limit", WAL_SIZE_LIMIT_BYTES)?;
        conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
        migrate(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            hub: Arc::new(Hub::default()),
        })
    }

    /// The change-notification hub. Transactions that touch an account
    /// publish its [`Topic::Account`] after they commit.
    pub fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panic inside a transaction closure rolls the transaction back, so
        // the connection stays consistent and a poisoned lock is safe to reuse.
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f` in a `BEGIN IMMEDIATE` transaction: commit on `Ok`, roll back on `Err`.
    pub fn with_tx<T>(&self, f: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        self.run(TransactionBehavior::Immediate, f)
    }

    /// Runs `f` in a deferred (read) transaction giving a consistent snapshot.
    /// Writes inside fail or upgrade the lock; use [`Store::with_tx`] to write.
    pub fn with_read<T>(&self, f: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        self.run(TransactionBehavior::Deferred, f)
    }

    fn run<T>(
        &self,
        behavior: TransactionBehavior,
        f: impl FnOnce(&Tx<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut guard = self.lock();
        let tx = Tx {
            tx: Transaction::new(&mut guard, behavior)?,
            touched: RefCell::new(BTreeSet::new()),
        };
        let out = f(&tx)?;
        let touched = tx.touched.take();
        tx.tx.commit()?;
        // Only after the commit, so listeners never see state that could roll back.
        for account in touched {
            if let Ok(id) = account.parse() {
                self.hub.publish(&Topic::Account(id));
            }
        }
        Ok(out)
    }

    /// Folds the write-ahead log into the main database file (graceful shutdown).
    pub fn checkpoint(&self) -> Result<()> {
        let g = self.lock();
        g.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// Cheap liveness probe for `/readyz`.
    pub fn ping(&self) -> Result<()> {
        let g = self.lock();
        g.query_row("SELECT 1", [], |_| Ok(()))?;
        Ok(())
    }
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = Transaction::new(conn, TransactionBehavior::Immediate)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let applied =
        usize::try_from(version).map_err(|_| StoreError::Setup("negative user_version".into()))?;
    if applied > MIGRATIONS.len() {
        return Err(StoreError::Setup(format!(
            "database schema version {applied} is newer than this build ({})",
            MIGRATIONS.len()
        )));
    }
    if applied > 0
        && !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('accounts') WHERE name='invite_number')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(StoreError::Setup(
            "legacy ledger: back it up and configure a fresh database for this release".into(),
        ));
    }
    let mut rebuild_stats = false;
    for (name, sql) in &MIGRATIONS[applied..] {
        tx.execute_batch(sql)
            .map_err(|e| StoreError::Setup(format!("migration {name}: {e}")))?;
        rebuild_stats |= *name == "0004_player_segments";
        if *name == "0005_benchmarks" {
            hands::backfill_players(&tx, rebuild_stats)?;
        }
        tracing::info!(migration = name, "applied database migration");
    }
    if applied < MIGRATIONS.len() {
        tx.pragma_update(
            None,
            "user_version",
            i64::try_from(MIGRATIONS.len()).unwrap_or(i64::MAX),
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// An open transaction; see the module docs. All amounts are `u64` chips or
/// `u128` base units, converted with checked arithmetic.
pub struct Tx<'c> {
    tx: Transaction<'c>,
    /// Accounts whose balances, deposits, withdrawals or settings changed;
    /// announced on the hub when the transaction commits.
    touched: RefCell<BTreeSet<String>>,
}

impl Tx<'_> {
    pub(crate) fn conn(&self) -> &Connection {
        &self.tx
    }

    /// Remembers that `account` changed, for the commit-time notification.
    pub(crate) fn touch(&self, account: &str) {
        self.touched.borrow_mut().insert(account.to_owned());
    }

    /// Sum of an integer expression over rows as `u128`, immune to SQLite's
    /// 64-bit overflow (sums the high and low 32-bit halves separately).
    pub(crate) fn sum_u128(
        &self,
        expr: &str,
        from_where: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<u128> {
        let sql = format!(
            "SELECT COALESCE(SUM(({expr}) >> 32), 0), COALESCE(SUM(({expr}) & 4294967295), 0) {from_where}"
        );
        let (hi, lo): (i64, i64) = self
            .conn()
            .query_row_cached(&sql, params, |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((u128::from(to_u64(hi)?) << 32) + u128::from(to_u64(lo)?))
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use crate::config::{AssetConfig, Config};

    pub fn store() -> Store {
        Store::open(&DatabaseConfig {
            path: ":memory:".into(),
            busy_timeout_ms: 1000,
        })
        .expect("open")
    }

    pub fn cfg() -> Config {
        Config::from_toml_str(include_str!("../testdata/anvil.toml")).expect("example")
    }

    pub fn asset(id: &str) -> AssetConfig {
        cfg().asset(id).expect("asset").clone()
    }

    pub fn account(store: &Store, name: &str) -> Account {
        let cfg = cfg();
        store
            .with_tx(|tx| tx.create_account(name, &cfg.accounts, &cfg.assets, 1000))
            .expect("account")
            .account
    }

    /// Gives `chips` of `asset` to the account through a deposit.
    pub fn fund(store: &Store, account: &str, asset: &str, chips: u64, transfer: &str) {
        let a = self::asset(asset);
        let amount = u128::from(chips) * a.unit_value();
        store
            .with_tx(|tx| {
                tx.credit_deposit(
                    &a,
                    &DepositInput {
                        transfer,
                        account,
                        amount,
                        tx: "0xaa",
                        block_height: 1,
                        block_hash: "0xbb",
                    },
                    1000,
                )
            })
            .expect("fund");
    }
}

#[cfg(test)]
mod tests {
    use super::{fixtures::*, *};

    #[test]
    fn open_applies_all_migrations_and_is_idempotent() {
        let dir = tempfile::tempdir().expect("dir");
        let cfg = DatabaseConfig {
            path: dir.path().join("t.sqlite").to_string_lossy().into(),
            busy_timeout_ms: 1000,
        };
        let s = Store::open(&cfg).expect("open");
        let (v, mode, sync, fk): (i64, String, i64, i64) = s
            .with_read(|tx| {
                let c = tx.conn();
                Ok((
                    c.pragma_query_value(None, "user_version", |r| r.get(0))?,
                    c.pragma_query_value(None, "journal_mode", |r| r.get(0))?,
                    c.pragma_query_value(None, "synchronous", |r| r.get(0))?,
                    c.pragma_query_value(None, "foreign_keys", |r| r.get(0))?,
                ))
            })
            .expect("pragmas");
        assert_eq!(v as usize, MIGRATIONS.len());
        assert_eq!(mode, "wal");
        assert_eq!(sync, 2, "synchronous=FULL");
        assert_eq!(fk, 1);
        drop(s);
        Store::open(&cfg).expect("reopen").ping().expect("ping");
    }

    #[test]
    fn newer_schema_is_rejected() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("t.sqlite");
        let c = Connection::open(&path).expect("c");
        c.pragma_update(None, "user_version", 99).expect("v");
        drop(c);
        let err = Store::open(&DatabaseConfig {
            path: path.to_string_lossy().into(),
            busy_timeout_ms: 100,
        })
        .expect_err("newer");
        assert!(matches!(err, StoreError::Setup(_)));
    }

    #[test]
    fn failed_migration_rolls_back_everything() {
        let mut conn = Connection::open_in_memory().expect("c");
        {
            let tx = Transaction::new(&mut conn, TransactionBehavior::Immediate).expect("tx");
            tx.execute_batch(MIGRATIONS[0].1).expect("first");
            tx.commit().expect("commit");
        }
        // Re-applying 0001 (user_version still 0) fails; version stays unchanged.
        assert!(migrate(&mut conn).is_err());
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("v");
        assert_eq!(v, 0);
    }

    #[test]
    fn with_tx_rolls_back_on_error() {
        let s = store();
        let a = account(&s, "alice");
        let r: Result<()> = s.with_tx(|tx| {
            tx.set_payout_settings(
                &a.id,
                Some("0x70997970c51812dc3a010c7d01b50e0d17dc79c8"),
                true,
                1,
            )?;
            Err(StoreError::NotFound)
        });
        assert!(r.is_err());
        let a2 = s
            .with_read(|tx| tx.account(&a.id))
            .expect("read")
            .expect("some");
        assert!(a2.payout_address.is_none() && !a2.auto_withdraw);
    }

    /// Dumps tables, indexes and triggers (name -> normalised SQL) of a database.
    fn schema_of(c: &Connection) -> Vec<(String, String)> {
        let mut st = c
            .prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
            .expect("prepare");
        st.query_map([], |r| {
            let sql: String = r.get(1)?;
            Ok((
                r.get(0)?,
                sql.split_whitespace().collect::<Vec<_>>().join(" "),
            ))
        })
        .expect("query")
        .map(|r| r.expect("row"))
        .collect()
    }

    #[test]
    fn migration_0006_upgrades_a_version_5_database() {
        assert_eq!(MIGRATIONS.len(), 6);
        assert_eq!(MIGRATIONS[5].0, "0006_withdrawal_safeguards");
        let mut conn = Connection::open_in_memory().expect("mem");
        conn.pragma_update(None, "foreign_keys", true).expect("fk");
        for (_, sql) in &MIGRATIONS[..5] {
            conn.execute_batch(sql).expect("apply");
        }
        conn.pragma_update(None, "user_version", 5).expect("v5");
        let (a1, a2) = (
            "11111111-0000-0000-0000-000000000001",
            "22222222-0000-0000-0000-000000000002",
        );
        let (addr1, addr2) = ("0xaaaa", "0xbbbb");
        for (n, id, created, payout) in [(1, a1, 1_000, Some(addr1)), (2, a2, 2_000, None::<&str>)]
        {
            conn.execute(
                "INSERT INTO accounts (id, name, token_hash, payout_address, created_at, name_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?2)",
                rusqlite::params![id, format!("p{n}"), vec![n as u8; 32], payout, created],
            )
            .expect("account");
        }
        for acct in [a1, a2] {
            conn.execute(
                "INSERT INTO journal (account, asset, kind, delta, ref, created_at)
                 VALUES (?1, 'usdt', 'deposit', 1000, 'seed', 1)",
                [acct],
            )
            .expect("fund");
        }
        for (id, acct, addr, created) in [
            ("w-pending", a1, addr1, 5_000),
            ("w-confirmed", a2, addr2, 6_000),
        ] {
            conn.execute(
                "INSERT INTO withdrawals (id, account, asset, chain, chips, fee, amount, address, created_at, updated_at)
                 VALUES (?1, ?2, 'usdt', 1, 100, 1, '100', ?3, ?4, ?4)",
                rusqlite::params![id, acct, addr, created],
            )
            .expect("withdrawal");
        }
        conn.execute(
            "UPDATE withdrawals SET status = 'signed', nonce = 0, raw_tx = '0x01', tx_hash = '0x02' WHERE id = 'w-confirmed'",
            [],
        )
        .expect("sign");
        conn.execute(
            "UPDATE withdrawals SET status = 'confirmed' WHERE id = 'w-confirmed'",
            [],
        )
        .expect("confirm");

        migrate(&mut conn).expect("migrate");

        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("v");
        assert_eq!(v, 6);
        let avail = |id: &str| -> (i64, i64) {
            conn.query_row(
                "SELECT available_at, created_at FROM withdrawals WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("row")
        };
        assert_eq!(avail("w-pending"), (5_000, 5_000));
        assert_eq!(avail("w-confirmed"), (6_000, 6_000));
        let seen: Vec<(String, String, i64)> = conn
            .prepare("SELECT account, address, first_seen_at FROM payout_addresses ORDER BY account, address")
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("query")
            .map(|r| r.expect("row"))
            .collect();
        assert_eq!(
            seen,
            vec![
                (a1.to_owned(), addr1.to_owned(), 1_000),
                (a2.to_owned(), addr2.to_owned(), 2_000),
            ]
        );

        // New tables and rules are usable; the invariant is enforced for new rows.
        conn.execute("INSERT INTO playthrough (account, asset, deposited, turnover) VALUES (?1, 'usdt', 50, 10)", [a1])
            .expect("playthrough");
        assert!(conn
            .execute("INSERT INTO playthrough (account, asset, deposited, turnover) VALUES (?1, 'usdc', 5, 10)", [a1])
            .is_err());
        conn.execute("INSERT INTO payout_addresses (account, address, first_seen_at) VALUES (?1, '0xcccc', 9)", [a1])
            .expect("address");
        let insert = |avail: i64| {
            conn.execute(
                "INSERT INTO withdrawals (id, account, asset, chain, chips, fee, amount, address, created_at, updated_at, available_at)
                 VALUES (?1, ?2, 'usdt', 1, 1, 0, '1', ?3, 10, 10, ?4)",
                rusqlite::params![format!("w-{avail}"), a1, addr1, avail],
            )
        };
        assert!(insert(9).is_err(), "available_at >= created_at");
        insert(10).expect("ok");
        assert!(
            conn.execute(
                "UPDATE withdrawals SET available_at = 99 WHERE id = 'w-pending'",
                []
            )
            .is_err(),
            "available_at is immutable"
        );

        // A fresh database reaches the same schema.
        let mut fresh = Connection::open_in_memory().expect("mem");
        migrate(&mut fresh).expect("fresh");
        assert_eq!(schema_of(&conn), schema_of(&fresh));
    }

    #[test]
    fn sum_u128_survives_i64_overflow() {
        let s = store();
        let a = account(&s, "alice");
        let b = account(&s, "bob");
        // Two balances of i64::MAX each: the SQL SUM would overflow.
        s.with_tx(|tx| {
            for acct in [&a.id, &b.id] {
                tx.conn().execute_cached(
                    "INSERT INTO balances (account, asset, chips) VALUES (?1, 'big', ?2)",
                    rusqlite::params![acct, i64::MAX],
                )?;
            }
            let sum = tx.sum_u128("chips", "FROM balances WHERE asset = 'big'", &[])?;
            assert_eq!(sum, 2 * u128::from(i64::MAX as u64));
            Err::<(), _>(StoreError::NotFound)
        })
        .expect_err("rolled back");
    }
}
