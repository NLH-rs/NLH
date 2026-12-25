//! Text, amounts and easing shared by everything that is drawn.

use std::fmt::Write;

use super::super::{
    art::{escape, readable_on},
    table::{INK, PAPER, text},
};

/// Progress of a movement that starts at `start` and takes `length` ms.
pub(super) fn span(t: u32, start: u32, length: u32) -> f32 {
    (t.saturating_sub(start) as f32 / length.max(1) as f32).min(1.0)
}

pub(super) fn ease(p: f32) -> f32 {
    1.0 - (1.0 - p).powi(3)
}

/// Starts and ends gently.
pub(super) fn smooth(p: f32) -> f32 {
    p * p * (3.0 - 2.0 * p)
}

/// Overshoots a little, then settles.
pub(super) fn pop(p: f32) -> f32 {
    let q = p - 1.0;
    1.0 + 2.7 * q.powi(3) + 1.7 * q.powi(2)
}

pub(super) fn mix(from: f32, to: f32, p: f32) -> f32 {
    from + (to - from) * p
}

pub(super) fn count(from: u64, to: u64, p: f32) -> u64 {
    if p >= 1.0 {
        return to;
    }
    let moved = (from.abs_diff(to) as f64 * f64::from(p)) as u64;
    if to > from {
        from + moved
    } else {
        from - moved
    }
}

pub(super) fn percent(share: f32) -> String {
    let percent = share * 100.0;
    // An outsider is not dead, and a favourite has not won.
    if percent > 0.0 && percent < 1.0 {
        "<1%".into()
    } else if percent > 99.0 && percent < 100.0 {
        "99%".into()
    } else {
        format!("{percent:.0}%")
    }
}

/// Roughly how wide a line of the bundled bold is.
pub(super) fn measure(value: &str, size: u32) -> f32 {
    let ems: f32 = value
        .chars()
        .map(|c| match c {
            '\u{0300}'..='\u{036f}' | '\u{093c}'..='\u{094d}' | '\u{09bc}'..='\u{09cd}' => 0.0,
            '\u{1100}'.. => 1.0,
            'i' | 'l' | 'j' | 'I' | '.' | ',' | ':' | '\'' | '!' | '|' | ' ' => 0.32,
            'm' | 'w' | 'M' | 'W' | '%' | '@' => 0.92,
            c if c.is_uppercase() => 0.72,
            _ => 0.61,
        })
        .sum();
    ems * size as f32
}

/// The largest size up to `size` at which `value` fits `width`.
pub(super) fn fitted(value: &str, size: u32, width: f32) -> u32 {
    let needed = measure(value, 100) / 100.0;
    size.min((width / needed.max(0.1)) as u32).max(8)
}

/// A drawing around its own centre, and the box it needs.
pub(super) struct Drawing {
    pub(super) svg: String,
    pub(super) size: (f32, f32),
}

/// One line of text within `width`.
pub(super) fn label(value: &str, size: u32, color: &str, width: f32) -> Drawing {
    let size = fitted(value, size, width);
    let mut svg = String::new();
    let y = size as i32 * 36 / 100;
    text(&mut svg, 0, y, size, color, "middle", value);
    Drawing {
        svg,
        size: (width, size as f32 * 1.6),
    }
}

/// Text on a rounded fill as wide as the text needs.
pub(super) fn pill(value: &str, size: u32, fill: &str, limit: f32) -> Drawing {
    // A long word gives up its margin before its size.
    let roomy = size as f32 * 0.8;
    let pad = ((limit - measure(value, size)) / 2.0).clamp(roomy * 0.45, roomy);
    let size = fitted(value, size, limit - 2.0 * pad);
    let width = (measure(value, size) + 2.0 * pad).round();
    let height = (size as f32 * 1.7).round();
    let mut svg = format!(
        r#"<rect x="{}" y="{}" width="{width}" height="{height}" rx="{}" fill="{}"/>"#,
        -width / 2.0,
        -height / 2.0,
        (height * 0.32).round(),
        escape(fill)
    );
    let y = size as i32 * 36 / 100;
    text(&mut svg, 0, y, size, readable_on(fill), "middle", value);
    Drawing {
        svg,
        size: (width + 2.0, height + 2.0),
    }
}

const CHIP: f32 = 13.0;
const CHIP_FLAT: f32 = 8.0;
const CHIP_HIGH: f32 = 5.0;

/// Columns of chips standing on the origin, seen from above the edge of the
/// table.
pub(super) fn chips(columns: &[u32], color: &str) -> Drawing {
    let color = escape(color);
    let mut svg = String::new();
    let middle = (columns.len() as f32 - 1.0) / 2.0;
    for (i, &count) in columns.iter().enumerate() {
        let x = (i as f32 - middle) * CHIP * 2.05;
        // The outer columns stand a little behind.
        let foot = -(i as f32 - middle).abs() * 5.0;
        for n in 0..count {
            let y = foot - n as f32 * CHIP_HIGH;
            let _ = write!(
                svg,
                r##"<ellipse cx="{x}" cy="{y}" rx="{CHIP}" ry="{CHIP_FLAT}" fill="{INK}"/><path d="M{} {y}v-{CHIP_HIGH}h{}v{CHIP_HIGH}a{CHIP} {CHIP_FLAT} 0 0 1 -{} 0Z" fill="{color}"/><path d="M{} {}v-{CHIP_HIGH}" stroke="{PAPER}" stroke-width="6"/><ellipse cx="{x}" cy="{}" rx="{CHIP}" ry="{CHIP_FLAT}" fill="{color}" stroke="{INK}" stroke-opacity=".45" stroke-width=".8"/><ellipse cx="{x}" cy="{}" rx="{}" ry="{}" fill="none" stroke="{PAPER}" stroke-width="2.4" stroke-dasharray="5 4"/>"##,
                x - CHIP,
                CHIP * 2.0,
                CHIP * 2.0,
                x,
                y + CHIP_FLAT - 0.6,
                y - CHIP_HIGH,
                y - CHIP_HIGH,
                CHIP * 0.74,
                CHIP_FLAT * 0.74,
            );
        }
    }
    let high = columns.iter().copied().max().unwrap_or_default() as f32 * CHIP_HIGH;
    Drawing {
        svg,
        size: (
            columns.len() as f32 * CHIP * 2.1 + 6.0,
            (high + CHIP_FLAT * 2.0 + 14.0) * 2.0,
        ),
    }
}

/// How many chips stand for `value`: each doubling of it adds one.
pub(super) fn chip_count(value: u64, big_blind: u64) -> u32 {
    let halves = value.saturating_mul(2) / big_blind.max(1);
    halves.checked_ilog2().unwrap_or_default() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_odds_are_never_rounded_to_certainty() {
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.004), "<1%");
        assert_eq!(percent(0.996), "99%");
        assert_eq!(percent(1.0), "100%");
    }

    #[test]
    fn a_larger_bet_is_a_taller_stack() {
        assert_eq!(chip_count(1, 2), 1);
        assert_eq!(chip_count(2, 2), 2);
        assert_eq!(chip_count(200, 2), 8);
        assert!(chip_count(u64::MAX, 1) < 65);
    }
}
