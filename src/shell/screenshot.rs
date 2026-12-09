//! Screenshots: Print takes the pointer's monitor, Alt+Print the focused
//! drop on a transparent background. Drawn on the main loop (the GPU lives
//! there), encoded and saved on a thread of its own so a slow disk never
//! stops the screen.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use smithay::backend::renderer::gles::GlesRenderer;

use super::{MeniscusState, render::Show};
use crate::model::{
    Drop, Size,
    screenshot::{
        Crop, Shot, ShotTarget, crop, drop_or_screen, failure_notice, file_stem, mask_to_drop,
        notice, screenshots_dir, unique_name,
    },
};

/// A screenshot waiting to be drawn.
#[derive(Debug)]
pub struct PendingShot {
    pub target: ShotTarget,
}

/// The white flash over what was just taken, from `start` (motion ms).
#[derive(Debug, Clone)]
pub(crate) struct Flash {
    pub target: ShotTarget,
    pub start: u64,
}

/// What a saved screenshot comes back as: its file and its PNG bytes, or
/// why it failed, in plain English.
pub type Saved = Result<(PathBuf, Arc<[u8]>), String>;

/// The drop to cut a picture to: its outline (page-local), page size and
/// the monitor's scale.
struct Mask {
    drop: Drop,
    page: Size,
    scale: f64,
}

/// Tries at a free name before giving up (a second's worth is plenty).
const MAX_TRIES: u32 = 1000;

impl MeniscusState {
    /// Take a screenshot of the pointer's monitor, or (Alt+Print) of the
    /// focused drop. Drawn the next time the screen is drawn. Nothing while
    /// locked.
    pub fn take_screenshot(&mut self, shot: Shot) {
        if self.is_locked() {
            return;
        }
        let p = self.pointer_location();
        let pointer_monitor = self
            .desk
            .monitor_at(crate::model::Point::new(p.x, p.y))
            .or_else(|| self.desk.monitors().first().map(|m| m.name.as_str()))
            .map(str::to_string);
        let Some(pointer_monitor) = pointer_monitor else {
            return;
        };
        let focused = self.desk.focused().and_then(|id| {
            let (monitor, _, _) = self.desk.local(id)?;
            let usable = !self.desk.is_away(id) && !self.desk.is_full(id);
            Some((id, monitor, usable))
        });
        let target = drop_or_screen(shot, &pointer_monitor, focused);
        tracing::info!(?target, "screenshot");
        self.shots.push(PendingShot { target });
        self.needs_redraw = true;
    }

    /// Draw every waiting screenshot with `renderer` and hand it to a
    /// thread to save. Called first in `serve_copies`.
    pub(crate) fn serve_shots(&mut self, mut renderer: Option<&mut GlesRenderer>) {
        for shot in std::mem::take(&mut self.shots) {
            // Locked since it was asked for: the lock screen is no picture.
            if self.is_locked() {
                continue;
            }
            let drawn = renderer
                .as_deref_mut()
                .and_then(|r| self.draw_shot(r, &shot.target));
            let Some((w, h, rgba, crop, mask)) = drawn else {
                self.shot_failed("Could not draw the screen");
                continue;
            };
            let dir = match &self.shots_dir {
                Some(dir) => dir.clone(),
                None => match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
                    Some(home) => screenshots_dir(Path::new(&home)),
                    None => {
                        self.shot_failed("Could not find your home folder");
                        continue;
                    }
                },
            };
            self.save_shot(shot.target, dir, (w, h, rgba), crop, mask);
        }
    }

    /// The monitor's pixels for `target`, and for a drop the part to keep
    /// and the outline to cut it to.
    #[allow(clippy::type_complexity)]
    fn draw_shot(
        &mut self,
        renderer: &mut GlesRenderer,
        target: &ShotTarget,
    ) -> Option<(u32, u32, Vec<u8>, Option<Crop>, Option<Mask>)> {
        let drawn = self.draw_shot_of(renderer, target);
        // A drop that can't be cropped (or is gone by now): the whole screen.
        match (drawn, target) {
            (None, ShotTarget::Drop { monitor, .. }) => self.draw_shot_of(
                renderer,
                &ShotTarget::Screen {
                    monitor: monitor.clone(),
                },
            ),
            (drawn, _) => drawn,
        }
    }

    #[allow(clippy::type_complexity)]
    fn draw_shot_of(
        &mut self,
        renderer: &mut GlesRenderer,
        target: &ShotTarget,
    ) -> Option<(u32, u32, Vec<u8>, Option<Crop>, Option<Mask>)> {
        let (monitor, show) = match target {
            ShotTarget::Screen { monitor } => (monitor, Show::Shot),
            ShotTarget::Drop { monitor, id } => (monitor, Show::Drop(*id)),
        };
        let output = self.outputs().into_iter().find(|o| o.name() == *monitor)?;
        let scale = output.current_scale().fractional_scale();
        let (w, rgba) = self.render_for_copy(renderer, monitor, show)?;
        if w <= 0 || rgba.is_empty() {
            return None;
        }
        let h = (rgba.len() / (w as usize * 4)) as i32;
        let (crop, mask) = match target {
            ShotTarget::Screen { .. } => (None, None),
            ShotTarget::Drop { id, .. } => {
                let (_, drop, page) = self.desk.local(*id)?;
                let c = crop(&drop, page, scale, (w, h))?;
                (Some(c), Some(Mask { drop, page, scale }))
            }
        };
        Some((w as u32, h as u32, rgba, crop, mask))
    }

    /// Cut, encode and write the picture on a thread named `screenshot`;
    /// `shot_done` hears how it went.
    fn save_shot(
        &mut self,
        target: ShotTarget,
        dir: PathBuf,
        (w, h, rgba): (u32, u32, Vec<u8>),
        crop: Option<Crop>,
        mask: Option<Mask>,
    ) {
        let (tx, rx) = smithay::reexports::calloop::channel::channel::<Saved>();
        let spawned = std::thread::Builder::new()
            .name("screenshot".into())
            .spawn(move || {
                let _ = tx.send(save(&dir, w, h, rgba, crop, mask));
            });
        if let Err(err) = spawned {
            tracing::warn!(%err, "could not start saving the screenshot");
            self.shot_failed("Could not save the picture");
            return;
        }
        // The source goes by itself once the thread is done.
        let inserted = self.loop_handle.insert_source(rx, move |event, _, state| {
            if let smithay::reexports::calloop::channel::Event::Msg(result) = event {
                state.shot_done(result, target.clone());
            }
        });
        if let Err(err) = inserted {
            tracing::warn!(%err, "could not wait for the screenshot");
        }
    }

    /// A screenshot was saved (or not).
    pub(crate) fn shot_done(&mut self, result: Saved, target: ShotTarget) {
        match result {
            Ok((path, png)) => {
                tracing::info!(path = %path.display(), bytes = png.len(), ?target, "screenshot saved");
                smithay::wayland::selection::data_device::set_data_device_selection(
                    &self.dh,
                    &self.seat,
                    vec!["image/png".into()],
                    Some(png),
                );
                self.spawn(&notice(&path));
                // Motion off (an accessibility choice) means no flash.
                if self.motion_enabled {
                    self.flash = Some(Flash {
                        target,
                        start: self.motion_now(),
                    });
                    self.needs_redraw = true;
                }
            }
            Err(reason) => self.shot_failed(&reason),
        }
    }

    fn shot_failed(&mut self, reason: &str) {
        tracing::warn!(reason, "screenshot failed");
        self.spawn(&failure_notice(reason));
    }
}

/// On the `screenshot` thread: cut `rgba` (`w` x `h`) to `crop`, mask it to
/// the drop, encode it and write it to a new file in `dir`.
fn save(
    dir: &Path,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    crop: Option<Crop>,
    mask: Option<Mask>,
) -> Saved {
    let (w, h, mut rgba) = match crop {
        Some(c) => (c.w as u32, c.h as u32, cut(&rgba, w, c)),
        None => (w, h, rgba),
    };
    if let (Some(c), Some(m)) = (crop, &mask) {
        mask_to_drop(&mut rgba, c, &m.drop, m.page, m.scale);
    }
    let png = encode(w, h, &rgba).map_err(|err| {
        tracing::warn!(%err, "could not encode the screenshot");
        "Could not make the picture".to_string()
    })?;
    let stem = file_stem(jiff::Zoned::now().datetime());
    let path = write_new(dir, &stem, &png).map_err(|err| {
        tracing::warn!(%err, dir = %dir.display(), "could not write the screenshot");
        if err.kind() == std::io::ErrorKind::StorageFull {
            "No room on the disk".to_string()
        } else {
            format!("Could not write to {}", shown(dir))
        }
    })?;
    Ok((path, png.into()))
}

/// The rows of `crop` out of an RGBA image `width` wide.
fn cut(rgba: &[u8], width: u32, c: Crop) -> Vec<u8> {
    let (width, row) = (width as usize, c.w as usize * 4);
    let mut out = Vec::with_capacity(row * c.h as usize);
    for y in c.y as usize..(c.y + c.h) as usize {
        let start = (y * width + c.x as usize) * 4;
        out.extend_from_slice(&rgba[start..start + row]);
    }
    out
}

fn encode(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(out)
}

/// Write `bytes` to `<stem>.png` in `dir` (made if missing), or
/// `<stem> (2).png` and so on if that is taken. Never overwrites.
fn write_new(dir: &Path, stem: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for n in 1..=MAX_TRIES {
        let path = dir.join(unique_name(stem, n));
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                if let Err(err) = file.write_all(bytes) {
                    // No half-written picture left behind.
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(err);
                }
                return Ok(path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// A folder as people say it: under the home folder, without it
/// ("Pictures/Screenshots").
fn shown(dir: &Path) -> String {
    std::env::var_os("HOME")
        .and_then(|home| dir.strip_prefix(home).ok().map(Path::to_path_buf))
        .filter(|rel| !rel.as_os_str().is_empty())
        .unwrap_or_else(|| dir.to_path_buf())
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_a_number_and_nothing_is_overwritten() {
        let dir = std::env::temp_dir().join(format!("meniscus-write-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = write_new(&dir, "Screenshot x", b"one").unwrap();
        let b = write_new(&dir, "Screenshot x", b"two").unwrap();
        assert_eq!(a.file_name().unwrap(), "Screenshot x.png");
        assert_eq!(b.file_name().unwrap(), "Screenshot x (2).png");
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_crop_keeps_just_its_rows() {
        // 3x2 image, pixel value = index.
        let rgba: Vec<u8> = (0..6u8).flat_map(|i| [i; 4]).collect();
        let c = Crop {
            x: 1,
            y: 1,
            w: 2,
            h: 1,
        };
        assert_eq!(cut(&rgba, 3, c), [[4u8; 4], [5u8; 4]].concat());
    }
}
