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
    /// Pause between the end of one hand and the deal of the next.
    pub hand_delay_ms: u64,
    /// Consecutive cash-table timeouts after which a seat is marked leaving.
    /// Ignored by tournaments, which never remove players for inactivity.
    pub max_missed_turns: u32,
}

impl Default for TableTiming {
    fn default() -> Self {
        Self {
            turn_timeout_ms: 30_000,
            hand_delay_ms: 1_500,
            max_missed_turns: 2,
        }
    }
}

impl TableTiming {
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
