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
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard},
    time::Duration,
};

use rusqlite::{Connection, Transaction, TransactionBehavior};
use uuid::Uuid;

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
    DepositAddresses, DepositInput, DepositOutcome, DepositReceipt, ReceiptStatus,
    account_id_from_reference, reference_for_account,
};
pub use hands::{BenchmarkKeyProfile, HandFilter, HandPlayer, HandRow, PlayerStats, StatsContext};
pub use ledger::Snapshot;
pub use notes::{Note, NoteLabel};
pub use oauth::{
    ACCESS_TOKEN_PREFIX, IssuedTokens, OauthClient, REFRESH_TOKEN_PREFIX, Refresh,
    access_token_well_formed,
};
pub use playthrough::PlayThrough;
pub(crate) use revenue::GameRevenue;
pub use revenue::{AssetRevenue, RevenueKind, RevenueTotals};
pub use series::{AmountSeries, AssetSeries, CountSeries, Period, PlayerSeries, Window};
pub use treasury::{AssetTreasury, TreasuryReport};
pub use withdrawals::{Withdrawal, WithdrawalStatus};

/// Embedded migrations, applied in order; `PRAGMA user_version` is the number applied.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_initial",
        include_str!("../../migrations/0001_initial.sql"),
    ),
    (
        "0002_benchmark_profile",
        include_str!("../../migrations/0002_benchmark_profile.sql"),
    ),
    (
        "0003_benchmark_key_stats",
        include_str!("../../migrations/0003_benchmark_key_stats.sql"),
    ),
];

/// SQLite header marker (`NLH\0`), distinguishing the new baseline from
/// legacy databases that also used `user_version = 1`.
const APPLICATION_ID: i32 = i32::from_be_bytes(*b"NLH\0");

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
    /// No published benchmark key with profile consent for this owner.
    #[error("benchmark key not found")]
    UnknownBenchmarkKey,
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
    /// Only public, profile-linked aliases, indexed by (account, key). Game
    /// projections can read these without taking the SQLite connection lock.
    live_agent_aliases: Arc<RwLock<LiveAgentAliases>>,
}

type LiveAgentAliases = BTreeMap<(Uuid, Uuid), String>;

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
        let live_agent_aliases = agent_keys::load_live_agent_aliases(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            hub: Arc::new(Hub::default()),
            live_agent_aliases: Arc::new(RwLock::new(live_agent_aliases)),
        })
    }

    pub(crate) fn live_agent_aliases(&self) -> RwLockReadGuard<'_, LiveAgentAliases> {
        self.live_agent_aliases
            .read()
            .unwrap_or_else(PoisonError::into_inner)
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
            live_agent_alias_changes: RefCell::new(BTreeMap::new()),
        };
        let out = f(&tx)?;
        let touched = tx.touched.take();
        let aliases = tx.live_agent_alias_changes.take();
        tx.tx.commit()?;
        // Only after the commit, so listeners never see state that could roll back.
        if !aliases.is_empty() {
            // Still under the connection mutex so concurrent writers update
            // the index in commit order. Never hold this index lock over I/O.
            let mut index = self
                .live_agent_aliases
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            let mut changed = false;
            for (key, alias) in aliases {
                match alias {
                    Some(alias) if index.get(&key) != Some(&alias) => {
                        index.insert(key, alias);
                        changed = true;
                    }
                    Some(_) => {}
                    None => changed |= index.remove(&key).is_some(),
                }
            }
            drop(index);
            if changed {
                self.hub.publish_live_tables();
            }
        }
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
            "database schema version {applied} exceeds this build's maximum ({}); back it up and configure a fresh database or use a compatible build",
            MIGRATIONS.len()
        )));
    }
    let application_id: i32 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
    if applied == 0 {
        let has_schema =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema)", [], |r| {
                r.get::<_, bool>(0)
            })?;
        if application_id != 0 || has_schema {
            return Err(StoreError::Setup(
                "unversioned database is not empty: back it up and configure a fresh database"
                    .into(),
            ));
        }
    } else if application_id != APPLICATION_ID {
        return Err(StoreError::Setup(
            "unrecognized database format: back it up and configure a fresh database for this release"
                .into(),
        ));
    }
    for (name, sql) in &MIGRATIONS[applied..] {
        tx.execute_batch(sql)
            .map_err(|e| StoreError::Setup(format!("migration {name}: {e}")))?;
        if *name == "0003_benchmark_key_stats" {
            hands::backfill_benchmark_key_stats(&tx)
                .map_err(|e| StoreError::Setup(format!("migration {name}: {e}")))?;
        }
        tracing::info!(migration = name, "applied database migration");
    }
    if applied == 0 {
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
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
    live_agent_alias_changes: RefCell<BTreeMap<(Uuid, Uuid), Option<String>>>,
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
    fn open_installs_baseline_and_is_idempotent() {
        let dir = tempfile::tempdir().expect("dir");
        let cfg = DatabaseConfig {
            path: dir.path().join("t.sqlite").to_string_lossy().into(),
            busy_timeout_ms: 1000,
        };
        let s = Store::open(&cfg).expect("open");
        let (v, app, mode, sync, fk): (i64, i32, String, i64, i64) = s
            .with_read(|tx| {
                let c = tx.conn();
                Ok((
                    c.pragma_query_value(None, "user_version", |r| r.get(0))?,
                    c.pragma_query_value(None, "application_id", |r| r.get(0))?,
                    c.pragma_query_value(None, "journal_mode", |r| r.get(0))?,
                    c.pragma_query_value(None, "synchronous", |r| r.get(0))?,
                    c.pragma_query_value(None, "foreign_keys", |r| r.get(0))?,
                ))
            })
            .expect("pragmas");
        assert_eq!(v, MIGRATIONS.len() as i64);
        assert_eq!(app, APPLICATION_ID);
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
    fn benchmark_profile_migration_does_not_link_existing_aliases() {
        let mut conn = Connection::open_in_memory().expect("database");
        conn.execute_batch(MIGRATIONS[0].1).expect("v1 schema");
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, name, name_key, token_hash, created_at)
                 VALUES ('owner', 'Owner', 'owner', zeroblob(32), 0);
             INSERT INTO agent_keys (id, account, name, token_hash, created_at,
                                    benchmark_id, benchmark_label, benchmark_name_key)
                 VALUES ('private', 'owner', 'Private', zeroblob(32), 0,
                         'public', 'Public', 'public');",
        )
        .expect("old published alias");
        migrate(&mut conn).expect("upgrade");
        let (id, label, profile): (String, String, bool) = conn
            .query_row(
                "SELECT benchmark_id, benchmark_label, benchmark_profile FROM agent_keys",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("published key");
        assert_eq!(
            (id.as_str(), label.as_str(), profile),
            ("public", "Public", false)
        );
    }

    #[test]
    fn failed_migration_rolls_back_everything() {
        let mut conn = Connection::open_in_memory().expect("c");
        // Leave room for the first table but not all the schema objects.
        conn.pragma_update_and_check(None, "max_page_count", 10, |r| r.get::<_, i64>(0))
            .expect("page limit");
        let err = migrate(&mut conn).expect_err("schema must hit the page limit");
        assert!(
            matches!(err, StoreError::Setup(message) if message.contains("database or disk is full"))
        );
        assert!(schema_of(&conn).is_empty());
        assert_eq!(schema_header(&conn), (0, 0));
    }

    #[test]
    fn legacy_and_nonempty_unversioned_schemas_are_rejected() {
        for version in 0..=6 {
            let mut conn = Connection::open_in_memory().expect("c");
            // invite_number was the old layout guard and was present in
            // the legacy version 1 whose version now collides with ours.
            conn.execute_batch("CREATE TABLE accounts (invite_number INTEGER PRIMARY KEY)")
                .expect("legacy table");
            conn.pragma_update(None, "user_version", version)
                .expect("version");
            let schema = schema_of(&conn);
            let err = migrate(&mut conn).expect_err("incompatible");
            assert!(
                matches!(err, StoreError::Setup(message) if message.contains("configure a fresh database"))
            );
            assert_eq!(schema_of(&conn), schema);
            assert_eq!(schema_header(&conn), (version, 0));
        }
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

    fn schema_header(c: &Connection) -> (i64, i64) {
        (
            c.pragma_query_value(None, "user_version", |r| r.get(0))
                .expect("version"),
            c.pragma_query_value(None, "application_id", |r| r.get(0))
                .expect("application id"),
        )
    }

    /// Dumps tables, indexes and triggers (name -> SQL) of a database.
    fn schema_of(c: &Connection) -> Vec<(String, String)> {
        let mut st = c
            .prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
            .expect("prepare");
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .map(|r| r.expect("row"))
            .collect()
    }

    #[test]
    fn baseline_has_final_schema_objects() {
        let s = store();
        s.with_read(|tx| {
            let mut stmt = tx.conn().prepare(
                "SELECT name FROM sqlite_schema
                 WHERE type = ?1 AND sql IS NOT NULL AND name NOT GLOB 'sqlite_*'
                 ORDER BY name",
            )?;
            for (kind, expected) in [
                (
                    "table",
                    "accounts agent_keys balances benchmark_key_stats deposit_addresses deposit_references escrow game_snapshots
                     hand_players hands journal oauth_clients oauth_tokens payout_addresses
                     payout_nonces player_notes player_stats playthrough receipts revenue
                     tournament_results withdrawals",
                ),
                (
                    "index",
                    "accounts_created accounts_invited_by accounts_name_key agent_keys_account
                     agent_keys_benchmark_id agent_keys_benchmark_name agent_keys_default agent_keys_oauth game_snapshots_kind
                      hand_players_agent_time hand_players_hand hand_players_key_time hand_players_owner_key_time hand_players_time
                     hands_game hands_recent hands_tournament
                     journal_account journal_buy_ins journal_once oauth_clients_age
                     oauth_tokens_expiry oauth_tokens_key receipts_account receipts_status
                     revenue_once revenue_report revenue_time withdrawals_account
                     withdrawals_chain_status withdrawals_confirmed withdrawals_nonce withdrawals_status",
                ),
                (
                    "trigger",
                    "accounts_invite_kept accounts_name_key_kept accounts_name_key_required
                     journal_apply journal_escrow_asset journal_no_delete journal_no_update
                     receipts_no_delete receipts_no_update revenue_apply revenue_escrow_asset
                     revenue_no_delete revenue_no_update withdrawals_available_at
                     withdrawals_fee_revenue withdrawals_hold withdrawals_immutable
                     withdrawals_insert_pending withdrawals_no_delete withdrawals_refund
                     withdrawals_signed_immutable withdrawals_status_machine",
                ),
            ] {
                let names: Vec<String> = stmt
                    .query_map([kind], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                assert_eq!(names.join(" "), expected.split_whitespace().collect::<Vec<_>>().join(" "), "{kind} names");
            }
            Ok(())
        })
        .expect("inspect baseline");
    }

    #[test]
    fn baseline_preserves_withdrawal_safeguards_and_accounting() {
        let mut conn = Connection::open_in_memory().expect("mem");
        conn.pragma_update(None, "foreign_keys", true).expect("fk");
        migrate(&mut conn).expect("migrate");
        conn.execute_batch(
            "INSERT INTO accounts (id, name, name_key, token_hash, created_at)
             VALUES ('a', 'A', 'a', zeroblob(32), 1);
             INSERT INTO journal (account, asset, kind, delta, ref, created_at)
             VALUES ('a', 'usdt', 'deposit', 1000, 'seed', 2);
             INSERT INTO payout_addresses VALUES ('a', '0xaaaa', 9);
             INSERT INTO playthrough VALUES ('a', 'usdt', 50, 10);",
        )
        .expect("seed");
        assert!(
            conn.execute("INSERT INTO playthrough VALUES ('a', 'usdc', 5, 10)", [])
                .is_err()
        );
        for sql in [
            "INSERT INTO payout_addresses VALUES ('a', '0xaaaa', 10)",
            "INSERT INTO payout_addresses VALUES ('missing', '0xbbbb', 10)",
        ] {
            assert!(conn.execute(sql, []).is_err());
        }
        let insert = |id: &str, available: i64| {
            conn.execute(
                "INSERT INTO withdrawals (id, account, asset, chain, chips, fee, amount, address, created_at, updated_at, available_at)
                 VALUES (?1, 'a', 'usdt', 1, 100, 1, '100', '0xaaaa', 10, 10, ?2)",
                rusqlite::params![id, available],
            )
        };
        assert!(
            insert("too-early", 9).is_err(),
            "available_at >= created_at"
        );
        insert("w-cancelled", 10).expect("immediately available");
        insert("w-confirmed", 11).expect("delayed");
        assert!(
            conn.execute(
                "UPDATE withdrawals SET available_at = 99 WHERE id = 'w-confirmed'",
                []
            )
            .is_err(),
            "available_at is immutable"
        );
        conn.execute_batch(
            "UPDATE withdrawals SET status = 'signed', nonce = 0, raw_tx = '0x01', tx_hash = '0x02'
             WHERE id = 'w-confirmed';
             UPDATE withdrawals SET status = 'confirmed' WHERE id = 'w-confirmed';
             UPDATE withdrawals SET status = 'cancelled' WHERE id = 'w-cancelled';",
        )
        .expect("transitions");
        let (balance, fee): (i64, i64) = conn
            .query_row(
                "SELECT balances.chips, revenue.chips FROM balances, revenue
                 WHERE balances.account = 'a' AND balances.asset = 'usdt'
                   AND revenue.kind = 'withdrawal_fee' AND revenue.ref = 'w-confirmed'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("ledger");
        assert_eq!((balance, fee), (899, 1), "hold, refund and fee triggers");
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
