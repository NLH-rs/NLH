//! Fixed-layout social cards. All markup is local; text and URL substitutions
//! are escaped before the SVG is sent or rasterized with the bundled fonts.

use std::{fmt::Write, sync::OnceLock};

use resvg::{tiny_skia, usvg};
use uuid::Uuid;

use super::{HEIGHT, Language as Lang, WIDTH, avatar, valid_accent};
use crate::{
    config::{Avatars, Color, RoomAvatars, RoomConfig},
    store::benchmarks::Rankings,
};

const BG: &str = "#0b141c";
const ROW: &str = "#142632";
const TEXT: &str = "#f6faf9";
const SOFT: &str = "#a4b8c5";
const MINT: &str = "#71e8bd";

/// The built-in mark on a 64 grid, for a room without a logo.
pub(super) const BRAND: &str = r##"<rect x="2" y="2" width="60" height="60" rx="15" fill="#ffcb42" stroke="#151619" stroke-width="4"/>
        <path fill="#151619" d="M8 33 10 9l14 8q8-2 16 0l14-8 2 24c6 31-54 31-48 0Z"/>
        <path fill="#ff8564" d="m14 22 1-6 6 4zm36 0-1-6-6 4z"/>
        <path fill="#fff9e9" d="M12 28h40l-2 6c-2 9-14 9-16 0l-1-3h-2l-1 3c-2 9-14 9-16 0zm16 15h8l-4 4z"/>
        <path fill="#151619" d="M16 31h11q-5 13-11 0m21 0h11q-5 13-11 0"/>
        <path fill="#ffcb42" d="m32 17 1.6 4.4L38 23l-4.4 1.6L32 29l-1.6-4.4L26 23l4.4-1.6Z"/>"##;

/// Black or white, whichever reads better on `fill` (WCAG 2 contrast); black
/// for a colour that is not plain hex.
pub(super) fn readable_on(fill: &str) -> &'static str {
    let channel = |i| {
        let v = f64::from(u8::from_str_radix(fill.get(i..i + 2)?, 16).ok()?) / 255.0;
        Some(if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        })
    };
    let luminance = valid_accent(fill)
        .then(|| Some(0.2126 * channel(1)? + 0.7152 * channel(3)? + 0.0722 * channel(5)?))
        .flatten();
    match luminance {
        Some(l) if 1.05 / (l + 0.05) > (l + 0.05) / 0.05 => "#ffffff",
        _ => "#151619",
    }
}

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

/// The font of a script whose letters join, for its letters only.
fn joined_font(c: char) -> Option<&'static str> {
    match c {
        '\u{0600}'..='\u{06ff}' => Some("Noto Sans Arabic"),
        '\u{0900}'..='\u{097f}' => Some("Noto Sans Devanagari"),
        '\u{0980}'..='\u{09ff}' => Some("Noto Sans Bengali"),
        _ => None,
    }
}

/// Text ready for an SVG `<text>`. Runs of a joined script name their font: as a
/// mere fallback next to digits or Latin they would be drawn as boxes, because
/// their glyphs do not match their characters one by one.
pub(super) fn words(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    // The font of the first run lays out the whole line, so when a line starts
    // with something else, an unseen character of the letters' font goes first.
    if value.chars().next().and_then(joined_font).is_none()
        && let Some((letter, font)) = value.chars().find_map(|c| Some((c, joined_font(c)?)))
    {
        // An Arabic letter would turn the line around; its comma does not.
        let unseen = if font.ends_with("Arabic") {
            '\u{060c}'
        } else {
            letter
        };
        let _ = write!(
            out,
            r#"<tspan font-family="{font}" font-size=".01" fill-opacity="0">{unseen}</tspan>"#
        );
    }
    let mut rest = value;
    while let Some(first) = rest.chars().next() {
        let font = joined_font(first);
        let end = rest
            .char_indices()
            // Joiners belong to the letters around them.
            .find(|&(_, c)| !matches!(c, '\u{200c}' | '\u{200d}') && joined_font(c) != font)
            .map_or(rest.len(), |(i, _)| i);
        let run = escape(&rest[..end]);
        match font {
            Some(font) => {
                let _ = write!(out, r#"<tspan font-family="{font}">{run}</tspan>"#);
            }
            None => out.push_str(&run),
        }
        rest = &rest[end..];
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

/// Parses a picture with the bundled fonts: Manrope, and Noto for the scripts
/// of the catalog that Manrope does not cover.
fn tree(svg: &str) -> Result<usvg::Tree, String> {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            const FONTS: [&[u8]; 8] = [
                include_bytes!("fonts/Manrope-Regular.ttf"),
                include_bytes!("fonts/Manrope-Bold.ttf"),
                include_bytes!("fonts/NotoSansArabic-Bold.ttf"),
                include_bytes!("fonts/NotoSansBengali-Bold.ttf"),
                include_bytes!("fonts/NotoSansDevanagari-Bold.ttf"),
                include_bytes!("fonts/NotoSansJP-Bold.ttf"),
                include_bytes!("fonts/NotoSansKR-Bold.ttf"),
                include_bytes!("fonts/NotoSansSC-Bold.ttf"),
            ];
            let mut fonts = usvg::fontdb::Database::new();
            for font in FONTS {
                fonts.load_font_source(usvg::fontdb::Source::Binary(std::sync::Arc::new(font)));
            }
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
    usvg::Tree::from_str(svg, &options, &resolvers).map_err(|error| error.to_string())
}

/// Draws a picture `scale` times its size.
pub(crate) fn rasterize(svg: &str, scale: f32) -> Result<tiny_skia::Pixmap, String> {
    let tree = tree(svg)?;
    let size = tree
        .size()
        .to_int_size()
        .scale_by(scale)
        .ok_or("invalid picture size")?;
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or_else(|| "cannot allocate share image".to_owned())?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}

pub(crate) fn png(svg: &str) -> Result<Vec<u8>, String> {
    rasterize(svg, 1.0)?
        .encode_png()
        .map_err(|error| error.to_string())
}

/// The room a card is printed for.
pub(crate) struct CardBrand<'a> {
    pub(crate) name: &'a str,
    logo: Option<&'a str>,
    avatars: &'a RoomAvatars,
    avatar_shape: Avatars,
    accent: &'a str,
    bg: &'a str,
    row: &'a str,
    text: &'a str,
    soft: &'a str,
}

impl<'a> CardBrand<'a> {
    /// The room's name, logo and default palette. A card is opaque, so a
    /// translucent colour does not count, and a palette that leaves out part of
    /// the page is not mixed with the built-in one.
    pub(crate) fn of(room: &'a RoomConfig) -> Self {
        let colors = if room.theme.default.as_deref() == Some("light") {
            &room.theme.light
        } else {
            &room.theme.dark
        };
        let color = |key: &str| {
            colors
                .get(key)
                .map(Color::as_str)
                .filter(|color| valid_accent(color))
        };
        let page = (|| {
            Some([
                color("bg")?,
                color("surface")?,
                color("text")?,
                color("muted")?,
            ])
        })();
        let [bg, row, text, soft] = page.unwrap_or([BG, ROW, TEXT, SOFT]);
        Self {
            name: &room.name,
            logo: room.prints.logo.as_deref(),
            avatars: room.portraits(),
            avatar_shape: room.layout.avatars,
            accent: color("accent").unwrap_or(MINT),
            bg,
            row,
            text,
            soft,
        }
    }
}

struct Card {
    svg: String,
}
impl Card {
    fn new(title: &str, brand: &CardBrand<'_>, height: u32) -> Self {
        let title_xml = escape(title);
        let (accent, bg) = (brand.accent, brand.bg);
        let mut card = Self {
            svg: format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
                 width=\"{WIDTH}\" height=\"{height}\" viewBox=\"0 0 {WIDTH} {height}\" role=\"img\">\
                 <title>{title_xml}</title><rect width=\"{WIDTH}\" height=\"{height}\" fill=\"{bg}\"/>\
                 <rect x=\"0\" y=\"0\" width=\"{WIDTH}\" height=\"7\" fill=\"{accent}\"/>\
                 <g font-family=\"Manrope, sans-serif\">"
            ),
        };
        let mark = brand.logo.map_or_else(
            || BRAND.to_owned(),
            |logo| {
                let logo = escape(logo);
                format!(r#"<image width="64" height="64" xlink:href="{logo}"/>"#)
            },
        );
        let _ = write!(
            card.svg,
            r#"<g transform="translate(1012 36) scale(2)">{mark}</g>"#
        );
        card.text(61, 68, 23, accent, true, brand.name);
        card.text(60, 134, 52, brand.text, true, title);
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
        let text = words(text);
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
    let words = &lang.board;
    let title = &words.title;
    let draw = if compact {
        rows.players.len().min(SOCIAL_ROWS)
    } else {
        rows.players.len()
    };
    let height = HEIGHT + 42 * (draw.saturating_sub(SOCIAL_ROWS) as u32);
    let mut card = Card::new(title, brand, height);
    let start = u64::from(offset);
    let caption = if draw > 0 {
        lang.range(start + 1, start + draw as u64, rows.total)
    } else {
        words.empty.clone()
    };
    card.text(62, 174, 25, brand.soft, false, &caption);
    if draw > 0 {
        for (x, label) in [
            (77, "#"),
            (226, &words.player),
            (609, &words.hands),
            (778, &words.net),
            (997, "BB / 100"),
        ] {
            card.text(x, 220, 20, brand.soft, true, label);
        }
    }
    for (i, row) in rows.players.iter().take(draw).enumerate() {
        let y = 232 + 42 * i as u32;
        card.rect(60, y, 1080, 38, brand.row);
        card.text(
            77,
            y + 26,
            20,
            brand.soft,
            false,
            &(start + i as u64 + 1).to_string(),
        );
        let _ = write!(
            card.svg,
            r#"<g transform="translate(177 {}) scale(.53)">"#,
            y + 2
        );
        avatar::draw(
            &mut card.svg,
            &row.id,
            by_key,
            brand.avatars,
            brand.avatar_shape,
        );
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
        card.text(226, y + 26, 22, brand.text, true, &short(&row.name, 24));
        if link.is_some() {
            card.svg.push_str("</a>");
        }
        card.text(609, y + 26, 20, brand.text, false, &row.hands.to_string());
        card.text(
            778,
            y + 26,
            20,
            brand.text,
            false,
            &format!("{:+.2}", row.net_bb),
        );
        card.text(
            997,
            y + 26,
            20,
            brand.accent,
            true,
            &format!("{:+.2}", row.bb_per_100),
        );
    }
    card.text(61, height - 29, 21, brand.soft, false, context);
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
            benchmarks(board, &CardBrand::of(room), Lang::default(), |_, _| {
                String::new()
            })
        };
        let plain = draw(&room);
        assert!(plain.contains(">A &amp; B</text>") && plain.contains(MINT));
        room.theme
            .dark
            .insert("accent".into(), "#ff5a7a".parse().unwrap());
        assert!(draw(&room).contains("#ff5a7a") && draw(&room).contains(BG));
        for (key, color) in [
            ("accent", "#d81e5b"),
            ("bg", "#edf0f5"),
            ("surface", "#ffffff"),
            ("text", "#1d2352"),
            ("muted", "#5b638a"),
        ] {
            room.theme.light.insert(key.into(), color.parse().unwrap());
        }
        room.theme.default = Some("light".into());
        room.prints.logo = Some("data:image/svg+xml;base64,PHN2Zy8+".into());
        let own = draw(&room);
        assert!(own.contains("#edf0f5") && own.contains("PHN2Zy8+") && !own.contains(BG));
        assert!(!own.contains(BRAND));
        room.theme.default = None;
        // Any CSS notation is drawn; a card has nothing for a translucent colour to show.
        for (color, drawn) in [("hsl(0 100% 50%)", "#ff0000"), ("#ff000080", MINT)] {
            room.theme
                .dark
                .insert("accent".into(), color.parse().unwrap());
            assert!(draw(&room).contains(drawn), "{color}");
        }
    }

    #[test]
    fn text_on_a_fill_is_the_colour_that_reads() {
        assert_eq!(readable_on("#d81e5b"), "#ffffff");
        assert_eq!(readable_on("#ffcb42"), "#151619");
        assert_eq!(readable_on("oklch(0.7 0.1 80)"), "#151619");
    }

    #[test]
    fn joined_scripts_name_their_font_between_digits_and_latin() {
        assert_eq!(words("Pot <4K>"), "Pot &lt;4K&gt;");
        assert_eq!(
            words("پات 4K"),
            r#"<tspan font-family="Noto Sans Arabic">پات</tspan> 4K"#
        );
        assert_eq!(words("पॉट").matches("Devanagari").count(), 1);
        // A word with a joiner stays one run.
        assert_eq!(words("می\u{200c}شود").matches("<tspan").count(), 1);
        // Before the word, digits need the word's font to lay out the line.
        assert!(words("4K पॉट").starts_with(r#"<tspan font-family="Noto Sans Devanagari""#));
        // With its digits unseen, a line shows exactly the word.
        let ink = |text: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40"><text x="4" y="28" font-family="Manrope" font-size="20" font-weight="700">{text}</text></svg>"#
            );
            rasterize(&svg, 1.0).unwrap().data().to_vec()
        };
        for word in ["पॉट", "পট"] {
            let line = words(&format!("{word} 4"));
            let unseen = line.replace(" 4", r#"<tspan fill-opacity="0"> 4</tspan>"#);
            assert_eq!(ink(&unseen), ink(&words(word)), "{word}");
        }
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
