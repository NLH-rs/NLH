//! A fixed social viewport of the browser replay's stage: paper, seigaiha,
//! superellipse rail, velvet, seat plates and the same four-suit deck.
use std::{f64::consts::TAU, fmt::Write};

use crate::{
    config::{Avatars, Color, RoomAvatars, RoomConfig, RoomPrints, Table},
    history::{DetailSeat, HandDetail},
    poker::{MAX_SEATS, engine::LoggedKind},
};

use super::{
    Language as Lang, Layout, Presentation,
    art::{BRAND, escape, readable_on, short, words},
    avatar,
    replay::{Event, Frame},
};

pub(super) const PAPER: &str = "#fff8e7";
const GOLD: &str = "#ffcb42";
pub(super) const WIN: &str = "#8be2a3";
pub(super) const INK: &str = "#151619";

#[derive(Clone, Copy)]
pub(super) struct Stage {
    pub(super) layout: Layout,
    pub(super) size: (u32, u32),
    pub(super) cx: i32,
    pub(super) cy: i32,
    radii: (f64, f64),
    outline: Outline,
    pub(super) board_card: i32,
}

impl Stage {
    fn new(layout: Layout, table: Table) -> Self {
        let size = layout.dimensions();
        let (cy, radii, board_card) = match layout {
            Layout::Landscape => (302, (477.0, 185.0), 64),
            Layout::Portrait => (592, (263.0, 420.0), 54),
        };
        Self {
            layout,
            size,
            cx: size.0 as i32 / 2,
            cy,
            radii,
            outline: Outline::of(table, layout),
            board_card,
        }
    }

    /// The stage of a video: 16:9 or 9:16, with larger community cards.
    pub(super) fn broadcast(layout: Layout, table: Table) -> Self {
        let still = Self::new(layout, table);
        match layout {
            // Rounder than the still table: the camera sees it at an angle.
            Layout::Landscape => Self {
                size: (1200, 675),
                radii: (477.0, 245.0),
                board_card: 70,
                ..still
            },
            Layout::Portrait => Self {
                radii: (263.0, 480.0),
                board_card: 60,
                ..still
            },
        }
    }

    /// Half the size of the table with its rail and shadow.
    pub(super) fn reach(self) -> (f32, f32) {
        (self.radii.0 as f32 + 60.0, self.radii.1 as f32 + 60.0)
    }

    /// Half the size of the cloth.
    pub(super) fn cloth(self) -> (f32, f32) {
        (self.radii.0 as f32, self.radii.1 as f32)
    }

    pub(super) fn portrait(self) -> bool {
        matches!(self.layout, Layout::Portrait)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct HandStyle<'a> {
    four_color: bool,
    felt: [&'a str; 3],
    /// Highlight, middle and edge.
    rail: [&'a str; 3],
    stitch: &'a str,
    lip: &'a str,
    line: &'a str,
    face: &'a str,
    suits: [&'a str; 2],
    pub(super) chip: &'a str,
    pub(super) bg: &'a str,
    ink: &'a str,
    pub(super) foreground: &'a str,
    pub(super) accent: &'a str,
    back: &'a str,
    prints: [Option<&'a str>; 3],
    pub(super) avatars: &'a RoomAvatars,
    pub(super) avatar_shape: Avatars,
    pub(super) table: Table,
    pub(super) room: &'a str,
    site: Option<&'a str>,
    referral: Option<u64>,
    pub(super) layout: Layout,
}

impl Default for HandStyle<'_> {
    fn default() -> Self {
        Self::new(None, None, false, None, None)
    }
}

impl<'a> HandStyle<'a> {
    pub(crate) fn new(
        theme: Option<&str>,
        felt: Option<&str>,
        four_color: bool,
        accent: Option<&'a str>,
        room: Option<&'a RoomConfig>,
    ) -> Self {
        let config = room.map(|r| &r.theme);
        let light = theme.or_else(|| config.and_then(|c| c.default.as_deref())) == Some("light");
        let selected = felt.or_else(|| config.and_then(|c| c.felt.as_deref()));
        let colors = config.map(|c| if light { &c.light } else { &c.dark });
        let color = |key| colors.and_then(|map| map.get(key)).map(Color::as_str);
        let felt_color = |key| {
            color(key).or_else(|| {
                config
                    .and_then(|c| c.light.get(key).or_else(|| c.dark.get(key)))
                    .map(Color::as_str)
            })
        };
        let emerald = ["#138c70", "#076c59", "#043f39"];
        let felt = match selected {
            Some("sapphire") => ["#2f73bb", "#1c4f8c", "#10305a"],
            Some("burgundy") => ["#9b3445", "#722130", "#45121c"],
            Some("graphite") => ["#545d6d", "#3a404c", "#22262e"],
            Some("room") => {
                let keys = ["felt_hi", "felt_mid", "felt_lo"];
                std::array::from_fn(|i| felt_color(keys[i]).unwrap_or(emerald[i]))
            }
            _ => emerald,
        };
        Self {
            four_color,
            felt,
            rail: [
                color("rail_hi").unwrap_or("#414757"),
                color("rail").unwrap_or("#262b39"),
                color("rail_edge").unwrap_or("#191c27"),
            ],
            stitch: color("rail_stitch").unwrap_or("#f7d8a1"),
            lip: color("rail_lip").unwrap_or("#e8bc72"),
            line: color("felt_line").unwrap_or("#fff7dc"),
            face: color("card_face").unwrap_or(if light { "#ffffff" } else { "#fbf8f1" }),
            suits: [
                color("suit_black").unwrap_or("#15151a"),
                color("suit_red").unwrap_or("#c8212f"),
            ],
            chip: color("chip").unwrap_or("#cb414a"),
            bg: color("bg").unwrap_or(if light { "#f5f3eb" } else { "#17171b" }),
            ink: color("ink").unwrap_or(INK),
            foreground: color("text").unwrap_or(if light { "#17171b" } else { PAPER }),
            accent: accent.or_else(|| color("accent")).unwrap_or(GOLD),
            back: color("card_back").unwrap_or(if selected == Some("burgundy") {
                "#2155be"
            } else {
                "#d93839"
            }),
            prints: room.map_or([None; 3], |r| {
                let RoomPrints {
                    logo,
                    table,
                    card_back,
                } = &r.prints;
                [logo.as_deref(), table.as_deref(), card_back.as_deref()]
            }),
            avatars: room.map_or_else(|| RoomAvatars::stock(), RoomConfig::portraits),
            avatar_shape: room.map(|r| r.layout.avatars).unwrap_or_default(),
            table: room.map(|r| r.layout.table).unwrap_or_default(),
            room: room.map_or("NLH", |r| &r.name),
            site: room.and_then(|r| r.website.as_deref()),
            referral: None,
            layout: Layout::Landscape,
        }
    }

    /// Whose invitation the printed link carries.
    pub(crate) fn with_referral(self, referral: Option<u64>) -> Self {
        Self { referral, ..self }
    }

    /// The link to type: the site, and the inviting player's number.
    pub(super) fn link(&self) -> Option<String> {
        let site = short(self.site.filter(|site| !site.is_empty())?, 64);
        Some(match self.referral {
            Some(number) => format!("{site}?{number}"),
            None => site,
        })
    }

    pub(crate) fn with_layout(self, layout: Layout) -> Self {
        Self { layout, ..self }
    }

    pub(crate) fn with_brand(self, name: Option<&'a str>, fallback_site: Option<&'a str>) -> Self {
        Self {
            room: name.unwrap_or(self.room),
            site: self.site.or(fallback_site),
            ..self
        }
    }
}

pub(crate) fn valid_accent(value: &str) -> bool {
    value.len() == 7
        && value
            .strip_prefix('#')
            .is_some_and(|rgb| rgb.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn text(
    svg: &mut String,
    x: i32,
    y: i32,
    size: u32,
    color: &str,
    align: &str,
    value: &str,
) {
    let value = words(value);
    let color = escape(color);
    let _ = write!(
        svg,
        r#"<text x="{x}" y="{y}" fill="{color}" font-size="{size}" font-weight="700" text-anchor="{align}">{value}</text>"#
    );
}

/// The outline of the table, as in the web client's js/poker/geometry.js.
#[derive(Clone, Copy)]
enum Outline {
    /// A superellipse with this exponent.
    Round(f64),
    /// An octagon whose corners lose this share of the short radius.
    Cut(f64),
}

impl Outline {
    fn of(table: Table, layout: Layout) -> Self {
        match (table, layout) {
            (Table::Racetrack, Layout::Landscape) => Self::Round(3.8),
            (Table::Racetrack, Layout::Portrait) => Self::Round(3.4),
            (Table::Oval, _) => Self::Round(2.3),
            (Table::Octagon, _) => Self::Cut(0.5),
        }
    }

    /// The point in the direction of angle `t`, from the centre.
    fn point(self, rx: f64, ry: f64, t: f64) -> (f64, f64) {
        let (s, c) = t.sin_cos();
        match self {
            Self::Round(n) => {
                let round = |v: f64| v.signum() * v.abs().powf(2.0 / n);
                (rx * round(c), ry * round(s))
            }
            Self::Cut(cut) => {
                let corner = cut * rx.min(ry);
                let edge = (c.abs() * rx + s.abs() * ry) / (rx + ry - corner);
                let reach = c.abs().max(s.abs()).max(edge);
                (rx * c / reach, ry * s / reach)
            }
        }
    }

    fn path(self, rx: f64, ry: f64) -> String {
        let points: Vec<_> = match self {
            Self::Round(_) => (0..96)
                .map(|i| self.point(rx, ry, f64::from(i) * TAU / 96.0))
                .collect(),
            Self::Cut(cut) => {
                let corner = cut * rx.min(ry);
                let (x, y) = (rx - corner, ry - corner);
                vec![
                    (rx, y),
                    (x, ry),
                    (-x, ry),
                    (-rx, y),
                    (-rx, -y),
                    (-x, -ry),
                    (x, -ry),
                    (rx, -y),
                ]
            }
        };
        let mut d = String::new();
        for (i, (x, y)) in points.into_iter().enumerate() {
            let cmd = if i == 0 { 'M' } else { 'L' };
            let _ = write!(d, "{cmd}{x:.1} {y:.1}");
        }
        d.push('Z');
        d
    }
}

/// Seat centres at equal arc lengths on the rail, clockwise from the bottom.
pub(super) fn positions(stage: Stage, count: usize) -> impl Iterator<Item = (i32, i32)> {
    let mut outline = Vec::with_capacity(193);
    let (rx, ry) = stage.radii;
    for i in 0..=192 {
        let angle = TAU / 4.0 + f64::from(i) * TAU / 192.0;
        let (x, y) = stage.outline.point(rx, ry, angle);
        let distance = outline
            .last()
            .map_or(0.0, |&(px, py, d): &(f64, f64, f64)| {
                d + (x - px).hypot(y - py)
            });
        outline.push((x, y, distance));
    }
    let length = outline[192].2;
    (0..count).map(move |i| {
        let d = length * i as f64 / count as f64;
        let b = outline.partition_point(|p| p.2 < d).max(1);
        let (x, y, a) = outline[b - 1];
        let (x2, y2, b) = outline[b];
        let f = (d - a) / (b - a);
        (
            (x + (x2 - x) * f).round() as i32,
            (y + (y2 - y) * f).round() as i32,
        )
    })
}

/// Definitions the cards, plates and marks refer to.
pub(super) fn defs(style: HandStyle<'_>) -> String {
    let [logo, _, card_back] = style.prints.map(|image| image.map(escape));
    let brand = logo.as_deref().map_or_else(
        || BRAND.to_owned(),
        |logo| image(logo, 64, 64, "xMidYMid meet"),
    );
    let back_art = card_back
        .as_deref()
        .map(|art| {
            format!(
                r##"<clipPath id="card-clip"><rect width="64" height="90" rx="8"/></clipPath><g id="back-art" clip-path="url(#card-clip)">{}</g>"##,
                image(art, 64, 90, "xMidYMid slice")
            )
        })
        .unwrap_or_default();
    let back = escape(style.back);
    let ink = escape(style.ink);
    format!(
        r##"<linearGradient id="plate" x2="0" y2="1"><stop stop-color="#29262a"/><stop offset="1" stop-color="{ink}"/></linearGradient>
      <pattern id="back" width="4" height="4" patternUnits="userSpaceOnUse">
        <path fill="{back}" d="M0 0h4v4H0z"/><path d="M-1 1l2-2M0 4l4-4m-1 5 2-2" stroke="#fff" opacity=".27"/>
      </pattern>
      <path id="club" d="M32 4a11 11 0 0 1 7 20 12 12 0 1 1-3 17q1 11 9 14H19q8-3 9-14a12 12 0 1 1-3-17A11 11 0 0 1 32 4Z"/>
      <path id="diamond" d="M32 3 54 32 32 61 10 32Z"/>
      <path id="heart" d="M32 58 9 34C-8 16 16-3 32 15 48-3 72 16 55 34Z"/>
      <path id="spade" d="M32 3C22 16 5 24 5 38c0 15 17 17 24 7q-2 11-10 15h26q-8-4-10-15c7 10 24 8 24-7C59 24 42 16 32 3Z"/>
      <g id="brand">{brand}</g>{back_art}"##
    )
}

fn background(svg: &mut String, style: HandStyle<'_>, stage: Stage) {
    let bg = escape(style.bg);
    let (width, height) = stage.size;
    let _ = write!(
        svg,
        r#"<defs>{}</defs><rect width="{width}" height="{height}" fill="{bg}"/><rect width="{width}" height="{height}" fill="url(#paper)"/>"#,
        paper(style)
    );
    furniture(svg, style, stage);
}

/// The pattern of the floor.
pub(super) fn paper(style: HandStyle<'_>) -> String {
    let foreground = escape(style.foreground);
    format!(
        r##"<path id="waves" d="M-32 0a32 32 0 0 1 64 0M-26 0a26 26 0 0 1 52 0M-20 0a20 20 0 0 1 40 0M-14 0a14 14 0 0 1 28 0M-8 0a8 8 0 0 1 16 0"/>
      <pattern id="paper" width="64" height="32" patternUnits="userSpaceOnUse">
        <g fill="none" stroke="{foreground}" stroke-width="1.5" opacity=".065">
          <use href="#waves" xlink:href="#waves" x="32" y="32"/><use href="#waves" xlink:href="#waves" y="16"/><use href="#waves" xlink:href="#waves" x="64" y="16"/>
        </g>
      </pattern>"##
    )
}

/// The table itself, with nothing around it.
pub(super) fn furniture(svg: &mut String, style: HandStyle<'_>, stage: Stage) {
    let (rx, ry) = stage.radii;
    let path = |rx, ry| stage.outline.path(rx, ry);
    let outer = path(rx + 18.0, ry + 11.0);
    let inner = path(rx - 15.0, ry - 22.0);
    let welt = path(rx + 35.0, ry + 28.0);
    let stitch = path(rx + 26.0, ry + 19.0);
    let [hi, mid, lo] = style.felt.map(escape);
    let [rail_hi, rail, edge] = style.rail.map(escape);
    let print = style.prints[1].map(escape);
    // The room's own print takes the place of the line on the cloth.
    let line = match &print {
        Some(print) => {
            let (w, h) = ((rx - 15.0) * 2.0, (ry - 22.0) * 2.0);
            let (x, y) = (-w / 2.0, -h / 2.0);
            format!(
                r##"<clipPath id="felt-clip"><path d="{inner}"/></clipPath><g clip-path="url(#felt-clip)"><image x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" preserveAspectRatio="none" xlink:href="{print}"/></g>"##
            )
        }
        None => format!(
            r#"<path d="{}" fill="none" stroke="{}" stroke-opacity=".33" stroke-width="1.25"/>"#,
            path((rx - 15.0) * 0.8, (ry - 22.0) * 0.74),
            escape(style.line)
        ),
    };
    let (cx, cy) = (stage.cx, stage.cy);
    let _ = write!(
        svg,
        r##"<defs>
      <pattern id="nap" width="9" height="8" patternUnits="userSpaceOnUse">
        <path fill="#000" opacity=".22" d="M0 2h1v1H0zm4 3h1v1H4zm4 3h1v1H8z"/>
        <path fill="#fff" opacity=".19" d="M2 0h1v1H2zm4 2h1v1H6zm-4 5h1v1H2z"/>
      </pattern>
      <radialGradient id="velvet" cx="50%" cy="45%" r="65%"><stop stop-color="{hi}"/><stop offset=".7" stop-color="{mid}"/><stop offset="1" stop-color="{lo}"/></radialGradient>
      <linearGradient id="rail" x2="0" y2="1"><stop stop-color="{rail_hi}"/><stop offset=".38" stop-color="{rail}"/><stop offset="1" stop-color="{edge}"/></linearGradient>
      <linearGradient id="bevel" x2="0" y2="1"><stop stop-color="#fff2d9" stop-opacity=".64"/><stop offset="1" stop-color="#0b0d15"/></linearGradient>
      {shared}
    </defs>
    <g transform="translate({cx} {cy})">
      <path d="{outer}" fill="#10101b" stroke="#10101b" stroke-width="46" opacity=".43" transform="translate(0 8)"/>
      <path d="{outer}" fill="url(#rail)" stroke="#100f15" stroke-width="43"/>
      <path d="{outer}" fill="url(#rail)" stroke="url(#rail)" stroke-width="38"/>
      <path d="{outer}" fill="none" stroke="url(#nap)" stroke-width="38" opacity=".45"/>
      <path d="{welt}" fill="none" stroke="url(#bevel)" stroke-width="2"/>
      <path d="{stitch}" fill="none" stroke="{stitch_color}" stroke-width="1.15" stroke-dasharray="3 4" stroke-linecap="round" opacity=".75"/>
      <path d="{inner}" fill="url(#velvet)" stroke="#0b1018" stroke-width="4"/>
      <path d="{inner}" fill="url(#nap)" stroke="{lip}" stroke-opacity=".65" stroke-width="1.6"/>
      {line}
    </g>"##,
        shared = defs(style),
        stitch_color = escape(style.stitch),
        lip = escape(style.lip),
    );
}

fn image(uri: &str, width: u32, height: u32, fit: &str) -> String {
    format!(
        r#"<image width="{width}" height="{height}" preserveAspectRatio="{fit}" xlink:href="{uri}"/>"#
    )
}

pub(super) fn card(
    svg: &mut String,
    x: i32,
    y: i32,
    width: i32,
    value: Option<u8>,
    style: HandStyle<'_>,
    win: bool,
) {
    let scale = f64::from(width) / 64.0;
    let lift = if win { width / 12 } else { 0 };
    let y = y - lift;
    let _ = write!(
        svg,
        r#"<g transform="translate({x} {y}) scale({scale:.4})">"#
    );
    let face = escape(style.face);
    let [black, red] = style.suits.map(escape);
    let _ = write!(
        svg,
        r##"<rect width="64" height="90" y="3" rx="8" fill="#151619" opacity=".52"/>"##
    );
    if win {
        let _ = write!(
            svg,
            r#"<rect x="-3" y="-3" width="70" height="96" rx="10" fill="{WIN}"/>"#
        );
    }
    match value {
        Some(c) if c < 52 => {
            let rank = [
                "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K", "A",
            ][usize::from(c % 13)];
            let (suit, color) = match c / 13 {
                0 => ("club", if style.four_color { "#1d7a3a" } else { &black }),
                1 => ("diamond", if style.four_color { "#1f5fc4" } else { &red }),
                2 => ("heart", red.as_str()),
                _ => ("spade", black.as_str()),
            };
            let _ = write!(
                svg,
                r##"<rect width="64" height="90" rx="8" fill="{face}"/>
              <use href="#{suit}" xlink:href="#{suit}" fill="{color}" transform="translate(11 35) scale(.23)"/>
              <use href="#{suit}" xlink:href="#{suit}" fill="{color}" transform="translate(26 50) scale(.52)"/>"##
            );
            text(svg, 6, 32, 32, color, "start", rank);
        }
        _ if style.prints[2].is_some() => {
            svg.push_str(r##"<use href="#back-art" xlink:href="#back-art"/>"##);
        }
        _ => {
            let _ = write!(
                svg,
                r##"<rect width="64" height="90" rx="8" fill="url(#back)"/>
              <use href="#brand" xlink:href="#brand" transform="translate(12 25) scale(.625)"/>"##
            );
        }
    }
    svg.push_str("</g>");
}

pub(super) fn amount(n: u64) -> String {
    const UNITS: [(u64, &str); 6] = [
        (1_000_000_000_000_000_000, "E"),
        (1_000_000_000_000_000, "P"),
        (1_000_000_000_000, "T"),
        (1_000_000_000, "B"),
        (1_000_000, "M"),
        (1_000, "K"),
    ];
    for (unit, suffix) in UNITS {
        if n >= unit {
            let tenths = n / (unit / 10);
            return if tenths.is_multiple_of(10) {
                format!("{}{suffix}", tenths / 10)
            } else {
                format!("{}.{:01}{suffix}", tenths / 10, tenths % 10)
            };
        }
    }
    n.to_string()
}

pub(super) fn name<'a>(seat: &'a DetailSeat, players: &[Presentation<'a>; MAX_SEATS]) -> &'a str {
    players
        .get(seat.seat)
        .and_then(|p| p.name)
        .or(seat.agent_alias.as_deref())
        .unwrap_or(&seat.name)
}

/// What already lies on the middle of the cloth.
#[derive(Clone, Copy)]
pub(super) enum Middle {
    Empty,
    Pot,
    Board,
}

/// One centred line printed on the cloth: capitals, `spacing` em apart.
struct Print {
    text: String,
    size: f64,
    spacing: f64,
    heavy: bool,
}

impl Print {
    /// Shrinks the line to `width` when it would be longer.
    fn new(text: &str, size: f64, spacing: f64, heavy: bool, width: f64) -> Self {
        let text = text.to_uppercase();
        // Bold Manrope capitals average about .7 em a character.
        let ems = text.chars().count().max(1) as f64 * (0.7 + spacing);
        Self {
            text,
            size: size.min(width / ems),
            spacing,
            heavy,
        }
    }

    fn draw(&self, svg: &mut String, cx: f64, top: f64) {
        let size = self.size;
        let spacing = size * self.spacing;
        // Centre the capitals (.72 em tall) in the line, and the ink rather
        // than the gap that follows the last letter.
        let y = top + size * 0.86;
        let x = cx + spacing / 2.0;
        // The bundled bold is lighter than the browser's headline face.
        let stroke = if self.heavy { size * 0.055 } else { 0.0 };
        let text = words(&self.text);
        let _ = write!(
            svg,
            r##"<text x="{x:.1}" y="{y:.1}" fill="#fff" stroke="#fff" stroke-width="{stroke:.2}" stroke-linejoin="round" font-size="{size:.1}" font-weight="700" letter-spacing="{spacing:.2}" text-anchor="middle">{text}</text>"##
        );
    }
}

/// The room's brand printed on the cloth, in the proportions of the live table
/// (`.felt-brand` in the web client's css/table.css): mark, name, site and the
/// engine credit. It is centred on an empty table and otherwise keeps clear of
/// the pot and the board, so the room can always be read.
pub(super) fn felt_brand(
    svg: &mut String,
    stage: Stage,
    style: HandStyle<'_>,
    lang: Lang,
    middle: Middle,
) {
    // The live table's `--u` and the width that is free between the seats.
    let (unit, width) = match (stage.layout, middle) {
        (Layout::Landscape, _) => (11.0, 520.0),
        (Layout::Portrait, Middle::Board) => (15.0, 330.0),
        (Layout::Portrait, _) => (17.0, 330.0),
    };
    let gap = 0.45 * unit;
    // Only the name and site fit between a landscape board and the felt line.
    let full = stage.portrait() || !matches!(middle, Middle::Board);
    let mark = if full { 6.4 * unit } else { 0.0 };
    let mut lines = vec![Print::new(
        &short(style.room, 26),
        3.2 * unit,
        0.0,
        true,
        width,
    )];
    // A room named after its domain needs no second line.
    let named = |site: &&str| !site.is_empty() && !site.eq_ignore_ascii_case(style.room.trim());
    if let Some(site) = style.site.filter(named) {
        lines.push(Print::new(
            &short(site, 58),
            1.35 * unit,
            0.14,
            false,
            width,
        ));
    }
    if full && !style.room.trim().eq_ignore_ascii_case("NLH") {
        lines.push(Print::new(&lang.credit, unit, 0.3, false, width));
    }
    let height = mark + lines.iter().map(|line| gap + line.size).sum::<f64>();
    let cx = f64::from(stage.cx);
    let mut top = f64::from(stage.cy)
        + match (stage.layout, middle) {
            (_, Middle::Empty) => -height / 2.0,
            (Layout::Landscape, Middle::Pot) => -42.0,
            (Layout::Landscape, Middle::Board) => 57.0,
            (Layout::Portrait, Middle::Pot) => -28.0,
            (Layout::Portrait, Middle::Board) => 66.0,
        };
    svg.push_str(r#"<g id="felt-brand" opacity=".26">"#);
    if full {
        let x = cx - mark / 2.0;
        let scale = mark / 64.0;
        let _ = write!(
            svg,
            r##"<use href="#brand" xlink:href="#brand" transform="translate({x:.1} {top:.1}) scale({scale:.4})"/>"##
        );
        top += mark + gap;
    }
    for line in lines {
        line.draw(svg, cx, top);
        top += line.size + gap;
    }
    svg.push_str("</g>");
}

struct Scene<'a> {
    hand: &'a HandDetail,
    frame: Frame<'a>,
    lang: Lang,
    style: HandStyle<'a>,
    stage: Stage,
    players: &'a [Presentation<'a>; MAX_SEATS],
}

impl Scene<'_> {
    fn seat(&self, svg: &mut String, seat: &DetailSeat, x: i32, y: i32) {
        let Some(st) = self.frame.seats.get(seat.seat).copied().flatten() else {
            return;
        };
        let result = matches!(self.frame.event, Event::Result);
        let won = self
            .hand
            .summary
            .winners
            .iter()
            .find(|winner| winner.player == seat.player)
            .filter(|_| result);
        let best = self
            .hand
            .pots
            .iter()
            .flat_map(|p| &p.winners)
            .find(|w| w.seat == seat.seat)
            .and_then(|w| w.best)
            .filter(|_| result);
        let current = matches!(self.frame.event, Event::Action(a) if a.seat == seat.seat);
        let display = name(seat, self.players);
        let title = escape(display);
        let opacity = if st.folded && !current { ".62" } else { "1" };
        let accent = escape(self.style.accent);
        let outline = if won.is_some() {
            WIN
        } else if current {
            &accent
        } else {
            "#736763"
        };
        let border = if won.is_some() || current { 3 } else { 1 };
        let _ = write!(
            svg,
            r#"<g transform="translate({x} {y})" opacity="{opacity}"><title>{title}</title>"#
        );
        let seen = self.frame.cards(self.hand, seat);
        if seen.is_some() || !st.folded {
            for i in 0..2 {
                let value = seen.map(|cards| cards[i]);
                let win = value.is_some_and(|v| best.is_some_and(|b| b.contains(&v)));
                card(svg, 5 + i as i32 * 39, -54, 36, value, self.style, win);
            }
        }
        let badge = won.map(|w| format!("+{}", amount(w.amount))).or_else(|| {
            st.last
                .filter(|_| current || st.folded)
                .map(|kind| self.lang.action(kind).to_owned())
        });
        let fill = if won.is_some() {
            WIN
        } else if current {
            &accent
        } else {
            PAPER
        };
        seat_badges(svg, self.hand.button == seat.seat, badge.as_deref(), fill);
        let _ = write!(
            svg,
            r##"<rect x="-84" y="8" width="168" height="50" rx="10" fill="#151619" opacity=".52" transform="translate(0 3)"/>
            <rect x="-84" y="8" width="168" height="50" rx="10" fill="url(#plate)" stroke="{outline}" stroke-width="{border}"/>"##
        );
        if let Some(uri) = self.players[seat.seat].avatar {
            let uri = escape(uri);
            let id = seat.seat;
            let outline = self.style.avatar_shape.outline(false);
            let _ = write!(
                svg,
                r##"<clipPath id="avatar-{id}"><path d="{outline}" transform="translate(-79 14) scale(.594)"/></clipPath>
                <path d="{outline}" transform="translate(-79 14) scale(.594)" fill="#fff8e7"/><image x="-78" y="15" width="36" height="36" preserveAspectRatio="xMidYMid meet" xlink:href="{uri}" clip-path="url(#avatar-{id})"/>"##
            );
        } else {
            svg.push_str(r#"<g transform="translate(-79 14) scale(.594)">"#);
            avatar::draw(
                svg,
                &seat.player.to_string(),
                seat.agent_only,
                self.style.avatars,
                self.style.avatar_shape,
            );
            svg.push_str("</g>");
        }
        let label = short(display, 18);
        let label_size = (170 / label.chars().count().max(1) as u32).clamp(10, 14);
        text(svg, -36, 28, label_size, PAPER, "start", &label);
        text(svg, -36, 48, 18, PAPER, "start", &amount(st.stack));
        if st.bet != 0 {
            let stage = self.stage;
            let dx = x - stage.cx;
            let (bet_x, bet_y) = match stage.layout {
                Layout::Portrait if dx.abs() > 128 => (0, 80),
                Layout::Landscape if dx.abs() > 310 => (-dx.signum() * 119, 32),
                _ => (-45, if y < stage.cy { 79 } else { -51 }),
            };
            let _ = write!(
                svg,
                r##"<g transform="translate({bet_x} {bet_y})"><rect x="-29" y="-12" width="58" height="24" rx="12" fill="#151619"/>
              <circle cx="-17" cy="0" r="7" fill="{chip}" stroke="#fff8e7" stroke-width="1.4" stroke-dasharray="3 2"/>"##,
                chip = escape(self.style.chip)
            );
            text(svg, 6, 5, 13, PAPER, "middle", &amount(st.bet));
            svg.push_str("</g>");
        }
        svg.push_str("</g>");
    }
}

fn seat_badges(svg: &mut String, dealer: bool, label: Option<&str>, fill: &str) {
    // Fit the badges in the lane left of the hole cards, above the plate.
    // Putting them on a common baseline keeps the dealer chip visible even
    // when the acting player is also the button.
    const LEFT: i32 = -82;
    const TOP: i32 = -33;
    const HEIGHT: i32 = 22;
    const GAP: i32 = 6;
    const RIGHT: i32 = 0;
    let cy = TOP + HEIGHT / 2;
    if dealer {
        let radius = HEIGHT / 2 - 1;
        let cx = LEFT + HEIGHT / 2;
        let _ = write!(
            svg,
            r##"<circle cx="{cx}" cy="{cy}" r="{radius}" fill="{PAPER}" stroke="{INK}" stroke-width="2"/>"##
        );
        text(svg, cx, cy + 5, 13, INK, "middle", "D");
    }
    if let Some(label) = label {
        let x = if dealer { LEFT + HEIGHT + GAP } else { LEFT };
        let chars = label.chars().count().max(1) as i32;
        let width = (chars * 8 + 16).clamp(38, RIGHT - x);
        let size = ((width - 8) * 3 / (chars * 2)).clamp(10, 13) as u32;
        let _ = write!(
            svg,
            r#"<rect x="{x}" y="{TOP}" width="{width}" height="{HEIGHT}" rx="11" fill="{fill}"/>"#
        );
        text(
            svg,
            x + width / 2,
            cy + 4,
            size,
            readable_on(fill),
            "middle",
            label,
        );
    }
}

pub(crate) fn hand(
    hand: &HandDetail,
    frame: Frame<'_>,
    lang: Lang,
    style: HandStyle<'_>,
    players: &[Presentation<'_>; MAX_SEATS],
) -> String {
    let stage = Stage::new(style.layout, style.table);
    let (width, height) = stage.size;
    let (cx, cy) = (stage.cx, stage.cy);
    let scene = Scene {
        hand,
        frame,
        lang,
        style,
        stage,
        players,
    };
    let summary = &hand.summary;
    let label = match frame.event {
        Event::Runout => lang.action(LoggedKind::AllIn),
        Event::Result => &lang.result,
        _ => lang.street(frame.street),
    };
    let title = format!("{} · {label}", lang.hand(summary.hand_number));
    let title = escape(&title);
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img"><title>{title}</title>"#
    );
    background(&mut svg, style, stage);
    svg.push_str(r#"<g font-family="Manrope, sans-serif">"#);
    svg.push_str(
        r##"<use href="#brand" xlink:href="#brand" transform="translate(32 17) scale(.5625)"/>"##,
    );
    text(
        &mut svg,
        78,
        42,
        20,
        style.foreground,
        "start",
        &short(style.room, 25),
    );
    text(
        &mut svg,
        width as i32 - 36,
        42,
        20,
        style.foreground,
        "end",
        &lang.pair(label, " · ", &format!("#{}", summary.hand_number)),
    );

    let best: Vec<_> = if matches!(frame.event, Event::Result) {
        hand.pots
            .iter()
            .flat_map(|p| &p.winners)
            .filter_map(|w| w.best)
            .flatten()
            .collect()
    } else {
        Vec::new()
    };
    let pot = if matches!(frame.event, Event::Result) {
        summary.pot
    } else {
        frame.pot
    };
    let middle = if !frame.board.is_empty() {
        Middle::Board
    } else if pot != 0 {
        Middle::Pot
    } else {
        Middle::Empty
    };
    felt_brand(&mut svg, stage, style, lang, middle);
    let card_w = stage.board_card;
    let card_h = card_w * 90 / 64;
    let board_y = cy - card_h / 2 + 8;
    if pot != 0 {
        let pot_x = cx - 70;
        let pot_y = board_y - 45;
        let fill = escape(style.accent);
        let _ = write!(
            svg,
            r#"<rect x="{pot_x}" y="{pot_y}" width="140" height="34" rx="11" fill="{fill}"/>"#
        );
        text(
            &mut svg,
            cx,
            pot_y + 23,
            18,
            readable_on(style.accent),
            "middle",
            &lang.figure(&lang.pot, &amount(pot)),
        );
    }
    let gap = card_w / 8;
    let start = cx - (5 * card_w + 4 * gap) / 2;
    for i in 0..5 {
        let x = start + (card_w + gap) * i;
        if let Some(&c) = frame.board.get(i as usize) {
            card(
                &mut svg,
                x,
                board_y,
                card_w,
                Some(c),
                style,
                best.contains(&c),
            );
        } else if !frame.board.is_empty() {
            let _ = write!(
                svg,
                r#"<rect x="{x}" y="{board_y}" width="{card_w}" height="{card_h}" rx="8" fill="none" stroke="{PAPER}" stroke-opacity=".28" stroke-dasharray="4 3"/>"#
            );
        }
    }
    let mut seats: Vec<_> = hand.seats.iter().take(MAX_SEATS).collect();
    seats.sort_by_key(|seat| seat.seat);
    for (seat, (x, y)) in seats.iter().zip(positions(stage, seats.len())) {
        scene.seat(&mut svg, seat, x + cx, y + cy);
    }
    let footer = height as i32 - 28;
    text(
        &mut svg,
        36,
        footer,
        16,
        style.foreground,
        "start",
        &format!(
            "{}/{} {}",
            amount(summary.small_blind),
            amount(summary.big_blind),
            short(&summary.asset, 12)
        ),
    );
    if let Some(link) = style.link() {
        text(
            &mut svg,
            width as i32 - 36,
            footer,
            20,
            style.foreground,
            "end",
            &link,
        );
    }
    svg.push_str("</g></svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brand(layout: Layout, middle: Middle, name: &str, site: &str) -> String {
        let style = HandStyle::default().with_brand(Some(name), Some(site));
        let mut svg = String::new();
        felt_brand(
            &mut svg,
            Stage::new(layout, Table::default()),
            style,
            Lang::default(),
            middle,
        );
        svg
    }

    fn numbers(svg: &str, attribute: &str) -> Vec<f64> {
        svg.split(&format!(" {attribute}=\""))
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap().parse().unwrap())
            .collect()
    }

    #[test]
    fn a_table_is_drawn_with_the_rooms_outline_and_art() {
        let draw = |style: HandStyle<'_>| {
            let mut svg = String::new();
            background(&mut svg, style, Stage::new(Layout::Landscape, style.table));
            card(&mut svg, 0, 0, 36, None, style, false);
            svg
        };
        let stock = draw(HandStyle::default());
        assert!(stock.contains(BRAND) && !stock.contains("<image"));

        let art = |name: &str| Some(format!("data:image/png;base64,{name}").into());
        let mut room = RoomConfig::default();
        room.layout.table = Table::Octagon;
        room.prints = RoomPrints {
            logo: art("LOGO"),
            table: art("FELT"),
            card_back: art("BACK"),
        };
        let own = draw(HandStyle::new(None, None, false, None, Some(&room)));
        for image in ["LOGO", "FELT", "BACK"] {
            assert_eq!(
                own.matches(&format!("base64,{image}\"")).count(),
                1,
                "{image}"
            );
        }
        assert!(!own.contains(BRAND) && own.contains(r##"href="#back-art""##));
        // Eight corners instead of a sampled curve.
        let edge = Outline::Cut(0.5).path(477.0, 185.0);
        assert_eq!(edge.matches('L').count(), 7);
    }

    #[test]
    fn an_octagon_reaches_its_edges_and_loses_its_corners() {
        let outline = Outline::Cut(0.5);
        let (x, y) = outline.point(200.0, 100.0, 0.0);
        assert!((x - 200.0).abs() < 1e-9 && y.abs() < 1e-9);
        let (x, y) = outline.point(200.0, 100.0, 100f64.atan2(200.0));
        assert!(x + y <= 250.0 + 1e-9, "{x} {y}");
    }

    #[test]
    fn felt_brand_prints_a_domain_name_once() {
        let svg = brand(
            Layout::Landscape,
            Middle::Empty,
            "River.Example",
            "river.example",
        );
        assert_eq!(svg.matches("RIVER.EXAMPLE").count(), 1, "{svg}");
    }

    #[test]
    fn felt_brand_is_printed_in_the_middle_of_an_empty_table() {
        for layout in [Layout::Landscape, Layout::Portrait] {
            let stage = Stage::new(layout, Table::default());
            let svg = brand(layout, Middle::Empty, "River <Club>", "river.example");
            assert!(svg.contains(">RIVER &lt;CLUB&gt;</text>"), "{svg}");
            assert!(svg.contains(">RIVER.EXAMPLE</text>"), "{svg}");
            assert!(svg.contains(">POWERED BY NLH</text>"), "{svg}");
            let mark = svg.split("translate(").nth(1).unwrap();
            let top: f64 = mark
                .split([' ', ')'])
                .nth(1)
                .and_then(|y| y.parse().ok())
                .unwrap();
            let bottom = numbers(&svg, "y").pop().unwrap();
            let middle = (top + bottom) / 2.0;
            assert!(
                (middle - f64::from(stage.cy)).abs() < 3.0,
                "{middle}: {svg}"
            );
        }
        let engine = brand(Layout::Landscape, Middle::Empty, "NLH", "");
        assert_eq!(engine.matches("<text").count(), 1, "{engine}");
    }

    #[test]
    fn felt_brand_stays_clear_of_the_pot_board_and_felt_line() {
        let pot = brand(Layout::Landscape, Middle::Pot, "Club", "club.example");
        // The pot ends at y = 254.
        assert!(pot.contains(" 260.0) scale("), "{pot}");
        // The board ends at y = 355 and the felt line runs at y = 422.
        let board = brand(Layout::Landscape, Middle::Board, "Club", "club.example");
        assert!(!board.contains("#brand\""), "{board}");
        let sizes = numbers(&board, "font-size");
        let baselines = numbers(&board, "y");
        assert!(baselines[0] - sizes[0] * 0.72 > 357.0, "{board}");
        assert!(baselines[1] < 418.0, "{board}");
        // In portrait the whole lockup fits above the felt line at y = 886.
        let tall = brand(Layout::Portrait, Middle::Board, "Club", "club.example");
        assert!(numbers(&tall, "y").iter().all(|&y| y < 870.0), "{tall}");
    }

    #[test]
    fn long_brands_shrink_to_fit_between_the_seats() {
        let long = brand(
            Layout::Portrait,
            Middle::Pot,
            &"W".repeat(26),
            &"a".repeat(58),
        );
        let sizes = numbers(&long, "font-size");
        assert!(sizes[0] * 0.7 * 26.0 < 332.0, "{long}");
        assert!(sizes[1] * 0.84 * 58.0 < 335.0, "{long}");
    }
}
