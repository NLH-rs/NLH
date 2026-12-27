//! `[room]`: how the web client presents this poker room. Its name, copy and
//! links, its files (`room.assets`), artwork, fonts, layout and theme, served
//! as-is by `GET /v1/room`.
//!
//! The section is data, never code: images and fonts must be paths on this
//! server or `data:` images, colours are served as hex, and layout and theme
//! keys come from fixed lists. A client on any platform can therefore apply the
//! whole look without a CSS engine, and one that holds the keys of several rooms
//! can do so safely.

mod assets;
mod avatars;
mod color;
mod layout;
mod looks;
mod prints;
#[cfg(test)]
mod tests;
mod theme;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::Errs;

pub use assets::{ASSET_PREFIX, RoomAsset, RoomAssets};
pub use avatars::{Paint, RoomAvatars};
pub use color::Color;
pub use layout::{Avatars, RoomLayout, Table};
pub use prints::RoomPrints;
pub use theme::{FELTS, RoomTheme};

use theme::valid_family;

const MAX_NAME: usize = 24;
const MAX_TAGLINE: usize = 48;
const MAX_DESCRIPTION: usize = 280;
const MAX_LINKS: usize = 6;
const MAX_LINK_LABEL: usize = 32;
const MAX_URL: usize = 512;
const MAX_IMAGE: usize = 64 * 1024;
const MAX_FONTS: usize = 8;
const FONT_FILES: &[&str] = &[".woff2", ".ttf", ".otf"];

/// `[room]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomConfig {
    /// Initial lobby selection when both modes are available and no choice is saved.
    pub play_money_default: bool,
    /// The look the room starts from, one of `looks.json`; its other keys
    /// are laid over it. Unset: the built-in one.
    pub look: Option<String>,
    /// The room's name: page titles, the lobby, the centre of the felt.
    pub name: String,
    /// One short line under the name.
    pub tagline: String,
    /// A sentence or two for the welcome card and the page description.
    pub description: String,
    /// Directory of the room's images and fonts, relative to the
    /// configuration file; served under [`ASSET_PREFIX`].
    #[serde(skip_serializing)]
    pub assets: Option<PathBuf>,
    /// The files of `assets`, read by [`RoomConfig::load_assets`].
    #[serde(skip)]
    pub files: RoomAssets,
    /// Artwork embedded in exported pictures, read with `files`.
    #[serde(skip)]
    pub prints: RoomPrints,
    /// The room's logo: a path on this server (`/v1/room/assets/logo.svg`) or
    /// a `data:image/...` URI. Unset: the built-in mark.
    pub logo: Option<String>,
    /// Artwork that replaces the client's own.
    pub art: RoomArt,
    /// The parts of the players' portraits. Unset: those of the built-in look.
    pub avatars: Option<RoomAvatars>,
    /// Fonts the theme's font stacks may name.
    pub fonts: Vec<RoomFont>,
    /// Navigation, screens and the shape of the table.
    pub layout: RoomLayout,
    /// The site name shown on the felt (for example `poker.example.com`). Unset: the
    /// host the web client is served from.
    pub website: Option<String>,
    /// Links shown on the profile page (rules, support, community).
    pub links: Vec<RoomLink>,
    /// Language-specific copy; the base fields remain the fallback.
    pub locales: BTreeMap<String, RoomLocale>,
    /// Colours, fonts and the default theme and felt.
    pub theme: RoomTheme,
}

impl Default for RoomConfig {
    fn default() -> Self {
        Self {
            play_money_default: false,
            look: None,
            name: "NLH".into(),
            tagline: "No-Limit Hold'em".into(),
            description: "No-Limit Hold'em cash games and tournaments with play chips and crypto on many networks.".into(),
            assets: None,
            files: RoomAssets::default(),
            prints: RoomPrints::default(),
            logo: None,
            art: RoomArt::default(),
            avatars: None,
            fonts: Vec::new(),
            layout: RoomLayout::default(),
            website: None,
            links: Vec::new(),
            locales: BTreeMap::new(),
            theme: RoomTheme::default(),
        }
    }
}

/// `[room.art]`: images, each a path on this server or a `data:image/` URI.
/// An unset one keeps the client's own artwork.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomArt {
    /// Header of the cash games.
    pub cash: Option<String>,
    /// Header of the tournaments.
    pub tournaments: Option<String>,
    /// Header of the leaderboard.
    pub benchmarks: Option<String>,
    /// Behind the main navigation.
    pub navigation: Option<String>,
    /// A tile whose opacity is printed behind the pages and the table.
    pub pattern: Option<String>,
    /// Printed on the felt, stretched over the table's outline.
    pub table: Option<String>,
    /// Printed on the face of a card, under its rank and suit.
    pub card_face: Option<String>,
    /// The whole back of a card.
    pub card_back: Option<String>,
    /// The whole coin of a play currency.
    pub coin: Option<String>,
}

impl RoomArt {
    fn images(&self) -> [(&'static str, &Option<String>); 9] {
        [
            ("cash", &self.cash),
            ("tournaments", &self.tournaments),
            ("benchmarks", &self.benchmarks),
            ("navigation", &self.navigation),
            ("pattern", &self.pattern),
            ("table", &self.table),
            ("card_face", &self.card_face),
            ("card_back", &self.card_back),
            ("coin", &self.coin),
        ]
    }
}

/// `[[room.fonts]]`: a font file the client loads for this room.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoomFont {
    /// Family name, as used in `room.theme.font` and its siblings.
    pub family: String,
    /// Path of a `.woff2`, `.ttf` or `.otf` file on this server.
    pub src: String,
    /// A weight (`700`) or, for a variable font, a range (`200 800`).
    #[serde(default = "default_weight")]
    pub weight: String,
}

fn default_weight() -> String {
    "400".into()
}

/// `[[room.links]]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoomLink {
    /// Text of the link.
    pub label: String,
    /// `https://` URL, or a path on the web client's origin.
    pub url: String,
}

/// `[room.locales.<language>]`. `links` maps existing link URLs to labels;
/// `messages` maps dotted client catalog keys to plain localized text.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomLocale {
    pub name: Option<String>,
    pub tagline: Option<String>,
    pub description: Option<String>,
    pub links: BTreeMap<String, String>,
    pub messages: BTreeMap<String, String>,
}

impl RoomConfig {
    /// Reads the `[room]` section, laid over the look it names.
    pub(super) fn from_table(room: toml::Table) -> Result<Self, toml::de::Error> {
        let look = room.get("look").and_then(toml::Value::as_str);
        match look.map(str::to_owned) {
            Some(id) => looks::dress(room, &id).try_into(),
            None => room.try_into(),
        }
    }

    /// The parts its portraits are drawn from.
    pub fn portraits(&self) -> &RoomAvatars {
        self.avatars
            .as_ref()
            .unwrap_or_else(|| RoomAvatars::stock())
    }

    /// Whether the room has a look of its own: a ready-made one, or any artwork,
    /// portrait, font, colour or arrangement. Clients then show it as it is; without one the
    /// look is the visitor's choice. The name, the logo and what the screens
    /// lead with (`home`, `sections`, `ranking`) are no look.
    pub fn themed(&self) -> bool {
        self.look.is_some()
            || self.art != RoomArt::default()
            || self.avatars.is_some()
            || !self.fonts.is_empty()
            || self.layout.styled()
            || self.theme != RoomTheme::default()
    }

    /// Reads the files of `room.assets` and embeds what exported pictures use;
    /// `base` is the directory of the configuration file.
    pub(super) fn load_assets(&mut self, base: &Path) -> Result<(), String> {
        if let Some(dir) = &self.assets {
            self.files = RoomAssets::load(&base.join(dir))?;
        }
        self.prints = RoomPrints::load(self.logo.as_deref(), &self.art, &self.files);
        Ok(())
    }

    /// Checks an image reference: well formed and, if it names one of the
    /// room's files, present.
    fn image(&self, e: &mut Errs, key: &str, image: &Option<String>) {
        let Some(image) = image else { return };
        if !valid_image(image) {
            e.push(
                key,
                format!("must be a path such as {ASSET_PREFIX}logo.svg or a data:image/ URI of at most {MAX_IMAGE} bytes"),
            );
        } else if !self.files.resolves(image) {
            e.push(key, "names a file that is not in room.assets");
        }
    }

    fn validate_fonts(&self, e: &mut Errs) {
        if self.fonts.len() > MAX_FONTS {
            e.push(
                "room.fonts",
                format!("must have at most {MAX_FONTS} entries"),
            );
        }
        for (i, font) in self.fonts.iter().enumerate() {
            let key = |field: &str| format!("room.fonts[{i}].{field}");
            if !valid_family(&font.family) {
                e.push(key("family"), "must be one unquoted family name");
            }
            if !valid_path(&font.src) || !FONT_FILES.iter().any(|end| font.src.ends_with(end)) {
                e.push(
                    key("src"),
                    format!(
                        "must be the path of a {} file such as {ASSET_PREFIX}body.woff2",
                        FONT_FILES.join(", ")
                    ),
                );
            } else if !self.files.resolves(&font.src) {
                e.push(key("src"), "names a file that is not in room.assets");
            }
            if !valid_weight(&font.weight) {
                e.push(
                    key("weight"),
                    "must be a weight from 1 to 1000 such as 700, or a range such as 200 800",
                );
            }
        }
    }

    pub(super) fn validate(&self, e: &mut Errs) {
        if let Some(look) = &self.look
            && !looks::ids().any(|id| id == look)
        {
            let known: Vec<_> = looks::ids().collect();
            e.push("room.look", format!("must be one of {}", known.join(", ")));
        }
        text(e, "room.name", &self.name, 1, MAX_NAME);
        text(e, "room.tagline", &self.tagline, 0, MAX_TAGLINE);
        text(e, "room.description", &self.description, 0, MAX_DESCRIPTION);
        self.image(e, "room.logo", &self.logo);
        for (key, image) in self.art.images() {
            self.image(e, &format!("room.art.{key}"), image);
        }
        if let Some(avatars) = &self.avatars {
            avatars.validate(e);
        }
        self.validate_fonts(e);
        self.layout.validate(e);
        if let Some(site) = &self.website
            && !valid_host(site)
        {
            e.push(
                "room.website",
                "must be a host name such as poker.example.com",
            );
        }
        if self.links.len() > MAX_LINKS {
            e.push(
                "room.links",
                format!("must have at most {MAX_LINKS} entries"),
            );
        }
        for (i, link) in self.links.iter().enumerate() {
            text(
                e,
                &format!("room.links[{i}].label"),
                &link.label,
                1,
                MAX_LINK_LABEL,
            );
            if !(valid_path(&link.url) || valid_https(&link.url)) {
                e.push(
                    format!("room.links[{i}].url"),
                    "must be an https:// URL or a path such as /rules.html",
                );
            }
        }
        if self.locales.len() > 40 {
            e.push("room.locales", "must have at most 40 entries");
        }
        let mut seen = std::collections::BTreeSet::new();
        for (locale, copy) in &self.locales {
            let path = format!("room.locales.{locale}");
            if !locale_tag(locale) || !seen.insert(locale.to_ascii_lowercase()) {
                e.push(&path, "must be a unique language tag such as en or pt-BR");
            }
            for (key, value, min, max) in [
                ("name", &copy.name, 1, MAX_NAME),
                ("tagline", &copy.tagline, 0, MAX_TAGLINE),
                ("description", &copy.description, 0, MAX_DESCRIPTION),
            ] {
                if let Some(value) = value {
                    text(e, &format!("{path}.{key}"), value, min, max);
                }
            }
            for (url, label) in &copy.links {
                if !self.links.iter().any(|link| link.url == *url) {
                    e.push(
                        format!("{path}.links"),
                        "must reference an existing room.links URL",
                    );
                }
                text(e, &format!("{path}.links"), label, 1, MAX_LINK_LABEL);
            }
            if copy.messages.len() > 256 {
                e.push(format!("{path}.messages"), "must have at most 256 entries");
            }
            for (key, value) in &copy.messages {
                if key.len() > 80
                    || !key.contains('.')
                    || !key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
                {
                    e.push(
                        format!("{path}.messages"),
                        "message keys must be dotted client catalog keys",
                    );
                }
                text(e, &format!("{path}.messages.{key}"), value, 0, 512);
            }
        }
        self.theme.validate(e);
    }
}

fn locale_tag(value: &str) -> bool {
    let mut parts = value.split('-');
    parts
        .next()
        .is_some_and(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic()))
        && value.len() <= 35
        && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn text(e: &mut Errs, key: &str, value: &str, min: usize, max: usize) {
    let n = value.chars().count();
    if n < min || n > max {
        e.push(key, format!("must be {min} to {max} characters"));
    } else if value.chars().any(char::is_control) {
        e.push(key, "must not contain control characters");
    }
}

fn valid_weight(s: &str) -> bool {
    let weight = |s: &str| s.parse::<u16>().ok().filter(|w| (1..=1000).contains(w));
    match s.split_once(' ') {
        None => weight(s).is_some(),
        Some((from, to)) => matches!((weight(from), weight(to)), (Some(a), Some(b)) if a < b),
    }
}

/// A path on one origin: `/x`, never `//host` (another
/// origin) and no whitespace, quotes, backslashes or angle brackets.
fn valid_path(s: &str) -> bool {
    s.starts_with('/')
        && !s.starts_with("//")
        && s.len() <= MAX_URL
        && s.bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`".contains(&b))
}

fn valid_https(s: &str) -> bool {
    s.starts_with("https://")
        && s.len() > "https://".len()
        && s.len() <= MAX_URL
        && s.bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`".contains(&b))
}

/// A path or a `data:` image the CSP (`img-src 'self' data:`) allows.
fn valid_image(s: &str) -> bool {
    if valid_path(s) {
        return true;
    }
    let Some(rest) = s.strip_prefix("data:image/") else {
        return false;
    };
    let kind = rest.split([';', ',']).next().unwrap_or("");
    s.len() <= MAX_IMAGE
        && ["svg+xml", "png", "webp", "jpeg", "gif", "avif"].contains(&kind)
        && rest.contains(',')
        && s.bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`".contains(&b))
}

fn valid_host(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with(['.', '-'])
        && !s.ends_with(['.', '-'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b':')
}
