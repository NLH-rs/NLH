//! Fixed-layout social cards. All markup is local; text and URL substitutions
//! are escaped before the SVG is sent or rasterized with the bundled fonts.

use std::{fmt::Write, sync::OnceLock};

use resvg::{tiny_skia, usvg};
use uuid::Uuid;

use super::{
    Caption, HEIGHT, Language as Lang, WIDTH,
    replay::{Event, Frame},
};
use crate::{
    api::agent_view,
    history::HandDetail,
    poker::{
        MAX_SEATS,
        engine::{LoggedKind, Street},
    },
    store::benchmarks::Rankings,
};

const BG: &str = "#0b141c";
const ROW: &str = "#142632";
const TEXT: &str = "#f6faf9";
const SOFT: &str = "#a4b8c5";
const MINT: &str = "#71e8bd";

pub(crate) fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}') => out.push(c),
            _ => {}
        }
    }
    out
}

fn short(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let mut text: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

pub(crate) fn png(svg: &str) -> Result<Vec<u8>, String> {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_font_data(include_bytes!("fonts/Manrope-Regular.ttf").to_vec());
            fonts.load_font_data(include_bytes!("fonts/Manrope-Bold.ttf").to_vec());
            fonts.set_sans_serif_family("Manrope");
            fonts
        })
    });
    let options = usvg::Options {
        font_family: "Manrope".into(),
        ..Default::default()
    };
    let resolvers = usvg::Resolvers {
        font: fonts,
        ..Default::default()
    };
    let tree =
        usvg::Tree::from_str(svg, &options, &resolvers).map_err(|error| error.to_string())?;
    let mut pixmap = tiny_skia::Pixmap::new(WIDTH, HEIGHT).expect("fixed share dimensions");
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().map_err(|error| error.to_string())
}

struct Card {
    svg: String,
}
impl Card {
    fn new(title: &str, label: &str, height: u32) -> Self {
        let title_xml = escape(title);
        let mut card = Self {
            svg: format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
                 width=\"{WIDTH}\" height=\"{height}\" viewBox=\"0 0 {WIDTH} {height}\" role=\"img\">\
                 <title>{title_xml}</title><rect width=\"{WIDTH}\" height=\"{height}\" fill=\"{BG}\"/>\
                 <rect x=\"0\" y=\"0\" width=\"{WIDTH}\" height=\"7\" fill=\"{MINT}\"/>\
                 <g font-family=\"Manrope, sans-serif\">"
            ),
        };
        card.text(61, 68, 23, MINT, true, &format!("NLH  /  {label}"));
        card.text(60, 134, 52, TEXT, true, title);
        card
    }
    fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, fill: &str) {
        let _ = write!(
            self.svg,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"10\" fill=\"{fill}\"/>"
        );
    }
    fn text(&mut self, x: u32, y: u32, size: u32, fill: &str, bold: bool, text: &str) {
        let weight = if bold { 700 } else { 400 };
        let text = escape(text);
        let _ = write!(
            self.svg,
            "<text x=\"{x}\" y=\"{y}\" font-size=\"{size}\" font-weight=\"{weight}\" fill=\"{fill}\">{text}</text>"
        );
    }
    fn finish(mut self) -> String {
        self.svg.push_str("</g></svg>");
        self.svg
    }
}

pub(crate) fn benchmarks(
    rows: &Rankings,
    offset: u32,
    by_key: bool,
    lang: Lang,
    context: &str,
    compact: bool,
    profile: impl Fn(Uuid) -> String,
) -> String {
    const SOCIAL_ROWS: usize = 8;
    let title = lang.text("Poker benchmarks", "Clasificación de póquer");
    let draw = if compact {
        rows.players.len().min(SOCIAL_ROWS)
    } else {
        rows.players.len()
    };
    let height = HEIGHT + 42 * (draw.saturating_sub(SOCIAL_ROWS) as u32);
    let mut card = Card::new(title, lang.text("LEADERBOARD", "CLASIFICACIÓN"), height);
    let start = u64::from(offset);
    let caption = if draw > 0 {
        let of = lang.text("of", "de");
        format!("{}–{} {of} {}", start + 1, start + draw as u64, rows.total)
    } else {
        lang.text(
            "No qualifying results on this page",
            "No hay resultados en esta página",
        )
        .into()
    };
    card.text(62, 174, 25, SOFT, false, &caption);
    if draw > 0 {
        for (x, label) in [
            (77, "#"),
            (226, lang.text("Player / key", "Jugador / clave")),
            (609, lang.text("Hands", "Manos")),
            (778, "Net BB"),
            (997, "BB / 100"),
        ] {
            card.text(x, 220, 20, SOFT, true, label);
        }
    }
    for (i, row) in rows.players.iter().take(draw).enumerate() {
        let y = 232 + 42 * i as u32;
        card.rect(60, y, 1080, 38, ROW);
        card.text(
            77,
            y + 26,
            20,
            SOFT,
            false,
            &(start + i as u64 + 1).to_string(),
        );
        // The benchmark id is not a player id for a published key.
        let link = if by_key {
            row.player_id.as_deref()
        } else {
            Some(row.id.as_str())
        };
        let link = link.and_then(|id| id.parse::<Uuid>().ok());
        if let Some(id) = link {
            let url = escape(&profile(id));
            let _ = write!(card.svg, "<a href=\"{url}\" xlink:href=\"{url}\">");
        }
        card.text(226, y + 26, 22, TEXT, true, &short(&row.name, 24));
        if link.is_some() {
            card.svg.push_str("</a>");
        }
        card.text(609, y + 26, 20, TEXT, false, &row.hands.to_string());
        card.text(778, y + 26, 20, TEXT, false, &format!("{:+.2}", row.net_bb));
        card.text(
            997,
            y + 26,
            20,
            MINT,
            true,
            &format!("{:+.2}", row.bb_per_100),
        );
    }
    card.text(61, height - 29, 21, SOFT, false, context);
    card.finish()
}

fn street(value: Street) -> &'static str {
    match value {
        Street::Preflop => "Preflop",
        Street::Flop => "Flop",
        Street::Turn => "Turn",
        Street::River => "River",
    }
}

fn action(lang: Lang, value: LoggedKind) -> &'static str {
    match value {
        LoggedKind::SmallBlind => lang.text("posts small blind", "pone la ciega pequeña"),
        LoggedKind::BigBlind => lang.text("posts big blind", "pone la ciega grande"),
        LoggedKind::Ante => lang.text("posts ante", "pone el ante"),
        LoggedKind::Fold => lang.text("folds", "se retira"),
        LoggedKind::Check => lang.text("checks", "pasa"),
        LoggedKind::Call => lang.text("calls", "iguala"),
        LoggedKind::Bet => lang.text("bets", "apuesta"),
        LoggedKind::Raise => lang.text("raises", "sube"),
        LoggedKind::AllIn => lang.text("goes all-in", "va con todo"),
    }
}

pub(crate) fn hand(
    hand: &HandDetail,
    frame: Frame<'_>,
    lang: Lang,
    caption: Option<Caption<'_>>,
) -> String {
    let summary = &hand.summary;
    let title = format!(
        "{} #{}",
        lang.text("Poker hand", "Mano de póquer"),
        summary.hand_number
    );
    let mut card = Card::new(
        &title,
        lang.text("HAND REPLAY", "REPETICIÓN DE MANO"),
        HEIGHT,
    );
    let event = match frame.event {
        Event::Deal => lang.text("Deal", "Reparto").into(),
        Event::Action(a) => {
            let name = hand
                .seats
                .iter()
                .find(|s| s.seat == a.seat)
                .map_or("", |s| &s.name);
            let mut label = format!("{} {}", short(name, 24), action(lang, a.kind));
            if a.amount != 0 {
                let _ = write!(label, " {}", a.amount);
            }
            label
        }
        Event::Street => street(frame.street).into(),
        Event::Runout => lang.text("All-in runout", "Cartas tras el all-in").into(),
        Event::Result => {
            let winners = summary
                .winners
                .iter()
                .take(3)
                .map(|w| short(&w.name, 18))
                .collect::<Vec<_>>();
            if winners.is_empty() {
                lang.text("Result", "Resultado").into()
            } else {
                format!("{} {}", lang.text("Won by", "Gana"), winners.join(", "))
            }
        }
    };
    if let Some(caption) = caption.as_ref() {
        card.rect(48, 24, 1104, 170, ROW);
        card.text(
            66,
            55,
            21,
            MINT,
            true,
            &format!(
                "{}  /  {}",
                lang.text("COMMENTARY", "COMENTARIO"),
                short(caption.speaker, 36)
            ),
        );
        for (i, line) in caption_lines(caption.text).iter().enumerate() {
            card.text(67, 88 + i as u32 * 28, 24, TEXT, false, line);
        }
    } else {
        card.text(62, 177, 26, SOFT, false, &event);
    }
    card.svg.push_str("<ellipse cx=\"600\" cy=\"378\" rx=\"490\" ry=\"170\" fill=\"#10382f\" stroke=\"#2c6656\" stroke-width=\"8\"/>");
    card.text(
        390,
        296,
        21,
        MINT,
        true,
        lang.text("COMMUNITY CARDS", "CARTAS COMUNITARIAS"),
    );
    card.text(
        390,
        453,
        25,
        TEXT,
        true,
        &format!("{}: {}", lang.text("Pot", "Bote"), frame.pot),
    );
    for i in 0..5 {
        let x = 390 + i as u32 * 86;
        if let Some(c) = frame.board.get(i) {
            card.rect(x, 313, 72, 97, TEXT);
            let color = if matches!(c / 13, 1 | 2) {
                "#b0263b"
            } else {
                BG
            };
            card.text(x + 12, 372, 35, color, true, &agent_view::card(*c));
        } else {
            card.rect(x, 313, 72, 97, "#214d43");
        }
    }
    // Clockwise around the felt, spreading short-handed tables over the ring.
    const AROUND: [(u32, u32); MAX_SEATS] = [
        (490, 207),
        (730, 232),
        (920, 280),
        (920, 405),
        (730, 483),
        (490, 519),
        (250, 483),
        (64, 405),
        (64, 280),
    ];
    let seats = hand.seats.len().min(MAX_SEATS);
    for (i, seat) in hand.seats.iter().take(MAX_SEATS).enumerate() {
        let (x, y) = AROUND[i * MAX_SEATS / seats];
        let seen = frame
            .cards(hand, seat)
            .map(|cards| agent_view::cards(&cards).join(" "));
        let folded = frame
            .seats
            .get(seat.seat)
            .and_then(|s| *s)
            .is_some_and(|s| s.folded);
        let color = if folded { SOFT } else { TEXT };
        let emphasized = caption.as_ref().map_or_else(
            || matches!(frame.event, Event::Action(action) if action.seat == seat.seat),
            |caption| caption.seat == seat.seat,
        );
        if emphasized {
            card.rect(x - 3, y - 3, 222, 59, MINT);
        }
        card.rect(x, y, 216, 53, ROW);
        card.text(x + 13, y + 33, 18, color, true, &short(&seat.name, 12));
        card.text(
            x + 155,
            y + 33,
            18,
            MINT,
            true,
            seen.as_deref().unwrap_or("—"),
        );
    }
    card.text(
        62,
        598,
        20,
        SOFT,
        false,
        &format!(
            "{} {}  /  {}/{} {}",
            lang.text("Step", "Paso"),
            frame.index,
            summary.small_blind,
            summary.big_blind,
            summary.asset
        ),
    );
    card.finish()
}

/// Keep the text within the editorial overlay, including long unbroken words.
fn caption_lines(text: &str) -> Vec<String> {
    const WIDTH: usize = 56;
    const LINES: usize = 4;
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rest = normalized.trim();
    let mut lines = Vec::new();
    while !rest.is_empty() && lines.len() < LINES {
        let Some((end, _)) = rest.char_indices().nth(WIDTH) else {
            lines.push(rest.to_owned());
            break;
        };
        if lines.len() + 1 == LINES {
            lines.push(short(rest, WIDTH - 1));
            break;
        }
        let split = rest[..end]
            .rfind(' ')
            .filter(|&i| i > end / 2)
            .unwrap_or(end);
        lines.push(rest[..split].to_owned());
        rest = rest[split..].trim_start();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_caption_and_bounds_unicode_without_splitting_bytes() {
        assert_eq!(caption_lines("   Uno \n dos"), ["Uno dos"]);
        let lines = caption_lines(&"é".repeat(500));
        assert_eq!(lines.len(), 4);
        assert!(lines[3].ends_with('…'));
        assert!(lines.iter().all(|line| line.chars().count() <= 56));
    }
}
