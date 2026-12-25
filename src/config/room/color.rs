//! A colour of `[room.theme]`. Operators may write any CSS notation; clients
//! and the picture renderer only ever see `#rrggbb` or `#rrggbbaa`, which every
//! platform reads without a CSS parser.

use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

const MAX_COLOR: usize = 64;

/// An sRGB colour in canonical lowercase hex, with the alpha only if it is not
/// opaque.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Color(String);

impl Color {
    /// `#rrggbb` or `#rrggbbaa`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for Color {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const EXPECTED: &str = "must be a colour such as #d6b26a, rgb(214 178 106), hsl(40 55% 63%) or oklch(0.78 0.1 83)";
        // Hex digits without `#` are a typo here, although the parser takes them.
        let notation = text.starts_with('#') || text.ends_with(')');
        if text.len() > MAX_COLOR || !notation {
            return Err(EXPECTED);
        }
        csscolorparser::parse(text)
            .map(|color| Self(color.to_css_hex().to_string()))
            .map_err(|_| EXPECTED)
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}
