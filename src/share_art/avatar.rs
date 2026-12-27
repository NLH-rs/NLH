//! The portraits of the room on shared pictures (see the browser's
//! `ui/avatar.js`): the same id gives the same portrait in both.
use std::{collections::BTreeMap, fmt::Write};

use crate::config::{Avatars, Color, Paint, RoomAvatars};

/// A stable, non-security hash of the id (FNV-1a), with each draw mixed on its
/// own (mulberry32), so ids in sequence do not march through the same parts.
struct Picks(u32);

impl Picks {
    fn new(id: &str) -> Self {
        Self(id.bytes().fold(2166136261, |bits, byte| {
            (bits ^ u32::from(byte)).wrapping_mul(16777619)
        }))
    }

    fn of<'a, T>(&mut self, choices: &'a [T]) -> Option<&'a T> {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut v = (self.0 ^ (self.0 >> 15)).wrapping_mul(self.0 | 1);
        v ^= v.wrapping_add((v ^ (v >> 7)).wrapping_mul(v | 61));
        choices.get((v ^ (v >> 14)) as usize % choices.len().max(1))
    }
}

/// Draws the portrait of `id` on a 64 x 64 canvas: first a row of every colour
/// group is chosen, then a variant of every layer. The parts are cut to the
/// outline of `shape`, and the frame is drawn along it.
pub(super) fn draw(svg: &mut String, id: &str, agent: bool, kit: &RoomAvatars, shape: Avatars) {
    let mut picks = Picks::new(id);
    let colors: BTreeMap<&str, &Color> = kit
        .colors
        .iter()
        .filter_map(|rows| picks.of(rows))
        .flatten()
        .map(|(name, color)| (name.as_str(), color))
        .collect();
    let paint = |paint: Option<&Paint>| {
        match paint {
            Some(Paint::Named(name)) => colors.get(name.as_str()).map_or("none", |c| c.as_str()),
            Some(Paint::Fixed(color)) => color.as_str(),
            None => "none",
        }
        .to_owned()
    };
    let (layers, frame) = if agent {
        (&kit.agent, &kit.frame.agent)
    } else {
        (&kit.player, &kit.frame.player)
    };
    let outline = shape.outline(agent);
    // Portraits of one picture share the shape, so equal ids mean equal outlines.
    let clip = if agent { "face-agent" } else { "face-player" };
    let _ = write!(
        svg,
        r##"<clipPath id="{clip}"><path d="{outline}"/></clipPath><g clip-path="url(#{clip})">"##
    );
    for shape in layers.iter().filter_map(|layer| picks.of(layer)).flatten() {
        let _ = write!(
            svg,
            r#"<path d="{}" fill="{}" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            shape.d,
            paint(shape.fill.as_ref()),
            paint(shape.stroke.as_ref()),
            shape.width,
        );
    }
    svg.push_str("</g>");
    for line in frame {
        let _ = write!(
            svg,
            r#"<path d="{outline}" fill="none" stroke="{}" stroke-width="{}"/>"#,
            paint(Some(&line.stroke)),
            line.width,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pinned in the web client's tests too (`tests/player-seat.test.mjs`).
    #[test]
    fn draws_the_same_portrait_as_the_browser() {
        let kit: RoomAvatars = toml::from_str(
            r##"
colors = [[{ base = "#111111" }, { base = "#222222" }, { base = "#333333" }], [{ trim = "#aaaaaa" }, { trim = "#bbbbbb" }]]
player = [[[{ d = "M0 0h64", fill = "base" }]], [[{ d = "M1 1", stroke = "trim" }], [{ d = "M2 2", stroke = "trim", width = 1.5 }], []]]
agent = [[[{ d = "M9 9", fill = "#12345680" }]]]
frame = { player = [{ stroke = "trim", width = 3 }] }
"##,
        )
        .unwrap();
        let drawn = |id: &str, agent| {
            let mut svg = String::new();
            draw(&mut svg, id, agent, &kit, Avatars::Rounded);
            let (_, parts) = svg.split_once("<g ").unwrap();
            let (parts, frame) = parts.split_once("</g>").unwrap();
            assert_eq!(
                frame.matches(Avatars::Rounded.outline(agent)).count(),
                usize::from(!agent)
            );
            parts
                .split("<path ")
                .skip(1)
                .map(|path| {
                    let of = |name: &str| {
                        let value = path.split_once(&format!("{name}=\"")).unwrap().1;
                        value.split('"').next().unwrap()
                    };
                    format!("{} {} {}", of("d"), of("fill"), of("stroke"))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(drawn("ada", true), ["M9 9 #12345680 none"]);
        let faces: Vec<_> = ["ada", "max", "zoë", "00000000-0000-4000-8000-000000000001"]
            .map(|id| drawn(id, false).join("; "))
            .into();
        assert_eq!(
            faces,
            [
                "M0 0h64 #111111 none; M1 1 none #bbbbbb",
                "M0 0h64 #111111 none; M1 1 none #aaaaaa",
                "M0 0h64 #333333 none",
                "M0 0h64 #111111 none; M1 1 none #aaaaaa",
            ]
        );
    }
}
