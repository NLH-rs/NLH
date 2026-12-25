//! The hand as a short broadcast: hole cards face up from the first frame, the
//! exact chance of every hand to win, and a camera that follows the drama.
//!
//! [`script`] turns the replay timeline into [`Shot`]s with their sounds,
//! `direct` decides what the camera does in each of them, and [`Broadcast`]
//! draws any moment of the film: the `set` in perspective, the `players` and
//! `cloth` on it, and the `graphics` on top.

mod camera;
mod canvas;
mod cloth;
mod direct;
mod draw;
mod graphics;
mod lettering;
mod odds;
mod players;
mod set;

pub(crate) use draw::Broadcast;

use crate::{
    history::{DetailAction, HandDetail},
    poker::{MAX_SEATS, engine::LoggedKind, engine::Street},
};

use super::replay::{Event, Frame, frames};

const INTRO_MS: u32 = 3400;
const DEAL_MS: u32 = 2300;
const AWARD_SHOT_MS: u32 = 5600;
const OUTRO_MS: u32 = 3000;
/// The room's colors sweep over the picture this long, before and after a cut.
const STINGER_MS: u32 = 320;
/// Bets travel to the pot before the next street is dealt.
const SWEEP_MS: u32 = 420;
/// A community card is turned over this long after it leaves the deck.
const TURN_MS: u32 = 420;
/// The cards of a flop are turned over one by one.
const FLOP_GAP_MS: u32 = 190;
/// How long a card takes to turn over.
const FLIP_MS: u32 = 320;
/// The face-down river of an all-in is turned over this long after it lands.
const SQUEEZE_MS: u32 = 2300;
/// The winning hand is read before the pot moves.
const AWARD_MS: u32 = 1300;
/// The browser starts queued sounds this far apart.
const CUE_GAP_MS: u32 = 55;
/// A decision this long is worth a close-up.
const CLOSE_UP_MS: u32 = 700;
/// A speaker is heard this long after the camera sets off.
const SPEAK_MS: u32 = 420;
const HEARTBEAT_MS: u32 = 800;
/// The rising sound before a decisive card.
pub(crate) const RISER_MS: u32 = 1200;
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

/// A sound of the video, by its name.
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
    pub(crate) start_ms: u32,
    pub(crate) duration_ms: u32,
    pub(crate) cues: Vec<Cue>,
}

impl Shot<'_> {
    fn end_ms(&self) -> u32 {
        self.start_ms + self.duration_ms
    }

    /// The river that decides an all-in stays face down for a while.
    fn squeezed(&self) -> bool {
        matches!(self.beat, Beat::Street(true)) && self.frame.street == Street::River
    }

    /// The time bets take to reach the pot before this street is dealt.
    fn sweep_ms(&self) -> u32 {
        if swept(&self.before) { SWEEP_MS } else { 0 }
    }

    /// When new community card `i`, counted within its street, starts to turn.
    fn turn_ms(&self, i: usize) -> u32 {
        let wait = if self.squeezed() {
            SQUEEZE_MS
        } else {
            TURN_MS + i as u32 * FLOP_GAP_MS
        };
        self.sweep_ms() + wait
    }

    /// When the viewer has seen what changes the odds.
    fn reveal_ms(&self) -> u32 {
        match self.beat {
            Beat::Deal => 1300,
            Beat::Street(_) => {
                let new = self.frame.board.len() - self.before.board.len();
                self.turn_ms(new.saturating_sub(1)) + FLIP_MS * 3 / 4
            }
            _ => 0,
        }
    }

    /// A player has all their chips in with this action.
    fn shove(&self) -> Option<usize> {
        let Beat::Action(action) = self.beat else {
            return None;
        };
        let all_in = |frame: &Frame<'_>| frame.seats[action.seat].is_some_and(|seat| seat.all_in);
        (all_in(&self.frame) && !all_in(&self.before)).then_some(action.seat)
    }
}

fn swept(before: &Frame<'_>) -> bool {
    before.seats.iter().flatten().any(|seat| seat.bet > 0)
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
        start_ms: 0,
        duration_ms,
        cues,
    };
    let note = |note: Note<'a>, frame| {
        shot(
            Beat::Note(note.caption),
            frame,
            frame,
            note.hold_ms,
            vec![cue(SPEAK_MS.min(note.hold_ms / 4), "speak")],
        )
    };
    let opening = vec![cue(0, "impact"), cue(INTRO_MS - STINGER_MS, "whoosh")];
    let mut shots = vec![shot(Beat::Intro, first, first, INTRO_MS, opening)];
    let mut before = first;
    let mut at = None;
    for frame in frames {
        match frame.event {
            Event::Deal => {
                let known = hand.seats.iter().any(|seat| seat.cards.is_some());
                let cues = in_turn(0, ["shuffle", if known { "hole" } else { "deal" }]);
                shots.push(shot(Beat::Deal, frame, frame, DEAL_MS, cues));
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
                let think = thinking_ms(&before, action, all_in, waited);
                if think > 0 {
                    let cues = heartbeat(0, think, facing_all_in(&before, action.seat));
                    let beat = Beat::Think(action.seat);
                    shots.push(shot(beat, before, before, think, cues));
                }
                let mut cues = in_turn(0, [action_sound(action, all_in)]);
                if all_in {
                    cues.push(cue(90, "impact"));
                }
                let hold = action_ms(action.kind, all_in);
                shots.push(shot(Beat::Action(action), before, frame, hold, cues));
                shots.extend(
                    notes(index, Side::After)
                        .into_iter()
                        .map(|n| note(n, frame)),
                );
            }
            Event::Street => {
                let runout = before.runout;
                let mut street = shot(Beat::Street(runout), before, frame, 0, Vec::new());
                let deal = street.sweep_ms();
                if deal > 0 {
                    street.cues.push(cue(0, "pot-sweep"));
                }
                if street.squeezed() {
                    let turn = street.turn_ms(0);
                    street.cues.push(cue(deal, "deal"));
                    street.cues.extend(heartbeat(deal + 300, turn - 300, true));
                    street.cues.push(cue(turn - RISER_MS, "riser"));
                    street.cues.push(cue(turn, "river"));
                    street.cues.push(cue(turn + FLIP_MS / 2, "impact"));
                } else {
                    street.cues.push(cue(deal, street_sound(frame.street)));
                }
                let read = match frame.street {
                    _ if street.squeezed() => 1700,
                    _ if runout => 1500,
                    Street::Flop => 1200,
                    _ => 900,
                };
                street.duration_ms = street.reveal_ms() + read;
                shots.push(street);
            }
            Event::Runout => {
                let cues = vec![cue(0, "runout"), cue(120, "impact")];
                shots.push(shot(Beat::AllIn, before, frame, 2400, cues));
            }
            Event::Result => {
                let mut cues = Vec::new();
                if hand.seats.iter().any(|seat| seat.shown) {
                    cues.extend(in_turn(0, ["showdown"]));
                }
                cues.extend(in_turn(AWARD_MS, award_sounds(hand)));
                cues.push(cue(AWARD_SHOT_MS - STINGER_MS, "whoosh"));
                shots.push(shot(Beat::Award, before, frame, AWARD_SHOT_MS, cues));
            }
        }
        before = frame;
    }
    pace(&mut shots);
    shots.push(shot(Beat::Outro, last, last, OUTRO_MS, Vec::new()));
    let mut start = 0;
    for shot in &mut shots {
        shot.start_ms = start;
        start += shot.duration_ms;
    }
    shots
}

fn cue(at_ms: u32, sound: &'static str) -> Cue {
    Cue { at_ms, sound }
}

/// A heart beats from `from` to `to` while `tense`.
fn heartbeat(from: u32, to: u32, tense: bool) -> Vec<Cue> {
    if !tense {
        return Vec::new();
    }
    (from..to)
        .step_by(HEARTBEAT_MS as usize)
        .map(|at_ms| cue(at_ms, "heartbeat"))
        .collect()
}

fn in_turn(at_ms: u32, sounds: impl IntoIterator<Item = &'static str>) -> Vec<Cue> {
    sounds
        .into_iter()
        .zip(0..)
        .map(|(sound, i)| cue(at_ms + i * CUE_GAP_MS, sound))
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

fn facing_all_in(before: &Frame<'_>, actor: usize) -> bool {
    before.seats.iter().enumerate().any(|(seat, state)| {
        seat != actor && state.is_some_and(|other| other.all_in && !other.folded && other.bet > 0)
    })
}

/// How long the camera waits for a decision: a hint of the real pause, and
/// longer when the stack is at stake.
fn thinking_ms(before: &Frame<'_>, action: &DetailAction, all_in: bool, waited_ms: u64) -> u32 {
    if forced(action.kind) {
        return 0;
    }
    let waited = u32::try_from(waited_ms / 8).unwrap_or(u32::MAX);
    match action.kind {
        _ if all_in || facing_all_in(before, action.seat) => waited.clamp(1500, 2400),
        LoggedKind::Fold | LoggedKind::Check => waited.clamp(160, 400),
        _ => waited.clamp(500, 1200),
    }
}

fn action_ms(kind: LoggedKind, all_in: bool) -> u32 {
    match kind {
        LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante => 420,
        _ if all_in => 1900,
        LoggedKind::Fold => 460,
        LoggedKind::Check => 520,
        LoggedKind::Call => 1000,
        LoggedKind::Bet | LoggedKind::Raise | LoggedKind::AllIn => 1300,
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
        shot.cues.retain(|cue| cue.at_ms < shot.duration_ms);
    }
}
