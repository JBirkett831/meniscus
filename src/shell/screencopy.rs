//! Screen copies (wlr-screencopy): how `xdg-desktop-portal-wlr` shares the
//! screen in a browser or call, and how `grim` takes screenshots.
//!
//! A client asks for a frame of the output (or a region of it), meniscus
//! says what shm buffer it needs, the client hands one over, and the next
//! time meniscus can render it draws the page into that buffer and says
//! `ready` (or `failed`). Only shm buffers are offered (ARGB8888).

use std::time::{SystemTime, UNIX_EPOCH};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        protocol::{wl_buffer::WlBuffer, wl_shm},
    },
    utils::{Rectangle, Transform},
    wayland::shm::with_buffer_contents_mut,
};
use wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};

use super::{MeniscusState, render::Show};

/// What one frame request is for: a region of the output, in physical px.
#[derive(Debug, Clone)]
pub struct FrameRequest {
    /// Which monitor (output name), and which part of it.
    output: String,
    region: Rectangle<i32, smithay::utils::Physical>,
}

/// A frame waiting for meniscus to draw into the buffer it was given.
#[derive(Debug)]
pub struct PendingCopy {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    output: String,
    region: Rectangle<i32, smithay::utils::Physical>,
    with_damage: bool,
}

/// The screencopy global, created once.
pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<MeniscusState, ZwlrScreencopyManagerV1, _>(3, ());
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for MeniscusState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for MeniscusState {
    fn request(
        state: &mut Self,
        _: &Client,
        manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let find = |wl: &smithay::reexports::wayland_server::protocol::wl_output::WlOutput| {
            state
                .outputs()
                .into_iter()
                .find(|o| o.owns(wl))
                .unwrap_or_else(|| state.output.clone())
        };
        let (frame, output, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput { frame, output, .. } => {
                let output = find(&output);
                let whole = output_rect(&output);
                (frame, output, whole)
            }
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                output,
                x,
                y,
                width,
                height,
                ..
            } => {
                // The region is in logical px; copy the physical pixels of
                // the part that is on the output.
                let output = find(&output);
                let whole = output_rect(&output);
                let scale = output.current_scale().fractional_scale();
                let logical = Rectangle::<i32, smithay::utils::Logical>::new(
                    (x, y).into(),
                    (width, height).into(),
                );
                let physical = logical.to_f64().to_physical_precise_round(scale);
                (
                    frame,
                    output,
                    physical.intersection(whole).unwrap_or_default(),
                )
            }
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };
        let frame = data_init.init(
            frame,
            FrameRequest {
                output: output.name(),
                region,
            },
        );
        if region.size.w <= 0 || region.size.h <= 0 {
            frame.failed();
            return;
        }
        let (w, h) = (region.size.w as u32, region.size.h as u32);
        frame.buffer(wl_shm::Format::Argb8888, w, h, w * 4);
        if manager.version() >= 3 {
            frame.buffer_done();
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameRequest> for MeniscusState {
    fn request(
        state: &mut Self,
        _: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameRequest,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, with_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        state.copies.push(PendingCopy {
            frame: frame.clone(),
            buffer,
            output: data.output.clone(),
            region: data.region,
            with_damage,
        });
        state.needs_redraw = true;
    }
}

/// An output's whole area in its own physical px.
fn output_rect(output: &smithay::output::Output) -> Rectangle<i32, smithay::utils::Physical> {
    let size = output.current_mode().map(|m| m.size).unwrap_or_default();
    Rectangle::from_size(size)
}

impl MeniscusState {
    /// Whether screen copies or screenshots are waiting to be drawn.
    pub fn has_copies(&self) -> bool {
        !self.copies.is_empty() || !self.shots.is_empty()
    }

    /// Draw the page into every waiting screenshot and screen copy, with
    /// `renderer`. With no renderer (no GPU) they fail.
    pub fn serve_copies(&mut self, mut renderer: Option<&mut GlesRenderer>) {
        self.serve_shots(renderer.as_deref_mut());
        let copies = std::mem::take(&mut self.copies);
        if copies.is_empty() {
            return;
        }
        // Each monitor asked for is drawn once.
        let mut pixels: std::collections::HashMap<String, Option<(i32, Vec<u8>)>> =
            std::collections::HashMap::new();
        for copy in copies {
            if !copy.frame.is_alive() {
                continue;
            }
            if !pixels.contains_key(&copy.output) {
                let drawn = renderer
                    .as_deref_mut()
                    .and_then(|r| self.render_for_copy(r, &copy.output, Show::Copy));
                pixels.insert(copy.output.clone(), drawn);
            }
            let ok = pixels[&copy.output]
                .as_ref()
                .is_some_and(|(w, p)| write_region(&copy.buffer, *w, p, copy.region));
            if !ok {
                copy.frame.failed();
                continue;
            }
            copy.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
            if copy.with_damage && copy.frame.version() >= 2 {
                copy.frame
                    .damage(0, 0, copy.region.size.w as u32, copy.region.size.h as u32);
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let secs = now.as_secs();
            copy.frame
                .ready((secs >> 32) as u32, secs as u32, now.subsec_nanos());
        }
    }

    /// A whole monitor (what `show` asks for of it), rendered offscreen:
    /// (width, RGBA rows top to bottom).
    pub(crate) fn render_for_copy(
        &mut self,
        renderer: &mut GlesRenderer,
        name: &str,
        show: Show,
    ) -> Option<(i32, Vec<u8>)> {
        let output = self.outputs().into_iter().find(|o| o.name() == name)?;
        let rect = output_rect(&output);
        let (w, h) = (rect.size.w, rect.size.h);
        if w <= 0 || h <= 0 {
            return None;
        }
        let scale = output.current_scale().fractional_scale();
        let elements = self.render_monitor_as(renderer, name, scale, show);
        let colour = self.page_colour();
        let mut texture: GlesTexture = renderer
            .create_buffer(Fourcc::Abgr8888, (w, h).into())
            .ok()?;
        let mut damage = OutputDamageTracker::new((w, h), scale, Transform::Normal);
        let mut fb = renderer.bind(&mut texture).ok()?;
        let result = damage
            .render_output(renderer, &mut fb, 0, &elements, colour)
            .ok()?;
        result.sync.wait().ok()?;
        let mapping = renderer
            .copy_framebuffer(&fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888)
            .ok()?;
        let pixels = renderer.map_texture(&mapping).ok()?.to_vec();
        Some((w, pixels))
    }
}

/// Copy `region` of the RGBA image `pixels` (rows of `width`) into the
/// client's shm `buffer` as ARGB8888 (bytes B, G, R, A). False if the
/// buffer isn't a matching shm buffer.
fn write_region(
    buffer: &WlBuffer,
    width: i32,
    pixels: &[u8],
    region: Rectangle<i32, smithay::utils::Physical>,
) -> bool {
    with_buffer_contents_mut(buffer, |ptr, len, data| {
        let (w, h) = (region.size.w, region.size.h);
        if data.width != w
            || data.height != h
            || data.stride < w * 4
            || data.format != wl_shm::Format::Argb8888 && data.format != wl_shm::Format::Xrgb8888
        {
            return false;
        }
        let stride = data.stride as usize;
        let offset = data.offset as usize;
        if offset + stride * (h as usize - 1) + (w as usize * 4) > len {
            return false;
        }
        // SAFETY: Smithay maps the client's shm pool and guarantees `ptr` is
        // valid for `len` bytes, for writing, for the length of this closure;
        // the slice doesn't outlive it. The client could write to the same
        // shared memory at the same time; it would only spoil its own copy.
        #[allow(unsafe_code)]
        let out = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
        for row in 0..h as usize {
            let src_row = (region.loc.y as usize + row) * width as usize * 4;
            let dst_row = offset + row * stride;
            for col in 0..w as usize {
                let s = src_row + (region.loc.x as usize + col) * 4;
                let d = dst_row + col * 4;
                let Some(px) = pixels.get(s..s + 4) else {
                    return false;
                };
                out[d] = px[2];
                out[d + 1] = px[1];
                out[d + 2] = px[0];
                out[d + 3] = px[3];
            }
        }
        true
    })
    .unwrap_or(false)
}
