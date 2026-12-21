//! Tiny deterministic generator for randomized tests (no extra crates).

use super::engine::{Action, LegalActions};

pub(crate) struct XorShift(u64);

impl XorShift {
    pub(crate) fn new(seed: u64) -> Self {
        // Mix the seed so that small consecutive seeds diverge immediately.
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Uniform-enough value in `0..n` for tests.
    pub(crate) fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 11) % n as u64) as usize
    }
}

/// A random action that is legal under `legal`.
pub(crate) fn random_action(rng: &mut XorShift, legal: &LegalActions) -> Action {
    match (rng.below(10), legal.min_raise_to, legal.max_raise_to) {
        (0, _, _) if legal.can_fold => Action::Fold,
        (1, _, _) if legal.all_in_to.is_some() => Action::AllIn,
        (2, Some(to), _) | (3, _, Some(to)) => Action::Raise { to },
        _ if legal.can_check => Action::Check,
        _ => Action::Call,
    }
}
