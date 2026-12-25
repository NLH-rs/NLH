//! Offline media exporter for the public hand replay.

mod audio;
mod effects;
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
    config::{Config, FELTS},
    history::HandDetail,
    share_art::{
        HandStyle, Language, Layout, Presentation,
        broadcast::{Caption, Note, Side, script},
        referral,
        replay::frames,
        room_brand, valid_accent,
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

pub(crate) const AFTER_HELP: &str = "\
The format follows the output's extension: .mp4 is the whole hand with sound,
.png and .svg are one step. An MP4 needs ffmpeg (with libx264 and AAC) on PATH.

A link carries its view along: lang, theme, felt, deck, accent, layout, step and
ref in its query are used unless an option overrides them. The logo, table and
colors come from the link's room.

Examples:
  nlh hand \"https://poker.example.com/hand/<uuid>?lang=es&layout=portrait\" -o replay.mp4
  nlh hand hand.json --config nlh.toml -o replay.mp4
  nlh hand https://poker.example.com/hand/<uuid> --step 7 --ref 123 -o flop.png";

#[derive(Args, Debug)]
pub struct Options {
    /// Link to a completed hand, or a local JSON export of one.
    #[arg(value_name = "INPUT")]
    input: OsString,
    /// File to write: .mp4, .png or .svg.
    #[arg(short, long, value_name = "OUTPUT")]
    output: PathBuf,
    /// Zero-based step for SVG or PNG (default: the linked step or final result).
    #[arg(long, value_name = "N")]
    step: Option<usize>,
    /// Local JSON with per-seat display names and PNG avatars.
    #[arg(help_heading = "Editing", long, value_name = "FILE")]
    presentation: Option<PathBuf>,
    /// Local author-provided commentary JSON for MP4 output.
    #[arg(help_heading = "Editing", long, value_name = "FILE")]
    commentary: Option<PathBuf>,
    /// Replay language tag (overrides the URL's lang parameter).
    #[arg(help_heading = "Look", long, value_name = "TAG")]
    lang: Option<String>,
    /// Replay color theme (default: room theme or dark).
    #[arg(help_heading = "Look", long, value_parser = ["dark", "light"])]
    theme: Option<String>,
    /// Felt palette (room uses the supplied configuration).
    #[arg(help_heading = "Look", long, value_parser = clap::builder::PossibleValuesParser::new(FELTS.iter().copied()))]
    felt: Option<String>,
    /// Two- or four-color cards.
    #[arg(help_heading = "Look", long, value_parser = ["two", "four"])]
    deck: Option<String>,
    /// Override the room accent with an RGB hex color, e.g. '#ffcb42'.
    #[arg(help_heading = "Look", long)]
    accent: Option<String>,
    /// Landscape (images 1200×630, video 1920×1080) or portrait (images
    /// 720×1280, video 1080×1920); defaults to the linked layout or landscape.
    #[arg(help_heading = "Look", long, value_enum)]
    layout: Option<Layout>,
    /// Invitation number printed after the site, as in example.com?123
    /// (overrides the URL's ref parameter).
    #[arg(help_heading = "Look", long = "ref", value_name = "NUMBER", value_parser = parse_referral)]
    referral: Option<u64>,
    /// Leave out the sound.
    #[arg(help_heading = "Editing", long)]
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    action_index: usize,
    at: Side,
    text: String,
    hold_ms: Option<u32>,
    seat: Option<usize>,
}

fn parse_referral(value: &str) -> Result<u64, String> {
    referral(value).ok_or_else(|| "must be an invitation number such as 123".into())
}

pub(crate) fn run(options: Options, config: Option<&Path>) -> Result<(), String> {
    let format = media::OutputFormat::from_path(&options.output)?;
    if format.is_video() {
        if options.step.is_some() {
            return Err("--step is only available with .svg or .png output".into());
        }
    } else if options.commentary.is_some() || options.mute {
        return Err("--commentary and --mute are only available with .mp4 output".into());
    }
    let parent = media::output_parent(&options.output, options.force)?;
    let input::Loaded {
        hand,
        embedded,
        view,
        room,
    } = input::load(&options.input, format.is_video(), config.is_none())?;
    if hand.actions.len() > MAX_ACTIONS {
        return Err(format!("hand exceeds the limit of {MAX_ACTIONS} actions"));
    }
    hand.validate_for_replay()
        .map_err(|err| format!("invalid replay hand: {err}"))?;

    let roster = input::load_presentation(options.presentation.as_deref(), &hand)?;
    let players = std::array::from_fn(|seat| Presentation {
        name: roster[seat].display_name.as_deref(),
        avatar: roster[seat].avatar_data_uri.as_deref(),
    });
    let language = Language::parse(
        options
            .lang
            .as_deref()
            .or(view.lang.as_deref())
            .unwrap_or(""),
    );
    if options
        .accent
        .as_deref()
        .is_some_and(|accent| !valid_accent(accent))
    {
        return Err("--accent must be an RGB hex color such as '#ffcb42'".into());
    }
    let config = config
        .map(|path| Config::load(Some(path), &|_| None))
        .transpose()
        .map_err(|err| err.to_string())?;
    let configured_brand = config.as_ref().map(room_brand);
    let brand = configured_brand.as_ref().or(hand.room.as_ref());
    let render = media::Render {
        hand: &hand,
        lang: language,
        players: &players,
        style: HandStyle::new(
            options.theme.as_deref().or(view.theme.as_deref()),
            options.felt.as_deref().or(view.felt.as_deref()),
            options.deck.as_deref().or(view.deck.as_deref()) == Some("four"),
            options.accent.as_deref().or(view.accent.as_deref()),
            config.as_ref().map(|c| &c.room).or(room.as_ref()),
        )
        .with_brand(
            brand.map(|r| r.name.as_str()),
            brand
                .and_then(|r| r.website.as_deref())
                .or_else(|| hand.room.as_ref().and_then(|r| r.website.as_deref()))
                .or(view.site.as_deref()),
        )
        .with_layout(options.layout.or(view.layout).unwrap_or_default())
        .with_referral(options.referral.or(view.referral)),
    };
    if !format.is_video() {
        let timeline = frames(&hand);
        let last_step = timeline.len() - 1;
        let frame = timeline
            .get(options.step.or(view.step).unwrap_or(last_step))
            .ok_or_else(|| format!("--step must be between 0 and {last_step} for this hand"))?;
        return media::write_still(render, *frame, format, parent, &options);
    }
    if let Some(note) = private_cards(&hand, unix_ms()) {
        eprintln!("note: {note}");
    }
    let commentary = load_commentary(options.commentary.as_deref(), embedded)?;
    let mut notes = prepare_notes(&hand, commentary.as_ref())?;
    let shots = script(&hand, |index, side| {
        notes.remove(&(index, side)).unwrap_or_default()
    });
    let duration_ms = shots.iter().map(|shot| shot.duration_ms).sum::<u32>();
    if duration_ms > MAX_DURATION_MS {
        return Err("replay exceeds 5 minutes; shorten or remove commentary".into());
    }
    media::write_video(render, &shots, duration_ms, parent, &options)
}

/// Why some hands stay face down in the video, and when they can be shown.
fn private_cards(hand: &HandDetail, now: u64) -> Option<String> {
    let hidden = hand.seats.iter().filter(|s| s.cards.is_none()).count();
    if hidden == 0 {
        return None;
    }
    let when = match hand.reveal_at.map(|at| at.saturating_sub(now)) {
        Some(0) => "download the hand again to show them".to_owned(),
        Some(wait) => {
            let minutes = wait.div_ceil(60_000);
            format!(
                "the room publishes them in {} h {} min",
                minutes / 60,
                minutes % 60
            )
        }
        None => "the room has not said when it publishes them".to_owned(),
    };
    Some(format!(
        "the cards of {hidden} of {} players are still private and stay face down; {when}",
        hand.seats.len()
    ))
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis().try_into().unwrap_or(u64::MAX))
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
) -> Result<BTreeMap<(usize, Side), Vec<Note<'a>>>, String> {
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
        if !hand.seats.iter().any(|seat| seat.seat == action.seat) {
            return Err(invalid("acting seat is not dealt into this hand"));
        }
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
                    text,
                    seat: action.seat,
                },
                hold_ms,
            });
    }
    Ok(notes)
}
