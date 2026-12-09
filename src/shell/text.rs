//! Grey text, drawn with Inter (Safyre's font) through fontdue.
//!
//! Text is rasterised at the screen's real pixel size and handed to Smithay
//! with its logical size, so it stays sharp at fractional scales. Rendered
//! strings are cached as textures.

use std::{collections::HashMap, path::Path, process::Command};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                texture::{TextureBuffer, TextureRenderElement},
            },
            gles::{GlesRenderer, GlesTexture},
        },
    },
    utils::{Logical, Point as SPoint, Size as SSize, Transform},
};

/// Where Safyre installs Inter (phase 1).
const INTER: &str = "/usr/share/fonts/rsms-inter-fonts/Inter-Regular.ttf";
/// Cached strings, at most.
const MAX_CACHED: usize = 512;

/// One cached string: its texture and logical size.
struct Rendered {
    buffer: TextureBuffer<GlesTexture>,
    /// Logical size, and the texture's size in pixels.
    size: (f64, f64),
    pixels: (i32, i32),
}

pub struct Text {
    font: Option<fontdue::Font>,
    cache: HashMap<(String, u32, u32, u64), Rendered>,
}

impl Text {
    /// Load Inter, or failing that whatever fontconfig calls "sans". With no
    /// font at all, text is simply not drawn (said once in the log).
    pub fn load() -> Self {
        let path = if Path::new(INTER).is_file() {
            Some(INTER.to_string())
        } else {
            Command::new("fc-match")
                .args(["-f", "%{file}", "sans"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .filter(|p| Path::new(p).is_file())
        };
        let font = path.and_then(|p| {
            let bytes = std::fs::read(&p).ok()?;
            fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).ok()
        });
        if font.is_none() {
            tracing::warn!("no font found: the half-ring will show no names");
        }
        Self {
            font,
            cache: HashMap::new(),
        }
    }

    /// Logical width of `text` at `size` px.
    pub fn width(&self, text: &str, size: f64) -> f64 {
        let Some(font) = &self.font else { return 0.0 };
        let px = size as f32;
        let mut width = 0.0;
        let mut prev = None;
        for c in text.chars() {
            if let Some(p) = prev {
                width += font.horizontal_kern(p, c, px).unwrap_or(0.0);
            }
            width += font.metrics(c, px).advance_width;
            prev = Some(c);
        }
        width as f64
    }

    /// `text` at `size` logical px in `grey` (0 = black, 1 = white), its left
    /// end at `start` with `start.y` on the middle of the line. `None` if
    /// there is no font or nothing to draw.
    pub fn element(
        &mut self,
        renderer: &mut GlesRenderer,
        text: &str,
        size: f64,
        grey: f32,
        start: SPoint<f64, Logical>,
        scale: f64,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        self.element_faded(renderer, text, size, grey, start, scale, 1.0)
    }

    /// `element`, faded by `alpha`.
    #[allow(clippy::too_many_arguments)]
    pub fn element_faded(
        &mut self,
        renderer: &mut GlesRenderer,
        text: &str,
        size: f64,
        grey: f32,
        start: SPoint<f64, Logical>,
        scale: f64,
        alpha: f32,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        if text.is_empty() {
            return None;
        }
        let key = (
            text.to_string(),
            (size * 100.0) as u32,
            (grey * 255.0) as u32,
            scale.to_bits(),
        );
        if !self.cache.contains_key(&key) {
            if self.cache.len() >= MAX_CACHED {
                self.cache.clear();
            }
            let rendered = self.render(renderer, text, size, grey, scale)?;
            self.cache.insert(key.clone(), rendered);
        }
        let rendered = self.cache.get(&key)?;
        let (w, h) = rendered.size;
        let top_left: SPoint<f64, Logical> = (start.x, start.y - h / 2.0).into();
        Some(TextureRenderElement::from_texture_buffer(
            top_left
                .to_physical_precise_round::<f64, i32>(scale)
                .to_f64(),
            &rendered.buffer,
            // Unfaded exactly as before (no alpha at all).
            (alpha < 1.0).then_some(alpha),
            // The whole texture (at buffer scale 1, its pixels), shown at
            // its logical size: so it is drawn 1:1 on screen.
            Some(smithay::utils::Rectangle::from_size(
                (rendered.pixels.0 as f64, rendered.pixels.1 as f64).into(),
            )),
            Some(SSize::from((w.ceil() as i32, h.ceil() as i32))),
            Kind::Unspecified,
        ))
    }

    fn render(
        &self,
        renderer: &mut GlesRenderer,
        text: &str,
        size: f64,
        grey: f32,
        scale: f64,
    ) -> Option<Rendered> {
        let font = self.font.as_ref()?;
        let px = (size * scale) as f32;
        let line = font.horizontal_line_metrics(px)?;
        // Logical size rounded up, then the pixel buffer to match exactly.
        let lw = (self.width(text, size) + 2.0).ceil();
        let lh = ((line.ascent - line.descent) as f64 / scale).ceil();
        let (w, h) = (
            ((lw * scale).round() as usize).max(1),
            ((lh * scale).round() as usize).max(1),
        );
        let mut alpha = vec![0f32; w * h];
        let baseline = (h as f32 + line.ascent + line.descent) / 2.0;
        let mut x = scale as f32;
        let mut prev = None;
        for c in text.chars() {
            if let Some(p) = prev {
                x += font.horizontal_kern(p, c, px).unwrap_or(0.0);
            }
            let (m, bitmap) = font.rasterize(c, px);
            let gx = (x + m.xmin as f32).round() as i64;
            let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i64;
            for row in 0..m.height {
                for col in 0..m.width {
                    let (tx, ty) = (gx + col as i64, gy + row as i64);
                    if tx < 0 || ty < 0 || tx >= w as i64 || ty >= h as i64 {
                        continue;
                    }
                    let a = bitmap[row * m.width + col] as f32 / 255.0;
                    let slot = &mut alpha[ty as usize * w + tx as usize];
                    *slot = (*slot + a).min(1.0);
                }
            }
            x += m.advance_width;
            prev = Some(c);
        }
        // Premultiplied RGBA, byte order R G B A.
        let mut pixels = Vec::with_capacity(w * h * 4);
        for a in alpha {
            let g = (grey * a * 255.0).round() as u8;
            pixels.extend_from_slice(&[g, g, g, (a * 255.0).round() as u8]);
        }
        let buffer = TextureBuffer::from_memory(
            renderer,
            &pixels,
            Fourcc::Abgr8888,
            (w as i32, h as i32),
            false,
            1,
            Transform::Normal,
            None,
        )
        .map_err(|err| tracing::warn!(?err, "could not upload text"))
        .ok()?;
        Some(Rendered {
            buffer,
            size: (lw, lh),
            pixels: (w as i32, h as i32),
        })
    }
}
