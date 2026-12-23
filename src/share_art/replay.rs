//! Step through the same zero-based timeline as the web replay.

use crate::{
    history::{DetailAction, DetailSeat, HandDetail, Reveal},
    poker::{
        MAX_SEATS,
        engine::{LoggedKind, Street},
    },
};

#[derive(Clone, Copy)]
pub(crate) enum Event<'a> {
    Deal,
    Action(&'a DetailAction),
    Street,
    Runout,
    Result,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Seat {
    pub(super) stack: u64,
    pub(super) bet: u64,
    committed: u64,
    pub(super) folded: bool,
    pub(super) last: Option<LoggedKind>,
    pub(super) all_in: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Frame<'a> {
    pub(crate) index: usize,
    pub(super) street: Street,
    pub(crate) event: Event<'a>,
    pub(crate) action_index: Option<usize>,
    pub(super) board: &'a [u8],
    pub(super) pot: u64,
    pub(super) seats: [Option<Seat>; MAX_SEATS],
    pub(super) runout: bool,
    before_runout: bool,
}

impl Frame<'_> {
    pub(super) fn cards(self, hand: &HandDetail, seat: &DetailSeat) -> Option<[u8; 2]> {
        let disclosed = hand.reveal == Reveal::All && !(seat.shown && self.before_runout);
        let folded = self
            .seats
            .get(seat.seat)
            .and_then(|s| *s)
            .is_some_and(|s| s.folded);
        let tabled = seat.shown && !folded && (self.runout || matches!(self.event, Event::Result));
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
    pub(crate) fn select(hand: &'a HandDetail, step: Option<usize>) -> Self {
        let mut picked = None;
        let mut last = None;
        let runout = visit_frames(hand, |frame| {
            if step == Some(frame.index) {
                picked = Some(frame);
            }
            last = Some(frame);
        });
        let mut frame = picked.or(last).expect("replay starts with a deal");
        frame.before_runout = runout && !frame.runout;
        frame
    }

    fn initial(hand: &HandDetail) -> Self {
        let mut frame = Self {
            index: 0,
            street: Street::Preflop,
            event: Event::Deal,
            action_index: None,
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
        frame
    }
}

/// Build the timeline once for a local video renderer. Individual server
/// image requests use `select` to avoid retaining every frame.
pub(crate) fn frames(hand: &HandDetail) -> Vec<Frame<'_>> {
    let mut frames = Vec::with_capacity(hand.actions.len() + 7);
    let runout = visit_frames(hand, |frame| frames.push(frame));
    if runout {
        for frame in &mut frames {
            frame.before_runout = !frame.runout;
        }
    }
    frames
}

fn visit_frames<'a>(hand: &'a HandDetail, mut visit: impl FnMut(Frame<'a>)) -> bool {
    let mut frame = Frame::initial(hand);
    visit(frame);
    let mut push = |frame: &mut Frame<'a>, event, action_index| {
        frame.index += 1;
        frame.event = event;
        frame.action_index = action_index;
        visit(*frame);
    };
    let board_at = |i| match i {
        1 if hand.streets.flop.is_some() => hand.summary.board.get(..3),
        2 if hand.streets.turn.is_some() => hand.summary.board.get(..4),
        3 if hand.streets.river.is_some() => hand.summary.board.get(..5),
        _ => None,
    };
    fn next_street<'a>(frame: &mut Frame<'a>, street: Street, board: &'a [u8]) {
        frame.street = street;
        frame.board = board;
        for seat in frame.seats.iter_mut().flatten() {
            seat.bet = 0;
            seat.last = seat.folded.then_some(LoggedKind::Fold);
        }
    }
    for (action_index, action) in hand.actions.iter().enumerate() {
        for (i, &street) in STREETS
            .iter()
            .enumerate()
            .take(street_index(action.street) + 1)
            .skip(street_index(frame.street) + 1)
        {
            if let Some(board) = board_at(i) {
                next_street(&mut frame, street, board);
                push(&mut frame, Event::Street, None);
            } else {
                break;
            }
        }
        if let Some(Some(seat)) = frame.seats.get_mut(action.seat) {
            seat.stack = seat.stack.saturating_sub(action.amount);
            seat.committed = seat.committed.saturating_add(action.amount);
            seat.bet = action.to;
            seat.folded |= action.kind == LoggedKind::Fold;
            seat.all_in |= seat.stack == 0 || action.kind == LoggedKind::AllIn;
            seat.last = Some(action.kind);
        }
        frame.pot = action.pot;
        push(&mut frame, Event::Action(action), Some(action_index));
    }
    let live = || frame.seats.iter().flatten().filter(|seat| !seat.folded);
    if !hand.actions.is_empty()
        && hand.seats.iter().any(|s| s.shown)
        && board_at(street_index(frame.street) + 1).is_some()
        && live().count() > 1
        && live().filter(|s| !s.all_in).count() < 2
    {
        frame.runout = true;
        push(&mut frame, Event::Runout, None);
    }
    for (i, &street) in STREETS
        .iter()
        .enumerate()
        .skip(street_index(frame.street) + 1)
    {
        if let Some(board) = board_at(i) {
            next_street(&mut frame, street, board);
            push(&mut frame, Event::Street, None);
        }
    }
    let returned = frame.pot.saturating_sub(hand.summary.pot);
    if returned != 0
        && let Some(seat) = frame
            .seats
            .iter_mut()
            .flatten()
            .rev()
            .max_by_key(|s| s.committed)
    {
        seat.stack = seat.stack.saturating_add(returned);
    }
    for winner in hand.pots.iter().flat_map(|pot| &pot.winners) {
        if let Some(Some(seat)) = frame.seats.get_mut(winner.seat) {
            seat.stack = seat.stack.saturating_add(winner.amount);
        }
    }
    for seat in frame.seats.iter_mut().flatten() {
        seat.bet = 0;
        seat.last = seat.folded.then_some(LoggedKind::Fold);
    }
    frame.pot = 0;
    push(&mut frame, Event::Result, None);
    frame.runout
}
