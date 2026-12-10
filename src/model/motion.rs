//! How drops move: Fall, Travel, Rise and Close, as plain functions of time.
//!
//! A motion never changes the real drop. It only says how the drop should
//! *look* `ms` milliseconds after it started: a drop to draw (moved, squashed
//! or shrunk), how visible the app is, how visible the water is and how dry a
//! closing bead has got, plus any rings spreading on the page.

use super::{
    BEAD_SIZE,
    drop::{Drop, MIN_RING},
    shape::{Point, Size},
    signal::Curve,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MotionKind {
    /// A new drop lands from above.
    Fall,
    /// A bead runs along the wire from `from` and swells into the drop.
    Travel { from: Point },
    /// Opened from the wheel: a bead runs out of the corner at `from` along
    /// the wheel's sweeping wire, then swells into the drop.
    Launch { from: Point },
    /// The drop shrinks to a bead that dries away.
    Close,
    /// Put away: the drop shrinks into its bead at `to`, the app fading out.
    PutAway { to: Point },
    /// Brought back: the bead at `from` grows back into the drop.
    Restore { from: Point },
    /// Grows out of the point `from` in the window that opened it (the app
    /// said where), while their wire grows to it.
    Rise { from: Point },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub kind: MotionKind,
    /// When it started, on the shell's clock (ms).
    pub start: u64,
}

/// How a drop looks right now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub drop: Drop,
    /// 0 = the app can't be seen (only water), 1 = fully there.
    pub app: f64,
    /// 0 = nothing at all, 1 = the water is fully there.
    pub water: f64,
    /// 0 = a wet bead, 1 = dried away (lighter and see-through).
    pub dry: f64,
}

impl Look {
    pub fn at_rest(drop: Drop) -> Self {
        Self {
            drop,
            app: 1.0,
            water: 1.0,
            dry: 0.0,
        }
    }

    /// Whether this is just the drop as it is.
    pub fn is_rest(&self, drop: &Drop) -> bool {
        self.drop == *drop && self.app == 1.0 && self.water == 1.0 && self.dry == 0.0
    }
}

/// A ring spreading on the page (a landing ripple, or a dried drop's mark).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ring {
    pub centre: Point,
    pub radius: f64,
    /// How dark, 0..1.
    pub strength: f64,
}

// Fall (ms).
pub const FALL_DROP: f64 = 260.0;
pub const FALL_SQUASH: f64 = 90.0;
pub const FALL_SWELL: f64 = 200.0;
pub const FALL_FOCUS: f64 = 250.0;
pub const FALL_RIPPLE: f64 = 650.0;
pub const FALL_TOTAL: f64 = 720.0;
// Travel (ms).
pub const TRAVEL_RUN: f64 = 360.0;
pub const TRAVEL_SWELL: f64 = 220.0;
pub const TRAVEL_FOCUS: f64 = 200.0;
pub const TRAVEL_TOTAL: f64 = 680.0;
// Launch from the wheel (ms): a longer run, the page is wide.
pub const LAUNCH_RUN: f64 = 640.0;
pub const LAUNCH_TOTAL: f64 = LAUNCH_RUN + TRAVEL_TOTAL - TRAVEL_RUN;
// Close (ms).
pub const CLOSE_SHRINK: f64 = 260.0;
pub const CLOSE_DRY: f64 = 300.0;
pub const CLOSE_RING: f64 = 600.0;
pub const CLOSE_TOTAL: f64 = CLOSE_SHRINK + CLOSE_RING;
// Put away and back (ms).
pub const PUT_AWAY: f64 = 320.0;
pub const PUT_AWAY_FADE: f64 = 140.0;
pub const RESTORE: f64 = 340.0;
pub const RESTORE_FOCUS: f64 = 140.0;
// Rise out of a point in the opener (ms).
pub const RISE: f64 = 520.0;
pub const RISE_FOCUS: f64 = 160.0;
/// An app's `rise` is kept this long for its next window (motion clock ms).
pub const RISE_WAIT: u64 = 2_000;
/// A bead appearing (after the drop it hangs from has come back) travels
/// out of that drop along its wire, taking this long.
pub const BEAD_TRAVEL: f64 = 300.0;

/// Where an appearing bead is, `ms` after it leaves the drop it hangs from:
/// along the hanging curve from that drop's rim (`from`) to its spot (`to`).
pub fn bead_travel(from: Point, to: Point, ms: f64) -> Point {
    Curve::hanging(from, to).at(ease_in_out(phase(ms, 0.0, BEAD_TRAVEL)))
}

/// A Fall that gets its wire this soon after starting becomes a Travel.
pub const BECOMES_TRAVEL: f64 = 300.0;

fn clamp01(t: f64) -> f64 {
    t.clamp(0.0, 1.0)
}

/// 0 at `start`, 1 at `start + length`, clamped.
fn phase(ms: f64, start: f64, length: f64) -> f64 {
    clamp01((ms - start) / length)
}

pub fn ease_in(t: f64) -> f64 {
    t * t
}

pub fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t) * (1.0 - t)
}

pub fn ease_in_out(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// Goes a little past 1 and settles back ("back out").
pub fn overshoot(t: f64) -> f64 {
    let c = 1.6;
    let u = t - 1.0;
    1.0 + (c + 1.0) * u * u * u + c * u * u
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// A drop's content scaled by `sx` and `sy` around its centre.
fn squashed(drop: Drop, sx: f64, sy: f64) -> Drop {
    drop.sized(Size::new(drop.content.w * sx, drop.content.h * sy))
}

/// The drop as a bead at `at`: a tiny circle.
fn bead_drop(drop: Drop, at: Point) -> Drop {
    let d = (BEAD_SIZE - 2.0 * MIN_RING).max(2.0);
    drop.at(at).sized(Size::new(d, d))
}

/// Between a bead (t = 0) and the full drop (t = 1), centred on the drop.
fn grow(drop: Drop, t: f64) -> Drop {
    let bead = bead_drop(drop, drop.centre).content;
    drop.sized(Size::new(
        lerp(bead.w, drop.content.w, t).max(0.5),
        lerp(bead.h, drop.content.h, t).max(0.5),
    ))
}

impl Motion {
    pub fn new(kind: MotionKind, start: u64) -> Self {
        Self { kind, start }
    }

    /// Until the drop is at rest and its rings have faded.
    pub fn duration(&self) -> f64 {
        match self.kind {
            MotionKind::Fall => FALL_TOTAL.max(FALL_DROP + FALL_RIPPLE),
            MotionKind::Travel { .. } => TRAVEL_TOTAL,
            MotionKind::Launch { .. } => LAUNCH_TOTAL,
            MotionKind::Close => CLOSE_TOTAL,
            MotionKind::PutAway { .. } => PUT_AWAY,
            MotionKind::Restore { .. } => RESTORE,
            MotionKind::Rise { .. } => RISE,
        }
    }

    pub fn elapsed(&self, now: u64) -> f64 {
        now.saturating_sub(self.start) as f64
    }

    pub fn finished(&self, now: u64) -> bool {
        self.elapsed(now) >= self.duration()
    }

    /// How `drop` (the real one) looks now.
    pub fn look(&self, drop: Drop, page: Size, now: u64) -> Look {
        let ms = self.elapsed(now);
        match self.kind {
            MotionKind::Fall => fall(drop, page, ms),
            MotionKind::Travel { from } => {
                run_and_swell(drop, Curve::hanging(from, drop.centre), TRAVEL_RUN, ms)
            }
            MotionKind::Launch { from } => {
                run_and_swell(drop, Curve::swept(from, drop.centre), LAUNCH_RUN, ms)
            }
            MotionKind::Close => close(drop, ms),
            MotionKind::PutAway { to } => put_away(drop, to, ms),
            MotionKind::Restore { from } => grow_from(drop, from, RESTORE, RESTORE_FOCUS, ms),
            MotionKind::Rise { from } => grow_from(drop, from, RISE, RISE_FOCUS, ms),
        }
    }

    /// While a bead is still running along its wire to this drop: how far
    /// along it is (0..1), so the wire can be drawn only that far.
    pub fn wire_reach(&self, now: u64) -> Option<f64> {
        let run = match self.kind {
            MotionKind::Travel { .. } => TRAVEL_RUN,
            MotionKind::Launch { .. } => LAUNCH_RUN,
            MotionKind::Rise { .. } => RISE,
            _ => return None,
        };
        let ms = self.elapsed(now);
        (ms < run).then(|| ease_in_out(phase(ms, 0.0, run)))
    }

    /// Rings this motion has spreading on the page now.
    pub fn rings(&self, drop: Drop, page: Size, now: u64) -> Vec<Ring> {
        let ms = self.elapsed(now);
        match self.kind {
            MotionKind::Fall => {
                let t = (ms - FALL_DROP) / FALL_RIPPLE;
                if !(0.0..1.0).contains(&t) {
                    return vec![];
                }
                let half = drop.outline_half(page);
                let start = half.w.max(half.h);
                vec![Ring {
                    centre: drop.centre,
                    radius: start + 140.0 * ease_out(t),
                    strength: 0.35 * (1.0 - t),
                }]
            }
            MotionKind::Close => {
                let t = (ms - CLOSE_SHRINK) / CLOSE_RING;
                if !(0.0..1.0).contains(&t) {
                    return vec![];
                }
                vec![Ring {
                    centre: drop.centre,
                    radius: BEAD_SIZE / 2.0 + 46.0 * ease_out(t),
                    strength: 0.22 * (1.0 - t),
                }]
            }
            MotionKind::Travel { .. }
            | MotionKind::Launch { .. }
            | MotionKind::PutAway { .. }
            | MotionKind::Restore { .. }
            | MotionKind::Rise { .. } => {
                vec![]
            }
        }
    }
}

fn fall(drop: Drop, page: Size, ms: f64) -> Look {
    let half = drop.outline_half(page);
    // Start with the whole drop (stretched tall) just above the page.
    let above = drop.centre.y + half.h * 1.12 + 24.0;
    let mut look = Look::at_rest(drop);
    look.app = ease_in_out(phase(ms, FALL_TOTAL - FALL_FOCUS, FALL_FOCUS));
    if ms < FALL_DROP {
        let t = ease_in(phase(ms, 0.0, FALL_DROP));
        let mut d = squashed(drop, 0.92, 1.12);
        d.centre = Point::new(drop.centre.x, drop.centre.y - above * (1.0 - t));
        look.drop = d;
    } else if ms < FALL_DROP + FALL_SQUASH {
        let t = ease_out(phase(ms, FALL_DROP, FALL_SQUASH));
        look.drop = squashed(drop, lerp(0.92, 1.18, t), lerp(1.12, 0.85, t));
    } else if ms < FALL_DROP + FALL_SQUASH + FALL_SWELL {
        let t = overshoot(phase(ms, FALL_DROP + FALL_SQUASH, FALL_SWELL));
        look.drop = squashed(drop, lerp(1.18, 1.0, t), lerp(0.85, 1.0, t));
    }
    look
}

/// A bead runs along `wire` (ending at the drop's centre) for `run` ms,
/// then swells into the drop, and the app shows last.
fn run_and_swell(drop: Drop, wire: Curve, run: f64, ms: f64) -> Look {
    let total = run + TRAVEL_SWELL + (TRAVEL_TOTAL - TRAVEL_RUN - TRAVEL_SWELL);
    let mut look = Look::at_rest(drop);
    look.app = ease_in_out(phase(ms, total - TRAVEL_FOCUS, TRAVEL_FOCUS));
    if ms < run {
        look.drop = bead_drop(drop, wire.at(ease_in_out(phase(ms, 0.0, run))));
    } else if ms < run + TRAVEL_SWELL {
        look.drop = grow(drop, overshoot(phase(ms, run, TRAVEL_SWELL)));
    }
    look
}

/// Between the drop (t = 0) and a bead at `bead` (t = 1).
fn towards_bead(drop: Drop, bead: Point, t: f64) -> Drop {
    let mut d = grow(drop, 1.0 - t);
    d.centre = Point::new(
        lerp(drop.centre.x, bead.x, t),
        lerp(drop.centre.y, bead.y, t),
    );
    d
}

fn put_away(drop: Drop, to: Point, ms: f64) -> Look {
    let t = ease_in_out(phase(ms, 0.0, PUT_AWAY));
    Look {
        drop: towards_bead(drop, to, t),
        app: 1.0 - ease_out(phase(ms, 0.0, PUT_AWAY_FADE)),
        water: 1.0,
        dry: 0.0,
    }
}

/// A bead at `from` grows into the drop over `length` ms; the app fades in
/// over the last `focus` ms.
fn grow_from(drop: Drop, from: Point, length: f64, focus: f64, ms: f64) -> Look {
    let t = ease_out(phase(ms, 0.0, length));
    let mut look = Look::at_rest(drop);
    look.app = ease_in_out(phase(ms, length - focus, focus));
    if t < 1.0 {
        look.drop = towards_bead(drop, from, 1.0 - t);
    }
    look
}

fn close(drop: Drop, ms: f64) -> Look {
    let shrink = ease_in(phase(ms, 0.0, CLOSE_SHRINK));
    let dry = ease_in_out(phase(ms, CLOSE_SHRINK, CLOSE_DRY));
    Look {
        drop: grow(drop, 1.0 - shrink),
        app: 0.0,
        water: 1.0 - dry,
        dry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Size = Size::new(1920.0, 1080.0);

    fn drop() -> Drop {
        Drop::new(Point::new(900.0, 500.0), Size::new(600.0, 400.0))
    }

    #[test]
    fn a_round_drop_stays_round_through_every_motion() {
        let mut d = drop();
        d.round = true;
        let p = Point::new(100.0, 100.0);
        let kinds = [
            MotionKind::Fall,
            MotionKind::Travel { from: p },
            MotionKind::Launch { from: p },
            MotionKind::Close,
            MotionKind::PutAway { to: p },
            MotionKind::Restore { from: p },
            MotionKind::Rise { from: p },
        ];
        for kind in kinds {
            for now in [0, 150, 300, 600, 5000] {
                let look = Motion::new(kind, 0).look(d, PAGE, now);
                assert!(look.drop.round, "{kind:?} at {now}");
            }
        }
    }

    fn steps(total: f64) -> impl Iterator<Item = u64> {
        (0..=(total as u64 + 50)).step_by(5)
    }

    #[test]
    fn easing_ends_where_it_should() {
        for f in [ease_in, ease_out, ease_in_out, overshoot] {
            assert!(f(0.0).abs() < 1e-9);
            assert!((f(1.0) - 1.0).abs() < 1e-9);
        }
        assert!(
            (0..=100).any(|i| overshoot(i as f64 / 100.0) > 1.0),
            "overshoots"
        );
    }

    #[test]
    fn every_motion_ends_at_rest() {
        for kind in [
            MotionKind::Fall,
            MotionKind::Travel {
                from: Point::new(100.0, 100.0),
            },
        ] {
            let m = Motion::new(kind, 1000);
            let end = 1000 + m.duration() as u64;
            assert!(m.finished(end));
            assert!(!m.finished(end - 1));
            assert!(m.look(drop(), PAGE, end).is_rest(&drop()), "{kind:?}");
            assert!(m.rings(drop(), PAGE, end).is_empty());
        }
        let close = Motion::new(MotionKind::Close, 0);
        let end = close.look(drop(), PAGE, CLOSE_TOTAL as u64);
        assert_eq!(end.water, 0.0, "a closed drop is gone");
        assert!(close.rings(drop(), PAGE, CLOSE_TOTAL as u64).is_empty());
    }

    #[test]
    fn fall_starts_above_the_page_and_lands() {
        let m = Motion::new(MotionKind::Fall, 0);
        let start = m.look(drop(), PAGE, 0).drop;
        let half = start.outline_half(PAGE);
        assert!(start.centre.y + half.h < 0.0, "fully above the page");
        let mut last_y = f64::NEG_INFINITY;
        for ms in steps(FALL_DROP).take_while(|&ms| (ms as f64) < FALL_DROP) {
            let y = m.look(drop(), PAGE, ms).drop.centre.y;
            assert!(y >= last_y, "falls down only");
            last_y = y;
        }
        let landed = m
            .look(drop(), PAGE, (FALL_DROP + FALL_SQUASH) as u64 - 1)
            .drop;
        assert_eq!(landed.centre, drop().centre);
        assert!(
            landed.content.w > drop().content.w && landed.content.h < drop().content.h,
            "squashed"
        );
        for ms in steps(FALL_TOTAL) {
            let d = m.look(drop(), PAGE, ms).drop;
            assert!(d.content.w > 0.0 && d.content.h > 0.0);
            assert!(d.content.w < drop().content.w * 1.25 && d.content.h < drop().content.h * 1.2);
        }
    }

    #[test]
    fn the_app_comes_into_focus_at_the_end() {
        for kind in [
            MotionKind::Fall,
            MotionKind::Travel {
                from: Point::new(0.0, 0.0),
            },
        ] {
            let m = Motion::new(kind, 0);
            let mut last = 0.0;
            for ms in steps(m.duration()) {
                let app = m.look(drop(), PAGE, ms).app;
                assert!(app >= last, "{kind:?}: focus only rises");
                if (ms as f64) < m.duration() / 2.0 {
                    assert_eq!(app, 0.0, "{kind:?}: hidden while it moves");
                }
                last = app;
            }
            assert_eq!(last, 1.0);
        }
    }

    #[test]
    fn travel_runs_a_bead_along_the_wire() {
        let from = Point::new(200.0, 200.0);
        let m = Motion::new(MotionKind::Travel { from }, 0);
        let first = m.look(drop(), PAGE, 0).drop;
        assert_eq!(first.centre, from);
        let across = first.outline_half(PAGE).w * 2.0;
        assert!((across - BEAD_SIZE).abs() < 1.0, "a bead: {across}");
        let wire = Curve::hanging(from, drop().centre);
        let mut last = -1.0;
        for ms in steps(TRAVEL_RUN).take_while(|&ms| (ms as f64) < TRAVEL_RUN) {
            let at = m.look(drop(), PAGE, ms).drop.centre;
            assert!(wire.distance(at) < 0.5, "on the wire");
            let along = (at.x - from.x) / (drop().centre.x - from.x);
            assert!(along >= last, "moves one way");
            last = along;
        }
    }

    #[test]
    fn close_shrinks_then_dries_and_leaves_a_fading_ring() {
        let m = Motion::new(MotionKind::Close, 0);
        let shrunk = m.look(drop(), PAGE, CLOSE_SHRINK as u64);
        assert!((shrunk.drop.outline_half(PAGE).w * 2.0 - BEAD_SIZE).abs() < 1.0);
        assert_eq!(shrunk.app, 0.0);
        let mut last_water = 1.0;
        let mut last_ring = f64::INFINITY;
        let mut saw_ring = false;
        for ms in steps(CLOSE_TOTAL) {
            let look = m.look(drop(), PAGE, ms);
            assert!(look.water <= last_water, "only dries");
            last_water = look.water;
            if let Some(r) = m.rings(drop(), PAGE, ms).first() {
                saw_ring = true;
                assert!(r.strength <= last_ring, "the ring only fades");
                last_ring = r.strength;
            }
        }
        assert!(saw_ring);
    }

    #[test]
    fn a_fall_has_a_ripple_after_landing_only() {
        let m = Motion::new(MotionKind::Fall, 0);
        assert!(m.rings(drop(), PAGE, 100).is_empty(), "not before landing");
        let r = m.rings(drop(), PAGE, (FALL_DROP + 100.0) as u64);
        assert_eq!(r.len(), 1);
        assert!(r[0].radius > drop().outline_half(PAGE).w);
    }

    #[test]
    fn putting_away_shrinks_into_the_bead_and_restoring_grows_back() {
        let bead = Point::new(1800.0, 1000.0);
        let away = Motion::new(MotionKind::PutAway { to: bead }, 0);
        let start = away.look(drop(), PAGE, 0);
        assert_eq!(start.drop, drop());
        assert_eq!(start.app, 1.0);
        let end = away.look(drop(), PAGE, PUT_AWAY as u64);
        assert_eq!(end.drop.centre, bead);
        assert!(
            (end.drop.outline_half(PAGE).w * 2.0 - BEAD_SIZE).abs() < 1.0,
            "a bead"
        );
        assert_eq!(end.app, 0.0);
        let mut last = f64::INFINITY;
        for ms in steps(PUT_AWAY) {
            let w = away.look(drop(), PAGE, ms).drop.content.w;
            assert!(w <= last + 1e-9, "only shrinks");
            last = w;
        }

        let back = Motion::new(MotionKind::Restore { from: bead }, 0);
        let first = back.look(drop(), PAGE, 0);
        assert_eq!(first.drop.centre, bead);
        assert_eq!(first.app, 0.0);
        assert!(back.look(drop(), PAGE, RESTORE as u64).is_rest(&drop()));
    }

    #[test]
    fn an_appearing_bead_travels_out_along_its_wire() {
        let (from, to) = (Point::new(100.0, 100.0), Point::new(400.0, 160.0));
        assert_eq!(bead_travel(from, to, 0.0), from);
        assert_eq!(bead_travel(from, to, BEAD_TRAVEL), to);
        let wire = Curve::hanging(from, to);
        let mut last = from.x;
        for i in 0..=30 {
            let p = bead_travel(from, to, i as f64 * 10.0);
            assert!(wire.distance(p) < 0.5, "on the wire");
            assert!(p.x >= last, "moves one way");
            last = p.x;
        }
    }

    #[test]
    fn launch_runs_a_bead_out_of_the_wheel_along_its_wire() {
        let from = Point::new(0.0, PAGE.h);
        let m = Motion::new(MotionKind::Launch { from }, 0);
        assert_eq!(m.look(drop(), PAGE, 0).drop.centre, from);
        let wire = Curve::swept(from, drop().centre);
        let mut last = -1.0;
        for ms in steps(LAUNCH_RUN).take_while(|&ms| (ms as f64) < LAUNCH_RUN) {
            let look = m.look(drop(), PAGE, ms);
            assert!(wire.distance(look.drop.centre) < 0.5, "on the wire");
            assert_eq!(look.app, 0.0, "only a bead while it runs");
            let reach = m.wire_reach(ms).unwrap();
            assert!(reach >= last, "the wire only grows");
            last = reach;
        }
        assert!(m.wire_reach(LAUNCH_RUN as u64).is_none());
        assert_eq!(m.duration(), LAUNCH_TOTAL);
        assert!(m.look(drop(), PAGE, LAUNCH_TOTAL as u64).is_rest(&drop()));
    }

    #[test]
    fn rise_grows_from_the_point() {
        let from = Point::new(700.0, 560.0);
        let m = Motion::new(MotionKind::Rise { from }, 0);
        assert_eq!(m.duration(), RISE);
        let first = m.look(drop(), PAGE, 0);
        assert_eq!(first.drop.centre, from);
        let across = first.drop.outline_half(PAGE).w * 2.0;
        assert!((across - BEAD_SIZE).abs() < 1.0, "a bead: {across}");
        assert!(m.look(drop(), PAGE, RISE as u64).is_rest(&drop()));
        assert!(m.rings(drop(), PAGE, 100).is_empty());
        let mut last = 0.0;
        for ms in steps(RISE) {
            let look = m.look(drop(), PAGE, ms);
            if (ms as f64) <= RISE - RISE_FOCUS {
                assert_eq!(look.app, 0.0, "hidden at {ms}");
            } else {
                assert!(look.app > 0.0 && look.app >= last, "fading in at {ms}");
            }
            let w = look.drop.content.w;
            assert!(w >= last_w(&m, ms) - 1e-9, "only grows at {ms}");
            last = look.app;
        }
    }

    /// The drop's width 5 ms earlier (for "only grows").
    fn last_w(m: &Motion, ms: u64) -> f64 {
        m.look(drop(), PAGE, ms.saturating_sub(5)).drop.content.w
    }

    #[test]
    fn rise_draws_its_wire_as_it_goes() {
        let m = Motion::new(
            MotionKind::Rise {
                from: Point::new(700.0, 560.0),
            },
            0,
        );
        assert_eq!(m.wire_reach(0), Some(0.0));
        let mut last = -1.0;
        for ms in steps(RISE).take_while(|&ms| (ms as f64) < RISE) {
            let reach = m.wire_reach(ms).unwrap();
            assert!(reach >= last, "the wire only grows");
            last = reach;
        }
        assert!(last > 0.99);
        assert!(m.wire_reach(RISE as u64).is_none(), "whole once risen");
    }
}
