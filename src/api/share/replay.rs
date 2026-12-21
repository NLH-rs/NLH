//! Select the same zero-based frame as the web replay, using only the public
//! history projection. Keep just the current frame and the selected one.

use crate::{
    history::{DetailAction, DetailSeat, HandDetail, Reveal},
    poker::{
        MAX_SEATS,
        engine::{LoggedKind, Street},
    },
};

#[derive(Clone, Copy)]
pub(super) enum Event<'a> {
    Deal,
    Action(&'a DetailAction),
    Street,
    Runout,
    Result,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Seat {
    stack: u64,
    pub(super) folded: bool,
    all_in: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Frame<'a> {
    pub(super) index: usize,
    pub(super) street: Street,
    pub(super) event: Event<'a>,
    pub(super) board: &'a [u8],
    pub(super) pot: u64,
    pub(super) seats: [Option<Seat>; MAX_SEATS],
    runout: bool,
    before_runout: bool,
}

impl Frame<'_> {
    pub(super) fn cards(self, hand: &HandDetail, seat: &DetailSeat) -> Option<[u8; 2]> {
        let disclosed = hand.reveal == Reveal::All && !(seat.shown && self.before_runout);
        let tabled = seat.shown && (self.runout || matches!(self.event, Event::Result));
        (disclosed || tabled).then_some(seat.cards).flatten()
    }
}

const STREETS: [Street; 4] = [Street::Preflop, Street::Flop, Street::Turn, Street::River];

fn street_index(street: Street) -> usize {
    match street {
        Street::Preflop => 0,
        Street::Flop => 1,
        Street::Turn => 2,
        Street::River => 3,
    }
}

impl<'a> Frame<'a> {
    pub(super) fn select(hand: &'a HandDetail, step: Option<usize>) -> Self {
        let mut frame = Self {
            index: 0,
            street: Street::Preflop,
            event: Event::Deal,
            board: &[],
            pot: 0,
            seats: [None; MAX_SEATS],
            runout: false,
            before_runout: false,
        };
        for seat in &hand.seats {
            if let Some(state) = frame.seats.get_mut(seat.seat) {
                *state = Some(Seat {
                    stack: seat.stack,
                    ..Seat::default()
                });
            }
        }
        let mut selected = step.filter(|&i| i == 0).map(|_| frame);
        let mut push = |frame: &mut Self, event| {
            frame.index += 1;
            frame.event = event;
            if step == Some(frame.index) {
                selected = Some(*frame);
            }
        };
        let board_at = |i| match i {
            1 if hand.streets.flop.is_some() => hand.summary.board.get(..3),
            2 if hand.streets.turn.is_some() => hand.summary.board.get(..4),
            3 if hand.streets.river.is_some() => hand.summary.board.get(..5),
            _ => None,
        };
        for action in &hand.actions {
            for (i, &street) in STREETS
                .iter()
                .enumerate()
                .take(street_index(action.street) + 1)
                .skip(street_index(frame.street) + 1)
            {
                frame.street = street;
                if let Some(board) = board_at(i) {
                    frame.board = board;
                    push(&mut frame, Event::Street);
                } else {
                    break;
                }
            }
            if let Some(Some(seat)) = frame.seats.get_mut(action.seat) {
                seat.stack = seat.stack.saturating_sub(action.amount);
                seat.folded |= action.kind == LoggedKind::Fold;
                seat.all_in |= seat.stack == 0 || action.kind == LoggedKind::AllIn;
            }
            frame.pot = action.pot;
            push(&mut frame, Event::Action(action));
        }
        let live = || frame.seats.iter().flatten().filter(|seat| !seat.folded);
        if !hand.actions.is_empty()
            && hand.seats.iter().any(|s| s.shown)
            && board_at(street_index(frame.street) + 1).is_some()
            && live().count() > 1
            && live().filter(|s| !s.all_in).count() < 2
        {
            frame.runout = true;
            push(&mut frame, Event::Runout);
        }
        for (i, &street) in STREETS
            .iter()
            .enumerate()
            .skip(street_index(frame.street) + 1)
        {
            if let Some(board) = board_at(i) {
                frame.street = street;
                frame.board = board;
                push(&mut frame, Event::Street);
            }
        }
        frame.pot = hand.summary.pot;
        push(&mut frame, Event::Result);
        let mut picked = selected.unwrap_or(frame);
        picked.before_runout = frame.runout && !picked.runout;
        picked
    }
}
