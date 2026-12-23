//! Everything a decision may use, as one JSON document: the exact action log,
//! prices, position, the own hand, and what is known about each opponent.

use serde_json::{Value, json};

use crate::poker::{
    engine::{HandView, PlayerView},
    equity::against_random,
    evaluator::{category, rank_cards},
};

use super::{Turn, api::Table, coach::Snapshot, policy::has_draw};

/// Deals behind the equity estimate; its error stays within about one percent.
const SAMPLES: u32 = 6_000;

pub(super) fn card_names(cards: &[u8]) -> Vec<String> {
    cards
        .iter()
        .filter_map(|&c| {
            let rank = *b"23456789TJQKA".get(usize::from(c % 13))?;
            let suit = *b"cdhs".get(usize::from(c / 13))?;
            Some(format!("{}{}", char::from(rank), char::from(suit)))
        })
        .collect()
}

/// The seat's place in the betting order, by its usual name.
fn position(hand: &HandView, seat: usize) -> &'static str {
    let count = hand.players.len();
    let dealt: Vec<usize> = (1..=count)
        .map(|i| (hand.button + i) % count)
        .filter(|&seat| hand.players[seat].occupied)
        .collect();
    if seat == hand.small_blind_seat && seat == hand.button {
        return "button and small blind";
    }
    if seat == hand.small_blind_seat {
        return "small blind";
    }
    if seat == hand.big_blind_seat {
        return "big blind";
    }
    let behind = dealt
        .iter()
        .position(|&other| other == seat)
        .map(|i| dealt.len() - 1 - i);
    match behind {
        Some(0) => "button",
        Some(1) => "cutoff",
        Some(2) => "hijack",
        Some(3 | 4) => "middle position",
        _ => "early position",
    }
}

fn hundredths(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// `earlier` are the agent's own reasons so far in this hand; `session` is the
/// state of the session and its goal.
pub(super) fn document(
    view: &Table,
    turn: &Turn<'_>,
    known: &Snapshot,
    earlier: &[String],
    session: Value,
) -> Value {
    let hand = turn.hand;
    let blind = hand.big_blind.max(1) as f64;
    let name = |seat: usize| {
        let player = view.table.seats.get(seat)?.as_ref()?.player;
        Some((player, view.names.get(&player)))
    };
    let own = hand.players.get(turn.you);
    let live = |p: &&PlayerView| p.occupied && !p.folded && p.seat != turn.you;
    let opponents: Vec<_> = hand.players.iter().filter(live).collect();
    let players: Vec<_> = hand
        .players
        .iter()
        .filter(|p| p.occupied)
        .map(|p| {
            let mut player = json!({
                "seat": p.seat, "position": position(hand, p.seat),
                "stack": p.stack, "stack_bb": hundredths(p.stack as f64 / blind),
                "street_bet": p.street_bet, "folded": p.folded, "all_in": p.all_in,
            });
            if p.seat == turn.you {
                player["you"] = true.into();
            } else if let Some((id, name)) = name(p.seat) {
                player["name"] = json!(name);
                player["public_stats"] = json!(known.stats.get(&id));
                player["your_note"] = json!(known.notes.get(&id).map(|note| &note.text));
            }
            player
        })
        .collect();
    let actions: Vec<_> = hand
        .actions
        .iter()
        .map(|a| {
            json!({
                "street": a.street, "seat": a.seat, "action": a.kind,
                "added": a.amount, "street_total": a.to, "pot": a.pot,
            })
        })
        .collect();
    let price = turn.legal.to_call;
    let effective = opponents
        .iter()
        .map(|p| p.stack + p.street_bet)
        .max()
        .unwrap_or_default()
        .min(own.map_or(0, |p| p.stack + p.street_bet));
    let mut document = json!({
        "street": hand.street, "blinds": [hand.small_blind, hand.big_blind],
        "your_seat": turn.you, "your_position": position(hand, turn.you),
        "board": card_names(&hand.board),
        "pot": hand.pot, "to_call": price, "current_bet": hand.current_bet,
        "legal": turn.legal,
        "effective_stack_bb": hundredths(effective as f64 / blind),
        "opponents_in_hand": opponents.len(),
        "players": players, "actions": actions,
        "your_earlier_reasons_this_hand": earlier,
        "session": session,
    });
    if price > 0 {
        document["equity_needed_to_call"] =
            json!(hundredths(price as f64 / (hand.pot + price) as f64));
    }
    if let Some(hole) = own.and_then(|p| p.hole_cards) {
        document["your_cards"] = json!(card_names(&hole));
        if !opponents.is_empty() {
            let equity = against_random(hole, &hand.board, opponents.len(), SAMPLES);
            document["equity_vs_random_hands"] = json!(hundredths(equity));
        }
        if hand.board.len() >= 3 {
            let cards: Vec<_> = hole.into_iter().chain(hand.board.iter().copied()).collect();
            document["your_made_hand"] = json!(category(rank_cards(&cards)));
            document["board_alone_makes"] = json!(category(rank_cards(&hand.board)));
            document["four_to_a_straight_or_flush"] =
                json!(hand.board.len() < 5 && has_draw(&cards));
        }
    }
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poker::cash::{CashConfig, CashTable};
    use crate::poker::{TableTiming, engine::Rake};
    use uuid::Uuid;

    #[test]
    fn positions_follow_the_button() {
        let mut table = CashTable::new(CashConfig {
            seats: 6,
            small_blind: 1,
            big_blind: 2,
            min_buy_in: 40,
            max_buy_in: 200,
            rake: Rake::NONE,
        })
        .unwrap();
        for seat in 0..6 {
            table.join(Uuid::new_v4(), 200, Some(seat)).unwrap();
        }
        assert!(table.tick(1_000_000, &TableTiming::default()).dealt);
        let hand = table.view(None).hand.unwrap();
        let from_button = |i: usize| position(&hand, (hand.button + i) % 6);
        assert_eq!(
            [0, 1, 2, 3, 4, 5].map(from_button),
            [
                "button",
                "small blind",
                "big blind",
                "middle position",
                "hijack",
                "cutoff"
            ]
        );
    }
}
