//! Shared counters, failure collection and histograms.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
pub struct Stats {
    counts: Mutex<BTreeMap<String, u64>>,
    status: Mutex<BTreeMap<String, u64>>,
    failures: Mutex<Vec<String>>,
    fail_total: AtomicU64,
    /// quick-seat / join targets: table id -> times seated
    tables: Mutex<BTreeMap<String, u64>>,
    /// seat index histogram
    seats: Mutex<BTreeMap<u64, u64>>,
}

impl Stats {
    pub fn count(&self, key: &str) {
        self.add(key, 1);
    }

    pub fn add(&self, key: &str, n: u64) {
        *self
            .counts
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_default() += n;
    }

    pub fn get(&self, key: &str) -> u64 {
        self.counts.lock().unwrap().get(key).copied().unwrap_or(0)
    }

    pub fn status(&self, label: &str, code: u16) {
        *self
            .status
            .lock()
            .unwrap()
            .entry(format!("{label} {code}"))
            .or_default() += 1;
    }

    pub fn status_count(&self, label: &str, code: u16) -> u64 {
        self.status
            .lock()
            .unwrap()
            .get(&format!("{label} {code}"))
            .copied()
            .unwrap_or(0)
    }

    /// Records a hard failure (the run exits non-zero).
    pub fn fail(&self, kind: &str, msg: impl AsRef<str>) {
        let line = format!("[{kind}] {}", msg.as_ref());
        eprintln!("FAIL {line}");
        self.fail_total.fetch_add(1, Ordering::Relaxed);
        let mut f = self.failures.lock().unwrap();
        if f.len() < 200 {
            f.push(line);
        }
    }

    pub fn failed(&self) -> u64 {
        self.fail_total.load(Ordering::Relaxed)
    }

    pub fn seated(&self, table: &str, seat: Option<u64>) {
        *self
            .tables
            .lock()
            .unwrap()
            .entry(table.to_string())
            .or_default() += 1;
        if let Some(s) = seat {
            *self.seats.lock().unwrap().entry(s).or_default() += 1;
        }
    }

    pub fn distinct_tables(&self) -> usize {
        self.tables.lock().unwrap().len()
    }

    pub fn distinct_seats(&self) -> usize {
        self.seats.lock().unwrap().len()
    }

    pub fn seat_total(&self) -> u64 {
        self.tables.lock().unwrap().values().sum()
    }

    pub fn snapshot(&self) -> Value {
        let tables = self.tables.lock().unwrap().clone();
        let mut sizes: BTreeMap<u64, u64> = BTreeMap::new();
        for n in tables.values() {
            *sizes.entry(*n).or_default() += 1;
        }
        json!({
            "counts": *self.counts.lock().unwrap(),
            "http_status": *self.status.lock().unwrap(),
            "seat_assignments": {
                "total": tables.values().sum::<u64>(),
                "distinct_tables": tables.len(),
                "per_table": tables,
                "tables_by_times_seated": sizes,
                "seat_index_histogram": *self.seats.lock().unwrap(),
            },
            "failure_total": self.failed(),
            "failures": *self.failures.lock().unwrap(),
        })
    }
}
