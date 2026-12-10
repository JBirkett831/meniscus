//! The shape of a drop.
//!
//! A drop is a superellipse, `|x/a|^n + |y/b|^n = 1`, centred on the drop.
//! With `n = 2` it is an ellipse (a circle for a square app); as `n` grows it
//! becomes a soft-edged rectangle.
//!
//! The app fills the drop: it is clipped to the inner superellipse with the
//! same half-size as its content rectangle, so the rectangle's corners are
//! cut off and never seen. Around that is a thin ring of water (the part you
//! scroll on to resize); the outline is the inner shape grown by the ring.
//!
//! A drop's size is one number on a scale from a tiny droplet to a puddle that
//! nearly fills the page. Near the bottom of the scale the shape rounds off
//! into a perfect circle (cut from the middle of the app); the exponent stays
//! at 2 (oval) for most of the scale and rises to `PUDDLE_EXPONENT` near the
//! top, so big drops spread out and show almost all of the app.

use super::shape::{Point, Size};

/// Exponent of an oval drop.
pub const OVAL_EXPONENT: f64 = 2.0;
/// Exponent at the top of the scale: a soft-edged rectangle.
pub const PUDDLE_EXPONENT: f64 = 12.0;
/// Where on the scale (0 = droplet, 1 = puddle) drops start to spread.
pub const SPREAD_START: f64 = 0.6;
/// Below this point on the scale drops round off toward a circle; at 0 they
/// are perfect circles.
pub const CIRCLE_END: f64 = 0.25;
/// A droplet is a circle this wide, ring included.
pub const DROPLET_ACROSS: f64 = 32.0;
/// Space left between a puddle and the page edge.
pub const PUDDLE_MARGIN: f64 = 24.0;
/// The app's edge fades into the water over 0.6 ring widths; the outer part
/// of that, where the app is less than half there, counts as water for the
/// pointer (so what looks like water acts like water).
pub const APP_EDGE: f64 = 0.3;
/// The water ring's width, as a share of the content's shorter half-side...
pub const RING_SHARE: f64 = 0.11;
/// ...but never thinner than this...
pub const MIN_RING: f64 = 2.0;
/// ...or wider than this, in logical px.
pub const MAX_RING: f64 = 20.0;

/// Which part of a drop a point is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    /// The app itself (inside the inner superellipse).
    Content,
    /// The water ring between the app and the rim.
    Water,
    Outside,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drop {
    pub centre: Point,
    /// Size of the app's content rectangle. Its corners are clipped away.
    pub content: Size,
    /// A gadget's drop: always a perfect circle, at every size.
    pub round: bool,
}

/// Width of the water ring for a content rectangle of this size.
pub fn ring_width(content: Size) -> f64 {
    (content.w.min(content.h) / 2.0 * RING_SHARE).clamp(MIN_RING, MAX_RING)
}

/// `|x/a|^n + |y/b|^n` for a point relative to the centre.
fn superellipse(dx: f64, dy: f64, half: Size, n: f64) -> f64 {
    (dx.abs() / half.w).powf(n) + (dy.abs() / half.h).powf(n)
}

impl Drop {
    pub fn new(centre: Point, content: Size) -> Self {
        Self {
            centre,
            content,
            round: false,
        }
    }

    /// This drop (round or not) somewhere else.
    pub fn at(&self, centre: Point) -> Drop {
        Drop { centre, ..*self }
    }

    /// This drop (round or not) with another content size.
    pub fn sized(&self, content: Size) -> Drop {
        Drop { content, ..*self }
    }

    /// Content size of the smallest drop with this aspect ratio.
    pub fn droplet_content(aspect: f64) -> Size {
        // A droplet is a circle DROPLET_ACROSS wide, ring included (the ring
        // is MIN_RING at this size), cut from the app's shorter side.
        let short = DROPLET_ACROSS - 2.0 * MIN_RING;
        if aspect >= 1.0 {
            Size::new(short * aspect, short)
        } else {
            Size::new(short, short / aspect)
        }
    }

    /// Content size of the largest drop with this aspect ratio on `page`.
    pub fn puddle_content(aspect: f64, page: Size) -> Size {
        let fit = |ring: f64| {
            let max_w = (page.w - 2.0 * (PUDDLE_MARGIN + ring)).max(1.0);
            let max_h = (page.h - 2.0 * (PUDDLE_MARGIN + ring)).max(1.0);
            let w = max_w.min(max_h * aspect);
            Size::new(w, w / aspect)
        };
        // The ring depends on the size; settle it (it is capped, so this is quick).
        let mut size = fit(MAX_RING);
        for _ in 0..4 {
            size = fit(ring_width(size));
        }
        size
    }

    /// Width / height of the content.
    pub fn aspect(&self) -> f64 {
        self.content.w / self.content.h
    }

    /// Position on the size scale: 0 = droplet, 1 = puddle.
    pub fn scale_position(&self, page: Size) -> f64 {
        let aspect = self.aspect();
        let low = Self::droplet_content(aspect).w;
        let high = Self::puddle_content(aspect, page).w;
        if high <= low {
            return 1.0;
        }
        ((self.content.w - low) / (high - low)).clamp(0.0, 1.0)
    }

    /// The outline's exponent at this size.
    pub fn exponent(&self, page: Size) -> f64 {
        if self.round {
            return OVAL_EXPONENT;
        }
        let t = self.scale_position(page);
        if t <= SPREAD_START {
            return OVAL_EXPONENT;
        }
        let u = (t - SPREAD_START) / (1.0 - SPREAD_START);
        let smooth = u * u * (3.0 - 2.0 * u);
        OVAL_EXPONENT + (PUDDLE_EXPONENT - OVAL_EXPONENT) * smooth
    }

    /// How round the drop is: 1 = a perfect circle, 0 = the app's own shape.
    pub fn roundness(&self, page: Size) -> f64 {
        if self.round {
            return 1.0;
        }
        let u = (self.scale_position(page) / CIRCLE_END).clamp(0.0, 1.0);
        1.0 - u * u * (3.0 - 2.0 * u)
    }

    /// Half-width and half-height of the part of the app that shows. Small
    /// drops pull the longer side in toward a circle.
    pub fn inner_half(&self, page: Size) -> Size {
        let (w, h) = (self.content.w / 2.0, self.content.h / 2.0);
        let r = w.min(h);
        let k = self.roundness(page);
        Size::new(w + (r - w) * k, h + (r - h) * k)
    }

    /// Width of this drop's water ring.
    pub fn ring(&self) -> f64 {
        ring_width(self.content)
    }

    /// Half-width and half-height of the outline (app plus water ring).
    pub fn outline_half(&self, page: Size) -> Size {
        let ring = self.ring();
        let inner = self.inner_half(page);
        Size::new(inner.w + ring, inner.h + ring)
    }

    /// The content rectangle's top-left corner.
    pub fn content_origin(&self) -> Point {
        Point::new(
            self.centre.x - self.content.w / 2.0,
            self.centre.y - self.content.h / 2.0,
        )
    }

    pub fn region(&self, p: Point, page: Size) -> Region {
        let dx = p.x - self.centre.x;
        let dy = p.y - self.centre.y;
        let n = self.exponent(page);
        let inner = self.inner_half(page);
        let edge = (APP_EDGE * self.ring()).min(inner.w.min(inner.h) * 0.5);
        let app = Size::new(inner.w - edge, inner.h - edge);
        if superellipse(dx, dy, app, n) <= 1.0 {
            Region::Content
        } else if superellipse(dx, dy, self.outline_half(page), n) <= 1.0 {
            Region::Water
        } else {
            Region::Outside
        }
    }

    /// Where a line from the centre toward `toward` crosses the outline.
    pub fn rim_point(&self, toward: Point, page: Size) -> Point {
        let (dx, dy) = (toward.x - self.centre.x, toward.y - self.centre.y);
        let len = (dx * dx + dy * dy).sqrt();
        if len == 0.0 {
            return self.centre;
        }
        let (ux, uy) = (dx / len, dy / len);
        let r = 1.0
            / superellipse(ux, uy, self.outline_half(page), self.exponent(page))
                .powf(1.0 / self.exponent(page));
        Point::new(self.centre.x + ux * r, self.centre.y + uy * r)
    }

    /// The outline's bounding box: (top-left corner, size).
    pub fn bounds(&self, page: Size) -> (Point, Size) {
        let half = self.outline_half(page);
        (
            Point::new(self.centre.x - half.w, self.centre.y - half.h),
            Size::new(half.w * 2.0, half.h * 2.0),
        )
    }

    /// The same drop scaled by `factor` around its centre, kept between a
    /// droplet and a puddle. The aspect ratio never changes.
    pub fn scaled(&self, factor: f64, page: Size) -> Self {
        let aspect = self.aspect();
        let low = Self::droplet_content(aspect).w;
        let high = Self::puddle_content(aspect, page).w.max(low);
        let w = (self.content.w * factor).clamp(low, high);
        self.sized(Size::new(w, w / aspect))
    }
}

/// Where point (`x`, `y`) of an app's surface (`app` px big) is on the
/// page, with the app drawn into `drop`'s content.
pub fn surface_to_page(drop: &Drop, app: Size, x: f64, y: f64) -> Point {
    Point::new(
        drop.centre.x - drop.content.w / 2.0 + x / app.w * drop.content.w,
        drop.centre.y - drop.content.h / 2.0 + y / app.h * drop.content.h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Size = Size::new(1920.0, 1080.0);
    const EPS: f64 = 1e-9;

    #[test]
    fn a_round_drop_is_a_circle_at_every_size() {
        let page = Size::new(1920.0, 1080.0);
        let mut d = Drop::new(Point::new(500.0, 500.0), Size::new(400.0, 400.0));
        d.round = true;
        for w in [40.0, 400.0, Drop::puddle_content(1.0, page).w] {
            let d = d.sized(Size::new(w, w));
            assert_eq!(d.exponent(page), OVAL_EXPONENT);
            assert_eq!(d.roundness(page), 1.0);
            let h = d.inner_half(page);
            assert!((h.w - h.h).abs() < 1e-9);
        }
    }

    fn drop(w: f64, h: f64) -> Drop {
        Drop::new(Point::new(960.0, 540.0), Size::new(w, h))
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn small_and_medium_drops_are_ovals() {
        let d = drop(400.0, 300.0);
        assert!(d.scale_position(PAGE) < SPREAD_START);
        assert_eq!(d.exponent(PAGE), OVAL_EXPONENT);
        assert!(close(d.ring(), 150.0 * RING_SHARE));
        let half = d.outline_half(PAGE);
        assert!(close(half.w, 200.0 + d.ring()));
        assert!(close(half.h, 150.0 + d.ring()));
    }

    #[test]
    fn a_square_app_gets_a_circle() {
        let half = drop(300.0, 300.0).outline_half(PAGE);
        assert!(close(half.w, half.h));
    }

    #[test]
    fn the_app_fills_the_drop_and_its_corners_are_cut_off() {
        let d = drop(400.0, 300.0);
        let c = d.centre;
        // The middle of each edge of the app's rectangle shows (inside the
        // faded edge, which the pointer treats as water)...
        let edge = APP_EDGE * d.ring() + 1.0;
        assert_eq!(
            d.region(Point::new(c.x + 200.0 - edge, c.y), PAGE),
            Region::Content
        );
        assert_eq!(
            d.region(Point::new(c.x, c.y - 150.0 + edge), PAGE),
            Region::Content
        );
        // ...its corners don't: they are water or the page.
        let corner = Point::new(c.x + 199.0, c.y + 149.0);
        assert_ne!(d.region(corner, PAGE), Region::Content);
        // A puddle shows nearly all of the app, corners included.
        let p = Drop::new(c, Drop::puddle_content(1.6, PAGE));
        let near_corner = Point::new(c.x + p.content.w / 2.0 * 0.9, c.y + p.content.h / 2.0 * 0.9);
        assert_eq!(p.region(near_corner, PAGE), Region::Content);
    }

    #[test]
    fn the_ring_stays_thin() {
        for size in [
            Size::new(28.0, 14.0),
            Size::new(400.0, 300.0),
            Size::new(1800.0, 1000.0),
        ] {
            let r = ring_width(size);
            assert!((MIN_RING..=MAX_RING).contains(&r), "ring {r}");
        }
    }

    #[test]
    fn droplet_and_puddle_sizes() {
        let droplet = Drop::new(Point::new(0.0, 0.0), Drop::droplet_content(2.0));
        let half = droplet.outline_half(PAGE);
        assert!(
            close(half.w * 2.0, DROPLET_ACROSS),
            "wide droplet is 32 px across"
        );
        assert!(close(droplet.scale_position(PAGE), 0.0));

        let puddle = Drop::new(Point::new(0.0, 0.0), Drop::puddle_content(2.0, PAGE));
        let half = puddle.outline_half(PAGE);
        assert!(close(puddle.scale_position(PAGE), 1.0));
        assert_eq!(puddle.exponent(PAGE), PUDDLE_EXPONENT);
        // A 2:1 puddle on a 16:9 page is limited by the width.
        assert!(close(half.w * 2.0, PAGE.w - 2.0 * PUDDLE_MARGIN));
        assert!(half.h * 2.0 <= PAGE.h - 2.0 * PUDDLE_MARGIN + EPS);

        let tall = Drop::new(Point::new(0.0, 0.0), Drop::puddle_content(0.5, PAGE));
        assert!(
            close(
                tall.outline_half(PAGE).h * 2.0,
                PAGE.h - 2.0 * PUDDLE_MARGIN
            ),
            "a tall puddle is limited by the height"
        );
    }

    #[test]
    fn the_exponent_rises_smoothly_toward_the_puddle() {
        let mut last = 0.0;
        let puddle_w = Drop::puddle_content(1.6, PAGE).w;
        let droplet_w = Drop::droplet_content(1.6).w;
        for i in 0..=200 {
            let w = droplet_w + (puddle_w - droplet_w) * i as f64 / 200.0;
            let n = drop(w, w / 1.6).exponent(PAGE);
            assert!(
                n >= last - EPS,
                "exponent must never shrink as the drop grows"
            );
            assert!(n - last < 0.5 || i == 0, "no jumps: {last} -> {n}");
            last = n;
        }
        assert!(close(last, PUDDLE_EXPONENT));
    }

    #[test]
    fn regions() {
        let d = drop(600.0, 400.0);
        let c = d.centre;
        let inner = d.inner_half(PAGE);
        let ring = d.ring();
        assert_eq!(d.region(c, PAGE), Region::Content);
        // Straight right: app, then the water ring, then the page.
        let right = |x: f64| d.region(Point::new(c.x + x, c.y), PAGE);
        assert_eq!(right(inner.w - APP_EDGE * ring - 2.0), Region::Content);
        // The faded outer edge of the app is water to the pointer.
        assert_eq!(right(inner.w - APP_EDGE * ring + 2.0), Region::Water);
        assert_eq!(right(inner.w + ring / 2.0), Region::Water);
        assert_eq!(right(inner.w + ring + 2.0), Region::Outside);
        // The empty corner of the bounding box is outside the oval.
        let half = d.outline_half(PAGE);
        assert_eq!(
            d.region(Point::new(c.x + half.w - 1.0, c.y + half.h - 1.0), PAGE),
            Region::Outside
        );
    }

    #[test]
    fn the_smallest_drops_are_perfect_circles() {
        for aspect in [1.6, 0.5, 3.0] {
            let d = Drop::new(Point::new(0.0, 0.0), Drop::droplet_content(aspect));
            let half = d.outline_half(PAGE);
            assert!(close(half.w, half.h), "aspect {aspect}: {half:?}");
            assert!(close(half.w * 2.0, DROPLET_ACROSS));
            assert_eq!(d.exponent(PAGE), OVAL_EXPONENT);
        }
    }

    #[test]
    fn drops_round_off_smoothly_as_they_shrink() {
        let aspect = 1.6;
        let low = Drop::droplet_content(aspect).w;
        let high = Drop::puddle_content(aspect, PAGE).w;
        let mut last = 1.0 + EPS;
        for i in 0..=200 {
            let w = low + (high - low) * i as f64 / 200.0;
            let d = drop(w, w / aspect);
            let half = d.inner_half(PAGE);
            let ratio = half.w / half.h;
            assert!(ratio >= 1.0 - EPS && ratio <= aspect + EPS);
            let k = d.roundness(PAGE);
            assert!(k <= last, "roundness must only fall as the drop grows");
            last = k;
            if d.scale_position(PAGE) >= CIRCLE_END {
                assert!(
                    close(ratio, aspect),
                    "past CIRCLE_END the drop has the app's shape"
                );
            }
        }
    }

    #[test]
    fn scaling_keeps_centre_and_aspect_and_stays_in_range() {
        let d = drop(400.0, 300.0);
        let bigger = d.scaled(1.08, PAGE);
        assert_eq!(bigger.centre, d.centre);
        assert!(close(bigger.content.w, 432.0));
        assert!(close(bigger.aspect(), d.aspect()));

        let huge = d.scaled(1000.0, PAGE);
        assert!(close(
            huge.content.w,
            Drop::puddle_content(d.aspect(), PAGE).w
        ));
        let tiny = d.scaled(0.0001, PAGE);
        assert!(close(tiny.content.w, Drop::droplet_content(d.aspect()).w));
    }

    #[test]
    fn surface_point_maps_into_the_drop() {
        let d = Drop::new(Point::new(900.0, 500.0), Size::new(600.0, 400.0));
        let app = Size::new(1200.0, 800.0);
        assert_eq!(surface_to_page(&d, app, 0.0, 0.0), Point::new(600.0, 300.0));
        assert_eq!(
            surface_to_page(&d, app, 1200.0, 800.0),
            Point::new(1200.0, 700.0)
        );
    }
}
