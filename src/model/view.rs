//! How an app is shown in its drop.
//!
//! Every app lays itself out at one size, its *page size*, whatever size its
//! drop is: the content of a puddle of the same shape. The drop's content
//! rectangle then shows the whole app, scaled to fit, so shrinking a drop
//! makes everything in it smaller instead of showing less of it. Input is
//! mapped back the other way.

use super::{Drop, Point, Size};

/// The size an app lays itself out at, in whole logical px: the content of
/// a puddle with this `aspect` on `page`, grown or shrunk (keeping its
/// shape) to stay within the app's `min` and `max` (0 = no limit).
pub fn layout_size(aspect: f64, page: Size, min: Size, max: Size) -> Size {
    let puddle = Drop::puddle_content(aspect, page);
    let mut k: f64 = 1.0;
    if max.w > 0.0 {
        k = k.min(max.w / puddle.w);
    }
    if max.h > 0.0 {
        k = k.min(max.h / puddle.h);
    }
    let fit = Size::new(puddle.w * k, puddle.h * k);
    let g = (min.w / fit.w).max(min.h / fit.h).max(1.0);
    // Limits that can't both hold for this shape: each side on its own.
    let clamp = |v: f64, lo: f64, hi: f64| {
        let v = v.max(lo);
        if hi > 0.0 { v.min(hi.max(lo)) } else { v }
    };
    Size::new(
        clamp(fit.w * g, min.w, max.w).round().max(1.0),
        clamp(fit.h * g, min.h, max.h).round().max(1.0),
    )
}

/// Fixed sizes up to this (logical px, each side) get a drop of their own size.
pub const FIXED_SIZE_MAX: f64 = 640.0;

/// The size of a window that asks for a fixed small size (`min` = `max`,
/// both sides non-zero and at most `FIXED_SIZE_MAX`): its drop and its
/// first configure are that size. Gadgets and prompts keep their own rules.
pub fn fixed_size(app_id: Option<&str>, min: Size, max: Size) -> Option<Size> {
    use super::bindings::{is_gadget, is_prompt};
    if app_id.is_some_and(|a| is_gadget(a) || is_prompt(a)) {
        return None;
    }
    let small = |v: f64| v > 0.0 && v <= FIXED_SIZE_MAX;
    (min == max && small(min.w) && small(min.h)).then_some(min)
}

/// How much an app drawn at `app` is scaled to show in `content` (the
/// whole app shows; the ratio is the same both ways). Within a pixel of the
/// app's own size it is exactly 1, so puddles and full screens stay sharp.
pub fn view_scale(content: Size, app: Size) -> f64 {
    if app.w < 1.0 || app.h < 1.0 || content.w <= 0.0 || content.h <= 0.0 {
        return 1.0;
    }
    let s = (content.w / app.w).min(content.h / app.h);
    if ((s - 1.0) * app.w.max(app.h)).abs() < 1.0 {
        1.0
    } else {
        s
    }
}

/// A point on the page as the app sees it: `origin` (the content
/// rectangle's corner) stays put and everything else is `1 / scale` as far
/// from it.
pub fn to_app(p: Point, origin: Point, scale: f64) -> Point {
    Point::new(
        origin.x + (p.x - origin.x) / scale,
        origin.y + (p.y - origin.y) / scale,
    )
}

/// The other way: where a point in the app's space is on the page.
pub fn to_screen(p: Point, origin: Point, scale: f64) -> Point {
    Point::new(
        origin.x + (p.x - origin.x) * scale,
        origin.y + (p.y - origin.y) * scale,
    )
}

/// The app drew at `app` though asked for another size: the drop takes the
/// app's shape, keeping its width (and so its scale: a fixed-size app grown
/// by hand is shown magnified).
pub fn follow_app(content: Size, app: Size) -> Size {
    if app.w < 1.0 || app.h < 1.0 {
        return content;
    }
    Size::new(content.w, content.w * app.h / app.w)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Size = Size::new(1920.0, 1080.0);
    const NONE: Size = Size::new(0.0, 0.0);

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn the_layout_is_a_puddle_of_the_same_shape() {
        let l = layout_size(1.6, PAGE, NONE, NONE);
        let puddle = Drop::puddle_content(1.6, PAGE);
        assert!((l.w - puddle.w).abs() <= 0.5 && (l.h - puddle.h).abs() <= 0.5);
        assert!((l.w / l.h - 1.6).abs() < 0.01);
        // A tall app gets a tall page.
        let tall = layout_size(0.5, PAGE, NONE, NONE);
        assert!(tall.h > tall.w);
    }

    #[test]
    fn the_layout_keeps_to_the_apps_limits_and_shape() {
        let max = layout_size(1.6, PAGE, NONE, Size::new(800.0, 0.0));
        assert_eq!(max.w, 800.0);
        assert!((max.w / max.h - 1.6).abs() < 0.01, "{max:?}");
        let min = layout_size(1.6, Size::new(400.0, 300.0), Size::new(500.0, 100.0), NONE);
        assert_eq!(min.w, 500.0);
        assert!((min.w / min.h - 1.6).abs() < 0.01, "{min:?}");
        // Limits that fight the shape: each side keeps to its own.
        let both = layout_size(1.6, PAGE, Size::new(0.0, 900.0), Size::new(600.0, 0.0));
        assert_eq!(both, Size::new(600.0, 900.0));
    }

    #[test]
    fn the_scale_shows_the_whole_app() {
        assert!(close(
            view_scale(Size::new(800.0, 500.0), Size::new(1600.0, 1000.0)),
            0.5
        ));
        // A drop of another shape: the smaller ratio, so nothing is cut off.
        assert!(close(
            view_scale(Size::new(800.0, 800.0), Size::new(1600.0, 1000.0)),
            0.5
        ));
        // Within a pixel of the app's size it is exactly 1.
        assert_eq!(
            view_scale(Size::new(1587.4, 992.2), Size::new(1587.0, 992.0)),
            1.0
        );
        assert_eq!(view_scale(Size::new(10.0, 10.0), Size::new(0.0, 0.0)), 1.0);
    }

    #[test]
    fn page_and_app_space_map_back_and_forth() {
        let origin = Point::new(100.0, 50.0);
        assert_eq!(to_app(origin, origin, 0.25), origin);
        // The content's far corner is the app's far corner.
        let app = Size::new(1600.0, 1000.0);
        let corner = Point::new(origin.x + app.w * 0.25, origin.y + app.h * 0.25);
        let seen = to_app(corner, origin, 0.25);
        assert!(close(seen.x, origin.x + app.w) && close(seen.y, origin.y + app.h));
        let back = to_screen(seen, origin, 0.25);
        assert!(close(back.x, corner.x) && close(back.y, corner.y));
    }

    #[test]
    fn a_drop_follows_an_app_that_picks_its_own_size() {
        // The drop keeps its width and takes the app's shape, whether the
        // app is smaller (shown magnified) or bigger (shown shrunk).
        assert_eq!(
            follow_app(Size::new(600.0, 400.0), Size::new(300.0, 300.0)),
            Size::new(600.0, 600.0)
        );
        assert_eq!(
            follow_app(Size::new(600.0, 400.0), Size::new(1200.0, 1200.0)),
            Size::new(600.0, 600.0)
        );
    }

    #[test]
    fn a_window_asking_for_a_small_fixed_size_gets_that_size() {
        let s = |w, h| Size::new(w, h);
        let fixed = s(360.0, 360.0);
        assert_eq!(fixed_size(Some("safnet"), fixed, fixed), Some(fixed));
        assert_eq!(fixed_size(None, fixed, fixed), Some(fixed));
        assert_eq!(
            fixed_size(None, s(640.0, 200.0), s(640.0, 200.0)),
            Some(s(640.0, 200.0))
        );
        // Not fixed, unset, or too big: the standard size.
        assert_eq!(fixed_size(None, s(200.0, 200.0), s(360.0, 360.0)), None);
        assert_eq!(fixed_size(None, NONE, NONE), None);
        assert_eq!(fixed_size(None, s(360.0, 0.0), s(360.0, 0.0)), None);
        assert_eq!(fixed_size(None, s(800.0, 800.0), s(800.0, 800.0)), None);
        assert_eq!(fixed_size(None, s(641.0, 300.0), s(641.0, 300.0)), None);
        // Gadgets and prompts keep their own rules.
        assert_eq!(fixed_size(Some("safyre-battery"), fixed, fixed), None);
        assert_eq!(fixed_size(Some("safyre-polkit-agent"), fixed, fixed), None);
    }
}
