//! Wires between drops, and the curve they hang along.
//!
//! A wire links two windows. Each unordered pair has at most one wire. Wires
//! sag a little in the middle, like a thread hanging between two pins.

use super::{WindowId, shape::Point};

/// Why two drops are linked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireKind {
    /// One app opened the other (an xdg-activation token was passed on).
    Opened,
    /// One window is the other's parent (a dialog).
    Parent,
    /// Drawn by hand.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    pub a: WindowId,
    pub b: WindowId,
    pub kind: WireKind,
}

impl Wire {
    pub fn touches(&self, id: WindowId) -> bool {
        self.a == id || self.b == id
    }

    /// The window at the other end from `id`.
    pub fn other(&self, id: WindowId) -> Option<WindowId> {
        if self.a == id {
            Some(self.b)
        } else if self.b == id {
            Some(self.a)
        } else {
            None
        }
    }

    fn joins(&self, a: WindowId, b: WindowId) -> bool {
        (self.a == a && self.b == b) || (self.a == b && self.b == a)
    }
}

/// Every wire on the page, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Signal {
    wires: Vec<Wire>,
}

impl Signal {
    /// Link two windows. Returns false (and changes nothing) if they are
    /// already linked or are the same window.
    pub fn link(&mut self, a: WindowId, b: WindowId, kind: WireKind) -> bool {
        if a == b || self.linked(a, b) {
            return false;
        }
        self.wires.push(Wire { a, b, kind });
        true
    }

    /// Cut the wire between two windows, if there is one.
    pub fn cut(&mut self, a: WindowId, b: WindowId) -> bool {
        let before = self.wires.len();
        self.wires.retain(|w| !w.joins(a, b));
        self.wires.len() != before
    }

    /// Remove every wire touching a window (it closed).
    pub fn forget(&mut self, id: WindowId) {
        self.wires.retain(|w| !w.touches(id));
    }

    pub fn linked(&self, a: WindowId, b: WindowId) -> bool {
        self.wires.iter().any(|w| w.joins(a, b))
    }

    pub fn wires(&self) -> &[Wire] {
        &self.wires
    }

    /// The windows linked to `id`, oldest wire first.
    pub fn partners(&self, id: WindowId) -> impl Iterator<Item = WindowId> + '_ {
        self.wires.iter().filter_map(move |w| w.other(id))
    }
}

/// How far the middle of a wire sags, as a share of its length.
pub const SAG: f64 = 0.06;
/// How far across a wheel's wire its bend sits (0 = straight up out of the
/// corner, then across).
pub const SWEEP: f64 = 0.12;
/// A point this close to a wire (logical px) is on it.
pub const WIRE_HIT: f64 = 6.0;
/// Straight pieces used to measure distance to a curve.
const PIECES: usize = 48;

/// A wire's path: a quadratic Bézier from `from` to `to`, sagging downward.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    pub from: Point,
    pub control: Point,
    pub to: Point,
}

impl Curve {
    /// The hanging curve between two points. The middle of a quadratic
    /// Bézier is halfway between the chord's middle and the control point, so
    /// the control point sits twice the sag below the chord.
    pub fn hanging(from: Point, to: Point) -> Self {
        let len = ((to.x - from.x).powi(2) + (to.y - from.y).powi(2)).sqrt();
        let mid = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        Self {
            from,
            control: Point::new(mid.x, mid.y + 2.0 * SAG * len),
            to,
        }
    }

    /// A wire out of the wheel's corner: it leaves upward, out of the
    /// ring, and sweeps round to arrive from the side.
    pub fn swept(from: Point, to: Point) -> Self {
        Self {
            from,
            control: Point::new(from.x + SWEEP * (to.x - from.x), to.y),
            to,
        }
    }

    pub fn at(&self, t: f64) -> Point {
        let u = 1.0 - t;
        Point::new(
            u * u * self.from.x + 2.0 * u * t * self.control.x + t * t * self.to.x,
            u * u * self.from.y + 2.0 * u * t * self.control.y + t * t * self.to.y,
        )
    }

    /// Shortest distance from `p` to the curve (to within a fraction of a px
    /// for wires of any on-screen length).
    pub fn distance(&self, p: Point) -> f64 {
        let mut best = f64::INFINITY;
        let mut prev = self.from;
        for i in 1..=PIECES {
            let next = self.at(i as f64 / PIECES as f64);
            best = best.min(segment_distance(p, prev, next));
            prev = next;
        }
        best
    }

    /// The part of the curve between `t0` and `t1`, as a curve of its own.
    pub fn piece(&self, t0: f64, t1: f64) -> Curve {
        let from = self.at(t0);
        let to = self.at(t1);
        // Tangent at t0, scaled to the piece: control = B(t0) + (t1 - t0) B'(t0) / 2.
        let d = |a: f64, c: f64, b: f64| 2.0 * (1.0 - t0) * (c - a) + 2.0 * t0 * (b - c);
        let h = (t1 - t0) / 2.0;
        Curve {
            from,
            control: Point::new(
                from.x + h * d(self.from.x, self.control.x, self.to.x),
                from.y + h * d(self.from.y, self.control.y, self.to.y),
            ),
            to,
        }
    }

    /// Split into `n` pieces that together are the same curve.
    pub fn pieces(&self, n: usize) -> Vec<Curve> {
        let n = n.max(1);
        (0..n)
            .map(|i| self.piece(i as f64 / n as f64, (i + 1) as f64 / n as f64))
            .collect()
    }

    pub fn length(&self) -> f64 {
        let mut total = 0.0;
        let mut prev = self.from;
        for i in 1..=PIECES {
            let next = self.at(i as f64 / PIECES as f64);
            total += ((next.x - prev.x).powi(2) + (next.y - prev.y).powi(2)).sqrt();
            prev = next;
        }
        total
    }
}

fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0)
    };
    let (cx, cy) = (a.x + t * dx, a.y + t * dy);
    ((p.x - cx).powi(2) + (p.y - cy).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: WindowId = WindowId(1);
    const B: WindowId = WindowId(2);
    const C: WindowId = WindowId(3);

    #[test]
    fn one_wire_per_pair() {
        let mut s = Signal::default();
        assert!(s.link(A, B, WireKind::Opened));
        assert!(
            !s.link(B, A, WireKind::Manual),
            "same pair, either way round"
        );
        assert!(!s.link(A, A, WireKind::Manual), "no wire to itself");
        assert_eq!(s.wires().len(), 1);
        assert!(s.linked(B, A));
    }

    #[test]
    fn cut_and_forget() {
        let mut s = Signal::default();
        s.link(A, B, WireKind::Opened);
        s.link(B, C, WireKind::Parent);
        s.link(A, C, WireKind::Manual);
        assert!(s.cut(C, B));
        assert!(!s.cut(C, B), "already cut");
        assert_eq!(s.wires().len(), 2);
        s.forget(A);
        assert!(s.wires().is_empty());
    }

    #[test]
    fn wires_keep_their_order() {
        let mut s = Signal::default();
        s.link(B, C, WireKind::Manual);
        s.link(A, B, WireKind::Opened);
        let pairs: Vec<_> = s.wires().iter().map(|w| (w.a, w.b)).collect();
        assert_eq!(pairs, vec![(B, C), (A, B)]);
        assert_eq!(s.partners(B).collect::<Vec<_>>(), vec![C, A]);
    }

    #[test]
    fn a_wire_sags_by_six_percent_in_the_middle() {
        let c = Curve::hanging(Point::new(0.0, 100.0), Point::new(400.0, 100.0));
        let mid = c.at(0.5);
        assert!((mid.x - 200.0).abs() < 1e-9);
        assert!((mid.y - (100.0 + 0.06 * 400.0)).abs() < 1e-9, "sags down");
        assert_eq!(c.at(0.0), c.from);
        assert_eq!(c.at(1.0), c.to);
    }

    #[test]
    fn distance_to_a_wire() {
        let c = Curve::hanging(Point::new(0.0, 0.0), Point::new(400.0, 0.0));
        let mid = c.at(0.5);
        assert!(c.distance(mid) < 0.5);
        assert!(c.distance(Point::new(mid.x, mid.y + 5.0)) <= WIRE_HIT);
        assert!(c.distance(Point::new(mid.x, mid.y - 10.0)) > WIRE_HIT);
        // Beyond the ends, distance is to the end point.
        assert!((c.distance(Point::new(-10.0, 0.0)) - 10.0).abs() < 1e-6);
        assert!(c.length() > 400.0);
    }

    #[test]
    fn pieces_follow_the_curve() {
        let c = Curve::hanging(Point::new(10.0, 50.0), Point::new(900.0, 300.0));
        let pieces = c.pieces(7);
        assert_eq!(pieces.len(), 7);
        assert_eq!(pieces[0].from, c.from);
        assert!((pieces[6].to.x - c.to.x).abs() < 1e-9 && (pieces[6].to.y - c.to.y).abs() < 1e-9);
        for (i, p) in pieces.iter().enumerate() {
            for k in 0..=10 {
                let local = k as f64 / 10.0;
                let global = (i as f64 + local) / 7.0;
                let (a, b) = (p.at(local), c.at(global));
                assert!((a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6);
            }
        }
    }
}
