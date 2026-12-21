//! Offline media exporter for the public hand replay.

mod input;
mod media;

use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use clap::Args;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    history::HandDetail,
    poker::engine::LoggedKind,
    share_art::{
        Caption, Language,
        replay::{Event, Frame, frames},
    },
};

const MAX_ACTIONS: usize = 512;
const MAX_COMMENTARY_BYTES: usize = 128 * 1024;
const MAX_NOTES: usize = 128;
const MAX_CAPTION_CHARS: usize = 180;
const DEFAULT_HOLD_MS: u32 = 1600;
const MIN_HOLD_MS: u32 = 400;
const MAX_HOLD_MS: u32 = 5000;
const MAX_DURATION_MS: u32 = 300_000;
const FRAME_MS: u32 = 40; // 25 fps

#[derive(Args, Debug)]
pub struct Options {
    /// Local hand JSON file or a public HTTP(S) hand page/JSON export URL.
    #[arg(value_name = "INPUT")]
    input: OsString,
    /// Output MP4 file.
    #[arg(short, long, value_name = "OUTPUT.mp4")]
    output: PathBuf,
    /// Local author-provided commentary sidecar JSON.
    #[arg(long, value_name = "FILE")]
    commentary: Option<PathBuf>,
    /// Replay language tag (overrides the URL's lang parameter).
    #[arg(long, value_name = "TAG")]
    lang: Option<String>,
    /// Do not include the action cue audio track.
    #[arg(long)]
    mute: bool,
    /// Replace an existing output file.
    #[arg(long)]
    force: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Commentary {
    version: u32,
    hand_id: Uuid,
    entries: Vec<Entry>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum At {
    Before,
    After,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    action_index: usize,
    at: At,
    text: String,
    hold_ms: Option<u32>,
    seat: Option<usize>,
}

struct Note<'a> {
    caption: Caption<'a>,
    hold_ms: u32,
}

struct Segment<'a> {
    frame: Frame<'a>,
    caption: Option<Caption<'a>>,
    duration_ms: u32,
    cue: Option<LoggedKind>,
}

pub(crate) fn run(options: Options) -> Result<(), String> {
    let parent = media::output_parent(&options.output, options.force)?;
    let input::Loaded {
        hand,
        embedded,
        url_lang,
    } = input::load(&options.input)?;
    if hand.actions.len() > MAX_ACTIONS {
        return Err(format!("hand exceeds the limit of {MAX_ACTIONS} actions"));
    }
    hand.validate_for_replay()
        .map_err(|err| format!("invalid replay hand: {err}"))?;

    let commentary = load_commentary(options.commentary.as_deref(), embedded)?;
    let segments = timeline(&hand, commentary.as_ref())?;
    let duration_ms = segments.iter().map(|s| s.duration_ms).sum::<u32>();
    if duration_ms > MAX_DURATION_MS {
        return Err("replay exceeds 5 minutes; shorten or remove commentary".into());
    }
    let language = Language::parse(
        options
            .lang
            .as_deref()
            .or(url_lang.as_deref())
            .unwrap_or(""),
    );
    media::write_video(&hand, &segments, duration_ms, language, parent, &options)
}

fn load_commentary(
    path: Option<&Path>,
    embedded: Option<Commentary>,
) -> Result<Option<Commentary>, String> {
    match (path, embedded) {
        (Some(_), Some(_)) => {
            Err("choose either --commentary or embedded local commentary, not both".into())
        }
        (Some(path), None) => {
            let bytes = input::read_local(path, MAX_COMMENTARY_BYTES)?;
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|err| format!("invalid commentary JSON in {}: {err}", path.display()))
        }
        (None, embedded) => Ok(embedded),
    }
}

fn prepare_notes<'a>(
    hand: &'a HandDetail,
    commentary: Option<&'a Commentary>,
) -> Result<BTreeMap<(usize, At), Vec<Note<'a>>>, String> {
    let mut notes: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let Some(commentary) = commentary else {
        return Ok(notes);
    };
    if commentary.version != 1 {
        return Err("unsupported commentary version; use version 1".into());
    }
    if commentary.hand_id != hand.summary.id {
        return Err(format!(
            "commentary hand_id does not match hand {}",
            hand.summary.id,
        ));
    }
    if commentary.entries.len() > MAX_NOTES {
        return Err(format!(
            "commentary exceeds the limit of {MAX_NOTES} entries"
        ));
    }
    for (i, entry) in commentary.entries.iter().enumerate() {
        let invalid = |reason: &str| format!("commentary entry {i}: {reason}");
        let action = hand
            .actions
            .get(entry.action_index)
            .ok_or_else(|| invalid("action_index is outside the hand's actions array"))?;
        if entry.seat.is_some_and(|seat| seat != action.seat) {
            return Err(invalid("seat does not match the acting seat"));
        }
        let speaker = hand
            .seats
            .iter()
            .find(|s| s.seat == action.seat)
            .ok_or_else(|| invalid("acting seat is not dealt into this hand"))?;
        let text = entry.text.trim();
        if text.is_empty()
            || text.chars().count() > MAX_CAPTION_CHARS
            || entry.text.chars().any(char::is_control)
        {
            return Err(invalid(&format!(
                "text must have 1–{MAX_CAPTION_CHARS} characters and no control characters",
            )));
        }
        let hold_ms = entry.hold_ms.unwrap_or(DEFAULT_HOLD_MS);
        if !(MIN_HOLD_MS..=MAX_HOLD_MS).contains(&hold_ms) {
            return Err(invalid(&format!(
                "hold_ms must be between {MIN_HOLD_MS} and {MAX_HOLD_MS}",
            )));
        }
        notes
            .entry((entry.action_index, entry.at))
            .or_default()
            .push(Note {
                caption: Caption {
                    speaker: &speaker.name,
                    text,
                    seat: speaker.seat,
                },
                hold_ms: hold_ms.div_ceil(FRAME_MS) * FRAME_MS,
            });
    }
    Ok(notes)
}

fn timeline<'a>(
    hand: &'a HandDetail,
    commentary: Option<&'a Commentary>,
) -> Result<Vec<Segment<'a>>, String> {
    let mut notes = prepare_notes(hand, commentary)?;
    let mut segments = Vec::new();
    let mut previous = None;
    let mut append_notes = |segments: &mut Vec<_>, key, frame| {
        for note in notes.remove(&key).into_iter().flatten() {
            let mut hold_ms = note.hold_ms;
            if let Some(prefix) = reveal_prefix(note.caption.text, hold_ms) {
                let reveal_ms = 280;
                segments.push(Segment {
                    frame,
                    caption: Some(Caption {
                        speaker: note.caption.speaker,
                        text: prefix,
                        seat: note.caption.seat,
                    }),
                    duration_ms: reveal_ms,
                    cue: None,
                });
                hold_ms -= reveal_ms;
            }
            segments.push(Segment {
                frame,
                caption: Some(note.caption),
                duration_ms: hold_ms,
                cue: None,
            });
        }
    };
    for frame in frames(hand) {
        if let (Some(index), Some(prior)) = (frame.action_index, previous) {
            append_notes(&mut segments, (index, At::Before), prior);
        }
        let (duration_ms, cue) = match frame.event {
            Event::Deal => (1000, None),
            Event::Action(action) => (480, Some(action.kind)),
            Event::Street => (880, None),
            Event::Runout => (880, None),
            Event::Result => (2200, None),
        };
        segments.push(Segment {
            frame,
            caption: None,
            duration_ms,
            cue,
        });
        if let Some(index) = frame.action_index {
            append_notes(&mut segments, (index, At::After), frame);
        }
        previous = Some(frame);
    }
    Ok(segments)
}

fn reveal_prefix(text: &str, hold_ms: u32) -> Option<&str> {
    if hold_ms < 1000 {
        return None;
    }
    let split = text
        .char_indices()
        .filter(|&(_, ch)| ch.is_whitespace())
        .min_by_key(|(index, _)| index.abs_diff(text.len() / 2))?
        .0;
    Some(text[..split].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_reveal_keeps_unicode_words_intact_and_skips_short_holds() {
        assert_eq!(reveal_prefix("Voy a esperar aquí", 1600), Some("Voy a"));
        assert_eq!(reveal_prefix("Voy a esperar aquí", 400), None);
        assert_eq!(reveal_prefix("Esperaré", 1600), None);
    }
}
