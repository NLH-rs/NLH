//! The hand as a short broadcast: hole cards face up from the first frame, the
//! exact chance of every hand to win, and pauses that follow the drama.
//!
//! [`script`] turns the replay timeline into [`Shot`]s with their sounds, and
//! [`Broadcast`] draws any moment of a shot.

mod canvas;
mod draw;
mod odds;

pub(crate) use draw::Broadcast;

use crate::{
    history::{DetailAction, HandDetail},
    poker::{MAX_SEATS, engine::LoggedKind, engine::Street},
};

use super::replay::{Event, Frame, frames};

const INTRO_MS: u32 = 2600;
const OUTRO_MS: u32 = 2600;
/// Bets travel to the pot before the next street is dealt.
const SWEEP_MS: u32 = 420;
/// The face-down river of an all-in is turned over this long after it lands.
const SQUEEZE_MS: u32 = 1300;
/// The winning hand is read before the pot moves.
const AWARD_MS: u32 = 1000;
/// The browser starts queued sounds this far apart.
const CUE_GAP_MS: u32 = 55;
/// Longer play is sped up towards this, but never to less than half.
const COMFORTABLE_MS: u32 = 60_000;

/// An editorial line about one seat's action.
#[derive(Clone, Copy)]
pub(crate) struct Caption<'a> {
    pub(crate) text: &'a str,
    pub(crate) seat: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Note<'a> {
    pub(crate) caption: Caption<'a>,
    pub(crate) hold_ms: u32,
}

/// Which side of an action a note belongs to.
#[derive(Clone, Copy, serde::Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Side {
    Before,
    After,
}

/// A recording of the web client, by its cue name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cue {
    pub(crate) at_ms: u32,
    pub(crate) sound: &'static str,
}

#[derive(Clone, Copy)]
enum Beat<'a> {
    Intro,
    Deal,
    Think(usize),
    Action(&'a DetailAction),
    /// `true` when nobody can bet any more.
    Street(bool),
    AllIn,
    Award,
    Note(Caption<'a>),
    Outro,
}

/// A stretch of the video between two states of the table.
pub(crate) struct Shot<'a> {
    beat: Beat<'a>,
    before: Frame<'a>,
    frame: Frame<'a>,
    pub(crate) duration_ms: u32,
    pub(crate) cues: Vec<Cue>,
}

impl Shot<'_> {
    /// From this moment to the end of the shot nothing moves.
    pub(crate) fn settled_ms(&self) -> u32 {
        match self.beat {
            Beat::Action(_) | Beat::Note(_) => 700.min(self.duration_ms),
            _ => self.duration_ms,
        }
    }
}

/// Plans the video. `notes` hands out the editorial lines of an action.
pub(crate) fn script<'a>(
    hand: &'a HandDetail,
    mut notes: impl FnMut(usize, Side) -> Vec<Note<'a>>,
) -> Vec<Shot<'a>> {
    let frames = frames(hand);
    let first = frames[0];
    let last = frames[frames.len() - 1];
    let shot = |beat, before, frame, duration_ms, cues| Shot {
        beat,
        before,
        frame,
        duration_ms,
        cues,
    };
    let note = |note: Note<'a>, frame| {
        shot(
            Beat::Note(note.caption),
            frame,
            frame,
            note.hold_ms,
            Vec::new(),
        )
    };
    let mut shots = vec![shot(Beat::Intro, first, first, INTRO_MS, Vec::new())];
    let mut before = first;
    let mut at = None;
    for frame in frames {
        match frame.event {
            Event::Deal => {
                let known = hand.seats.iter().any(|seat| seat.cards.is_some());
                let cues = in_turn(0, ["shuffle", if known { "hole" } else { "deal" }]);
                shots.push(shot(Beat::Deal, frame, frame, 1700, cues));
            }
            Event::Action(action) => {
                let index = frame.action_index.unwrap_or_default();
                shots.extend(
                    notes(index, Side::Before)
                        .into_iter()
                        .map(|n| note(n, before)),
                );
                let all_in = frame.seats[action.seat].is_some_and(|seat| seat.all_in);
                let waited = action.at.saturating_sub(at.unwrap_or(action.at));
                at = Some(action.at);
                let think = thinking_ms(hand, &before, action, all_in, waited);
                if think > 0 {
                    shots.push(shot(
                        Beat::Think(action.seat),
                        before,
                        before,
                        think,
                        Vec::new(),
                    ));
                }
                let cues = in_turn(0, [action_sound(action, all_in)]);
                let hold = action_ms(action.kind, all_in);
                shots.push(shot(Beat::Action(action), before, frame, hold, cues));
                shots.extend(
                    notes(index, Side::After)
                        .into_iter()
                        .map(|n| note(n, frame)),
                );
            }
            Event::Street => {
                let swept = before.seats.iter().flatten().any(|seat| seat.bet > 0);
                let runout = before.runout;
                let river = frame.street == Street::River;
                let deal = if swept { SWEEP_MS } else { 0 };
                let mut cues = if swept {
                    in_turn(0, ["pot-sweep"])
                } else {
                    Vec::new()
                };
                cues.extend(in_turn(deal, [street_sound(frame.street)]));
                let hold = match frame.street {
                    _ if runout && river => SQUEEZE_MS + 1500,
                    Street::Flop if runout => 2000,
                    _ if runout => 1700,
                    Street::Flop => 1500,
                    _ => 1150,
                };
                shots.push(shot(Beat::Street(runout), before, frame, deal + hold, cues));
            }
            Event::Runout => {
                let cues = in_turn(0, ["runout"]);
                shots.push(shot(Beat::AllIn, before, frame, 1900, cues));
            }
            Event::Result => {
                let mut cues = Vec::new();
                if hand.seats.iter().any(|seat| seat.shown) {
                    cues.extend(in_turn(0, ["showdown"]));
                }
                cues.extend(in_turn(AWARD_MS, award_sounds(hand)));
                shots.push(shot(Beat::Award, before, frame, 4600, cues));
            }
        }
        before = frame;
    }
    pace(&mut shots);
    shots.push(shot(Beat::Outro, last, last, OUTRO_MS, Vec::new()));
    shots
}

fn in_turn(at_ms: u32, sounds: impl IntoIterator<Item = &'static str>) -> Vec<Cue> {
    sounds
        .into_iter()
        .zip(0..)
        .map(|(sound, i)| Cue {
            at_ms: at_ms + i * CUE_GAP_MS,
            sound,
        })
        .collect()
}

fn action_sound(action: &DetailAction, all_in: bool) -> &'static str {
    if action.timed_out {
        return "timeout";
    }
    match action.kind {
        LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante => "blind",
        LoggedKind::AllIn => "all-in",
        _ if all_in => "all-in",
        LoggedKind::Fold => "fold",
        LoggedKind::Check => "check",
        LoggedKind::Call => "call",
        LoggedKind::Bet => "bet",
        LoggedKind::Raise => "raise",
    }
}

fn street_sound(street: Street) -> &'static str {
    match street {
        Street::Preflop => "deal",
        Street::Flop => "flop",
        Street::Turn => "turn",
        Street::River => "river",
    }
}

/// The pot, and the fanfare the winner of the most hears.
fn award_sounds(hand: &HandDetail) -> [&'static str; 2] {
    let mut won = [0u64; MAX_SEATS];
    for winner in hand.pots.iter().flat_map(|pot| &pot.winners) {
        if let Some(won) = won.get_mut(winner.seat) {
            *won = won.saturating_add(winner.amount);
        }
    }
    let split = hand.pots.iter().any(|pot| pot.winners.len() > 1);
    let blinds = won.into_iter().max().unwrap_or_default() / hand.summary.big_blind.max(1);
    let fanfare = match blinds {
        _ if split => "tie",
        100.. => "win-huge",
        20.. => "win-big",
        _ => "win-small",
    };
    [if split { "pot-split" } else { "pot-sweep" }, fanfare]
}

fn forced(kind: LoggedKind) -> bool {
    matches!(
        kind,
        LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante
    )
}

/// How long the camera waits for a decision: a hint of the real pause, and
/// longer when the stack is at stake.
fn thinking_ms(
    hand: &HandDetail,
    before: &Frame<'_>,
    action: &DetailAction,
    all_in: bool,
    waited_ms: u64,
) -> u32 {
    if forced(action.kind) {
        return 0;
    }
    let shoved = |seat: usize| {
        before.seats[seat].is_some_and(|other| other.all_in && !other.folded && other.bet > 0)
    };
    let facing_all_in = hand
        .seats
        .iter()
        .any(|seat| seat.seat != action.seat && shoved(seat.seat));
    let waited = u32::try_from(waited_ms / 8).unwrap_or(u32::MAX);
    match action.kind {
        _ if all_in || facing_all_in => waited.clamp(900, 1500),
        LoggedKind::Fold | LoggedKind::Check => waited.clamp(120, 350),
        _ => waited.clamp(300, 900),
    }
}

fn action_ms(kind: LoggedKind, all_in: bool) -> u32 {
    match kind {
        LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante => 380,
        _ if all_in => 1500,
        LoggedKind::Fold => 420,
        LoggedKind::Check => 480,
        LoggedKind::Call => 760,
        LoggedKind::Bet | LoggedKind::Raise | LoggedKind::AllIn => 920,
    }
}

/// Speeds up the decisions of a long hand; streets, notes and the result keep
/// their time.
fn pace(shots: &mut [Shot<'_>]) {
    let routine = |shot: &Shot<'_>| matches!(shot.beat, Beat::Think(_) | Beat::Action(_));
    let total: u32 = shots
        .iter()
        .filter(|shot| routine(shot))
        .map(|shot| shot.duration_ms)
        .sum();
    if total <= COMFORTABLE_MS {
        return;
    }
    let percent = (COMFORTABLE_MS * 100 / total).max(50);
    for shot in shots.iter_mut().filter(|shot| routine(shot)) {
        shot.duration_ms = shot.duration_ms * percent / 100;
    }
}
