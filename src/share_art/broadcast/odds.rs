//! Each live hand's chance to win at every frame, when all of them are known.

use std::collections::HashMap;

use crate::{
    history::HandDetail,
    poker::{MAX_SEATS, equity::equities},
};

use super::super::replay::{Event, Frame, frames};

/// Shares of the pot by seat.
pub(super) type Odds = [Option<f32>; MAX_SEATS];

/// By frame index.
pub(super) fn of(hand: &HandDetail) -> Vec<Odds> {
    let mut seen = HashMap::new();
    frames(hand)
        .iter()
        .map(|frame| {
            if matches!(frame.event, Event::Result) {
                return Odds::default();
            }
            let live = live_seats(frame);
            *seen
                .entry((live, frame.board.len()))
                .or_insert_with(|| odds(hand, live, frame.board).unwrap_or_default())
        })
        .collect()
}

fn live_seats(frame: &Frame<'_>) -> u16 {
    frame
        .seats
        .iter()
        .enumerate()
        .filter(|(_, seat)| seat.is_some_and(|seat| !seat.folded))
        .fold(0, |live, (i, _)| live | 1 << i)
}

fn odds(hand: &HandDetail, live: u16, board: &[u8]) -> Option<Odds> {
    let playing = |seat: usize| live & 1 << seat != 0;
    let (mut seats, mut hands, mut dead) = (Vec::new(), Vec::new(), Vec::new());
    for seat in &hand.seats {
        if playing(seat.seat) {
            seats.push(seat.seat);
            hands.push(seat.cards?);
        } else {
            dead.extend(seat.cards.into_iter().flatten());
        }
    }
    if hands.len() < 2 {
        return None;
    }
    let mut odds = Odds::default();
    for (seat, share) in seats.into_iter().zip(equities(&hands, board, &dead)) {
        odds[seat] = Some(share as f32);
    }
    Some(odds)
}
