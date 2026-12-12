//! The page and everything on it. Plain Rust: this module must never use Smithay
//! (a test below checks), so it can be tested without a screen and reused by the
//! Safyre login screen later.

pub mod bindings;
pub mod desk;
pub mod desktop;
pub mod drop;
pub mod greeter;
pub mod memory;
pub mod motion;
pub mod motion_feed;
pub mod outputs;
pub mod ring;
pub mod screenshot;
pub mod settings;
pub mod setup;
pub mod shape;
pub mod shape_feed;
pub mod signal;
pub mod system_keyboard;
pub mod view;

pub use drop::{Drop, Region, surface_to_page};
pub use shape::{Point, Size};
pub use signal::{Curve, Signal, Wire, WireKind};

/// Identifies a window. The shell hands these out; the model treats them as opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

impl WindowId {
    /// The half-ring launcher in the bottom-left corner of the first page:
    /// apps opened from it, and drops wired to it by hand, hang from it on
    /// wires. Never a real window (the shell numbers those from 1).
    pub const WHEEL: WindowId = WindowId(0);
}

/// New drops keep at least this much page between their outline's box and
/// any other drop's (and the page edge).
pub const PLACE_GAP: f64 = 24.0;
/// Placing searches spots this far apart.
const PLACE_STEP: f64 = 24.0;
/// A new drop shrinks to find free space, but never below this share.
pub const PLACE_MIN_SCALE: f64 = 0.3;
/// How much of a drop must always stay on the page when it is dragged.
pub const MIN_VISIBLE: f64 = 48.0;
/// A new drop is at most this share of the page in each direction.
pub const NEW_DROP_MAX: f64 = 0.6;
/// A newly opened app is first offered its page size in these proportions
/// (width / height).
pub const NEW_APP_ASPECT: f64 = 1.6;
/// A bead is this wide (logical px).
pub const BEAD_SIZE: f64 = 14.0;
/// A point this close to a bead's centre is on it.
pub const BEAD_HIT: f64 = 10.0;
/// Unwired beads sit in a row this far apart, this far from the corner.
pub const BEAD_SPACING: f64 = 24.0;
pub const BEAD_MARGIN: f64 = 24.0;
/// The Settings bead in the bottom-right corner is this many times a bead's
/// size, a point this close to its centre is on it, and the row of parked
/// beads starts this far to its left.
pub const CORNER_BEAD_SCALE: f64 = 1.6;
pub const CORNER_BEAD_HIT: f64 = 16.0;
pub const CORNER_ROW_GAP: f64 = 30.0;
/// A wired bead sits at least this far out from its partner's rim.
pub const BEAD_MIN_OUT: f64 = 40.0;
/// A bead hanging from the wheel sits this far out from the page corner,
/// and at least this far (px along the arc) from the next one.
pub const WHEEL_BEAD_OUT: f64 = 84.0;
pub const WHEEL_BEAD_SPACING: f64 = 22.0;
/// A drop opened by another lands this far beside it (between rims).
pub const BESIDE_GAP: f64 = 96.0;
/// One scroll notch changes a drop's size by this factor.
pub const NOTCH_FACTOR: f64 = 1.08;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Entry {
    id: WindowId,
    drop: Drop,
    /// The size before spreading into a puddle, to go back to.
    before_puddle: Option<Size>,
    /// Filling the whole page, edge to edge, with no water: the step after
    /// a puddle.
    full: bool,
    /// A gadget: its drop is always round and it is never wired.
    gadget: bool,
    /// The Settings drop: never wired, and put away into the corner bead.
    settings: bool,
    /// A password prompt: round, in the middle, never wired, never put away.
    prompt: bool,
}

/// The page: one per monitor. Holds drops from bottom to top.
#[derive(Debug, Clone)]
pub struct Page {
    size: Size,
    /// Bottom first.
    stack: Vec<Entry>,
    /// Put away as beads, oldest first. Their drops are kept to come back to.
    away: Vec<Entry>,
    focused: Option<WindowId>,
    signal: Signal,
}

/// One wire as drawn: its two windows and the curve between where they are
/// (a drop's centre, or a bead).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WirePath {
    pub a: WindowId,
    pub b: WindowId,
    pub curve: Curve,
}

impl Page {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            stack: Vec::new(),
            away: Vec::new(),
            focused: None,
            signal: Signal::default(),
        }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// The size to offer an app that has just opened: its page size (see
    /// `view::layout_size`) in 16:10. Apps may pick another size; this just
    /// stops them from guessing (kitty, for one, reuses whatever size it
    /// last closed at).
    pub fn new_app_size(&self) -> Size {
        let none = Size::new(0.0, 0.0);
        view::layout_size(NEW_APP_ASPECT, self.size, none, none)
    }

    /// The page changed size (monitor or nested window resized). Drops that
    /// would end up out of reach are pulled back.
    pub fn set_size(&mut self, size: Size) {
        self.size = size;
        for i in 0..self.stack.len() {
            if self.stack[i].full {
                self.stack[i].drop = self.stack[i]
                    .drop
                    .at(Point::new(size.w / 2.0, size.h / 2.0))
                    .sized(size);
            }
            self.stack[i].drop.centre = self.clamp(self.stack[i].drop);
        }
    }

    /// Add a drop for a window whose app wants `app_size`, at most
    /// `NEW_DROP_MAX` of the page, on top and focused. It goes in free space
    /// nearest the middle of the page, never over another drop (shrinking if
    /// it must, see `find_free`). Adding a known id is ignored.
    pub fn add(&mut self, id: WindowId, app_size: Size) {
        if self.index(id).is_some() || self.is_away(id) {
            return;
        }
        let w = app_size.w.max(1.0);
        let h = app_size.h.max(1.0);
        let fit = (self.size.w * NEW_DROP_MAX / w)
            .min(self.size.h * NEW_DROP_MAX / h)
            .min(1.0);
        let content = Size::new(w * fit, h * fit);
        let middle = Point::new(self.size.w / 2.0, self.size.h / 2.0);
        let drop = self.find_free(id, Drop::new(middle, content), |_| vec![middle]);
        self.stack.push(Entry {
            id,
            drop,
            before_puddle: None,
            full: false,
            gadget: false,
            settings: false,
            prompt: false,
        });
        self.focused = Some(id);
        self.keep_prompts_on_top();
    }

    /// Where `drop` (keeping its aspect) can go without touching any drop but
    /// `id`'s own, with `PLACE_GAP` around it and fully on the page. Tries the
    /// spots `prefer` gives (for the drop's outline half-size) in order, then
    /// the nearest free spot to the first of them. If nothing is free it
    /// shrinks in steps (to `PLACE_MIN_SCALE`) and looks again; if still
    /// nothing, it stays at its first preferred spot.
    pub fn find_free(&self, id: WindowId, drop: Drop, prefer: impl Fn(Size) -> Vec<Point>) -> Drop {
        let page = self.size;
        let others: Vec<(Point, Size)> = self
            .stack
            .iter()
            .filter(|e| e.id != id)
            .map(|e| e.drop.bounds(page))
            .collect();
        let free = |d: &Drop| {
            let (o, s) = d.bounds(page);
            let (x0, y0, x1, y1) = (o.x, o.y, o.x + s.w, o.y + s.h);
            if x0 < PLACE_GAP
                || y0 < PLACE_GAP
                || x1 > page.w - PLACE_GAP
                || y1 > page.h - PLACE_GAP
            {
                return false;
            }
            others.iter().all(|(oo, os)| {
                x1 + PLACE_GAP <= oo.x
                    || oo.x + os.w + PLACE_GAP <= x0
                    || y1 + PLACE_GAP <= oo.y
                    || oo.y + os.h + PLACE_GAP <= y0
            })
        };
        let mut scale = 1.0;
        while scale >= PLACE_MIN_SCALE - 1e-9 {
            let sized = if scale < 1.0 {
                drop.scaled(scale, page)
            } else {
                drop
            };
            let half = sized.outline_half(page);
            let wanted = prefer(half);
            let at = |c: Point| sized.at(c);
            if let Some(d) = wanted.iter().map(|&c| at(c)).find(|d| free(d)) {
                return d;
            }
            if let Some(&target) = wanted.first() {
                let mut spots = Vec::new();
                let mut y = PLACE_GAP + half.h;
                while y <= page.h - PLACE_GAP - half.h {
                    let mut x = PLACE_GAP + half.w;
                    while x <= page.w - PLACE_GAP - half.w {
                        spots.push(Point::new(x, y));
                        x += PLACE_STEP;
                    }
                    y += PLACE_STEP;
                }
                let dist = |p: &Point| (p.x - target.x).powi(2) + (p.y - target.y).powi(2);
                spots.sort_by(|a, b| dist(a).total_cmp(&dist(b)));
                if let Some(d) = spots.into_iter().map(at).find(|d| free(d)) {
                    return d;
                }
            }
            scale *= 0.85;
        }
        let mut d = drop.at(prefer(drop.outline_half(page))
            .first()
            .copied()
            .unwrap_or(drop.centre));
        d.centre = self.clamp(d);
        d
    }

    /// Put a window's drop near `drop` (its remembered spot) in free space:
    /// on top, focused. Like `place`, but never over another drop.
    pub fn place_free(&mut self, id: WindowId, drop: Drop) {
        let want = drop.centre;
        let found = self.find_free(id, drop, |_| vec![want]);
        self.place(id, found);
    }

    /// Put a window's drop (keeping its size) at the nearest free spot to the
    /// top-left corner of the page: on top, focused, never over another drop.
    pub fn place_top_left(&mut self, id: WindowId) {
        let Some(drop) = self.drop(id) else { return };
        let found = self.find_free(id, drop, |half| {
            vec![Point::new(PLACE_GAP + half.w, PLACE_GAP + half.h)]
        });
        self.place(id, found);
    }

    /// Mark a window a password prompt and put its drop (keeping its size)
    /// round in the middle of the page, on top and focused. It may cover
    /// other drops: it is above them all until it goes.
    pub fn place_centre(&mut self, id: WindowId) {
        self.set_prompt(id);
        let Some(drop) = self.drop(id) else { return };
        let middle = Point::new(self.size.w / 2.0, self.size.h / 2.0);
        self.place(id, drop.at(middle));
    }

    /// Mark a window a password prompt (it keeps the mark on any page): its
    /// drop becomes round, its wires are cut, and it stays above every other
    /// drop on the page.
    pub fn set_prompt(&mut self, id: WindowId) {
        let e = self
            .stack
            .iter_mut()
            .chain(self.away.iter_mut())
            .find(|e| e.id == id);
        let Some(e) = e else { return };
        e.prompt = true;
        // Round because it is a prompt, not a gadget (see `place`).
        e.gadget = false;
        e.drop.round = true;
        let partners: Vec<WindowId> = self.signal.partners(id).collect();
        for p in partners {
            self.signal.cut(id, p);
        }
        self.keep_prompts_on_top();
    }

    /// Prompts are drawn (and clicked) above every other drop, whatever
    /// else is raised.
    fn keep_prompts_on_top(&mut self) {
        // A stable sort: the order among prompts, and among the rest, stays.
        self.stack.sort_by_key(|e| e.prompt);
    }

    pub fn is_prompt(&self, id: WindowId) -> bool {
        self.stack
            .iter()
            .chain(self.away.iter())
            .any(|e| e.id == id && e.prompt)
    }

    /// Put a window's drop exactly here (on top, focused), or move an existing
    /// one there. The drop is kept within reach, like any other.
    pub fn place(&mut self, id: WindowId, drop: Drop) {
        let page = self.size;
        let low = Drop::droplet_content(drop.aspect()).w;
        let high = Drop::puddle_content(drop.aspect(), page).w.max(low);
        let w = drop.content.w.clamp(low, high);
        let mut drop = drop.sized(Size::new(w, w / drop.aspect()));
        if self.is_gadget(id) {
            drop.round = true;
        }
        drop.centre = self.clamp(drop);
        match self.index(id) {
            Some(i) => self.stack[i].drop = drop,
            None if !self.is_away(id) => self.stack.push(Entry {
                id,
                drop,
                before_puddle: None,
                full: false,
                // Coming from another page: only gadgets are round.
                gadget: drop.round,
                settings: false,
                prompt: false,
            }),
            None => return,
        }
        self.focus(id);
    }

    /// Remove a drop. If it had focus, focus goes to the next one down the
    /// stack, or to nothing. Unknown ids are ignored.
    pub fn remove(&mut self, id: WindowId) {
        self.signal.forget(id);
        self.away.retain(|e| e.id != id);
        let Some(i) = self.index(id) else { return };
        self.stack.remove(i);
        if self.focused == Some(id) {
            self.focused = self.stack.last().map(|e| e.id);
        }
    }

    /// The nearest drop from `from` whose centre lies within 45° of `dir`
    /// (beads don't count). Ties go to the one most nearly straight that way.
    pub fn nearest(&self, from: WindowId, dir: bindings::Direction) -> Option<WindowId> {
        use bindings::Direction::*;
        let origin = self.drop(from)?.centre;
        let (ux, uy) = match dir {
            Left => (-1.0, 0.0),
            Right => (1.0, 0.0),
            Up => (0.0, -1.0),
            Down => (0.0, 1.0),
        };
        self.stack
            .iter()
            .filter(|e| e.id != from)
            .filter_map(|e| {
                let (dx, dy) = (e.drop.centre.x - origin.x, e.drop.centre.y - origin.y);
                let along = dx * ux + dy * uy;
                let across = (dx * uy - dy * ux).abs();
                // Within 45°: further along than across.
                (along > 0.0 && across <= along).then(|| (e.id, along.hypot(across), across))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
            .map(|(id, _, _)| id)
    }

    /// Move `id` beside `opener` so the wire between them shows: right,
    /// left, below or above it, in free space (see `find_free`: never over
    /// another drop, shrinking if it must).
    pub fn place_beside(&mut self, id: WindowId, opener: WindowId) -> bool {
        let (Some(i), Some(o)) = (self.index(id), self.drop(opener)) else {
            return false;
        };
        let page = self.size;
        let oh = o.outline_half(page);
        let c = o.centre;
        let found = self.find_free(id, self.stack[i].drop, |dh| {
            vec![
                Point::new(c.x + oh.w + BESIDE_GAP + dh.w, c.y),
                Point::new(c.x - oh.w - BESIDE_GAP - dh.w, c.y),
                Point::new(c.x, c.y + oh.h + BESIDE_GAP + dh.h),
                Point::new(c.x, c.y - oh.h - BESIDE_GAP - dh.h),
            ]
        });
        self.stack[i].drop = found;
        true
    }

    // ---- Wires ----

    pub fn signal(&self) -> &Signal {
        &self.signal
    }

    /// Link two windows on the page (drops or beads). Unknown ids are ignored.
    pub fn link(&mut self, a: WindowId, b: WindowId, kind: WireKind) -> bool {
        if !self.knows(a)
            || !self.knows(b)
            || self.is_gadget(a)
            || self.is_gadget(b)
            || self.is_settings(a)
            || self.is_settings(b)
            || self.is_prompt(a)
            || self.is_prompt(b)
        {
            return false;
        }
        self.signal.link(a, b, kind)
    }

    /// Mark a window a gadget: its drop becomes (and stays) round, and it is
    /// never wired.
    pub fn set_gadget(&mut self, id: WindowId) {
        let e = self
            .stack
            .iter_mut()
            .chain(self.away.iter_mut())
            .find(|e| e.id == id);
        if let Some(e) = e {
            e.gadget = true;
            e.drop.round = true;
        }
    }

    pub fn is_gadget(&self, id: WindowId) -> bool {
        self.stack
            .iter()
            .chain(self.away.iter())
            .any(|e| e.id == id && e.gadget)
    }

    /// Mark the Settings drop: its wires are cut, it is never wired again,
    /// and it is put away into the corner bead.
    pub fn set_settings(&mut self, id: WindowId) {
        let e = self
            .stack
            .iter_mut()
            .chain(self.away.iter_mut())
            .find(|e| e.id == id);
        if let Some(e) = e {
            e.settings = true;
            let partners: Vec<WindowId> = self.signal.partners(id).collect();
            for p in partners {
                self.signal.cut(id, p);
            }
        }
    }

    pub fn is_settings(&self, id: WindowId) -> bool {
        self.stack
            .iter()
            .chain(self.away.iter())
            .any(|e| e.id == id && e.settings)
    }

    /// The centre of the Settings bead, in the bottom-right corner.
    pub fn corner_bead_point(&self) -> Point {
        let extra = (CORNER_BEAD_SCALE - 1.0) * BEAD_SIZE / 2.0;
        Point::new(
            self.size.w - BEAD_MARGIN - extra,
            self.size.h - BEAD_MARGIN - extra,
        )
    }

    pub fn cut(&mut self, a: WindowId, b: WindowId) -> bool {
        self.signal.cut(a, b)
    }

    fn knows(&self, id: WindowId) -> bool {
        id == WindowId::WHEEL || self.index(id).is_some() || self.is_away(id)
    }

    /// Where the wheel's wires start: the page's bottom-left corner.
    pub fn wheel_point(&self) -> Point {
        Point::new(0.0, self.size.h)
    }

    /// Where a window shows on the page: its drop's centre, or its bead (or
    /// the wheel's corner).
    pub fn anchor(&self, id: WindowId) -> Option<Point> {
        if id == WindowId::WHEEL {
            return Some(self.wheel_point());
        }
        self.drop(id)
            .map(|d| d.centre)
            .or_else(|| self.bead_position(id))
    }

    /// The windows wired to the wheel, oldest wire first.
    pub fn on_wheel(&self) -> Vec<WindowId> {
        self.signal.partners(WindowId::WHEEL).collect()
    }

    /// The wires to draw. A wire between two beads isn't drawn.
    pub fn wire_paths(&self) -> Vec<WirePath> {
        self.signal
            .wires()
            .iter()
            .filter(|w| !(self.is_away(w.a) && self.is_away(w.b)))
            .filter_map(|w| {
                // A wheel's wire sweeps out of its corner; others hang.
                let (a, b) = if w.b == WindowId::WHEEL {
                    (w.b, w.a)
                } else {
                    (w.a, w.b)
                };
                let (from, to) = (self.anchor(a)?, self.anchor(b)?);
                Some(WirePath {
                    a,
                    b,
                    curve: if a == WindowId::WHEEL {
                        Curve::swept(from, to)
                    } else {
                        Curve::hanging(from, to)
                    },
                })
            })
            .collect()
    }

    /// The wire under a point (within `WIRE_HIT`), topmost drawn last.
    pub fn wire_at(&self, p: Point) -> Option<(WindowId, WindowId)> {
        self.wire_paths()
            .into_iter()
            .rev()
            .find(|w| w.curve.distance(p) <= signal::WIRE_HIT)
            .map(|w| (w.a, w.b))
    }

    // ---- Beads ----

    /// Put a drop away as a bead. Focus goes to the next drop down.
    /// A password prompt stays out until it is answered.
    pub fn put_away(&mut self, id: WindowId) -> bool {
        let Some(i) = self.index(id).filter(|&i| !self.stack[i].prompt) else {
            return false;
        };
        let mut e = self.stack.remove(i);
        if e.full {
            e.full = false;
            let aspect = e.before_puddle.map_or(e.drop.aspect(), |b| b.w / b.h);
            e.drop.content = Drop::puddle_content(aspect, self.size);
        }
        self.away.push(e);
        if self.focused == Some(id) {
            self.focused = self.stack.last().map(|e| e.id);
        }
        true
    }

    /// Bring a bead back as the drop it was, on top and focused.
    pub fn restore(&mut self, id: WindowId) -> bool {
        let Some(i) = self.away.iter().position(|e| e.id == id) else {
            return false;
        };
        let mut e = self.away.remove(i);
        e.drop.centre = self.clamp(e.drop);
        self.stack.push(e);
        self.focused = Some(id);
        self.keep_prompts_on_top();
        true
    }

    pub fn is_away(&self, id: WindowId) -> bool {
        self.away.iter().any(|e| e.id == id)
    }

    /// Beads, oldest first.
    pub fn beads(&self) -> Vec<WindowId> {
        self.away.iter().map(|e| e.id).collect()
    }

    /// Where a bead sits. On its oldest wire to a visible drop: out from that
    /// drop's rim toward where the bead's own drop was, a third of the way
    /// (at least `BEAD_MIN_OUT`). Otherwise in a row in the bottom-right
    /// corner, in the order they were put away.
    pub fn bead_position(&self, id: WindowId) -> Option<Point> {
        let e = self.away.iter().find(|e| e.id == id)?;
        if e.settings {
            return Some(self.corner_bead_point());
        }
        let partner = self.signal.partners(id).find_map(|p| self.drop(p));
        if let Some(partner) = partner {
            let toward = if e.drop.centre == partner.centre {
                Point::new(partner.centre.x, partner.centre.y + 1.0)
            } else {
                e.drop.centre
            };
            let rim = partner.rim_point(toward, self.size);
            let (dx, dy) = (toward.x - rim.x, toward.y - rim.y);
            let gap = (dx * dx + dy * dy).sqrt();
            let (ux, uy) = if gap == 0.0 {
                let (cx, cy) = (rim.x - partner.centre.x, rim.y - partner.centre.y);
                let l = (cx * cx + cy * cy).sqrt().max(1e-9);
                (cx / l, cy / l)
            } else {
                (dx / gap, dy / gap)
            };
            let out = (gap / 3.0).max(BEAD_MIN_OUT);
            let r = BEAD_SIZE / 2.0;
            return Some(Point::new(
                (rim.x + ux * out).clamp(r, (self.size.w - r).max(r)),
                (rim.y + uy * out).clamp(r, (self.size.h - r).max(r)),
            ));
        }
        if let Some(at) = self.wheel_bead_position(id) {
            return Some(at);
        }
        let slot = self
            .away
            .iter()
            .filter(|b| !self.signal.partners(b.id).any(|p| self.index(p).is_some()))
            .filter(|b| !self.signal.linked(b.id, WindowId::WHEEL))
            .filter(|b| !b.settings)
            .position(|b| b.id == id)?;
        Some(Point::new(
            self.corner_bead_point().x - CORNER_ROW_GAP - slot as f64 * BEAD_SPACING,
            self.size.h - BEAD_MARGIN,
        ))
    }

    /// A bead with no drop to hang from but wired to the wheel sits on an
    /// arc around the wheel's corner, toward where its drop was, kept
    /// `WHEEL_BEAD_SPACING` from its neighbours.
    fn wheel_bead_position(&self, id: WindowId) -> Option<Point> {
        let corner = self.wheel_point();
        // Angle up from the bottom edge toward each wheel bead's drop.
        let angle = |e: &Entry| {
            let (dx, dy) = (e.drop.centre.x - corner.x, corner.y - e.drop.centre.y);
            dy.max(0.0).atan2(dx.max(1e-9))
        };
        let mut beads: Vec<(WindowId, f64)> = self
            .away
            .iter()
            .filter(|b| self.signal.linked(b.id, WindowId::WHEEL))
            .filter(|b| !self.signal.partners(b.id).any(|p| self.index(p).is_some()))
            .map(|b| (b.id, angle(b)))
            .collect();
        if !beads.iter().any(|(b, _)| *b == id) {
            return None;
        }
        beads.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
        let step = WHEEL_BEAD_SPACING / WHEEL_BEAD_OUT;
        let (low, high) = (8f64.to_radians(), 82f64.to_radians());
        let mut last = f64::NEG_INFINITY;
        for (b, a) in &beads {
            let a = a.max(low).max(last + step);
            last = a;
            if *b == id {
                // Past the top: the row wraps onto a second arc further out.
                let turns = ((a - low) / (high - low)).floor().max(0.0);
                let a = low + (a - low) - turns * (high - low);
                let r = WHEEL_BEAD_OUT + turns * WHEEL_BEAD_SPACING;
                return Some(Point::new(corner.x + r * a.cos(), corner.y - r * a.sin()));
            }
        }
        None
    }

    /// The drop a bead hangs from (the one its bead sits beside), if any.
    pub fn bead_anchor(&self, id: WindowId) -> Option<WindowId> {
        if !self.is_away(id) {
            return None;
        }
        self.signal.partners(id).find(|&p| self.index(p).is_some())
    }

    /// The bead under a point. A bead sits just above the drop it hangs
    /// from (beneath every drop if it hangs from none), so a drop higher up
    /// hides it.
    pub fn bead_at(&self, p: Point) -> Option<WindowId> {
        let top = self.region_at(p).and_then(|(id, _)| self.index(id));
        self.away.iter().rev().find_map(|e| {
            let hit = if e.settings {
                CORNER_BEAD_HIT
            } else {
                BEAD_HIT
            };
            let level = self.bead_anchor(e.id).and_then(|a| self.index(a));
            let hidden = !e.settings && top.is_some_and(|t| level.is_none_or(|l| t > l));
            (!hidden
                && self
                    .bead_position(e.id)
                    .is_some_and(|b| ((b.x - p.x).powi(2) + (b.y - p.y).powi(2)).sqrt() <= hit))
            .then_some(e.id)
        })
    }

    pub fn drop(&self, id: WindowId) -> Option<Drop> {
        self.index(id).map(|i| self.stack[i].drop)
    }

    /// The app drew at a size of its own choosing: the drop follows it,
    /// keeping its centre.
    pub fn set_content(&mut self, id: WindowId, content: Size) {
        if let Some(i) = self.index(id) {
            self.stack[i].drop.content = content;
            self.stack[i].drop.centre = self.clamp(self.stack[i].drop);
        }
    }

    /// Grow (positive) or shrink (negative) a drop by scroll notches, around
    /// its centre, between a droplet and a puddle.
    pub fn resize_by_notches(&mut self, id: WindowId, notches: f64) {
        let page = self.size;
        if let Some(i) = self.index(id) {
            let drop = self.stack[i].drop.scaled(NOTCH_FACTOR.powf(notches), page);
            self.stack[i].drop = drop;
            self.stack[i].before_puddle = None;
            self.stack[i].full = false;
            self.stack[i].drop.centre = self.clamp(drop);
        }
    }

    /// Step a drop along drop → puddle → full page → drop: spread it into a
    /// puddle in the middle of the page, then fill the page edge to edge,
    /// then bring it back to the size it had. A gadget or a prompt skips the
    /// full page.
    pub fn toggle_puddle(&mut self, id: WindowId) {
        let page = self.size;
        let Some(i) = self.index(id) else { return };
        let e = self.stack[i];
        match e.before_puddle {
            Some(size) if e.full || e.gadget || e.prompt => {
                self.stack[i].drop.content = size;
                self.stack[i].before_puddle = None;
                self.stack[i].full = false;
            }
            Some(_) => {
                self.stack[i].drop = self.stack[i]
                    .drop
                    .at(Point::new(page.w / 2.0, page.h / 2.0))
                    .sized(page);
                self.stack[i].full = true;
            }
            None => {
                self.stack[i].before_puddle = Some(e.drop.content);
                self.stack[i].drop.content = Drop::puddle_content(e.drop.aspect(), page);
                self.stack[i].drop.centre = Point::new(page.w / 2.0, page.h / 2.0);
            }
        }
        self.stack[i].drop.centre = self.clamp(self.stack[i].drop);
    }

    pub fn raise(&mut self, id: WindowId) {
        if let Some(i) = self.index(id) {
            let e = self.stack.remove(i);
            self.stack.push(e);
            self.keep_prompts_on_top();
        }
    }

    /// Focus a drop and bring it to the top.
    pub fn focus(&mut self, id: WindowId) {
        if self.index(id).is_some() {
            self.raise(id);
            self.focused = Some(id);
        }
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.focused
    }

    /// Move a drop. At least `MIN_VISIBLE` pixels of its outline stay on the page.
    pub fn move_by(&mut self, id: WindowId, dx: f64, dy: f64) {
        if let Some(i) = self.index(id).filter(|&i| !self.stack[i].full) {
            let mut drop = self.stack[i].drop;
            drop.centre = Point::new(drop.centre.x + dx, drop.centre.y + dy);
            self.stack[i].drop.centre = self.clamp(drop);
        }
    }

    /// The topmost drop under a point, and which part of it.
    pub fn region_at(&self, p: Point) -> Option<(WindowId, Region)> {
        self.stack
            .iter()
            .rev()
            .find_map(|e| match self.region_of(e.id, p)? {
                Region::Outside => None,
                region => Some((e.id, region)),
            })
    }

    /// Which part of drop `id` a point is in. A full drop is all app, to
    /// its corners.
    pub fn region_of(&self, id: WindowId, p: Point) -> Option<Region> {
        let e = &self.stack[self.index(id)?];
        if !e.full {
            return Some(e.drop.region(p, self.size));
        }
        let o = e.drop.content_origin();
        let inside = (o.x..o.x + e.drop.content.w).contains(&p.x)
            && (o.y..o.y + e.drop.content.h).contains(&p.y);
        Some(if inside {
            Region::Content
        } else {
            Region::Outside
        })
    }

    /// Whether drop `id` fills its page, edge to edge.
    pub fn is_full(&self, id: WindowId) -> bool {
        self.index(id).is_some_and(|i| self.stack[i].full)
    }

    /// Fill the page edge to edge (an app asked for full screen), or go
    /// back to the size it had before. Gadgets and prompts never fill the page.
    pub fn set_full(&mut self, id: WindowId, on: bool) {
        let page = self.size;
        let Some(i) = self.index(id) else { return };
        let e = &mut self.stack[i];
        if on && !e.full && !e.gadget && !e.prompt {
            e.before_puddle.get_or_insert(e.drop.content);
            e.drop = e
                .drop
                .at(Point::new(page.w / 2.0, page.h / 2.0))
                .sized(page);
            e.full = true;
        } else if !on && e.full {
            if let Some(size) = e.before_puddle.take() {
                e.drop.content = size;
            }
            e.full = false;
            let drop = e.drop;
            self.stack[i].drop.centre = self.clamp(drop);
        }
    }

    /// The topmost drop under a point.
    pub fn window_at(&self, p: Point) -> Option<WindowId> {
        self.region_at(p).map(|(id, _)| id)
    }

    /// Drops in drawing order: bottom first.
    pub fn windows_bottom_to_top(&self) -> Vec<WindowId> {
        self.stack.iter().map(|e| e.id).collect()
    }

    fn index(&self, id: WindowId) -> Option<usize> {
        self.stack.iter().position(|e| e.id == id)
    }

    /// Where `drop`'s centre may be so that some of it stays on the page.
    fn clamp(&self, drop: Drop) -> Point {
        let half = drop.outline_half(self.size);
        let clamp = |v: f64, lo: f64, hi: f64| if lo > hi { lo } else { v.clamp(lo, hi) };
        Point::new(
            clamp(
                drop.centre.x,
                MIN_VISIBLE - half.w,
                self.size.w - MIN_VISIBLE + half.w,
            ),
            clamp(
                drop.centre.y,
                MIN_VISIBLE - half.h,
                self.size.h - MIN_VISIBLE + half.h,
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Size = Size::new(1000.0, 800.0);
    const WIN: Size = Size::new(200.0, 100.0);

    fn centre(page: &Page, id: WindowId) -> Point {
        page.drop(id).unwrap().centre
    }

    fn content(page: &Page, id: WindowId) -> Size {
        page.drop(id).unwrap().content
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn new_drop_is_centred_on_top_and_focused() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        assert_eq!(centre(&page, WindowId(1)), Point::new(500.0, 400.0));
        assert_eq!(content(&page, WindowId(1)), WIN);
        assert_eq!(
            page.drop(WindowId(1)).unwrap().content_origin(),
            Point::new(400.0, 350.0)
        );
        assert_eq!(page.focused(), Some(WindowId(1)));
        assert_eq!(page.windows_bottom_to_top(), vec![WindowId(1)]);
    }

    #[test]
    fn big_apps_start_as_at_most_sixty_percent_of_the_page() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), Size::new(2000.0, 1000.0));
        let c = content(&page, WindowId(1));
        assert!(close(c.w, 600.0) && close(c.h, 300.0), "{c:?}");
    }

    /// No two drops' boxes (outline bounds plus the gap) touch.
    fn apart(page: &Page) -> bool {
        let ids = page.windows_bottom_to_top();
        let boxes: Vec<_> = ids
            .iter()
            .map(|&i| page.drop(i).unwrap().bounds(page.size()))
            .collect();
        for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                let ((a, sa), (b, sb)) = (boxes[i], boxes[j]);
                let overlap =
                    a.x < b.x + sb.w && b.x < a.x + sa.w && a.y < b.y + sb.h && b.y < a.y + sa.h;
                if overlap {
                    return false;
                }
            }
        }
        true
    }

    #[test]
    fn new_drops_never_open_over_each_other() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        assert_eq!(
            centre(&page, WindowId(1)),
            Point::new(500.0, 400.0),
            "the first in the middle"
        );
        for id in 2..=6 {
            page.add(WindowId(id), WIN);
            assert!(apart(&page), "drop {id} overlaps");
        }
        assert_eq!(page.focused(), Some(WindowId(6)));
        // The second goes as near the middle as it can.
        let d = |id| page.drop(WindowId(id)).unwrap();
        let near = (d(2).centre.x - 500.0)
            .abs()
            .max((d(2).centre.y - 400.0).abs());
        assert!(near < 260.0, "{:?}", d(2).centre);
    }

    #[test]
    fn a_full_page_shrinks_new_drops_to_fit() {
        let mut page = Page::new(PAGE);
        let big = Size::new(420.0, 270.0);
        page.add(WindowId(1), big);
        page.add(WindowId(2), big);
        assert!(apart(&page));
        assert!(content(&page, WindowId(2)).w < 420.0, "shrunk to fit");
        assert!(content(&page, WindowId(2)).w >= 420.0 * PLACE_MIN_SCALE - 1e-6);
    }

    #[test]
    fn a_remembered_spot_is_kept_if_free_else_the_nearest_free_one() {
        let mut page = Page::new(PAGE);
        page.place_free(WindowId(1), Drop::new(Point::new(300.0, 300.0), WIN));
        assert_eq!(centre(&page, WindowId(1)), Point::new(300.0, 300.0));
        page.place_free(WindowId(2), Drop::new(Point::new(300.0, 300.0), WIN));
        assert!(apart(&page));
        assert_eq!(content(&page, WindowId(2)), WIN, "room nearby: same size");
    }

    #[test]
    fn focus_raises_and_raise_alone_does_not_focus() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.add(WindowId(3), WIN);
        page.focus(WindowId(1));
        assert_eq!(
            page.windows_bottom_to_top(),
            vec![WindowId(2), WindowId(3), WindowId(1)]
        );
        page.raise(WindowId(2));
        assert_eq!(page.focused(), Some(WindowId(1)));
        assert_eq!(
            page.windows_bottom_to_top(),
            vec![WindowId(3), WindowId(1), WindowId(2)]
        );
    }

    #[test]
    fn removing_the_focused_drop_focuses_the_next_one_down() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.remove(WindowId(2));
        assert_eq!(page.focused(), Some(WindowId(1)));
        page.remove(WindowId(1));
        assert_eq!(page.focused(), None);
    }

    #[test]
    fn removing_an_unfocused_drop_keeps_focus() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.remove(WindowId(1));
        assert_eq!(page.focused(), Some(WindowId(2)));
    }

    #[test]
    fn unknown_ids_are_ignored() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.remove(WindowId(9));
        page.focus(WindowId(9));
        page.raise(WindowId(9));
        page.move_by(WindowId(9), 5.0, 5.0);
        page.set_content(WindowId(9), WIN);
        page.resize_by_notches(WindowId(9), 1.0);
        page.toggle_puddle(WindowId(9));
        assert_eq!(page.focused(), Some(WindowId(1)));
        assert_eq!(page.drop(WindowId(9)), None);
    }

    #[test]
    fn move_by_moves_but_keeps_part_of_the_drop_on_the_page() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.move_by(WindowId(1), -10.0, 20.0);
        assert_eq!(centre(&page, WindowId(1)), Point::new(490.0, 420.0));
        let half = page.drop(WindowId(1)).unwrap().outline_half(PAGE);
        page.move_by(WindowId(1), -10_000.0, -10_000.0);
        let c = centre(&page, WindowId(1));
        assert!(close(c.x, MIN_VISIBLE - half.w) && close(c.y, MIN_VISIBLE - half.h));
        page.move_by(WindowId(1), 10_000.0, 10_000.0);
        let c = centre(&page, WindowId(1));
        assert!(
            close(c.x, PAGE.w - MIN_VISIBLE + half.w) && close(c.y, PAGE.h - MIN_VISIBLE + half.h)
        );
    }

    #[test]
    fn hit_testing_follows_the_oval_not_the_box() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN); // centre (500, 400), content 200 x 100
        assert_eq!(
            page.region_at(Point::new(500.0, 400.0)),
            Some((WindowId(1), Region::Content))
        );
        assert_eq!(
            page.region_at(Point::new(500.0, 445.0)),
            Some((WindowId(1), Region::Content))
        );
        assert_eq!(
            page.region_at(Point::new(500.0, 453.0)),
            Some((WindowId(1), Region::Water))
        );
        let half = page.drop(WindowId(1)).unwrap().outline_half(PAGE);
        // The bounding box's corner is outside the oval.
        assert_eq!(
            page.window_at(Point::new(500.0 + half.w - 2.0, 400.0 + half.h - 2.0)),
            None
        );
    }

    #[test]
    fn the_topmost_drop_wins() {
        // New drops don't overlap, but moved ones can: place two on top.
        let mut page = Page::new(PAGE);
        page.place(WindowId(1), Drop::new(Point::new(500.0, 400.0), WIN));
        page.place(WindowId(2), Drop::new(Point::new(532.0, 432.0), WIN));
        assert_eq!(page.window_at(Point::new(520.0, 420.0)), Some(WindowId(2)));
        page.raise(WindowId(1));
        assert_eq!(page.window_at(Point::new(520.0, 420.0)), Some(WindowId(1)));
    }

    #[test]
    fn scroll_notches_resize_around_the_centre() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.resize_by_notches(WindowId(1), 1.0);
        assert!(close(content(&page, WindowId(1)).w, 216.0));
        assert_eq!(centre(&page, WindowId(1)), Point::new(500.0, 400.0));
        page.resize_by_notches(WindowId(1), -1.0);
        assert!(close(content(&page, WindowId(1)).w, 200.0));
        page.resize_by_notches(WindowId(1), -1000.0);
        assert!(close(
            content(&page, WindowId(1)).w,
            Drop::droplet_content(2.0).w
        ));
    }

    #[test]
    fn puddle_and_back() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.move_by(WindowId(1), -100.0, 0.0);
        page.toggle_puddle(WindowId(1));
        assert!(close(
            content(&page, WindowId(1)).w,
            Drop::puddle_content(2.0, PAGE).w
        ));
        assert_eq!(centre(&page, WindowId(1)), Point::new(500.0, 400.0));
        page.toggle_puddle(WindowId(1)); // the full page
        page.toggle_puddle(WindowId(1));
        assert_eq!(content(&page, WindowId(1)), WIN);
    }

    #[test]
    fn puddle_then_full_page_then_back() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.move_by(WindowId(1), -100.0, 0.0);
        let before = page.drop(WindowId(1)).unwrap();
        page.toggle_puddle(WindowId(1));
        assert!(!page.is_full(WindowId(1)));
        page.toggle_puddle(WindowId(1));
        assert!(page.is_full(WindowId(1)));
        assert_eq!(content(&page, WindowId(1)), PAGE);
        assert_eq!(centre(&page, WindowId(1)), Point::new(500.0, 400.0));
        // All app, right into the corners; and it can't be dragged about.
        assert_eq!(
            page.region_at(Point::new(1.0, 1.0)),
            Some((WindowId(1), Region::Content))
        );
        page.move_by(WindowId(1), 50.0, 0.0);
        assert_eq!(centre(&page, WindowId(1)), Point::new(500.0, 400.0));
        page.toggle_puddle(WindowId(1));
        assert!(!page.is_full(WindowId(1)));
        assert_eq!(content(&page, WindowId(1)), WIN);
        assert_eq!(content(&page, WindowId(1)), before.content);
    }

    #[test]
    fn an_app_asking_for_full_screen_fills_the_page_and_goes_back() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.set_full(WindowId(1), true);
        assert!(page.is_full(WindowId(1)));
        assert_eq!(content(&page, WindowId(1)), PAGE);
        page.set_full(WindowId(1), true); // asking twice changes nothing
        page.set_full(WindowId(1), false);
        assert!(!page.is_full(WindowId(1)));
        assert_eq!(content(&page, WindowId(1)), WIN);
        // From a puddle it goes back to the drop, as Mod+F would.
        page.toggle_puddle(WindowId(1));
        page.set_full(WindowId(1), true);
        page.set_full(WindowId(1), false);
        assert_eq!(content(&page, WindowId(1)), WIN);
    }

    #[test]
    fn a_full_drop_put_away_comes_back_a_puddle() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.toggle_puddle(WindowId(1));
        page.toggle_puddle(WindowId(1));
        page.put_away(WindowId(1));
        page.restore(WindowId(1));
        assert!(!page.is_full(WindowId(1)));
        assert!(close(
            content(&page, WindowId(1)).w,
            Drop::puddle_content(2.0, PAGE).w
        ));
        // and the next press goes on to the full page again
        page.toggle_puddle(WindowId(1));
        assert!(page.is_full(WindowId(1)));
    }

    #[test]
    fn the_app_choosing_its_own_size_keeps_the_centre() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.set_content(WindowId(1), Size::new(300.0, 300.0));
        assert_eq!(content(&page, WindowId(1)), Size::new(300.0, 300.0));
        assert_eq!(centre(&page, WindowId(1)), Point::new(500.0, 400.0));
    }

    #[test]
    fn shrinking_the_page_pulls_drops_back_into_reach() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.move_by(WindowId(1), 10_000.0, 10_000.0);
        page.set_size(Size::new(500.0, 400.0));
        let half = page.drop(WindowId(1)).unwrap().outline_half(page.size());
        let c = centre(&page, WindowId(1));
        assert!(close(c.x, 500.0 - MIN_VISIBLE + half.w));
        assert!(close(c.y, 400.0 - MIN_VISIBLE + half.h));
    }

    #[test]
    fn new_apps_are_offered_their_page_size_in_16_by_10() {
        let size = Page::new(PAGE).new_app_size();
        let puddle = Drop::puddle_content(NEW_APP_ASPECT, PAGE);
        assert!((size.w - puddle.w).abs() <= 0.5);
        assert!((size.w / size.h - NEW_APP_ASPECT).abs() < 0.01);
    }

    // ---- Milestone 3: wires and beads ----

    fn three() -> Page {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.add(WindowId(3), WIN);
        page.move_by(WindowId(2), 400.0, 0.0);
        page.move_by(WindowId(3), 0.0, 300.0);
        page
    }

    #[test]
    fn wires_only_join_windows_on_the_page() {
        let mut page = three();
        assert!(page.link(WindowId(1), WindowId(2), WireKind::Opened));
        assert!(!page.link(WindowId(1), WindowId(9), WireKind::Manual));
        assert_eq!(page.wire_paths().len(), 1);
    }

    #[test]
    fn closing_a_window_takes_its_wires_and_bead_with_it() {
        let mut page = three();
        page.link(WindowId(1), WindowId(2), WireKind::Opened);
        page.link(WindowId(2), WindowId(3), WireKind::Manual);
        page.put_away(WindowId(2));
        page.remove(WindowId(2));
        assert!(page.signal().wires().is_empty());
        assert!(page.beads().is_empty());
        assert!(!page.restore(WindowId(2)));
    }

    #[test]
    fn a_gadget_stays_round_and_unwired_through_page_changes() {
        let mut page = Page::new(Size::new(1920.0, 1080.0));
        page.add(WindowId(1), Size::new(400.0, 400.0));
        page.add(WindowId(2), Size::new(800.0, 600.0));
        page.set_gadget(WindowId(1));
        page.resize_by_notches(WindowId(1), 5.0);
        page.toggle_puddle(WindowId(1));
        page.move_by(WindowId(1), 30.0, 0.0);
        let d = page.drop(WindowId(1)).unwrap();
        page.place_free(WindowId(1), d);
        assert!(page.drop(WindowId(1)).unwrap().round);
        assert!(!page.drop(WindowId(2)).unwrap().round);
        assert!(!page.link(WindowId(1), WindowId(2), WireKind::Opened));
        assert!(!page.link(WindowId(2), WindowId(1), WireKind::Opened));
    }

    #[test]
    fn a_prompt_opens_round_in_the_middle_on_top_and_focused() {
        let mut page = Page::new(Size::new(1000.0, 800.0));
        page.add(WindowId(1), Size::new(400.0, 300.0));
        page.add(WindowId(2), Size::new(400.0, 300.0));
        page.add(WindowId(3), Size::new(360.0, 360.0));
        page.focus(WindowId(1));
        page.place_centre(WindowId(3));
        let d = page.drop(WindowId(3)).unwrap();
        assert!(d.round);
        assert!(
            (d.centre.x - 500.0).abs() < 1e-6 && (d.centre.y - 400.0).abs() < 1e-6,
            "{d:?}"
        );
        assert_eq!(page.windows_bottom_to_top().last(), Some(&WindowId(3)));
        assert_eq!(page.focused(), Some(WindowId(3)));
        assert!(page.is_prompt(WindowId(3)));
        assert!(!page.is_prompt(WindowId(1)));
    }

    #[test]
    fn a_prompt_gets_no_wire_and_cannot_be_put_away() {
        let mut page = Page::new(Size::new(1000.0, 800.0));
        page.add(WindowId(1), Size::new(400.0, 300.0));
        page.add(WindowId(2), Size::new(360.0, 360.0));
        page.place_centre(WindowId(2));
        assert!(!page.link(WindowId(1), WindowId(2), WireKind::Opened));
        assert!(!page.link(WindowId(2), WindowId(1), WireKind::Parent));
        assert!(!page.link(WindowId::WHEEL, WindowId(2), WireKind::Opened));
        assert!(page.signal().wires().is_empty());
        assert!(!page.put_away(WindowId(2)));
        assert!(!page.is_away(WindowId(2)));
        assert!(page.drop(WindowId(2)).is_some());
    }

    #[test]
    fn a_prompt_stays_above_every_other_drop() {
        let mut page = Page::new(Size::new(1000.0, 800.0));
        page.add(WindowId(1), Size::new(400.0, 300.0));
        page.add(WindowId(2), Size::new(400.0, 300.0));
        page.add(WindowId(3), Size::new(360.0, 360.0));
        page.place_centre(WindowId(3));
        page.focus(WindowId(1));
        assert_eq!(page.focused(), Some(WindowId(1)), "focus may still move");
        assert_eq!(page.windows_bottom_to_top().last(), Some(&WindowId(3)));
        page.raise(WindowId(2));
        assert_eq!(page.windows_bottom_to_top().last(), Some(&WindowId(3)));
        // A drop opened, or brought back, after it goes below it too.
        page.add(WindowId(4), Size::new(300.0, 200.0));
        assert_eq!(page.windows_bottom_to_top().last(), Some(&WindowId(3)));
        assert!(page.put_away(WindowId(1)));
        assert!(page.restore(WindowId(1)));
        assert_eq!(page.windows_bottom_to_top().last(), Some(&WindowId(3)));
        // It takes the click in the middle, over whatever is under it.
        assert_eq!(page.window_at(Point::new(500.0, 400.0)), Some(WindowId(3)));
        page.focus(WindowId(3));
        assert_eq!(page.focused(), Some(WindowId(3)));
    }

    #[test]
    fn a_prompt_never_fills_the_page_and_stays_round() {
        let mut page = Page::new(Size::new(1000.0, 800.0));
        page.add(WindowId(1), Size::new(360.0, 360.0));
        page.place_centre(WindowId(1));
        let before = page.drop(WindowId(1)).unwrap().content;
        page.set_full(WindowId(1), true);
        assert!(!page.is_full(WindowId(1)));
        assert!(page.drop(WindowId(1)).unwrap().round);
        for _ in 0..3 {
            page.toggle_puddle(WindowId(1));
            assert!(!page.is_full(WindowId(1)));
            assert!(page.drop(WindowId(1)).unwrap().round);
        }
        page.toggle_puddle(WindowId(1));
        assert_eq!(page.drop(WindowId(1)).unwrap().content, before);
    }

    #[test]
    fn a_gadget_goes_drop_puddle_drop_and_never_fills_the_page() {
        let mut page = Page::new(Size::new(1920.0, 1080.0));
        page.add(WindowId(1), Size::new(300.0, 300.0));
        page.set_gadget(WindowId(1));
        let before = page.drop(WindowId(1)).unwrap().content;
        page.toggle_puddle(WindowId(1));
        assert!(page.drop(WindowId(1)).unwrap().content.w > before.w);
        page.toggle_puddle(WindowId(1));
        assert!(!page.is_full(WindowId(1)));
        assert_eq!(page.drop(WindowId(1)).unwrap().content, before);
        page.set_full(WindowId(1), true);
        assert!(!page.is_full(WindowId(1)));
        assert_eq!(page.drop(WindowId(1)).unwrap().content, before);
    }

    #[test]
    fn a_remembered_drop_placed_for_a_gadget_comes_out_round() {
        let mut page = Page::new(Size::new(1920.0, 1080.0));
        page.add(WindowId(1), Size::new(400.0, 400.0));
        page.set_gadget(WindowId(1));
        // As memory recall produces it: not round.
        let remembered = Drop::new(Point::new(900.0, 500.0), Size::new(300.0, 300.0));
        assert!(!remembered.round);
        page.place_free(WindowId(1), remembered);
        page.place_top_left(WindowId(1));
        let d = page.drop(WindowId(1)).unwrap();
        assert!(d.round);
        assert!(
            (d.content.w - 300.0).abs() < 1.0,
            "keeps the remembered size"
        );
        let (o, _) = d.bounds(page.size());
        assert!(o.x <= PLACE_GAP + 1.0 && o.y <= PLACE_GAP + 1.0, "{o:?}");
    }

    #[test]
    fn put_away_and_restore() {
        let mut page = three();
        let before = page.drop(WindowId(3)).unwrap();
        assert_eq!(page.focused(), Some(WindowId(3)));
        assert!(page.put_away(WindowId(3)));
        assert_eq!(
            page.drop(WindowId(3)),
            None,
            "a bead has no drop on the page"
        );
        assert!(page.is_away(WindowId(3)));
        assert_eq!(
            page.focused(),
            Some(WindowId(2)),
            "focus moves down the stack"
        );
        assert!(!page.windows_bottom_to_top().contains(&WindowId(3)));
        page.focus(WindowId(1));
        assert!(page.restore(WindowId(3)));
        assert_eq!(page.drop(WindowId(3)), Some(before), "same place and size");
        assert_eq!(page.focused(), Some(WindowId(3)));
        assert_eq!(page.windows_bottom_to_top().last(), Some(&WindowId(3)));
        assert!(!page.put_away(WindowId(9)));
    }

    #[test]
    fn parked_beads_sit_left_of_the_corner_bead() {
        let mut page = three();
        page.put_away(WindowId(1));
        page.put_away(WindowId(3));
        let c = page.corner_bead_point();
        assert_eq!(
            page.bead_position(WindowId(1)),
            Some(Point::new(c.x - CORNER_ROW_GAP, PAGE.h - BEAD_MARGIN))
        );
        assert_eq!(
            page.bead_position(WindowId(3)),
            Some(Point::new(
                c.x - CORNER_ROW_GAP - BEAD_SPACING,
                PAGE.h - BEAD_MARGIN
            ))
        );
    }

    #[test]
    fn the_settings_drop_puts_away_into_the_corner_bead_and_is_never_wired() {
        let mut page = three();
        page.set_settings(WindowId(2));
        assert!(page.is_settings(WindowId(2)));
        assert!(!page.link(WindowId(1), WindowId(2), WireKind::Manual));
        assert!(!page.link(WindowId::WHEEL, WindowId(2), WireKind::Manual));
        page.put_away(WindowId(2));
        page.put_away(WindowId(1));
        let c = page.corner_bead_point();
        assert_eq!(page.bead_position(WindowId(2)), Some(c));
        // It takes no slot in the row.
        assert_eq!(
            page.bead_position(WindowId(1)).unwrap().x,
            c.x - CORNER_ROW_GAP
        );
        // Clicking anywhere on the larger bead finds it.
        assert_eq!(page.bead_at(Point::new(c.x + 14.0, c.y)), Some(WindowId(2)));
    }

    #[test]
    fn marking_the_settings_drop_cuts_its_wires() {
        let mut page = three();
        assert!(page.link(WindowId(1), WindowId(2), WireKind::Opened));
        page.set_settings(WindowId(2));
        assert!(page.wire_paths().is_empty());
    }

    #[test]
    fn a_bead_hides_under_drops_above_the_one_it_hangs_from() {
        let mut page = three();
        assert!(page.link(WindowId(1), WindowId(2), WireKind::Opened));
        page.put_away(WindowId(2));
        let b = page.bead_position(WindowId(2)).unwrap();
        assert_eq!(page.bead_at(b), Some(WindowId(2)));
        // Drop 3 comes over the bead, on top: it hides the bead.
        let over = page.drop(WindowId(3)).unwrap().at(b);
        page.place(WindowId(3), over);
        assert_eq!(page.window_at(b), Some(WindowId(3)));
        assert_eq!(page.bead_at(b), None);
        // Its own drop comes to the front: the bead is in front again.
        page.raise(WindowId(1));
        assert_eq!(page.bead_at(b), Some(WindowId(2)));
    }

    #[test]
    fn an_unwired_bead_goes_to_the_bottom_row() {
        let mut page = three();
        page.put_away(WindowId(1));
        page.put_away(WindowId(3));
        let first = page.bead_position(WindowId(1)).unwrap();
        let second = page.bead_position(WindowId(3)).unwrap();
        let row = page.corner_bead_point().x - CORNER_ROW_GAP;
        assert_eq!(first, Point::new(row, PAGE.h - BEAD_MARGIN));
        assert_eq!(second, Point::new(row - BEAD_SPACING, PAGE.h - BEAD_MARGIN));
        assert_eq!(page.bead_at(second), Some(WindowId(3)));
        assert_eq!(page.bead_at(Point::new(10.0, 10.0)), None);
    }

    #[test]
    fn a_wired_bead_sits_on_its_wire_outside_its_partner() {
        let mut page = three();
        page.link(WindowId(1), WindowId(2), WireKind::Opened);
        page.put_away(WindowId(2));
        let bead = page.bead_position(WindowId(2)).unwrap();
        let partner = page.drop(WindowId(1)).unwrap();
        assert_eq!(
            partner.region(bead, PAGE),
            Region::Outside,
            "outside the drop"
        );
        // Out toward where drop 2 was (to the right of drop 1).
        assert!(bead.x > partner.centre.x);
        // The drawn wire ends at the bead.
        let paths = page.wire_paths();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].curve.to, bead);
        // Its slot in the corner row is not taken.
        page.put_away(WindowId(3));
        assert_eq!(
            page.bead_position(WindowId(3)),
            Some(Point::new(
                page.corner_bead_point().x - CORNER_ROW_GAP,
                PAGE.h - BEAD_MARGIN
            ))
        );
        // A wire between two beads isn't drawn.
        page.link(WindowId(2), WindowId(3), WireKind::Manual);
        assert_eq!(page.wire_paths().len(), 1);
    }

    #[test]
    fn a_wire_can_be_found_by_pointing_at_it() {
        let mut page = three();
        page.link(WindowId(1), WindowId(2), WireKind::Manual);
        let path = page.wire_paths()[0];
        assert_eq!(
            page.wire_at(path.curve.at(0.5)),
            Some((WindowId(1), WindowId(2)))
        );
        let off = path.curve.at(0.5);
        assert_eq!(page.wire_at(Point::new(off.x, off.y - 20.0)), None);
    }

    #[test]
    fn nearest_drop_in_a_direction() {
        use bindings::Direction::*;
        let mut page = Page::new(Size::new(4000.0, 3000.0));
        let at = |page: &mut Page, id: u64, x: f64, y: f64| {
            page.place(WindowId(id), Drop::new(Point::new(x, y), WIN));
        };
        at(&mut page, 1, 1000.0, 1000.0);
        at(&mut page, 2, 1600.0, 1000.0); // right, far
        at(&mut page, 3, 1300.0, 1250.0); // right and down: 40° off, nearer
        at(&mut page, 4, 1000.0, 400.0); // straight up
        at(&mut page, 5, 1200.0, 1500.0); // down-right, 68° off "right"
        let from = WindowId(1);
        assert_eq!(page.nearest(from, Right), Some(WindowId(3)));
        assert_eq!(page.nearest(from, Up), Some(WindowId(4)));
        assert_eq!(page.nearest(from, Down), Some(WindowId(5)));
        assert_eq!(page.nearest(from, Left), None);
        // Beads don't count.
        page.put_away(WindowId(3));
        assert_eq!(page.nearest(from, Right), Some(WindowId(2)));
        assert_eq!(page.nearest(WindowId(9), Right), None);
    }

    #[test]
    fn an_opened_drop_lands_beside_its_opener() {
        let mut page = Page::new(PAGE); // 1000 x 800
        page.place(WindowId(1), Drop::new(Point::new(300.0, 400.0), WIN));
        page.add(WindowId(2), WIN);
        assert!(page.place_beside(WindowId(2), WindowId(1)));
        let (o, d) = (
            page.drop(WindowId(1)).unwrap(),
            page.drop(WindowId(2)).unwrap(),
        );
        assert_eq!(d.centre.y, o.centre.y, "to the right, level with it");
        let gap = (d.centre.x - d.outline_half(PAGE).w) - (o.centre.x + o.outline_half(PAGE).w);
        assert!((gap - BESIDE_GAP).abs() < 1e-6, "a clear gap: {gap}");

        // No room on the right: it goes left.
        page.place(WindowId(1), Drop::new(Point::new(850.0, 400.0), WIN));
        page.place_beside(WindowId(2), WindowId(1));
        assert!(page.drop(WindowId(2)).unwrap().centre.x < 850.0);
        // A big opener in the middle: the new drop shrinks to fit beside it,
        // fully on the page.
        let mut page = Page::new(PAGE);
        page.place(
            WindowId(1),
            Drop::new(Point::new(500.0, 400.0), Size::new(480.0, 300.0)),
        );
        page.place(
            WindowId(2),
            Drop::new(Point::new(500.0, 400.0), Size::new(480.0, 300.0)),
        );
        page.place_beside(WindowId(2), WindowId(1));
        let (o, d) = (
            page.drop(WindowId(1)).unwrap(),
            page.drop(WindowId(2)).unwrap(),
        );
        let dh = d.outline_half(PAGE);
        assert!(
            d.content.w < 480.0 && d.content.w >= 480.0 * PLACE_MIN_SCALE * 0.9,
            "{:?}",
            d.content
        );
        assert!(
            d.centre.x - dh.w >= -1e-6
                && d.centre.x + dh.w <= PAGE.w + 1e-6
                && d.centre.y - dh.h >= -1e-6
                && d.centre.y + dh.h <= PAGE.h + 1e-6,
            "on the page: {d:?}"
        );
        let apart_x = (d.centre.x - o.centre.x).abs() >= dh.w + o.outline_half(PAGE).w;
        let apart_y = (d.centre.y - o.centre.y).abs() >= dh.h + o.outline_half(PAGE).h;
        assert!(apart_x || apart_y, "clear of its opener");
        assert!(!page.place_beside(WindowId(9), WindowId(1)));
    }

    /// Review focus 5: the model must stay free of Smithay.
    #[test]
    fn model_does_not_use_smithay() {
        fn check(dir: &std::path::Path) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    check(&path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let needle = ["smith", "ay::"].concat();
                assert!(
                    !text.contains(&needle),
                    "{} mentions {needle}",
                    path.display()
                );
            }
        }
        check(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/model"));
    }

    // ---- The wheel ----

    fn wheel_page() -> Page {
        let mut page = Page::new(PAGE);
        page.place(WindowId(1), Drop::new(Point::new(300.0, 300.0), WIN));
        page.place(WindowId(2), Drop::new(Point::new(700.0, 250.0), WIN));
        page.place(WindowId(3), Drop::new(Point::new(720.0, 600.0), WIN));
        page
    }

    #[test]
    fn drops_hang_from_the_wheel_on_sweeping_wires() {
        let mut page = wheel_page();
        assert!(page.link(WindowId(1), WindowId::WHEEL, WireKind::Manual));
        assert!(page.link(WindowId::WHEEL, WindowId(2), WireKind::Opened));
        assert_eq!(page.on_wheel(), vec![WindowId(1), WindowId(2)]);
        let paths = page.wire_paths();
        assert_eq!(paths.len(), 2);
        for p in &paths {
            // Always drawn from the wheel's corner out to the drop.
            assert_eq!(p.a, WindowId::WHEEL);
            assert_eq!(p.curve.from, Point::new(0.0, PAGE.h));
            assert_eq!(p.curve.to, centre(&page, p.b));
            // It leaves the corner going up, not sagging off the page.
            let early = p.curve.at(0.1);
            assert!(early.y < PAGE.h && early.x < p.curve.to.x * 0.2);
        }
        assert!(page.cut(WindowId::WHEEL, WindowId(1)));
        assert_eq!(page.on_wheel(), vec![WindowId(2)]);
    }

    #[test]
    fn beads_of_the_wheel_sit_on_an_arc_round_its_corner_apart() {
        let mut page = wheel_page();
        for i in 1..=3 {
            page.link(WindowId::WHEEL, WindowId(i), WireKind::Manual);
        }
        // A bead that also hangs from a drop still on the page stays there.
        page.link(WindowId(3), WindowId(2), WireKind::Manual);
        for i in 1..=3 {
            page.put_away(WindowId(i));
        }
        let corner = Point::new(0.0, PAGE.h);
        let spots: Vec<Point> = (1..=3)
            .map(|i| page.bead_position(WindowId(i)).unwrap())
            .collect();
        for (i, b) in spots.iter().enumerate() {
            let r = ((b.x - corner.x).powi(2) + (b.y - corner.y).powi(2)).sqrt();
            assert!(
                (r - WHEEL_BEAD_OUT).abs() < WHEEL_BEAD_SPACING + 1e-6,
                "bead {i} at {r} from the corner"
            );
            assert!(b.x > 0.0 && b.y < PAGE.h, "on the page");
            for c in &spots[i + 1..] {
                let d = ((b.x - c.x).powi(2) + (b.y - c.y).powi(2)).sqrt();
                assert!(d >= WHEEL_BEAD_SPACING * 0.9, "{d} apart");
            }
        }
        // Each hangs on its wire from the wheel.
        assert_eq!(page.wire_paths().len(), 3);
        // Coming back, one drop pulls its partner's bead beside it instead.
        page.restore(WindowId(2));
        let b3 = page.bead_position(WindowId(3)).unwrap();
        let rim = page.drop(WindowId(2)).unwrap();
        assert!(((b3.x - rim.centre.x).powi(2) + (b3.y - rim.centre.y).powi(2)).sqrt() < 300.0);
    }

    #[test]
    fn wheel_beads_crowding_one_way_still_keep_apart() {
        let mut page = Page::new(PAGE);
        for i in 1..=12 {
            page.place(
                WindowId(i),
                Drop::new(Point::new(900.0, 700.0), Size::new(20.0, 20.0)),
            );
            page.link(WindowId::WHEEL, WindowId(i), WireKind::Manual);
            page.put_away(WindowId(i));
        }
        let spots: Vec<Point> = (1..=12)
            .map(|i| page.bead_position(WindowId(i)).unwrap())
            .collect();
        for (i, b) in spots.iter().enumerate() {
            for c in &spots[i + 1..] {
                let d = ((b.x - c.x).powi(2) + (b.y - c.y).powi(2)).sqrt();
                assert!(d >= WHEEL_BEAD_SPACING * 0.9, "{d} apart");
            }
        }
    }
}
