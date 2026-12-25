//! The set of the broadcast: the table, its seats and the room around them.

use std::f32::consts::TAU;

use crate::{
    history::{DetailSeat, HandDetail},
    poker::MAX_SEATS,
};

use super::{
    super::{
        Language, Layout,
        art::escape,
        table::{HandStyle, Middle, PAPER, Stage, felt_brand, furniture, paper, positions},
    },
    canvas::Sheet,
};

/// Pixels per unit of the cloth: sharp from the nearest shot of the board.
const TABLE_DENSITY: f32 = 2.4;
const FLOOR_DENSITY: f32 = 0.5;
/// Half the size of the floor; beyond it there is only darkness.
const FLOOR: (f32, f32) = (1500.0, 1400.0);

pub(super) struct Place<'a> {
    pub(super) seat: &'a DetailSeat,
    /// From the centre of the table.
    pub(super) x: f32,
    pub(super) y: f32,
}

pub(super) struct Set<'a> {
    pub(super) stage: Stage,
    /// Seats grow into the room a short table leaves.
    pub(super) zoom: f32,
    /// In button order, small blind first.
    pub(super) places: Vec<Place<'a>>,
}

impl<'a> Set<'a> {
    pub(super) fn new(hand: &'a HandDetail, style: HandStyle<'_>) -> Self {
        let stage = Stage::broadcast(style.layout, style.table);
        let mut seats: Vec<_> = hand.seats.iter().collect();
        seats.sort_by_key(|seat| seat.seat);
        let mut places: Vec<_> = seats
            .into_iter()
            .zip(positions(stage, hand.seats.len()))
            .map(|(seat, (x, y))| Place {
                seat,
                x: x as f32,
                y: y as f32,
            })
            .collect();
        places.sort_by_key(|place| (place.seat.seat + MAX_SEATS - hand.button - 1) % MAX_SEATS);
        Self {
            stage,
            zoom: match (style.layout, hand.seats.len()) {
                (Layout::Portrait, ..=2) => 1.4,
                (Layout::Landscape, ..=4) => 1.25,
                (Layout::Landscape, ..=6) => 1.2,
                _ => 1.0,
            },
            places,
        }
    }

    pub(super) fn portrait(&self) -> bool {
        self.stage.portrait()
    }

    /// The size of the picture in view units.
    pub(super) fn size(&self) -> (f32, f32) {
        (self.stage.size.0 as f32, self.stage.size.1 as f32)
    }

    pub(super) fn place(&self, seat: usize) -> Option<&Place<'a>> {
        self.places.iter().find(|place| place.seat.seat == seat)
    }

    /// Where community card `i` lies.
    pub(super) fn board_x(&self, i: usize) -> f32 {
        let card = self.stage.board_card;
        (card + card / 8) as f32 * (i as f32 - 2.0)
    }

    /// Where the pot is piled up, above the board.
    pub(super) fn pot(&self) -> (f32, f32) {
        (0.0, -(self.stage.board_card as f32) * 0.7 - 50.0)
    }

    /// Where a player's bet lies: in front of the seat, clear of the board and
    /// of the pot.
    pub(super) fn bet(&self, place: &Place<'_>) -> (f32, f32) {
        let &Place { x, y, .. } = place;
        let side = if x < -1.0 { -1.0 } else { 1.0 };
        let below = if y < -20.0 { -1.0 } else { 1.0 };
        match (self.stage.layout, x.abs()) {
            // Beside the seat, and above or below the board.
            (Layout::Portrait, 200.0..) => (x * 0.45, below * (y + 26.0).abs().max(92.0)),
            (Layout::Portrait, _) => (x + side * 34.0, y * 0.62),
            (Layout::Landscape, 310.0..) => (x - side * (88.0 * self.zoom + 54.0), y * 0.8),
            (Layout::Landscape, _) => (side * x.abs().max(104.0 * self.zoom + 30.0), y * 0.42),
        }
    }
}

/// The table on its own; what is around it stays clear.
pub(super) fn table(style: HandStyle<'_>, stage: Stage, lang: Language) -> Result<Sheet, String> {
    let (across, along) = stage.reach();
    let (width, height) = (across * 2.0, along * 2.0);
    let (left, top) = (stage.cx as f32 - across, stage.cy as f32 - along);
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="{left} {top} {width} {height}">"#
    );
    furniture(&mut svg, style, stage);
    svg.push_str(r#"<g font-family="Manrope, sans-serif">"#);
    felt_brand(&mut svg, stage, style, lang, Middle::Board);
    let card = stage.board_card;
    let (step, height) = (card + card / 8, card * 90 / 64);
    for i in -2..=2 {
        let (x, y) = (stage.cx + step * i - card / 2, stage.cy - height / 2);
        svg.push_str(&format!(
            r##"<rect x="{x}" y="{y}" width="{card}" height="{height}" rx="8" fill="none" stroke="{PAPER}" stroke-opacity=".2" stroke-dasharray="4 3"/>"##
        ));
    }
    svg.push_str("</g></svg>");
    Sheet::new(&svg, TABLE_DENSITY, 3)
}

/// The room's paper under the light above the table, fading into the dark.
pub(super) fn floor(style: HandStyle<'_>) -> Result<Sheet, String> {
    let (width, height) = (FLOOR.0 * 2.0, FLOOR.1 * 2.0);
    let bg = escape(style.bg);
    // Coloured spotlights around the table, so that it never stands in a void.
    let colors = [style.accent, style.chip].map(escape);
    let mut pools = String::new();
    for i in 0..10 {
        let (sin, cos) = (i as f32 / 10.0 * TAU).sin_cos();
        let (x, y) = (FLOOR.0 + cos * 760.0, FLOOR.1 + sin * 690.0);
        pools.push_str(&format!(
            r##"<circle cx="{x:.0}" cy="{y:.0}" r="330" fill="url(#pool{})"/>"##,
            i % 2
        ));
    }
    let pool = |i: usize| {
        let color = &colors[i];
        format!(
            r##"<radialGradient id="pool{i}"><stop stop-color="{color}" stop-opacity=".3"/><stop offset="1" stop-color="{color}" stop-opacity="0"/></radialGradient>"##
        )
    };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><defs>{}<radialGradient id="light"><stop offset=".2" stop-color="#05060a" stop-opacity="0"/><stop offset=".95" stop-color="#05060a" stop-opacity=".78"/></radialGradient>{}{}</defs><rect width="{width}" height="{height}" fill="{bg}"/><rect width="{width}" height="{height}" fill="url(#paper)"/><rect width="{width}" height="{height}" fill="url(#light)"/>{pools}</svg>"##,
        paper(style),
        pool(0),
        pool(1)
    );
    Sheet::new(&svg, FLOOR_DENSITY, 1)
}
