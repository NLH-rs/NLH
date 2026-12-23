//! A frame buffer that stamps cached vector sprites. Every sprite is drawn once
//! at the output scale and then only moved, turned and faded.

use std::{collections::HashMap, rc::Rc};

use resvg::tiny_skia::{Color, FilterQuality, Paint, Pixmap, PixmapPaint, Rect, Transform};

use super::super::art;

/// Counters make a new sprite for every value they pass.
const MAX_SPRITES: usize = 1024;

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
}

pub(super) struct Canvas {
    pixmap: Pixmap,
    scale: f32,
    /// Shared definitions every sprite may refer to.
    defs: String,
    sprites: HashMap<(u32, String), Rc<Pixmap>>,
    /// Extra size of the sprites drawn next.
    pub(super) zoom: f32,
}

impl Canvas {
    pub(super) fn new(size: (u32, u32), scale: f32, defs: String) -> Result<Self, String> {
        let pixels = |n: u32| (n as f32 * scale).round() as u32;
        Ok(Self {
            pixmap: Pixmap::new(pixels(size.0), pixels(size.1))
                .ok_or("cannot allocate a video frame")?,
            scale,
            defs,
            sprites: HashMap::new(),
            zoom: 1.0,
        })
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (self.pixmap.width(), self.pixmap.height())
    }

    /// Opaque frames are plain RGBA.
    pub(super) fn pixels(&self) -> &[u8] {
        self.pixmap.data()
    }

    pub(super) fn cover(&mut self, picture: &Pixmap) {
        self.pixmap.data_mut().copy_from_slice(picture.data());
    }

    pub(super) fn picture(&self, svg: &str) -> Result<Pixmap, String> {
        art::rasterize(svg, self.scale)
    }

    /// Darkens or tints the whole frame.
    pub(super) fn wash(&mut self, [r, g, b]: [u8; 3], alpha: f32) {
        let alpha = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
        if alpha == 0 {
            return;
        }
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(r, g, b, alpha));
        let (w, h) = self.size();
        if let Some(all) = Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
            self.pixmap
                .fill_rect(all, &paint, Transform::identity(), None);
        }
    }

    /// Draws `markup`, whose origin is its centre, in a `width` by `height`
    /// box at `at`.
    pub(super) fn stamp(
        &mut self,
        markup: &str,
        (width, height): (f32, f32),
        at: At,
    ) -> Result<(), String> {
        if at.alpha < 0.004 || at.scale.0.abs() < 0.01 || at.scale.1.abs() < 0.01 {
            return Ok(());
        }
        let key = (self.zoom.to_bits(), markup.to_owned());
        let sprite = match self.sprites.get(&key) {
            Some(sprite) => Rc::clone(sprite),
            None => {
                let (left, top) = (-width / 2.0, -height / 2.0);
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="{left} {top} {width} {height}"><defs>{}</defs><g font-family="Manrope, sans-serif">{markup}</g></svg>"#,
                    self.defs
                );
                let sprite = Rc::new(art::rasterize(&svg, self.scale * self.zoom)?);
                if self.sprites.len() >= MAX_SPRITES {
                    self.sprites.clear();
                }
                self.sprites.insert(key, Rc::clone(&sprite));
                sprite
            }
        };
        let (w, h) = (sprite.width() as f32, sprite.height() as f32);
        let (mut x, mut y) = (at.x * self.scale, at.y * self.scale);
        let still = at.scale == (1.0, 1.0) && at.turn == 0.0;
        if still {
            // Whole pixels keep text at rest sharp.
            x = (x - w / 2.0).round() + w / 2.0;
            y = (y - h / 2.0).round() + h / 2.0;
        }
        let transform = Transform::from_translate(-w / 2.0, -h / 2.0)
            .post_scale(at.scale.0, at.scale.1)
            .post_rotate(at.turn)
            .post_translate(x, y);
        let paint = PixmapPaint {
            opacity: at.alpha,
            quality: if still {
                FilterQuality::Nearest
            } else {
                FilterQuality::Bilinear
            },
            ..PixmapPaint::default()
        };
        self.pixmap
            .draw_pixmap(0, 0, sprite.as_ref().as_ref(), &paint, transform, None);
        Ok(())
    }
}
