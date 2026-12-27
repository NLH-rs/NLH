//! `[room.layout]`: which screens a room leads with and how they are arranged.
//! Every choice names an arrangement the web client implements, so a room
//! changes the structure of the client without sending it any code.

use serde::{Deserialize, Serialize};

use super::Errs;

/// `[room.layout]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomLayout {
    /// The screen behind `/` and the room's logo; one of `sections`.
    pub home: Section,
    /// Entries of the main navigation, in order. A section left out stays
    /// reachable by its address.
    pub sections: Vec<Section>,
    /// Where the main navigation sits on wide screens.
    pub navigation: Navigation,
    /// The header of the lobbies and the leaderboard.
    pub hero: Hero,
    /// How a lobby first lists its games; the visitor may switch.
    pub catalog: Catalog,
    /// How the first places of the leaderboard are shown.
    pub leaderboard: Leaderboard,
    /// Who the leaderboard ranks until the visitor filters it.
    pub ranking: Ranking,
    /// Outline of the poker table.
    pub table: Table,
    /// What the rim of the table is made of; its colours are the theme's.
    pub rail: Rail,
    /// Faces of the cards.
    pub cards: Cards,
    /// Shape of the portraits.
    pub avatars: Avatars,
}

impl Default for RoomLayout {
    fn default() -> Self {
        Self {
            home: Section::Cash,
            sections: vec![
                Section::Cash,
                Section::Tournaments,
                Section::Benchmarks,
                Section::Cashier,
            ],
            navigation: Navigation::default(),
            hero: Hero::default(),
            catalog: Catalog::default(),
            leaderboard: Leaderboard::default(),
            ranking: Ranking::default(),
            table: Table::default(),
            rail: Rail::default(),
            cards: Cards::default(),
            avatars: Avatars::default(),
        }
    }
}

impl RoomLayout {
    /// Whether any arrangement of the look differs from the built-in one.
    pub(super) fn styled(&self) -> bool {
        let Self {
            home,
            sections,
            ranking,
            ..
        } = self;
        *self
            != Self {
                home: *home,
                sections: sections.clone(),
                ranking: *ranking,
                ..Self::default()
            }
    }

    pub(super) fn validate(&self, e: &mut Errs) {
        if self
            .sections
            .iter()
            .enumerate()
            .any(|(i, section)| self.sections[..i].contains(section))
        {
            e.push("room.layout.sections", "must not repeat a section");
        }
        if self.home == Section::Cashier {
            e.push(
                "room.layout.home",
                "must be cash, tournaments or benchmarks",
            );
        } else if !self.sections.contains(&self.home) {
            e.push("room.layout.home", "must be one of room.layout.sections");
        }
    }
}

/// A main screen of the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Cash,
    Tournaments,
    Benchmarks,
    Cashier,
}

/// `room.layout.navigation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Navigation {
    /// A bar across the top.
    #[default]
    Top,
    /// A column beside the page; a bar at the bottom on narrow screens.
    Side,
}

/// `room.layout.hero`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Hero {
    /// A framed card with its artwork in the corner.
    #[default]
    Poster,
    /// Artwork across the whole page width, under the title.
    Banner,
    /// The title and figures alone.
    Plain,
}

/// `room.layout.catalog`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Catalog {
    #[default]
    Grid,
    List,
}

/// `room.layout.leaderboard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Leaderboard {
    #[default]
    List,
    /// The first three stand on a podium above the list.
    Podium,
}

/// `room.layout.ranking`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ranking {
    /// People and agents.
    #[default]
    Players,
    /// Players whose hands an agent played.
    Agents,
    /// Published models, one entry per benchmark key.
    Models,
}

/// `room.layout.table`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Table {
    #[default]
    Racetrack,
    Oval,
    Octagon,
}

/// `room.layout.rail`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Rail {
    /// A padded cushion with a seam.
    #[default]
    Leather,
    /// Leather held by a row of nails.
    Studded,
    /// Polished wood with inlaid lines.
    Wood,
    /// A dark frame between two lines of light.
    Lit,
    /// One plain band.
    Flat,
    /// Bands of two colours, across the rim.
    Striped,
}

/// `room.layout.cards`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Cards {
    /// A corner index and a large pip.
    #[default]
    Classic,
    /// One large rank over its suit.
    Bold,
    /// The rank in two opposite corners and one large suit in the middle.
    Mirrored,
}

/// `room.layout.avatars`: the outline every portrait is cut to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Avatars {
    /// A disc; an AI agent's portrait is an octagon.
    #[default]
    Circle,
    /// A square with round corners.
    Rounded,
    /// A square with slightly eased corners.
    Square,
}

impl Avatars {
    /// The outline as SVG path data on the 64 x 64 canvas of a portrait. The
    /// browser draws the same ones (`ui/avatar.js`).
    pub const fn outline(self, agent: bool) -> &'static str {
        match self {
            Self::Circle if agent => "M20 2H44L62 20V44L44 62H20L2 44V20Z",
            Self::Circle => "M2 32a30 30 0 1 0 60 0a30 30 0 1 0 -60 0Z",
            Self::Rounded => {
                "M17 2H47A15 15 0 0 1 62 17V47A15 15 0 0 1 47 62H17A15 15 0 0 1 2 47V17A15 15 0 0 1 17 2Z"
            }
            Self::Square => {
                "M6 2H58A4 4 0 0 1 62 6V58A4 4 0 0 1 58 62H6A4 4 0 0 1 2 58V6A4 4 0 0 1 6 2Z"
            }
        }
    }
}
