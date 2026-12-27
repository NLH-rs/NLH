//! `[room.avatars]`: the parts a room's portraits are put together from.
//!
//! Nobody uploads a portrait: it is drawn from the player's public id, and is
//! the same wherever the player sits in this room. The parts belong to the look,
//! so they are data like the rest of it: hex colours and SVG path data on a
//! 64 x 64 canvas, from which any client can draw without a markup parser.
//!
//! The parts fill the whole canvas. `room.layout.avatars` decides which outline
//! they are cut to, and `frame` says how that outline is drawn, so one set of
//! parts works in every shape.

use std::{collections::BTreeMap, fmt, str::FromStr, sync::LazyLock};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

use super::{Color, looks};
use crate::config::Errs;

const MAX_GROUPS: usize = 6;
const MAX_LAYERS: usize = 12;
const MAX_CHOICES: usize = 16;
const MAX_SHAPES: usize = 16;
const MAX_NAME: usize = 16;
const MAX_PATH: usize = 1024;
const MAX_WIDTH: f32 = 64.0;
const MAX_LINES: usize = 4;

/// One group of colours that belong together: rows to choose from, each
/// giving the same names a colour.
type Group = Vec<BTreeMap<String, Color>>;
/// One layer of the picture: variants to choose from.
type Layer = Vec<Vec<Shape>>;

/// `[room.avatars]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoomAvatars {
    /// Colours by name; a portrait takes one row of every group.
    pub colors: Vec<Group>,
    /// Layers of a player's portrait, the lowest first; it takes one variant of each.
    pub player: Vec<Layer>,
    /// The same for a player whose hands an AI agent plays.
    pub agent: Vec<Layer>,
    /// How the outline of a portrait is drawn over it.
    #[serde(default, skip_serializing_if = "Frame::is_empty")]
    pub frame: Frame,
}

/// `[room.avatars.frame]`: the lines along the outline, the lowest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Frame {
    pub player: Vec<Line>,
    pub agent: Vec<Line>,
}

impl Frame {
    fn is_empty(&self) -> bool {
        self.player.is_empty() && self.agent.is_empty()
    }
}

/// One line along the outline.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub stroke: Paint,
    #[serde(default, skip_serializing_if = "Width::is_default")]
    pub width: Width,
}

/// One path on the 64 x 64 canvas. Without `fill` it is not filled, without
/// `stroke` it has no line.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    /// SVG path data.
    pub d: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    /// Drawn with round caps and joins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Paint>,
    #[serde(default, skip_serializing_if = "Width::is_default")]
    pub width: Width,
}

/// A colour of a shape: a name from `colors`, or a colour of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Paint {
    Named(String),
    Fixed(Color),
}

impl FromStr for Paint {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if valid_name(text) {
            Ok(Self::Named(text.into()))
        } else {
            text.parse().map(Self::Fixed)
        }
    }
}

impl<'de> Deserialize<'de> for Paint {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

/// Width of a line in canvas units, always a number above 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Width(f32);

/// Holds because a width is never NaN.
impl Eq for Width {}

impl Default for Width {
    fn default() -> Self {
        Self(2.0)
    }
}

impl Width {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl fmt::Display for Width {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for Width {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f32(self.0)
    }
}

impl<'de> Deserialize<'de> for Width {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let width = f32::deserialize(deserializer)?;
        if width > 0.0 && width <= MAX_WIDTH {
            Ok(Self(width))
        } else {
            Err(D::Error::custom(format!(
                "a width must be above 0 and at most {MAX_WIDTH}"
            )))
        }
    }
}

impl RoomAvatars {
    /// The portraits of a room that brings none: those of the built-in look.
    pub fn stock() -> &'static Self {
        static STOCK: LazyLock<RoomAvatars> = LazyLock::new(|| {
            looks::avatars(looks::STOCK)
                .expect("the built-in look has portraits")
                .try_into()
                .expect("the built-in portraits are valid")
        });
        &STOCK
    }

    /// The names the colour groups define.
    fn names(&self) -> impl Iterator<Item = &str> {
        self.colors
            .iter()
            .filter_map(|rows| rows.first())
            .flat_map(|row| row.keys().map(String::as_str))
    }

    pub(super) fn validate(&self, e: &mut Errs) {
        self.validate_colors(e);
        for (key, layers) in [("player", &self.player), ("agent", &self.agent)] {
            let key = format!("room.avatars.{key}");
            if !(1..=MAX_LAYERS).contains(&layers.len()) {
                e.push(&key, format!("must have 1 to {MAX_LAYERS} layers"));
            }
            for (i, layer) in layers.iter().enumerate() {
                self.validate_layer(e, &format!("{key}[{i}]"), layer);
            }
        }
        for (key, lines) in [("player", &self.frame.player), ("agent", &self.frame.agent)] {
            let key = format!("room.avatars.frame.{key}");
            if lines.len() > MAX_LINES {
                e.push(&key, format!("must have at most {MAX_LINES} lines"));
            }
            for (i, line) in lines.iter().enumerate() {
                self.validate_paint(e, format!("{key}[{i}].stroke"), &line.stroke);
            }
        }
    }

    fn validate_paint(&self, e: &mut Errs, key: String, paint: &Paint) {
        if let Paint::Named(name) = paint
            && !self.names().any(|known| known == name)
        {
            e.push(key, "must be a colour or a name from room.avatars.colors");
        }
    }

    fn validate_colors(&self, e: &mut Errs) {
        const KEY: &str = "room.avatars.colors";
        if self.colors.len() > MAX_GROUPS {
            e.push(KEY, format!("must have at most {MAX_GROUPS} groups"));
        }
        for (i, rows) in self.colors.iter().enumerate() {
            let key = format!("{KEY}[{i}]");
            if !(1..=MAX_CHOICES).contains(&rows.len()) {
                e.push(&key, format!("must have 1 to {MAX_CHOICES} rows"));
            }
            if rows.iter().any(|row| !row.keys().eq(rows[0].keys())) {
                e.push(&key, "must give the same names a colour in every row");
            }
            if !rows
                .iter()
                .flat_map(|row| row.keys())
                .all(|n| valid_name(n))
            {
                e.push(
                    &key,
                    format!("names must be 1 to {MAX_NAME} lowercase letters, digits or underscores and start with a letter"),
                );
            }
        }
        let mut names: Vec<_> = self.names().collect();
        names.sort_unstable();
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            e.push(KEY, "must not define a name in two groups");
        }
    }

    fn validate_layer(&self, e: &mut Errs, key: &str, layer: &Layer) {
        if !(1..=MAX_CHOICES).contains(&layer.len()) {
            e.push(key, format!("must have 1 to {MAX_CHOICES} variants"));
        }
        for (i, shapes) in layer.iter().enumerate() {
            let key = format!("{key}[{i}]");
            if shapes.len() > MAX_SHAPES {
                e.push(&key, format!("must have at most {MAX_SHAPES} shapes"));
            }
            for (j, shape) in shapes.iter().enumerate() {
                let key = format!("{key}[{j}]");
                if !valid_path_data(&shape.d) {
                    e.push(
                        format!("{key}.d"),
                        format!("must be SVG path data of at most {MAX_PATH} characters"),
                    );
                }
                for (field, paint) in [("fill", &shape.fill), ("stroke", &shape.stroke)] {
                    if let Some(paint) = paint {
                        self.validate_paint(e, format!("{key}.{field}"), paint);
                    }
                }
            }
        }
    }
}

fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Commands, numbers and separators only; exponents are not needed at this size.
fn valid_path_data(d: &str) -> bool {
    d.len() <= MAX_PATH
        && d.starts_with(['M', 'm'])
        && d.bytes()
            .all(|b| b.is_ascii_digit() || b"MmLlHhVvCcSsQqTtAaZz ,.-".contains(&b))
}
