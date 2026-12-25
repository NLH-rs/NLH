//! A frame buffer for vector sprites. A sprite is drawn once at about the size
//! it is seen, and then only moved, turned, faded or laid in perspective.

use std::{collections::HashMap, rc::Rc};

use resvg::tiny_skia::{Color, Paint, Pixmap, PixmapPaint, Rect, Transform};

use super::{super::art, camera::Homography, draw::Drawn};

/// Counters make a new sprite for every value they pass.
const MAX_SPRITE_BYTES: usize = 64 * 1024 * 1024;
/// Pixels per view pixel of a light, which has no edges to keep.
const SOFT: f32 = 0.25;

/// Where a sprite goes: its centre in view units, and how it is transformed.
#[derive(Clone, Copy)]
pub(super) struct At {
    x: f32,
    y: f32,
    scale: (f32, f32),
    turn: f32,
    alpha: f32,
}

pub(super) fn at(x: f32, y: f32) -> At {
    At {
        x,
        y,
        scale: (1.0, 1.0),
        turn: 0.0,
        alpha: 1.0,
    }
}

impl At {
    pub(super) fn scale(self, by: f32) -> Self {
        let (x, y) = self.scale;
        Self {
            scale: (x * by, y * by),
            ..self
        }
    }

    /// Narrows the sprite, as a card seen from its edge.
    pub(super) fn narrow(self, by: f32) -> Self {
        Self {
            scale: (self.scale.0 * by, self.scale.1),
            ..self
        }
    }

    pub(super) fn turn(self, degrees: f32) -> Self {
        Self {
            turn: self.turn + degrees,
            ..self
        }
    }

    pub(super) fn alpha(self, alpha: f32) -> Self {
        Self {
            alpha: self.alpha * alpha.clamp(0.0, 1.0),
            ..self
        }
    }

    fn plane(self) -> Homography {
        let (sin, cos) = self.turn.to_radians().sin_cos();
        let (x, y) = self.scale;
        [
            [cos * x, -sin * y, self.x],
            [sin * x, cos * y, self.y],
            [0.0, 0.0, 1.0],
        ]
    }

    fn hidden(self) -> bool {
        self.alpha < 0.004 || self.scale.0.abs() < 0.01 || self.scale.1.abs() < 0.01
    }
}

/// A picture to lay on a plane, with its smaller copies for a distant view.
pub(super) struct Sheet {
    levels: Vec<Pixmap>,
    /// Pixels per unit.
    density: f32,
}

impl Sheet {
    pub(super) fn new(svg: &str, density: f32, levels: usize) -> Result<Self, String> {
        let mut sheet = vec![art::rasterize(svg, density)?];
        while sheet.len() < levels {
            let smaller = halve(&sheet[sheet.len() - 1])?;
            sheet.push(smaller);
        }
        Ok(Self {
            levels: sheet,
            density,
        })
    }

    fn all(&self) -> Vec<&Pixmap> {
        self.levels.iter().collect()
    }
}

fn halve(from: &Pixmap) -> Result<Pixmap, String> {
    let (width, height) = (from.width() / 2, from.height() / 2);
    let mut to = Pixmap::new(width, height).ok_or("cannot allocate a texture")?;
    let row = from.width() as usize;
    let (source, _) = from.data().as_chunks::<4>();
    let (target, _) = to.data_mut().as_chunks_mut::<4>();
    for (i, pixel) in target.iter_mut().enumerate() {
        let (x, y) = (i % width as usize * 2, i / width as usize * 2);
        let first = y * row + x;
        *pixel = std::array::from_fn(|c| {
            let sum: u16 = [first, first + 1, first + row, first + row + 1]
                .iter()
                .map(|&i| u16::from(source[i][c]))
                .sum();
            ((sum + 2) / 4) as u8
        });
    }
    Ok(to)
}

pub(super) struct Canvas {
    pixmap: Pixmap,
    scale: f32,
    /// Shared definitions every sprite may refer to.
    defs: String,
    sprites: HashMap<(u32, String), Rc<Pixmap>>,
    sprite_bytes: usize,
}

impl Canvas {
    pub(super) fn new(size: (u32, u32), scale: f32, defs: String) -> Result<Self, String> {
        let (width, height) = pixels(size, scale);
        Ok(Self {
            pixmap: Pixmap::new(width, height).ok_or("cannot allocate a video frame")?,
            scale,
            defs,
            sprites: HashMap::new(),
            sprite_bytes: 0,
        })
    }

    /// Opaque frames are plain RGBA.
    pub(super) fn pixels(&self) -> &[u8] {
        self.pixmap.data()
    }

    /// Darkens or tints the whole frame.
    pub(super) fn wash(&mut self, [r, g, b]: [u8; 3], alpha: f32) {
        let alpha = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
        if alpha == 0 {
            return;
        }
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(r, g, b, alpha));
        let (w, h) = (self.pixmap.width() as f32, self.pixmap.height() as f32);
        if let Some(all) = Rect::from_xywh(0.0, 0.0, w, h) {
            self.pixmap
                .fill_rect(all, &paint, Transform::identity(), None);
        }
    }

    /// Draws `markup`, whose origin is its centre, in a `width` by `height`
    /// box at `at`.
    pub(super) fn stamp(&mut self, markup: &str, size: (f32, f32), at: At) -> Result<(), String> {
        if at.hidden() {
            return Ok(());
        }
        let seen = at.scale.0.abs().max(at.scale.1.abs());
        let density = self.scale * detail(seen);
        let sprite = self.sprite(markup, size, density)?;
        if at.scale != (1.0, 1.0) || at.turn != 0.0 {
            self.warp(&[sprite.as_ref()], density, at.plane(), over(at.alpha));
            return Ok(());
        }
        // Whole pixels keep text at rest sharp.
        let corner = |at: f32, size: u32| (at * self.scale - size as f32 / 2.0).round() as i32;
        let (left, top) = (corner(at.x, sprite.width()), corner(at.y, sprite.height()));
        let paint = PixmapPaint {
            opacity: at.alpha,
            ..PixmapPaint::default()
        };
        let sprite = sprite.as_ref().as_ref();
        self.pixmap
            .draw_pixmap(left, top, sprite, &paint, Transform::identity(), None);
        Ok(())
    }

    /// Draws light and shadow, which stay smooth at any size.
    pub(super) fn glow(&mut self, markup: &str, size: (f32, f32), at: At) -> Result<(), String> {
        if at.hidden() {
            return Ok(());
        }
        let density = self.scale * SOFT;
        let sprite = self.sprite(markup, size, density)?;
        self.warp(&[sprite.as_ref()], density, at.plane(), over(at.alpha));
        Ok(())
    }

    /// Lays `markup`, whose origin is its centre, on a plane given in units.
    /// `seen` is about how large the plane's unit is in the picture.
    pub(super) fn lay(
        &mut self,
        markup: &str,
        size: (f32, f32),
        plane: Homography,
        seen: f32,
        alpha: f32,
    ) -> Result<(), String> {
        let density = self.scale * detail(seen);
        let sprite = self.sprite(markup, size, density)?;
        self.warp(&[sprite.as_ref()], density, plane, over(alpha));
        Ok(())
    }

    /// Starts a picture with a sheet on a plane given in units; the sheet's
    /// origin is its centre.
    pub(super) fn spread(&mut self, sheet: &Sheet, plane: Homography) {
        self.pixmap.fill(Color::TRANSPARENT);
        let put = |color: Packed, pixel: &mut [u8; 4]| *pixel = color.pixel();
        self.warp(&sheet.all(), sheet.density, plane, put);
    }

    /// Puts another sheet under the first. Its outermost pixels go on for ever,
    /// so that nothing stays empty.
    pub(super) fn underlay(&mut self, sheet: &Sheet, plane: Homography) {
        let (width, height) = (self.pixmap.width() as usize, self.pixmap.height() as usize);
        let Some(view) = View::new(plane, sheet.density, &sheet.all(), self.scale) else {
            return;
        };
        let (pixels, _) = self.pixmap.data_mut().as_chunks_mut::<4>();
        for (y, row) in pixels.chunks_exact_mut(width).enumerate().take(height) {
            view.row(row, 0, y, |run, line| {
                if run.iter().all(|pixel| pixel[3] == 255) {
                    return;
                }
                line.walk(run, true, |color, pixel| color.under(pixel));
            });
        }
    }

    /// Lays a picture-sized `markup` over everything, such as a dark edge. It
    /// never moves, so it costs little.
    pub(super) fn overlay(&mut self, markup: &str, size: (f32, f32), alpha: f32) -> Drawn {
        let opacity = opacity(alpha);
        if opacity == 0 {
            return Ok(());
        }
        let sprite = self.sprite(markup, size, self.scale)?;
        let (pixels, _) = self.pixmap.data_mut().as_chunks_mut::<4>();
        let (colors, _) = sprite.data().as_chunks::<4>();
        for (pixel, &[r, g, b, a]) in pixels.iter_mut().zip(colors) {
            let rest = 256 - ((u32::from(a) * opacity) >> 8);
            for (under, color) in pixel.iter_mut().zip([r, g, b]) {
                let sum = u32::from(color) * opacity + u32::from(*under) * rest;
                *under = (sum >> 8).min(255) as u8;
            }
        }
        Ok(())
    }

    fn sprite(
        &mut self,
        markup: &str,
        (width, height): (f32, f32),
        density: f32,
    ) -> Result<Rc<Pixmap>, String> {
        let key = (density.to_bits(), markup.to_owned());
        if let Some(sprite) = self.sprites.get(&key) {
            return Ok(Rc::clone(sprite));
        }
        let (left, top) = (-width / 2.0, -height / 2.0);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="{left} {top} {width} {height}"><defs>{}</defs><g font-family="Manrope, sans-serif">{markup}</g></svg>"#,
            self.defs
        );
        let sprite = Rc::new(art::rasterize(&svg, density)?);
        let bytes = sprite.data().len();
        if self.sprite_bytes + bytes > MAX_SPRITE_BYTES {
            self.sprites.clear();
            self.sprite_bytes = 0;
        }
        self.sprite_bytes += bytes;
        self.sprites.insert(key, Rc::clone(&sprite));
        Ok(sprite)
    }

    /// Draws the first of `levels`, or a smaller copy where it is far away.
    fn warp(
        &mut self,
        levels: &[&Pixmap],
        density: f32,
        plane: Homography,
        put: impl Fn(Packed, &mut [u8; 4]),
    ) {
        let (width, height) = (self.pixmap.width() as usize, self.pixmap.height() as usize);
        let Some(view) = View::new(plane, density, levels, self.scale) else {
            return;
        };
        let Some((left, top, right, bottom)) = view.bounds((width, height)) else {
            return;
        };
        let (pixels, _) = self.pixmap.data_mut().as_chunks_mut::<4>();
        for y in top..bottom {
            let row = &mut pixels[y * width + left..y * width + right];
            view.row(row, left, y, |run, line| line.walk(run, false, &put));
        }
    }
}

fn opacity(alpha: f32) -> u32 {
    (alpha.clamp(0.0, 1.0) * 256.0) as u32
}

/// Blends over an opaque picture.
fn over(alpha: f32) -> impl Fn(Packed, &mut [u8; 4]) {
    let opacity = opacity(alpha);
    move |color, pixel| color.over(pixel, opacity)
}

/// Texture coordinates are 16.16 fixed-point numbers.
const ONE: i32 = 1 << 16;
/// Perspective is exact at the ends of runs this long and linear in between.
const RUN: usize = 16;

fn fixed(texel: f32) -> i32 {
    // Far outside of any texture, where only its edge is seen.
    (texel.clamp(-8000.0, 8000.0) * ONE as f32) as i32
}

/// A texture on a plane, as the picture sees it.
struct View<'a> {
    levels: Vec<Level<'a>>,
    size: (f32, f32),
    /// Texels to pixels, and pixels to texels.
    forward: Homography,
    back: Homography,
}

impl<'a> View<'a> {
    /// The plane is given in units around the centre of the texture. There is
    /// nothing to see when it is turned edge on.
    fn new(plane: Homography, density: f32, levels: &[&'a Pixmap], scale: f32) -> Option<Self> {
        let texture = levels[0];
        let size = (texture.width() as f32, texture.height() as f32);
        let mut forward = plane.map(|[u, v, o]| {
            let (u, v) = (u / density, v / density);
            [u, v, o - u * size.0 / 2.0 - v * size.1 / 2.0]
        });
        for row in &mut forward[..2] {
            *row = row.map(|v| v * scale);
        }
        Some(Self {
            back: invert(forward)?,
            levels: levels
                .iter()
                .enumerate()
                .map(|(shrink, level)| Level::new(level, shrink as u32))
                .collect(),
            size,
            forward,
        })
    }

    /// Texel coordinates of a pixel, before the division by the last one.
    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        self.back.map(|[a, b, c]| a * x + b * y + c)
    }

    /// Hands out a row of pixels in short runs with the texels they show.
    #[inline]
    fn row(
        &self,
        pixels: &mut [[u8; 4]],
        left: usize,
        y: usize,
        mut draw: impl FnMut(&mut [[u8; 4]], Line<'_>),
    ) {
        let y = y as f32 + 0.5;
        let (near, far, blend) = self.detail(left as f32 + pixels.len() as f32 / 2.0, y);
        let [mut u, mut v, mut w] = self.at(left as f32 + 0.5, y);
        let [du, dv, dw] = self.back.map(|row| row[0]);
        for run in pixels.chunks_mut(RUN) {
            let from = (fixed(u / w), fixed(v / w));
            let steps = run.len() as f32;
            u += du * steps;
            v += dv * steps;
            w += dw * steps;
            let to = (fixed(u / w), fixed(v / w));
            let line = Line {
                near: &self.levels[near],
                far: &self.levels[far],
                blend,
                from,
                to,
                limit: (fixed(self.size.0), fixed(self.size.1)),
            };
            draw(run, line);
        }
    }

    /// The two levels nearest to the size of a texel in this row, and how much
    /// of the second to take: the cloth is nearly level in the picture.
    fn detail(&self, x: f32, y: f32) -> (usize, usize, u32) {
        let last = self.levels.len() - 1;
        if last == 0 {
            return (0, 0, 0);
        }
        let [u, v, w] = self.at(x, y);
        let along = |axis: usize| {
            let [du, dv, dw] = self.back.map(|row| row[axis]);
            (du - u / w * dw).hypot(dv - v / w * dw)
        };
        let level = (along(0).max(along(1)) / w.abs()).log2();
        let level = level.clamp(0.0, last as f32);
        let near = level as usize;
        let far = (near + 1).min(last);
        (near, far, (level.fract() * 256.0) as u32)
    }

    /// The pixels the texture can reach, or nothing when it is out of view.
    fn bounds(&self, (width, height): (usize, usize)) -> Option<(usize, usize, usize, usize)> {
        let (tw, th) = self.size;
        let (mut left, mut top) = (f32::MAX, f32::MAX);
        let (mut right, mut bottom) = (f32::MIN, f32::MIN);
        for (u, v) in [(0.0, 0.0), (tw, 0.0), (0.0, th), (tw, th)] {
            let [x, y, w] = self.forward.map(|[a, b, c]| a * u + b * v + c);
            if w <= 0.0 {
                return Some((0, 0, width, height));
            }
            left = left.min(x / w);
            right = right.max(x / w);
            top = top.min(y / w);
            bottom = bottom.max(y / w);
        }
        let clip = |v: f32, limit: usize| (v.max(0.0) as usize).min(limit);
        let edges = (
            clip(left.floor(), width),
            clip(top.floor(), height),
            clip(right.ceil() + 1.0, width),
            clip(bottom.ceil() + 1.0, height),
        );
        (edges.0 < edges.2 && edges.1 < edges.3).then_some(edges)
    }
}

/// The texels behind a run of pixels.
struct Line<'a> {
    near: &'a Level<'a>,
    far: &'a Level<'a>,
    /// How much of `far` to take, up to 256.
    blend: u32,
    from: (i32, i32),
    to: (i32, i32),
    limit: (i32, i32),
}

impl Line<'_> {
    /// Without `endless`, there is nothing outside of the texture.
    #[inline]
    fn walk(&self, run: &mut [[u8; 4]], endless: bool, put: impl Fn(Packed, &mut [u8; 4])) {
        let count = run.len() as i32;
        let (mut x, mut y) = self.from;
        let (dx, dy) = ((self.to.0 - x) / count, (self.to.1 - y) / count);
        let clear = |x: i32, y: i32, edge: i32| {
            (-edge..self.limit.0 + edge).contains(&x) && (-edge..self.limit.1 + edge).contains(&y)
        };
        // Texels of every level around the whole run exist.
        let edge = -(ONE << (self.far.shrink + 1));
        let inside = clear(x, y, edge) && clear(self.to.0, self.to.1, edge);
        for pixel in run {
            let (u, v) = (x, y);
            x += dx;
            y += dy;
            let sample = |level: &Level<'_>| {
                if inside {
                    level.sample::<true>(u, v)
                } else {
                    level.sample::<false>(u, v)
                }
            };
            if !inside && !endless && !clear(u, v, ONE) {
                continue;
            }
            let mut color = sample(self.near);
            if self.blend != 0 {
                color = color.mix(sample(self.far), self.blend);
            }
            put(color, pixel);
        }
    }
}

pub(super) fn pixels((width, height): (u32, u32), scale: f32) -> (u32, u32) {
    let pixels = |n: u32| (n as f32 * scale).round() as u32;
    (pixels(width), pixels(height))
}

/// Sprites are kept in half-octave sizes, at least as large as they are seen.
fn detail(seen: f32) -> f32 {
    ((seen.clamp(0.5, 4.0).log2() * 2.0 - 0.01).ceil() / 2.0).exp2()
}

/// The four channels of a premultiplied pixel, 16 bits apart, so that one
/// multiplication does them all.
#[derive(Clone, Copy)]
struct Packed(u64);

impl Packed {
    const CHANNELS: u64 = 0x00ff_00ff_00ff_00ff;
    const HALVES: u32 = 0x00ff_00ff;

    #[inline]
    fn new(pixel: [u8; 4]) -> Self {
        let word = u32::from_le_bytes(pixel);
        let (even, odd) = (word & Self::HALVES, word >> 8 & Self::HALVES);
        Self(u64::from(even) | u64::from(odd) << 32)
    }

    /// `by` goes to 256.
    #[inline]
    fn mix(self, to: Self, by: u32) -> Self {
        let by = u64::from(by);
        Self((self.0 * (256 - by) + to.0 * by) >> 8 & Self::CHANNELS)
    }

    #[inline]
    fn pixel(self) -> [u8; 4] {
        (self.0 as u32 | ((self.0 >> 32) as u32) << 8).to_le_bytes()
    }

    /// Fills what `pixel` leaves open, and makes it opaque.
    #[inline]
    fn under(self, pixel: &mut [u8; 4]) {
        let top = Self::new(*pixel).0;
        let alpha = top >> 48;
        let rest = 256 - (alpha + (alpha >> 7));
        let sum = top + ((self.0 * rest) >> 8 & Self::CHANNELS);
        *pixel = Self(sum | 0xff << 48).pixel();
    }

    #[inline]
    fn over(self, pixel: &mut [u8; 4], opacity: u32) {
        let color = (self.0 * u64::from(opacity)) >> 8 & Self::CHANNELS;
        let alpha = color >> 48;
        if alpha == 0 {
            return;
        }
        let rest = 256 - (alpha + (alpha >> 7));
        let sum = color + ((Self::new(*pixel).0 * rest) >> 8 & Self::CHANNELS);
        // Frames are opaque.
        *pixel = Self(sum | 0xff << 48).pixel();
    }
}

struct Level<'a> {
    texels: &'a [[u8; 4]],
    row: usize,
    last: (i32, i32),
    /// How often it was halved.
    shrink: u32,
}

impl<'a> Level<'a> {
    fn new(pixmap: &'a Pixmap, shrink: u32) -> Self {
        Self {
            texels: pixmap.data().as_chunks::<4>().0,
            row: pixmap.width() as usize,
            last: (pixmap.width() as i32 - 1, pixmap.height() as i32 - 1),
            shrink,
        }
    }

    /// The colour at a point given in texels of the first level. Only a point
    /// `INSIDE` has all its four neighbours in the texture.
    #[inline(always)]
    fn sample<const INSIDE: bool>(&self, x: i32, y: i32) -> Packed {
        let (x, y) = ((x >> self.shrink) - ONE / 2, (y >> self.shrink) - ONE / 2);
        let (right, down) = ((x >> 8 & 255) as u32, (y >> 8 & 255) as u32);
        let (x, y) = (x >> 16, y >> 16);
        let fit = |v: i32, last: i32| if INSIDE { v } else { v.clamp(0, last) } as usize;
        let (left, next) = (fit(x, self.last.0), fit(x + 1, self.last.0));
        let above = fit(y, self.last.1) * self.row;
        let below = fit(y + 1, self.last.1) * self.row;
        let texel = |i: usize| Packed::new(self.texels[i]);
        let above = texel(above + left).mix(texel(above + next), right);
        let below = texel(below + left).mix(texel(below + next), right);
        above.mix(below, down)
    }
}

fn invert(m: Homography) -> Option<Homography> {
    let minor = |r: [usize; 2], c: [usize; 2]| {
        f64::from(m[r[0]][c[0]]) * f64::from(m[r[1]][c[1]])
            - f64::from(m[r[0]][c[1]]) * f64::from(m[r[1]][c[0]])
    };
    const REST: [[usize; 2]; 3] = [[1, 2], [0, 2], [0, 1]];
    let cofactor = |r: usize, c: usize| {
        let sign = if (r + c).is_multiple_of(2) { 1.0 } else { -1.0 };
        sign * minor(REST[r], REST[c])
    };
    let size: f64 = (0..3).map(|c| f64::from(m[0][c]) * cofactor(0, c)).sum();
    if size.abs() < 1e-9 {
        // A card seen exactly from its edge.
        return None;
    }
    Some(std::array::from_fn(|r| {
        std::array::from_fn(|c| (cofactor(c, r) / size) as f32)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_facing_the_view_keeps_its_place_and_colour() {
        let mut canvas = Canvas::new((40, 20), 1.0, String::new()).unwrap();
        canvas.wash([0, 0, 0], 1.0);
        let markup = r##"<rect x="-5" y="-5" width="10" height="10" fill="#ff8000"/>"##;
        let plane = [[1.0, 0.0, 30.0], [0.0, 1.0, 10.0], [0.0, 0.0, 1.0]];
        canvas.lay(markup, (12.0, 12.0), plane, 1.0, 1.0).unwrap();
        let (pixels, _) = canvas.pixels().as_chunks::<4>();
        let [r, g, b, a] = pixels[10 * 40 + 30];
        assert!(r >= 253 && (126..=129).contains(&g) && b == 0 && a == 255);
        assert_eq!(pixels[10 * 40 + 10], [0, 0, 0, 255]);
        assert_eq!(pixels[10 * 40 + 38], [0, 0, 0, 255]);
    }

    #[test]
    fn sprites_are_never_smaller_than_they_are_seen() {
        for seen in [0.6, 1.0, 1.3, 2.0, 2.7] {
            let kept = detail(seen);
            assert!(kept >= seen * 0.99 && kept <= seen * 1.45, "{seen} {kept}");
        }
        assert_eq!(detail(1.0), 1.0);
    }
}
