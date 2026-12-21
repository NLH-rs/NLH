//! `[room]`: how the web client presents this poker room. Its name, tagline,
//! description, logo, links and look (theme colours, fonts, felt, an optional
//! stylesheet), served as-is by `GET /v1/room`.
//!
//! Everything here ends up in a browser under a strict Content Security
//! Policy, so values are checked tightly: images and stylesheets must come
//! from the web client's own origin (a path) or be `data:` images, colours use
//! a small CSS colour syntax and theme keys come from a fixed list.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Errs;

/// Theme keys an operator may set, per theme (`[room.theme.dark]`,
/// `[room.theme.light]`). The web client maps each to a CSS custom property.
pub const THEME_COLORS: &[&str] = &[
    "ink",
    "spot",
    "accent",
    "accent_hi",
    "accent_lo",
    "accent_text",
    "on_accent",
    "bg",
    "floor",
    "floor_edge",
    "surface",
    "text",
    "text_2",
    "muted",
    "line",
    "ok",
    "warn",
    "danger",
    "info",
    "felt_hi",
    "felt_mid",
    "felt_lo",
    "rail",
    "rail_edge",
];

/// Felt choices the web client knows, plus `room` (the room's own colours).
pub const FELTS: &[&str] = &["emerald", "sapphire", "burgundy", "graphite", "room"];

const MAX_NAME: usize = 24;
const MAX_TAGLINE: usize = 48;
const MAX_DESCRIPTION: usize = 280;
const MAX_LINKS: usize = 6;
const MAX_LINK_LABEL: usize = 32;
const MAX_URL: usize = 512;
const MAX_LOGO: usize = 64 * 1024;
const MAX_FONT: usize = 200;
const MAX_COLOR: usize = 64;

/// `[room]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomConfig {
    /// Initial lobby selection when both modes are available and no choice is saved.
    pub play_money_default: bool,
    /// The room's name: page titles, the lobby, the centre of the felt.
    pub name: String,
    /// One short line under the name.
    pub tagline: String,
    /// A sentence or two for the welcome card and the page description.
    pub description: String,
    /// The room's logo: a path on the web client's origin (`/logo.svg`) or a
    /// `data:image/...` URI. Unset: the built-in mark.
    pub logo: Option<String>,
    /// The site name shown on the felt (for example `poker.example.com`). Unset: the
    /// host the web client is served from.
    pub website: Option<String>,
    /// Links shown on the profile page (rules, support, community).
    pub links: Vec<RoomLink>,
    /// Language-specific copy; the base fields remain the fallback.
    pub locales: BTreeMap<String, RoomLocale>,
    /// Colours, fonts and the default theme and felt.
    pub theme: RoomTheme,
    /// A stylesheet on the web client's origin (`/room.css`) loaded after the
    /// built-in styles, for anything the theme keys do not cover.
    pub stylesheet: Option<String>,
}

impl Default for RoomConfig {
    fn default() -> Self {
        Self {
            play_money_default: false,
            name: "NLH".into(),
            tagline: "No-Limit Hold'em".into(),
            description: "No-Limit Hold'em cash games and tournaments with play chips and crypto on many networks.".into(),
            logo: None,
            website: None,
            links: Vec::new(),
            locales: BTreeMap::new(),
            theme: RoomTheme::default(),
            stylesheet: None,
        }
    }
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

/// `[room.theme]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomTheme {
    /// Theme for visitors who never picked one: `system`, `dark` or `light`.
    pub default: Option<String>,
    /// Felt for visitors who never picked one; `room` uses `felt_*` below.
    pub felt: Option<String>,
    /// Body font stack, e.g. `"Inter", system-ui, sans-serif`.
    pub font: Option<String>,
    /// Heading and number font stack.
    pub font_display: Option<String>,
    /// Colours for the dark theme, keyed by [`THEME_COLORS`].
    pub dark: BTreeMap<String, String>,
    /// Colours for the light theme, keyed by [`THEME_COLORS`].
    pub light: BTreeMap<String, String>,
    /// Overrides for shared radius, border, spacing and elevation roles.
    pub design: RoomDesign,
}

/// `[room.theme.design]` groups portable, pixel-valued design tokens.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomDesign {
    pub shape: BTreeMap<String, u16>,
    pub layout: BTreeMap<String, u16>,
    pub elevation: BTreeMap<String, u16>,
}

impl RoomConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        text(e, "room.name", &self.name, 1, MAX_NAME);
        text(e, "room.tagline", &self.tagline, 0, MAX_TAGLINE);
        text(e, "room.description", &self.description, 0, MAX_DESCRIPTION);
        if let Some(logo) = &self.logo
            && !valid_image(logo)
        {
            e.push(
                "room.logo",
                format!("must be a path such as /logo.svg or a data:image/ URI of at most {MAX_LOGO} bytes"),
            );
        }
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
        if let Some(sheet) = &self.stylesheet
            && !valid_path(sheet)
        {
            e.push(
                "room.stylesheet",
                "must be a path on the web client's origin such as /room.css",
            );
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

impl RoomTheme {
    fn validate(&self, e: &mut Errs) {
        for (group, values) in [
            ("shape", &self.design.shape),
            ("layout", &self.design.layout),
            ("elevation", &self.design.elevation),
        ] {
            for (key, value) in values {
                let range = match (group, key.as_str()) {
                    ("shape", "border") => Some(0..=8),
                    (
                        "shape",
                        "inset" | "control_sm" | "control" | "control_lg" | "surface" | "modal"
                        | "pill",
                    ) => Some(0..=999),
                    ("layout", "padding" | "gutter" | "gap" | "page_gap") => Some(0..=96),
                    ("layout", "page_width") => Some(640..=2400),
                    ("layout", "control_sm" | "control" | "control_lg") => Some(28..=80),
                    ("elevation", "control" | "surface" | "overlay") => Some(0..=24),
                    _ => None,
                };
                let path = format!("room.theme.design.{group}.{key}");
                match range {
                    None => e.push(path, "unknown design token"),
                    Some(range) if !range.contains(value) => e.push(
                        path,
                        format!("must be {}..={} pixels", range.start(), range.end()),
                    ),
                    _ => {}
                }
            }
        }
        if let Some(t) = &self.default
            && !["system", "dark", "light"].contains(&t.as_str())
        {
            e.push("room.theme.default", "must be system, dark or light");
        }
        if let Some(f) = &self.felt
            && !FELTS.contains(&f.as_str())
        {
            e.push(
                "room.theme.felt",
                format!("must be one of {}", FELTS.join(", ")),
            );
        }
        if self.felt.as_deref() == Some("room")
            && !["felt_hi", "felt_mid", "felt_lo"]
                .iter()
                .all(|k| self.dark.contains_key(*k) || self.light.contains_key(*k))
        {
            e.push("room.theme.felt", "room needs felt_hi, felt_mid and felt_lo in [room.theme.dark] or [room.theme.light]");
        }
        for (key, font) in [
            ("room.theme.font", &self.font),
            ("room.theme.font_display", &self.font_display),
        ] {
            if let Some(f) = font
                && !valid_font(f)
            {
                e.push(
                    key,
                    "must be a font list of letters, digits, spaces, quotes, commas and hyphens",
                );
            }
        }
        for (name, colors) in [("dark", &self.dark), ("light", &self.light)] {
            for (key, value) in colors {
                let at = format!("room.theme.{name}.{key}");
                if !THEME_COLORS.contains(&key.as_str()) {
                    e.push(
                        at,
                        format!("unknown colour; use one of {}", THEME_COLORS.join(", ")),
                    );
                } else if !valid_color(value) {
                    e.push(
                        at,
                        "must be a colour such as #d6b26a, rgb(214 178 106) or hsl(40 55% 63%)",
                    );
                }
            }
        }
    }
}

fn text(e: &mut Errs, key: &str, value: &str, min: usize, max: usize) {
    let n = value.chars().count();
    if n < min || n > max {
        e.push(key, format!("must be {min} to {max} characters"));
    } else if value.chars().any(char::is_control) {
        e.push(key, "must not contain control characters");
    }
}

/// A path on the web client's own origin: `/x`, never `//host` (another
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

/// A same-origin path or a `data:` image the CSP (`img-src 'self' data:`) allows.
fn valid_image(s: &str) -> bool {
    if valid_path(s) {
        return true;
    }
    let Some(rest) = s.strip_prefix("data:image/") else {
        return false;
    };
    let kind = rest.split([';', ',']).next().unwrap_or("");
    s.len() <= MAX_LOGO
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

fn valid_font(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= MAX_FONT
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ,'\"-".contains(c))
}

/// `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or `rgb()`, `rgba()`, `hsl()`,
/// `hsla()`, `oklch()`, `oklab()` with numbers, `%`, `.`, `,`, `/` and spaces.
fn valid_color(s: &str) -> bool {
    if s.len() > MAX_COLOR {
        return false;
    }
    if let Some(hex) = s.strip_prefix('#') {
        return [3, 4, 6, 8].contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let Some((func, rest)) = s.split_once('(') else {
        return false;
    };
    let Some(args) = rest.strip_suffix(')') else {
        return false;
    };
    ["rgb", "rgba", "hsl", "hsla", "oklch", "oklab"].contains(&func)
        && !args.trim().is_empty()
        && args.bytes().all(|b| {
            b.is_ascii_digit() || b" .,%/-".contains(&b) || b == b'e' || b == b'g' || b == b'd'
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(room: &RoomConfig) -> Vec<String> {
        let mut e = Errs::default();
        room.validate(&mut e);
        e.into_vec().into_iter().map(|x| x.key).collect()
    }

    #[test]
    fn defaults_are_valid() {
        assert!(errors(&RoomConfig::default()).is_empty());
    }

    #[test]
    fn localized_brand_and_design_round_trip_as_public_room_fields() {
        let mut room: RoomConfig = toml::from_str(
            r#"
[[links]]
label = "Rules"
url = "/rules"

[locales.pt-BR]
name = "Clube"
description = ""
[locales.pt-BR.links]
"/rules" = "Regras"
[locales.pt-BR.messages]
"title.cashGames" = "Mesas"

[theme.design.shape]
surface = 32
[theme.design.layout]
page_width = 1440
[theme.design.elevation]
overlay = 0
"#,
        )
        .unwrap();
        assert!(errors(&room).is_empty());
        let public = serde_json::to_value(&room).unwrap();
        assert_eq!(public["name"], "NLH");
        assert_eq!(public["locales"]["pt-BR"]["links"]["/rules"], "Regras");
        assert_eq!(public["theme"]["design"]["shape"]["surface"], 32);
        room.locales.insert("pt-br".into(), RoomLocale::default());
        room.theme.design.shape.insert("unknown".into(), 4);
        room.theme.design.layout.insert("page_width".into(), 4);
        let invalid = errors(&room);
        assert_eq!(invalid.len(), 3, "{invalid:?}");
    }

    #[test]
    fn colors() {
        for ok in [
            "#fff",
            "#d6b26a",
            "#d6b26a80",
            "rgb(214 178 106)",
            "rgba(0, 0, 0, .5)",
            "hsl(40deg 55% 63%)",
            "oklch(0.7 0.1 80)",
        ] {
            assert!(valid_color(ok), "{ok}");
        }
        for bad in [
            "red",
            "#ggg",
            "#12345",
            "url(x)",
            "rgb(1 2 3); color: red",
            "expression(alert(1))",
            "rgb()",
            "hsl(1 2 3",
        ] {
            assert!(!valid_color(bad), "{bad}");
        }
    }

    #[test]
    fn images_and_paths_stay_on_the_site() {
        assert!(valid_image("/logo.svg"));
        assert!(valid_image("data:image/svg+xml;base64,PHN2Zy8+"));
        assert!(valid_image("data:image/png;base64,iVBORw0KGgo="));
        assert!(!valid_image("//evil.example/logo.svg"));
        assert!(!valid_image("https://evil.example/logo.svg"));
        assert!(!valid_image("javascript:alert(1)"));
        assert!(!valid_image("data:text/html;base64,PGgxPg=="));
        assert!(!valid_image("/a\"b.svg"));
        assert!(valid_path("/room.css"));
        assert!(!valid_path("/room.css onload=x"));
        assert!(valid_https("https://example.com/rules"));
        assert!(!valid_https("http://example.com"));
    }

    #[test]
    fn reports_each_bad_key() {
        let mut room = RoomConfig {
            name: String::new(),
            logo: Some("https://cdn.example/logo.png".into()),
            website: Some("bad host".into()),
            stylesheet: Some("https://cdn.example/x.css".into()),
            links: vec![RoomLink {
                label: "Rules".into(),
                url: "javascript:alert(1)".into(),
            }],
            ..RoomConfig::default()
        };
        room.theme.default = Some("blue".into());
        room.theme.felt = Some("room".into());
        room.theme.font = Some("x; } body { display: none".into());
        room.theme.dark.insert("accent".into(), "url(x)".into());
        room.theme
            .dark
            .insert("background-image".into(), "#fff".into());
        let keys = errors(&room);
        for key in [
            "room.name",
            "room.logo",
            "room.website",
            "room.stylesheet",
            "room.links[0].url",
            "room.theme.default",
            "room.theme.felt",
            "room.theme.font",
            "room.theme.dark.accent",
            "room.theme.dark.background-image",
        ] {
            assert!(keys.iter().any(|k| k == key), "{key} missing from {keys:?}");
        }
    }

    #[test]
    fn room_felt_with_colors_is_valid() {
        let mut room = RoomConfig::default();
        room.theme.felt = Some("room".into());
        for k in ["felt_hi", "felt_mid", "felt_lo"] {
            room.theme.dark.insert(k.into(), "#224466".into());
        }
        assert!(errors(&room).is_empty());
    }
}
