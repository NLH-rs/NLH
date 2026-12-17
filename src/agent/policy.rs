//! Local rules and legalization shared by both policies.

use serde::Deserialize;
use serde_json::Number;

use crate::poker::{
    engine::{Action, HandCategory as Category, HandView, LegalActions},
    evaluator::{category, rank_cards},
};

#[derive(Deserialize)]
pub(super) struct Decision {
    action: String,
    to: Option<Number>,
}

impl Decision {
    pub(super) fn legalize(&self, legal: &LegalActions) -> Option<Action> {
        let name = self
            .action
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '-'], "_");
        match name.as_str() {
            "fold" => safe(legal),
            "check" if legal.can_check => Some(Action::Check),
            "call" if legal.can_call => Some(Action::Call),
            "call" if legal.can_check => Some(Action::Check),
            "all_in" | "allin" if legal.all_in_to.is_some() => Some(Action::AllIn),
            "raise" | "bet" => {
                let amount = self.to.as_ref()?;
                let to = amount.as_u64().or_else(|| {
                    let amount = amount.as_f64()?.round();
                    (amount >= 0.0 && amount < u64::MAX as f64).then_some(amount as u64)
                })?;
                raise(to, legal)
            }
            _ => None,
        }
    }
}

pub(super) fn safe(legal: &LegalActions) -> Option<Action> {
    if legal.can_check {
        Some(Action::Check)
    } else if legal.can_fold {
        Some(Action::Fold)
    } else {
        None
    }
}

fn raise(to: u64, legal: &LegalActions) -> Option<Action> {
    let bounds = legal.min_raise_to.zip(legal.max_raise_to);
    if let Some((min, max)) = bounds.filter(|(min, max)| min <= max) {
        let to = to.clamp(min, max);
        if legal.all_in_to.is_some_and(|all_in| to >= all_in) {
            Some(Action::AllIn)
        } else {
            Some(Action::Raise { to })
        }
    } else if legal.all_in_to.is_some_and(|all_in| to >= all_in) {
        Some(Action::AllIn)
    } else {
        None
    }
}

pub(super) fn revalidate(action: Action, legal: &LegalActions) -> Option<Action> {
    match action {
        Action::Fold => safe(legal),
        Action::Check if legal.can_check => Some(Action::Check),
        Action::Call if legal.can_call => Some(Action::Call),
        Action::Raise { to } => raise(to, legal),
        Action::AllIn if legal.all_in_to.is_some() => Some(Action::AllIn),
        _ => None,
    }
}

pub(super) fn rules(hand: &HandView, you: usize, legal: &LegalActions) -> Option<Action> {
    let call = || {
        legal
            .can_call
            .then_some(Action::Call)
            .or_else(|| safe(legal))
    };
    let Some(hole) = hand.players.get(you).and_then(|p| p.hole_cards) else {
        return safe(legal);
    };
    let can_raise = legal.min_raise_to.is_some();
    let bb = hand.big_blind;
    if hand.board.is_empty() {
        let strength = chen(hole);
        if strength >= 10 && can_raise {
            return raise(hand.current_bet.max(bb).saturating_mul(3), legal).or_else(call);
        }
        return if (strength >= 8 && legal.to_call <= bb.saturating_mul(6))
            || (strength >= 6 && legal.to_call <= bb.saturating_mul(2))
        {
            call()
        } else {
            safe(legal)
        };
    }

    let cards: Vec<_> = hole.into_iter().chain(hand.board.iter().copied()).collect();
    if !(5..=7).contains(&cards.len()) || cards.iter().any(|&c| c >= 52) {
        return safe(legal);
    }
    let made = category(rank_cards(&cards));
    let board = category(rank_cards(&hand.board));
    let fraction = |n: u64, d: u64| (u128::from(hand.pot) * u128::from(n) / u128::from(d)) as u64;
    let bet = |n, d| raise(hand.current_bet.saturating_add(fraction(n, d)), legal);
    if made >= Category::Straight && made > board && can_raise {
        bet(3, 4).or_else(call)
    } else if made >= Category::TwoPair && made > board {
        if can_raise && legal.to_call <= hand.pot {
            bet(1, 2).or_else(call)
        } else {
            call()
        }
    } else if (made == Category::Pair && made > board && legal.to_call <= fraction(3, 5))
        || (hand.board.len() < 5 && legal.to_call <= fraction(3, 10) && has_draw(&cards))
    {
        call()
    } else {
        safe(legal)
    }
}

fn chen([a, b]: [u8; 2]) -> i16 {
    let (a_rank, b_rank) = (i16::from(a % 13), i16::from(b % 13));
    let high = a_rank.max(b_rank);
    // Work in half points so the final division rounds up.
    let points = match high {
        12 => 20,
        11 => 16,
        10 => 14,
        9 => 12,
        n => n + 2,
    };
    if a_rank == b_rank {
        return points.max(5);
    }
    let gap = (a_rank - b_rank).abs() - 1;
    let penalty = match gap {
        0 => 0,
        1 => 2,
        2 => 4,
        3 => 8,
        _ => 10,
    };
    let suited = if a / 13 == b / 13 { 4 } else { 0 };
    let connected = if gap <= 1 && high < 10 { 2 } else { 0 };
    (points + suited + connected - penalty + 1).div_euclid(2)
}

fn has_draw(cards: &[u8]) -> bool {
    let mut suits = [0; 4];
    let mut ranks = 0u16;
    for &card in cards {
        suits[usize::from(card / 13)] += 1;
        ranks |= 1 << (1 + card % 13);
    }
    if ranks & (1 << 13) != 0 {
        ranks |= 1; // An ace also plays below the deuce in a wheel.
    }
    suits.contains(&4) || (0..=9).any(|i| ((ranks >> i) & 31).count_ones() == 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legal() -> LegalActions {
        LegalActions {
            can_fold: true,
            can_check: false,
            can_call: true,
            to_call: 10,
            min_raise_to: Some(20),
            max_raise_to: Some(100),
            all_in_to: Some(100),
        }
    }

    #[test]
    fn model_moves_are_validated_against_authoritative_bounds() {
        let decide = |input: &str, legal: &LegalActions| {
            serde_json::from_str::<Decision>(input)
                .unwrap()
                .legalize(legal)
        };
        assert_eq!(
            decide(r#"{"action":"raise","to":1}"#, &legal()),
            Some(Action::Raise { to: 20 })
        );
        assert_eq!(
            decide(r#"{"action":"raise","to":1000}"#, &legal()),
            Some(Action::AllIn)
        );
        assert_eq!(decide(r#"{"action":"raise","to":null}"#, &legal()), None);
        assert_eq!(decide(r#"{"action":"check"}"#, &legal()), None);
        let free = LegalActions {
            can_check: true,
            can_call: false,
            ..legal()
        };
        assert_eq!(decide(r#"{"action":"fold"}"#, &free), Some(Action::Check));
        assert_eq!(revalidate(Action::Call, &free), None);
    }

    #[test]
    fn chen_values_reference_hands() {
        assert_eq!(chen([12, 25]), 20); // aces
        assert_eq!(chen([12, 11]), 12); // suited ace-king
        assert_eq!(chen([0, 13]), 5); // deuces
        assert!(chen([0, 18]) < 6); // offsuit seven-deuce
    }
}
