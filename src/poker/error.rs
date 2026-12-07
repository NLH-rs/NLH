//! Typed rule violations shared by the hand engine, cash tables and tournaments.
//!
//! Every variant maps to a stable, snake_case [`RuleError::code`] so an API
//! layer can expose machine-readable errors without matching on prose.

use std::fmt;

/// A rejected operation. The game state is never modified when one is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleError {
    /// A configuration value is out of range; the text names the offending key.
    InvalidConfig(&'static str),
    /// A hand cannot be dealt with these seats, button or blinds.
    InvalidHand(&'static str),
    /// The hand is over.
    HandFinished,
    /// The acting seat is someone else (or nobody).
    NotYourTurn,
    /// Checking while facing a wager.
    CannotCheck,
    /// Calling when nothing is owed.
    NothingToCall,
    /// A raise target that does not exceed the current wager.
    RaiseNotAboveBet,
    /// A wager larger than the player's stack.
    BetExceedsStack,
    /// Earlier short all-ins did not reopen the betting for this player.
    BettingClosed,
    /// A raise smaller than the minimum increment (and not all-in).
    RaiseBelowMinimum,
    /// No hand is in progress.
    NoHand,
    /// A hand is already in progress.
    HandInProgress,
    /// Fewer than two funded players are available to start a hand.
    NotEnoughPlayers,
    /// The player already occupies a seat.
    AlreadySeated,
    /// The player has no seat at this table.
    NotSeated,
    /// The requested seat does not exist or is taken.
    SeatUnavailable,
    /// Every seat is taken.
    TableFull,
    /// The buy-in is outside the table limits.
    BuyInOutOfRange,
    /// A top-up must be positive and keep the stack within the buy-in limits.
    RebuyOutOfRange,
    /// The player is leaving after the current hand and cannot add chips.
    PlayerLeaving,
    /// The tournament is not in a phase that allows this operation.
    WrongPhase,
    /// The player is already registered.
    AlreadyRegistered,
    /// The player is not registered.
    NotRegistered,
    /// The tournament has reached its maximum number of entrants.
    TournamentFull,
    /// Fewer entrants than the configured minimum.
    TooFewEntrants,
    /// No such table in this tournament.
    UnknownTable,
    /// The player is not seated at that table.
    NotAtTable,
    /// A chip total would not fit the supported range.
    ChipOverflow,
    /// The account already sits at the most cash tables it may.
    TableLimit,
    /// Another account from the same client address already sits here.
    SameAddress,
}

impl RuleError {
    /// Stable machine-readable identifier (snake_case, never changes).
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "invalid_config",
            Self::InvalidHand(_) => "invalid_hand",
            Self::HandFinished => "hand_finished",
            Self::NotYourTurn => "not_your_turn",
            Self::CannotCheck => "cannot_check",
            Self::NothingToCall => "nothing_to_call",
            Self::RaiseNotAboveBet => "raise_not_above_bet",
            Self::BetExceedsStack => "bet_exceeds_stack",
            Self::BettingClosed => "betting_closed",
            Self::RaiseBelowMinimum => "raise_below_minimum",
            Self::NoHand => "no_hand",
            Self::HandInProgress => "hand_in_progress",
            Self::NotEnoughPlayers => "not_enough_players",
            Self::AlreadySeated => "already_seated",
            Self::NotSeated => "not_seated",
            Self::SeatUnavailable => "seat_unavailable",
            Self::TableFull => "table_full",
            Self::BuyInOutOfRange => "buy_in_out_of_range",
            Self::RebuyOutOfRange => "rebuy_out_of_range",
            Self::PlayerLeaving => "player_leaving",
            Self::WrongPhase => "wrong_phase",
            Self::AlreadyRegistered => "already_registered",
            Self::NotRegistered => "not_registered",
            Self::TournamentFull => "tournament_full",
            Self::TooFewEntrants => "too_few_entrants",
            Self::UnknownTable => "unknown_table",
            Self::NotAtTable => "not_at_table",
            Self::ChipOverflow => "chip_overflow",
            Self::TableLimit => "table_limit",
            Self::SameAddress => "same_address",
        }
    }
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(what) => write!(f, "invalid configuration: {what}"),
            Self::InvalidHand(what) => write!(f, "cannot deal hand: {what}"),
            Self::HandFinished => f.write_str("the hand is finished"),
            Self::NotYourTurn => f.write_str("it is not this player's turn"),
            Self::CannotCheck => f.write_str("cannot check while facing a bet"),
            Self::NothingToCall => f.write_str("there is nothing to call"),
            Self::RaiseNotAboveBet => f.write_str("a raise must exceed the current bet"),
            Self::BetExceedsStack => f.write_str("the wager exceeds the player's stack"),
            Self::BettingClosed => f.write_str("betting has not been reopened for a raise"),
            Self::RaiseBelowMinimum => f.write_str("the raise is below the minimum"),
            Self::NoHand => f.write_str("no hand is in progress"),
            Self::HandInProgress => f.write_str("a hand is already in progress"),
            Self::NotEnoughPlayers => f.write_str("at least two funded players are required"),
            Self::AlreadySeated => f.write_str("the player is already seated"),
            Self::NotSeated => f.write_str("the player is not seated"),
            Self::SeatUnavailable => f.write_str("the seat does not exist or is taken"),
            Self::TableFull => f.write_str("the table is full"),
            Self::BuyInOutOfRange => f.write_str("the buy-in is outside the table limits"),
            Self::RebuyOutOfRange => f.write_str(
                "the top-up must be positive and keep the stack within the buy-in limits",
            ),
            Self::PlayerLeaving => f.write_str("the player is leaving the table"),
            Self::WrongPhase => f.write_str("not allowed in the tournament's current phase"),
            Self::AlreadyRegistered => f.write_str("the player is already registered"),
            Self::NotRegistered => f.write_str("the player is not registered"),
            Self::TournamentFull => f.write_str("the tournament is full"),
            Self::TooFewEntrants => f.write_str("not enough entrants to start"),
            Self::UnknownTable => f.write_str("no such table"),
            Self::NotAtTable => f.write_str("the player is not seated at this table"),
            Self::ChipOverflow => f.write_str("chip total out of range"),
            Self::TableLimit => {
                f.write_str("the account already sits at the maximum number of cash tables")
            }
            Self::SameAddress => {
                f.write_str("another account from the same address is already in this game")
            }
        }
    }
}

impl std::error::Error for RuleError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_snake_case_and_display_is_nonempty() {
        let all = [
            RuleError::InvalidConfig("x"),
            RuleError::InvalidHand("x"),
            RuleError::HandFinished,
            RuleError::NotYourTurn,
            RuleError::CannotCheck,
            RuleError::NothingToCall,
            RuleError::RaiseNotAboveBet,
            RuleError::BetExceedsStack,
            RuleError::BettingClosed,
            RuleError::RaiseBelowMinimum,
            RuleError::NoHand,
            RuleError::HandInProgress,
            RuleError::NotEnoughPlayers,
            RuleError::AlreadySeated,
            RuleError::NotSeated,
            RuleError::SeatUnavailable,
            RuleError::TableFull,
            RuleError::BuyInOutOfRange,
            RuleError::RebuyOutOfRange,
            RuleError::PlayerLeaving,
            RuleError::WrongPhase,
            RuleError::AlreadyRegistered,
            RuleError::NotRegistered,
            RuleError::TournamentFull,
            RuleError::TooFewEntrants,
            RuleError::UnknownTable,
            RuleError::NotAtTable,
            RuleError::ChipOverflow,
            RuleError::TableLimit,
            RuleError::SameAddress,
        ];
        let mut codes: Vec<_> = all.iter().map(RuleError::code).collect();
        for (code, err) in codes.iter().zip(all) {
            assert!(code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
            assert!(!err.to_string().is_empty());
        }
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), all.len());
    }
}
