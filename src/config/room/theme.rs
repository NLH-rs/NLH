//! `[room.theme]`: colours, fonts, shadows and shared design tokens.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Errs;

const MAX_FONT: usize = 200;
const MAX_COLOR: usize = 64;

/// Theme keys an operator may set, per theme (`[room.theme.dark]`,
/// `[room.theme.light]`). The web client maps each to a CSS custom property.
pub const THEME_COLORS: &[&str] = &[
    "ink",
    "paper",
    "spot",
    "accent",
    "accent_hi",
    "accent_lo",
    "accent_text",
    "on_accent",
    "bg",
    "surface",
    "surface_2",
    "surface_3",
    "outline",
    "text",
    "text_2",
    "muted",
    "line",
    "ok",
    "warn",
    "danger",
    "info",
    "hero",
    "on_hero",
    "nav",
    "on_nav",
    "win",
    "card_face",
    "card_back",
    "suit_black",
    "suit_red",
    "fold",
    "call",
    "chip",
    "chip_pot",
    "felt_hi",
    "felt_mid",
    "felt_lo",
    "felt_line",
    "rail",
    "rail_hi",
    "rail_edge",
    "rail_lip",
    "rail_stitch",
];

/// Felt choices the web client knows, plus `room` (the room's own colours).
pub const FELTS: &[&str] = &["emerald", "sapphire", "burgundy", "graphite", "room"];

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
    /// Font stack of labels, counters and other small figures.
    pub font_mono: Option<String>,
    /// How raised surfaces cast their shadow.
    pub shadow: Shadow,
    /// Letter case of headings.
    pub heading_case: HeadingCase,
    /// Colours for the dark theme, keyed by [`THEME_COLORS`].
    pub dark: BTreeMap<String, String>,
    /// Colours for the light theme, keyed by [`THEME_COLORS`].
    pub light: BTreeMap<String, String>,
    /// Overrides for shared radius, border, spacing and elevation roles.
    pub design: RoomDesign,
}

/// `room.theme.shadow`. The size comes from `[room.theme.design.elevation]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Shadow {
    /// A hard shadow, offset like a stamp.
    #[default]
    Offset,
    /// A blurred shadow below the surface.
    Soft,
    /// A halo in the accent colour.
    Glow,
    /// No shadow.
    None,
}

/// `room.theme.heading_case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HeadingCase {
    /// As written in the catalog.
    #[default]
    None,
    Upper,
    Lower,
}

/// `[room.theme.design]` groups portable, pixel-valued design tokens.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomDesign {
    pub shape: BTreeMap<String, u16>,
    pub layout: BTreeMap<String, u16>,
    pub elevation: BTreeMap<String, u16>,
}

impl RoomTheme {
    pub(super) fn validate(&self, e: &mut Errs) {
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
            ("room.theme.font_mono", &self.font_mono),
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

pub(super) fn valid_font(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= MAX_FONT
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ,'\"-".contains(c))
}

/// `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or `rgb()`, `rgba()`, `hsl()`,
/// `hsla()`, `oklch()`, `oklab()` with numbers, `%`, `.`, `,`, `/` and spaces.
pub(super) fn valid_color(s: &str) -> bool {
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
