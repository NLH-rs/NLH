//! Injectable wall clock.
//!
//! The runtime reads time only through [`Clock::now`] (Unix milliseconds), so
//! tests can use a [`Clock::manual`] clock and drive the game driver
//! deterministically with `tick(now)`.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// A cheap-to-clone time source.
#[derive(Debug, Clone)]
pub struct Clock(Source);

#[derive(Debug, Clone)]
enum Source {
    System,
    Manual(Arc<AtomicU64>),
}

impl Clock {
    /// The operating system's wall clock.
    pub fn system() -> Self {
        Self(Source::System)
    }

    /// A clock that only moves when [`Clock::advance`] or [`Clock::set`] is called.
    /// All clones share the same time.
    pub fn manual(start_ms: u64) -> Self {
        Self(Source::Manual(Arc::new(AtomicU64::new(start_ms))))
    }

    /// Current time in Unix milliseconds.
    pub fn now(&self) -> u64 {
        match &self.0 {
            Source::System => unix_millis(),
            Source::Manual(t) => t.load(Ordering::SeqCst),
        }
    }

    /// Moves a manual clock forward (saturating); a no-op on the system clock.
    pub fn advance(&self, ms: u64) {
        if let Source::Manual(t) = &self.0 {
            let _ = t.try_update(Ordering::SeqCst, Ordering::SeqCst, |c| {
                Some(c.saturating_add(ms))
            });
        }
    }

    /// Sets a manual clock; a no-op on the system clock.
    pub fn set(&self, ms: u64) {
        if let Source::Manual(t) = &self.0 {
            t.store(ms, Ordering::SeqCst);
        }
    }
}

/// The system wall clock as Unix milliseconds (0 before the epoch).
///
/// Server code reads time through [`Clock`]; this is for clients such as
/// `nlh agent` that compare against server deadlines.
pub fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_is_shared_and_saturating() {
        let a = Clock::manual(10);
        let b = a.clone();
        a.advance(5);
        assert_eq!(b.now(), 15);
        b.set(u64::MAX - 1);
        a.advance(10);
        assert_eq!(a.now(), u64::MAX);
    }

    #[test]
    fn system_clock_ignores_manual_controls() {
        let c = Clock::system();
        let before = c.now();
        c.advance(1_000_000);
        c.set(0);
        assert!(c.now() >= before);
    }
}
