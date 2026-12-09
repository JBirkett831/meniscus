//! Screenshot rules: which key takes which picture, what the file is called,
//! which part of the screen it covers, and the flash and notice that follow.
//! Plain Rust: no Smithay, no clock, no disk.

use std::path::{Path, PathBuf};

use super::{Drop, Region, Size, WindowId};

/// What a screenshot key takes a picture of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shot {
    Screen,
    Drop,
}

/// `Screenshot 2026-12-09 14-03-07`
pub fn file_stem(t: jiff::civil::DateTime) -> String {
    format!(
        "Screenshot {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// The file name for the `n`th try (from 1) at this stem.
pub fn unique_name(stem: &str, n: u32) -> String {
    if n <= 1 {
        format!("{stem}.png")
    } else {
        format!("{stem} ({n}).png")
    }
}

pub fn screenshots_dir(home: &Path) -> PathBuf {
    home.join("Pictures").join("Screenshots")
}

/// A rectangle of physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// The drop's outline box in physical pixels, rounded outward and clipped to
/// the monitor. `None` if nothing of it is on the monitor.
pub fn crop(drop: &Drop, page: Size, scale: f64, monitor_px: (i32, i32)) -> Option<Crop> {
    let (origin, size) = drop.bounds(page);
    let x0 = ((origin.x * scale).floor() as i32).max(0);
    let y0 = ((origin.y * scale).floor() as i32).max(0);
    let x1 = (((origin.x + size.w) * scale).ceil() as i32).min(monitor_px.0);
    let y1 = (((origin.y + size.h) * scale).ceil() as i32).min(monitor_px.1);
    (x1 > x0 && y1 > y0).then_some(Crop {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    })
}

/// Sub-samples per side for pixels the rim crosses.
const EDGE_SAMPLES: i32 = 4;

/// Scales each pixel's alpha by how much of it lies inside the drop's outline.
/// `rgba` is the `crop`'s pixels, row by row, 4 bytes each. RGB is untouched.
pub fn mask_to_drop(rgba: &mut [u8], crop: Crop, drop: &Drop, page: Size, scale: f64) {
    let (w, h) = (crop.w as usize, crop.h as usize);
    assert!(
        rgba.len() >= w * h * 4,
        "pixel buffer smaller than the crop"
    );
    let inside = |px: f64, py: f64| {
        let p = super::Point::new((crop.x as f64 + px) / scale, (crop.y as f64 + py) / scale);
        drop.region(p, page) != Region::Outside
    };
    // Test every pixel corner once; only pixels whose corners disagree
    // (the rim runs through them) need sub-sampling.
    let stride = w + 1;
    let mut corners = vec![false; stride * (h + 1)];
    for cy in 0..=h {
        for cx in 0..=w {
            corners[cy * stride + cx] = inside(cx as f64, cy as f64);
        }
    }
    for y in 0..h {
        for x in 0..w {
            let c = [
                corners[y * stride + x],
                corners[y * stride + x + 1],
                corners[(y + 1) * stride + x],
                corners[(y + 1) * stride + x + 1],
            ];
            let cover = if c.iter().all(|&b| b) {
                1.0
            } else if !c.iter().any(|&b| b) {
                0.0
            } else {
                let n = EDGE_SAMPLES;
                let mut hit = 0;
                for sy in 0..n {
                    for sx in 0..n {
                        let fx = x as f64 + (sx as f64 + 0.5) / n as f64;
                        let fy = y as f64 + (sy as f64 + 0.5) / n as f64;
                        hit += inside(fx, fy) as i32;
                    }
                }
                hit as f64 / (n * n) as f64
            };
            let a = &mut rgba[(y * w + x) * 4 + 3];
            *a = (*a as f64 * cover).round() as u8;
        }
    }
}

/// Which monitor and what on it a screenshot covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShotTarget {
    Screen { monitor: String },
    Drop { monitor: String, id: WindowId },
}

/// `focused` is (id, its monitor, usable): usable means on the page, not put
/// away and not full-screen. Anything but a usable focused drop falls back to
/// the pointer's monitor.
pub fn drop_or_screen(
    shot: Shot,
    pointer_monitor: &str,
    focused: Option<(WindowId, &str, bool)>,
) -> ShotTarget {
    match (shot, focused) {
        (Shot::Drop, Some((id, monitor, true))) => ShotTarget::Drop {
            monitor: monitor.to_string(),
            id,
        },
        _ => ShotTarget::Screen {
            monitor: pointer_monitor.to_string(),
        },
    }
}

pub const FLASH_MS: u64 = 250;
pub const FLASH_ALPHA: f32 = 0.8;

/// The white flash after a shot: fades linearly, gone after `FLASH_MS`.
pub fn flash_alpha(start: u64, now: u64) -> Option<f32> {
    let t = now.saturating_sub(start);
    (t < FLASH_MS).then(|| FLASH_ALPHA * (1.0 - t as f32 / FLASH_MS as f32))
}

const APP: &str = "--app-name=Screenshots";

/// The command that says a picture was saved, showing it.
pub fn notice(path: &Path) -> Vec<String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    vec![
        "notify-send".into(),
        APP.into(),
        format!("--icon={}", path.display()),
        "Screenshot saved".into(),
        name,
    ]
}

pub fn failure_notice(reason: &str) -> Vec<String> {
    vec![
        "notify-send".into(),
        APP.into(),
        "--icon=dialog-error".into(),
        "Screenshot failed".into(),
        reason.into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Point;

    const PAGE: Size = Size::new(1920.0, 1080.0);

    fn drop_at(x: f64, y: f64) -> Drop {
        Drop::new(Point::new(x, y), Size::new(200.0, 100.0))
    }

    #[test]
    fn names_follow_the_clock_and_never_repeat() {
        let t = jiff::civil::date(2026, 12, 9).at(14, 3, 7, 0);
        assert_eq!(file_stem(t), "Screenshot 2026-12-09 14-03-07");
        assert_eq!(
            unique_name(&file_stem(t), 1),
            "Screenshot 2026-12-09 14-03-07.png"
        );
        assert_eq!(
            unique_name(&file_stem(t), 2),
            "Screenshot 2026-12-09 14-03-07 (2).png"
        );
        assert_eq!(
            screenshots_dir(Path::new("/home/a")),
            Path::new("/home/a/Pictures/Screenshots")
        );
    }

    #[test]
    fn the_crop_is_the_drop_on_its_monitor() {
        let d = drop_at(400.0, 300.0);
        let (o, s) = d.bounds(PAGE);
        let c = crop(&d, PAGE, 2.0, (3840, 2160)).unwrap();
        assert_eq!(c.x, (o.x * 2.0).floor() as i32);
        assert_eq!(c.y, (o.y * 2.0).floor() as i32);
        assert_eq!(c.x + c.w, ((o.x + s.w) * 2.0).ceil() as i32);
        assert_eq!(c.y + c.h, ((o.y + s.h) * 2.0).ceil() as i32);
        assert!((c.w as f64 - s.w * 2.0).abs() < 2.0 && (c.h as f64 - s.h * 2.0).abs() < 2.0);

        let edge = crop(&drop_at(20.0, 300.0), PAGE, 2.0, (3840, 2160)).unwrap();
        assert_eq!(edge.x, 0);
        assert!(edge.w < c.w);

        assert_eq!(crop(&drop_at(-500.0, 300.0), PAGE, 2.0, (3840, 2160)), None);
    }

    fn grey(c: Crop) -> Vec<u8> {
        [128, 128, 128, 255].repeat((c.w * c.h) as usize)
    }

    #[test]
    fn the_mask_keeps_the_drop_and_clears_the_rest() {
        let d = drop_at(400.0, 300.0);
        let c = crop(&d, PAGE, 2.0, (3840, 2160)).unwrap();
        let mut px = grey(c);
        mask_to_drop(&mut px, c, &d, PAGE, 2.0);
        let at = |x: i32, y: i32| &px[((y * c.w + x) * 4) as usize..][..4];
        assert_eq!(at(c.w / 2, c.h / 2), [128, 128, 128, 255]);
        assert_eq!(at(0, 0)[3], 0);
        let mid = c.h / 2;
        assert!(
            (0..c.w).any(|x| (1..255).contains(&at(x, mid)[3])),
            "the rim is anti-aliased"
        );
        assert!((0..c.w).all(|x| at(x, mid)[..3] == [128, 128, 128]));
    }

    #[test]
    fn a_round_gadget_drop_leaves_its_corners_clear() {
        let mut d = Drop::new(Point::new(300.0, 300.0), Size::new(120.0, 120.0));
        d.round = true;
        let c = crop(&d, PAGE, 1.0, (1920, 1080)).unwrap();
        let mut px = grey(c);
        mask_to_drop(&mut px, c, &d, PAGE, 1.0);
        let alpha = |x: i32, y: i32| px[((y * c.w + x) * 4 + 3) as usize];
        for (x, y) in [(0, 0), (c.w - 1, 0), (0, c.h - 1), (c.w - 1, c.h - 1)] {
            assert_eq!(alpha(x, y), 0);
        }
        assert_eq!(alpha(c.w / 2, c.h / 2), 255);
    }

    #[test]
    fn alt_print_falls_back_to_the_screen() {
        let id = WindowId(7);
        let screen = ShotTarget::Screen {
            monitor: "eDP-1".into(),
        };
        assert_eq!(drop_or_screen(Shot::Drop, "eDP-1", None), screen);
        assert_eq!(
            drop_or_screen(Shot::Drop, "eDP-1", Some((id, "HDMI-A-1", false))),
            screen
        );
        assert_eq!(
            drop_or_screen(Shot::Drop, "eDP-1", Some((id, "HDMI-A-1", true))),
            ShotTarget::Drop {
                monitor: "HDMI-A-1".into(),
                id
            }
        );
        assert_eq!(
            drop_or_screen(Shot::Screen, "eDP-1", Some((id, "HDMI-A-1", true))),
            screen
        );
    }

    #[test]
    fn the_flash_fades_in_a_quarter_second() {
        assert_eq!(flash_alpha(1000, 1000), Some(FLASH_ALPHA));
        let mid = flash_alpha(1000, 1125).unwrap();
        assert!(mid > 0.0 && mid < FLASH_ALPHA);
        assert_eq!(flash_alpha(1000, 1250), None);
    }

    #[test]
    fn the_notice_says_saved_and_shows_the_picture() {
        let argv = notice(Path::new(
            "/h/Pictures/Screenshots/Screenshot 2026-12-09 14-03-07.png",
        ));
        assert_eq!(
            argv,
            [
                "notify-send",
                "--app-name=Screenshots",
                "--icon=/h/Pictures/Screenshots/Screenshot 2026-12-09 14-03-07.png",
                "Screenshot saved",
                "Screenshot 2026-12-09 14-03-07.png"
            ]
        );
        assert_eq!(
            failure_notice("No room on the disk"),
            [
                "notify-send",
                "--app-name=Screenshots",
                "--icon=dialog-error",
                "Screenshot failed",
                "No room on the disk"
            ]
        );
    }
}
