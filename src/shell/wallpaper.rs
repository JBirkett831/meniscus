//! The wallpaper: an image drawn as the page, under everything, cut to
//! cover each monitor. Decoded when the setting changes, uploaded to the GPU
//! when first drawn.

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
    utils::Transform,
};

use crate::model::{Size, settings::cover};

/// Images bigger than this (either side, px) are scaled down first.
const MAX_SIDE: u32 = 4096;

#[derive(Default)]
pub struct Wallpaper {
    path: Option<String>,
    /// The decoded image (premultiplied RGBA) until it is uploaded.
    pixels: Option<Vec<u8>>,
    size: (u32, u32),
    buffer: Option<TextureBuffer<GlesTexture>>,
}

/// Decode the image at `path` as premultiplied RGBA, at most `MAX_SIDE` big.
/// An image's pixels and size.
type Image = (Vec<u8>, (u32, u32));

fn load(path: &str) -> Result<Image, Box<dyn std::error::Error>> {
    let image = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?;
    let mut rgba = image.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w > MAX_SIDE || h > MAX_SIDE {
        let k = MAX_SIDE as f64 / w.max(h) as f64;
        let (nw, nh) = (
            ((w as f64 * k).round() as u32).max(1),
            ((h as f64 * k).round() as u32).max(1),
        );
        rgba = image::imageops::resize(&rgba, nw, nh, image::imageops::FilterType::Triangle);
    }
    let size = rgba.dimensions();
    let mut pixels = rgba.into_raw();
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    Ok((pixels, size))
}

impl Wallpaper {
    /// Whether the chosen image (if any) has been read.
    pub(crate) fn decoded(&self) -> bool {
        self.path.is_none() || self.pixels.is_some() || self.buffer.is_some()
    }

    /// Show the image at `path` from now on (`None`: no wallpaper). True if
    /// it has to be read: see `MeniscusState::set_wallpaper`.
    fn choose(&mut self, path: Option<&str>) -> bool {
        if self.path.as_deref() == path {
            return false;
        }
        *self = Wallpaper {
            path: path.map(str::to_string),
            ..Wallpaper::default()
        };
        path.is_some()
    }

    /// The image at `path` was read. Ignored if another one was chosen since.
    fn loaded(&mut self, path: &str, result: Result<Image, String>) -> bool {
        if self.path.as_deref() != Some(path) {
            return false;
        }
        match result {
            Ok((pixels, size)) => {
                tracing::info!(path, w = size.0, h = size.1, "wallpaper");
                self.pixels = Some(pixels);
                self.size = size;
                self.buffer = None;
                true
            }
            Err(err) => {
                tracing::warn!(path, %err, "could not read the wallpaper");
                false
            }
        }
    }

    /// The wallpaper covering a page `page` big (logical px) at its top-left.
    pub fn element(
        &mut self,
        renderer: &mut GlesRenderer,
        page: Size,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        if self.buffer.is_none() {
            let pixels = self.pixels.take()?;
            let (w, h) = (self.size.0 as i32, self.size.1 as i32);
            match TextureBuffer::from_memory(
                renderer,
                &pixels,
                Fourcc::Abgr8888,
                (w, h),
                false,
                1,
                Transform::Normal,
                None,
            ) {
                Ok(buffer) => self.buffer = Some(buffer),
                Err(err) => {
                    tracing::warn!(?err, "could not upload the wallpaper");
                    return None;
                }
            }
        }
        let buffer = self.buffer.as_ref()?;
        let (x, y, w, h) = cover((self.size.0 as f64, self.size.1 as f64), (page.w, page.h));
        Some(TextureRenderElement::from_texture_buffer(
            (0.0, 0.0),
            buffer,
            None,
            Some(smithay::utils::Rectangle::new((x, y).into(), (w, h).into())),
            Some((page.w.round() as i32, page.h.round() as i32).into()),
            Kind::Unspecified,
        ))
    }
}

impl super::MeniscusState {
    /// Show the image at `path` as the page (`None`: the plain colour). It
    /// is decoded on its own thread: a big image (or a path that never
    /// answers, like a pipe) must not stop the screen and input meanwhile.
    pub(crate) fn set_wallpaper(&mut self, path: Option<&str>) {
        if !self.wallpaper.choose(path) {
            return;
        }
        let Some(path) = path.map(str::to_string) else {
            return;
        };
        let (tx, rx) = smithay::reexports::calloop::channel::channel();
        let spawned = std::thread::Builder::new()
            .name("wallpaper".into())
            .spawn(move || {
                let result = load(&path).map_err(|e| e.to_string());
                let _ = tx.send((path, result));
            });
        if let Err(err) = spawned {
            tracing::warn!(%err, "could not read the wallpaper");
            return;
        }
        // The source goes by itself once the thread is done (and its
        // sender dropped).
        let inserted = self.loop_handle.insert_source(rx, |event, _, state| {
            use smithay::reexports::calloop::channel::Event;
            if let Event::Msg((path, result)) = event
                && state.wallpaper.loaded(&path, result)
            {
                // The frosted glass shows the page: draw it again.
                state.backdrops.clear();
                state.needs_redraw = true;
            }
        });
        if let Err(err) = inserted {
            tracing::warn!(%err, "could not wait for the wallpaper");
        }
    }
}
