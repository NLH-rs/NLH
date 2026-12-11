//! Time parameters shared by cash tables and tournaments.

use serde::{Deserialize, Serialize};

use super::error::RuleError;

/// Pacing knobs. All durations are wall-clock milliseconds; the engine itself
/// never reads a clock, callers pass `now` (Unix milliseconds) explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TableTiming {
    /// How long the player to act may take before being checked or folded.
    pub turn_timeout_ms: u64,
    /// Pause between the end of one hand and the deal of the next when the
    /// hand ended without a showdown (everybody else folded).
    pub hand_delay_ms: u64,
    /// The same pause after a hand that went to a showdown, long enough for
    /// the players to read who won with what.
    pub showdown_delay_ms: u64,
    /// Added to the showdown pause for every awarded pot beyond the first
    /// (side pots take longer to read).
    pub showdown_pot_delay_ms: u64,
    /// Consecutive cash-table timeouts after which a seat is marked leaving.
    /// Ignored by tournaments, which never remove players for inactivity.
    pub max_missed_turns: u32,
}

impl Default for TableTiming {
    fn default() -> Self {
        Self {
            turn_timeout_ms: 30_000,
            hand_delay_ms: 1_500,
            showdown_delay_ms: 5_000,
            showdown_pot_delay_ms: 1_000,
            max_missed_turns: 2,
        }
    }
}

impl TableTiming {
    /// How long the finished hand stays on show before the next one is dealt:
    /// [`hand_delay_ms`](Self::hand_delay_ms) when it ended without a
    /// showdown, otherwise [`showdown_delay_ms`](Self::showdown_delay_ms) plus
    /// [`showdown_pot_delay_ms`](Self::showdown_pot_delay_ms) for each pot
    /// beyond the first (`pots` awarded pots).
    pub fn pause_after(&self, showdown: bool, pots: usize) -> u64 {
        if !showdown {
            return self.hand_delay_ms;
        }
        let extra = u64::try_from(pots.saturating_sub(1)).unwrap_or(u64::MAX);
        self.showdown_delay_ms
            .saturating_add(self.showdown_pot_delay_ms.saturating_mul(extra))
    }

    /// The longest [`pause_after`](Self::pause_after) a hand at a table of
    /// `seats` seats can cause.
    pub fn longest_pause(&self, seats: usize) -> u64 {
        self.pause_after(true, seats).max(self.hand_delay_ms)
    }

    /// Rejects values that would make tables unplayable.
    pub fn validate(&self) -> Result<(), RuleError> {
        if self.turn_timeout_ms == 0 {
            return Err(RuleError::InvalidConfig("turn_timeout_ms must be positive"));
        }
        if self.max_missed_turns == 0 {
            return Err(RuleError::InvalidConfig(
                "max_missed_turns must be positive",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::TableTiming;

    #[test]
    fn showdowns_pause_longer_and_side_pots_longer_still() {
        let t = TableTiming {
            hand_delay_ms: 1_500,
            showdown_delay_ms: 5_000,
            showdown_pot_delay_ms: 1_000,
            ..TableTiming::default()
        };
        assert_eq!(t.pause_after(false, 0), 1_500, "nobody showed");
        assert_eq!(t.pause_after(false, 3), 1_500, "pots do not matter then");
        assert_eq!(t.pause_after(true, 1), 5_000);
        assert_eq!(
            t.pause_after(true, 3),
            7_000,
            "one extra second per side pot"
        );
        assert_eq!(t.longest_pause(9), 13_000);
        let huge = TableTiming {
            showdown_delay_ms: u64::MAX,
            ..t
        };
        assert_eq!(huge.pause_after(true, 4), u64::MAX, "saturates");
    }
}
