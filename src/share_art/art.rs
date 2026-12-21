//! Fixed-layout social cards. All markup is local; text and URL substitutions
//! are escaped before the SVG is sent or rasterized with the bundled fonts.

use std::{fmt::Write, sync::OnceLock};

use resvg::{tiny_skia, usvg};
use uuid::Uuid;

use super::{HEIGHT, Language as Lang, WIDTH, avatar, valid_accent};
use crate::{config::RoomConfig, store::benchmarks::Rankings};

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

pub(super) fn short(value: &str, limit: usize) -> String {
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
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or_else(|| "cannot allocate share image".to_owned())?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().map_err(|error| error.to_string())
}

/// The room a card is printed for.
pub(crate) struct CardBrand<'a> {
    pub(crate) name: &'a str,
    accent: &'a str,
}

impl<'a> CardBrand<'a> {
    /// The room's name and, when it is a plain hex colour, its dark accent.
    pub(crate) fn of(room: &'a RoomConfig) -> Self {
        let colors = &room.theme.dark;
        Self {
            name: &room.name,
            accent: colors
                .get("accent")
                .or_else(|| colors.get("spot"))
                .map(String::as_str)
                .filter(|color| valid_accent(color))
                .unwrap_or(MINT),
        }
    }
}

struct Card {
    svg: String,
}
impl Card {
    fn new(title: &str, brand: &CardBrand<'_>, label: &str, height: u32) -> Self {
        let title_xml = escape(title);
        let accent = brand.accent;
        let mut card = Self {
            svg: format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
                 width=\"{WIDTH}\" height=\"{height}\" viewBox=\"0 0 {WIDTH} {height}\" role=\"img\">\
                 <title>{title_xml}</title><rect width=\"{WIDTH}\" height=\"{height}\" fill=\"{BG}\"/>\
                 <rect x=\"0\" y=\"0\" width=\"{WIDTH}\" height=\"7\" fill=\"{accent}\"/>\
                 <g font-family=\"Manrope, sans-serif\">"
            ),
        };
        card.text(
            61,
            68,
            23,
            accent,
            true,
            &format!("{}  /  {label}", brand.name),
        );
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

pub(crate) struct Board<'a> {
    pub(crate) rows: &'a Rankings,
    pub(crate) offset: u32,
    pub(crate) by_key: bool,
    /// Draw only the rows that fit a social preview.
    pub(crate) compact: bool,
    /// What the ranking was filtered by.
    pub(crate) context: &'a str,
}

/// The leaderboard card. `profile` links a player and an optional benchmark key.
pub(crate) fn benchmarks(
    board: Board<'_>,
    brand: &CardBrand<'_>,
    lang: Lang,
    profile: impl Fn(Uuid, Option<Uuid>) -> String,
) -> String {
    const SOCIAL_ROWS: usize = 8;
    let Board {
        rows,
        offset,
        by_key,
        compact,
        context,
    } = board;
    let title = lang.text("Poker benchmarks", "Clasificación de póquer");
    let draw = if compact {
        rows.players.len().min(SOCIAL_ROWS)
    } else {
        rows.players.len()
    };
    let height = HEIGHT + 42 * (draw.saturating_sub(SOCIAL_ROWS) as u32);
    let mut card = Card::new(
        title,
        brand,
        lang.text("LEADERBOARD", "CLASIFICACIÓN"),
        height,
    );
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
        let _ = write!(
            card.svg,
            r#"<g transform="translate(177 {}) scale(.53)">"#,
            y + 2
        );
        avatar::draw(&mut card.svg, &row.id, by_key);
        card.svg.push_str("</g>");
        // The benchmark id is not a player id for a published key.
        let link = if by_key {
            row.player_id.as_deref()
        } else {
            Some(row.id.as_str())
        };
        let link = link.and_then(|id| id.parse::<Uuid>().ok());
        if let Some(id) = link {
            let benchmark_key = by_key.then(|| row.id.parse::<Uuid>().ok()).flatten();
            let url = escape(&profile(id, benchmark_key));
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
            brand.accent,
            true,
            &format!("{:+.2}", row.bb_per_100),
        );
    }
    card.text(61, height - 29, 21, SOFT, false, context);
    card.finish()
}

/// Keep the text within the editorial overlay, including long unbroken words.
pub(super) fn caption_lines(text: &str, width: usize, limit: usize) -> Vec<String> {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rest = normalized.trim();
    let mut lines = Vec::new();
    while !rest.is_empty() && lines.len() < limit {
        let Some((end, _)) = rest.char_indices().nth(width) else {
            lines.push(rest.to_owned());
            break;
        };
        if lines.len() + 1 == limit {
            lines.push(short(rest, width - 1));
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
    fn a_leaderboard_card_carries_the_room() {
        let mut room = RoomConfig {
            name: "A & B".into(),
            ..RoomConfig::default()
        };
        let draw = |room: &RoomConfig| {
            let board = Board {
                rows: &Rankings::default(),
                offset: 0,
                by_key: true,
                compact: true,
                context: "",
            };
            benchmarks(board, &CardBrand::of(room), Lang::En, |_, _| String::new())
        };
        let plain = draw(&room);
        assert!(plain.contains("A &amp; B  /  LEADERBOARD") && plain.contains(MINT));
        room.theme.dark.insert("accent".into(), "#ff5a7a".into());
        assert!(draw(&room).contains("#ff5a7a"));
        // The rasterizer's fonts and colours are narrower than CSS.
        room.theme
            .dark
            .insert("accent".into(), "oklch(0.7 0.1 80)".into());
        assert!(draw(&room).contains(MINT));
    }

    #[test]
    fn wraps_caption_and_bounds_unicode_without_splitting_bytes() {
        assert_eq!(caption_lines("   Uno \n dos", 86, 3), ["Uno dos"]);
        let lines = caption_lines(&"é".repeat(500), 86, 3);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].ends_with('…'));
        assert!(lines.iter().all(|line| line.chars().count() <= 86));
    }
}
