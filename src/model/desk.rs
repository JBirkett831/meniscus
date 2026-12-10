//! The desk: one page per monitor, side by side. Desk coordinates are logical
//! px; each monitor's page starts at its `origin`. A drop belongs to exactly
//! one page and is drawn only there. Wires hang within a page: a drop moved
//! to another monitor leaves its wires behind (cut).

use super::{Page, Point, Size, WindowId, bindings::Direction};

#[derive(Debug, Clone)]
pub struct Monitor {
    pub name: String,
    /// Top-left of this monitor's page in desk coordinates.
    pub origin: Point,
    pub page: Page,
}

impl Monitor {
    fn contains(&self, p: Point) -> bool {
        let s = self.page.size();
        p.x >= self.origin.x
            && p.y >= self.origin.y
            && p.x < self.origin.x + s.w
            && p.y < self.origin.y + s.h
    }

    fn to_page(&self, p: Point) -> Point {
        Point::new(p.x - self.origin.x, p.y - self.origin.y)
    }

    fn to_desk(&self, p: Point) -> Point {
        Point::new(p.x + self.origin.x, p.y + self.origin.y)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Desk {
    monitors: Vec<Monitor>,
    /// The monitor whose page holds the focused drop (or was last used).
    active: usize,
    /// The Settings window (see `set_settings`).
    settings: Option<WindowId>,
    /// Password prompts (see `place_centre`): they keep the mark on any page.
    prompts: Vec<WindowId>,
}

impl Desk {
    /// One page at the origin: the nested backends' whole desk.
    pub fn single(name: &str, size: Size) -> Self {
        let mut desk = Self::default();
        desk.add_monitor(name, Point::new(0.0, 0.0), size);
        desk
    }

    pub fn monitors(&self) -> &[Monitor] {
        &self.monitors
    }

    /// A monitor appeared. Adding a known name moves and resizes it instead.
    pub fn add_monitor(&mut self, name: &str, origin: Point, size: Size) {
        if let Some(m) = self.monitors.iter_mut().find(|m| m.name == name) {
            m.origin = origin;
            m.page.set_size(size);
            return;
        }
        self.monitors.push(Monitor {
            name: name.to_string(),
            origin,
            page: Page::new(size),
        });
    }

    /// A monitor went away. Its drops move to the first remaining page, at
    /// the same place relative to the page, in free space; its beads and
    /// wires go with them. The last monitor is never removed (the drops have
    /// nowhere else to be); it waits for the next one instead.
    pub fn remove_monitor(&mut self, name: &str) {
        if self.monitors.len() < 2 {
            return;
        }
        let Some(i) = self.monitors.iter().position(|m| m.name == name) else {
            return;
        };
        let gone = self.monitors.remove(i);
        let target = &mut self.monitors[0].page;
        let (from, to) = (gone.page.size(), target.size());
        for e in &gone.page.stack {
            let mut drop = e.drop;
            drop.centre = Point::new(drop.centre.x / from.w * to.w, drop.centre.y / from.h * to.h);
            target.place_free(e.id, drop);
        }
        for e in &gone.page.away {
            target.away.push(*e);
        }
        for w in gone.page.signal.wires() {
            target.signal.link(w.a, w.b, w.kind);
        }
        if let Some(f) = gone.page.focused {
            target.focus(f);
        }
        let marked: Vec<WindowId> = self
            .settings
            .into_iter()
            .chain(self.prompts.clone())
            .collect();
        for id in marked {
            self.remark(id);
        }
        self.active = if gone.page.focused.is_some() {
            0
        } else if self.active > i {
            self.active - 1
        } else {
            self.active.min(self.monitors.len() - 1)
        };
    }

    pub fn page(&self, monitor: &str) -> Option<&Page> {
        self.monitors
            .iter()
            .find(|m| m.name == monitor)
            .map(|m| &m.page)
    }

    pub fn page_mut(&mut self, monitor: &str) -> Option<&mut Page> {
        self.monitors
            .iter_mut()
            .find(|m| m.name == monitor)
            .map(|m| &mut m.page)
    }

    /// The monitor whose page holds this window (as a drop or a bead).
    pub fn monitor_of(&self, id: WindowId) -> Option<&str> {
        self.index_of(id).map(|i| self.monitors[i].name.as_str())
    }

    /// The monitor under a desk point, or the nearest one when the point is
    /// in a gap between monitors.
    pub fn monitor_at(&self, p: Point) -> Option<&str> {
        self.index_at(p).map(|i| self.monitors[i].name.as_str())
    }

    pub fn set_gadget(&mut self, id: WindowId) {
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.set_gadget(id);
        }
    }

    pub fn place_top_left(&mut self, id: WindowId) {
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.place_top_left(id);
            self.active = i;
        }
    }

    /// A password prompt: round in the middle of its page, on top, focused.
    pub fn place_centre(&mut self, id: WindowId) {
        if let Some(i) = self.index_of(id) {
            if !self.prompts.contains(&id) {
                self.prompts.push(id);
            }
            self.monitors[i].page.place_centre(id);
            self.active = i;
        }
    }

    pub fn is_prompt(&self, id: WindowId) -> bool {
        self.index_of(id)
            .is_some_and(|i| self.monitors[i].page.is_prompt(id))
    }

    /// Mark the Settings window (it keeps the mark on any page).
    pub fn set_settings(&mut self, id: WindowId) {
        self.settings = Some(id);
        self.remark(id);
    }

    pub fn is_settings(&self, id: WindowId) -> bool {
        self.settings == Some(id) && self.index_of(id).is_some()
    }

    /// The Settings window, if one is showing or put away.
    pub fn settings_window(&self) -> Option<WindowId> {
        self.settings.filter(|&id| self.index_of(id).is_some())
    }

    /// A page forgets the mark when a window moves to another page.
    /// Put back the marks a window loses when it moves to another page:
    /// Settings, or password prompt.
    fn remark(&mut self, id: WindowId) {
        let Some(i) = self.index_of(id) else { return };
        if self.settings == Some(id) {
            self.monitors[i].page.set_settings(id);
        }
        if self.prompts.contains(&id) {
            self.monitors[i].page.set_prompt(id);
        }
    }

    /// The Settings bead's centre: the first page's bottom-right corner.
    pub fn corner_bead_point(&self) -> Point {
        self.monitors.first().map_or(Point::new(0.0, 0.0), |m| {
            m.to_desk(m.page.corner_bead_point())
        })
    }

    /// Whether a drop filling its screen edge to edge covers `p` (beads and
    /// the corner bead under it are hidden and take no clicks).
    pub fn covered_at(&self, p: Point) -> bool {
        self.index_at(p).is_some_and(|i| {
            let page = &self.monitors[i].page;
            page.windows_bottom_to_top()
                .iter()
                .any(|&id| page.is_full(id))
        })
    }

    /// Whether `p` is on the Settings bead.
    pub fn corner_bead_at(&self, p: Point) -> bool {
        let c = self.corner_bead_point();
        !self.monitors.is_empty()
            && ((c.x - p.x).powi(2) + (c.y - p.y).powi(2)).sqrt() <= super::CORNER_BEAD_HIT
    }

    pub fn is_gadget(&self, id: WindowId) -> bool {
        self.index_of(id)
            .is_some_and(|i| self.monitors[i].page.is_gadget(id))
    }

    /// A window's drop in desk coordinates.
    pub fn drop(&self, id: WindowId) -> Option<super::Drop> {
        let m = &self.monitors[self.index_of(id)?];
        let mut d = m.page.drop(id)?;
        d.centre = Point::new(d.centre.x + m.origin.x, d.centre.y + m.origin.y);
        Some(d)
    }

    /// A new window opens on the page under `pointer` (desk coordinates).
    pub fn add(&mut self, id: WindowId, app_size: Size, pointer: Point) {
        if self.index_of(id).is_some() {
            return;
        }
        let Some(i) = self.index_at(pointer) else {
            return;
        };
        self.monitors[i].page.add(id, app_size);
        self.active = i;
    }

    pub fn remove(&mut self, id: WindowId) {
        self.prompts.retain(|&p| p != id);
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.remove(id);
        }
    }

    /// Focus a drop on whichever page it is.
    pub fn focus(&mut self, id: WindowId) {
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.focus(id);
            self.active = i;
        }
    }

    /// The focused drop: the one focused on the active page.
    pub fn focused(&self) -> Option<WindowId> {
        self.monitors.get(self.active)?.page.focused()
    }

    /// Move a drop. If its centre ends up on another monitor's page, it
    /// moves to that page (leaving its wires behind); otherwise its own page
    /// keeps it in reach as usual.
    pub fn move_by(&mut self, id: WindowId, dx: f64, dy: f64) {
        let Some(from) = self.index_of(id) else {
            return;
        };
        let Some(drop) = self.drop(id) else { return };
        let centre = Point::new(drop.centre.x + dx, drop.centre.y + dy);
        let to = self
            .monitors
            .iter()
            .position(|m| m.contains(centre))
            .filter(|&to| to != from);
        match to {
            Some(to) => {
                // Dragging is holding: the moved drop is on top and focused.
                self.monitors[from].page.remove(id);
                let m = &mut self.monitors[to];
                let mut moved = drop;
                moved.centre = m.to_page(centre);
                m.page.place(id, moved);
                self.active = to;
                self.remark(id);
            }
            None => self.monitors[from].page.move_by(id, dx, dy),
        }
    }

    /// The nearest drop from `from` within 45° of `dir`, on any page.
    pub fn nearest(&self, from: WindowId, dir: Direction) -> Option<WindowId> {
        use Direction::*;
        let origin = self.drop(from)?.centre;
        let (ux, uy) = match dir {
            Left => (-1.0, 0.0),
            Right => (1.0, 0.0),
            Up => (0.0, -1.0),
            Down => (0.0, 1.0),
        };
        self.monitors
            .iter()
            .flat_map(|m| m.page.windows_bottom_to_top())
            .filter(|&id| id != from)
            .filter_map(|id| {
                let c = self.drop(id)?.centre;
                let (dx, dy) = (c.x - origin.x, c.y - origin.y);
                let along = dx * ux + dy * uy;
                let across = (dx * uy - dy * ux).abs();
                (along > 0.0 && across <= along).then(|| (id, along.hypot(across), across))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
            .map(|(id, _, _)| id)
    }

    /// Put `id` beside `opener`, moving it to the opener's page first.
    pub fn place_beside(&mut self, id: WindowId, opener: WindowId) -> bool {
        let (Some(from), Some(to)) = (self.index_of(id), self.index_of(opener)) else {
            return false;
        };
        if from != to {
            let Some(drop) = self.monitors[from].page.drop(id) else {
                return false;
            };
            self.monitors[from].page.remove(id);
            self.monitors[to].page.place(id, drop);
            self.remark(id);
        }
        self.active = to;
        self.monitors[to].page.place_beside(id, opener)
    }

    // ---- The page's API, in desk coordinates ----

    /// The size of the page a window is on (drop shapes depend on it).
    pub fn size_of(&self, id: WindowId) -> Option<Size> {
        Some(self.monitors[self.index_of(id)?].page.size())
    }

    /// Where the page a window is on lies on the desk: its origin and size.
    pub fn area_of(&self, id: WindowId) -> Option<(Point, Size)> {
        let m = &self.monitors[self.index_of(id)?];
        Some((m.origin, m.page.size()))
    }

    /// The first monitor's page size (the launcher ring and layers live there).
    pub fn primary_size(&self) -> Size {
        self.monitors
            .first()
            .map_or(Size::new(0.0, 0.0), |m| m.page.size())
    }

    /// The size a new app is offered on the page under `p`.
    pub fn new_app_size(&self, p: Point) -> Size {
        self.index_at(p).map_or(Size::new(640.0, 400.0), |i| {
            self.monitors[i].page.new_app_size()
        })
    }

    /// The nearest point on any monitor (for keeping the pointer on screen).
    pub fn clamp_point(&self, p: Point) -> Point {
        let Some(i) = self.index_at(p) else { return p };
        let m = &self.monitors[i];
        let s = m.page.size();
        Point::new(
            p.x.clamp(m.origin.x, m.origin.x + (s.w - 1e-3).max(0.0)),
            p.y.clamp(m.origin.y, m.origin.y + (s.h - 1e-3).max(0.0)),
        )
    }

    /// A window's page-local drop, page size and monitor (for memory).
    pub fn local(&self, id: WindowId) -> Option<(&str, super::Drop, Size)> {
        let m = &self.monitors[self.index_of(id)?];
        Some((m.name.as_str(), m.page.drop(id)?, m.page.size()))
    }

    /// Drops in drawing order, bottom first: page by page (pages don't overlap).
    pub fn windows_bottom_to_top(&self) -> Vec<WindowId> {
        self.monitors
            .iter()
            .flat_map(|m| m.page.windows_bottom_to_top())
            .collect()
    }

    pub fn is_away(&self, id: WindowId) -> bool {
        self.monitors.iter().any(|m| m.page.is_away(id))
    }

    pub fn beads(&self) -> Vec<WindowId> {
        self.monitors.iter().flat_map(|m| m.page.beads()).collect()
    }

    /// Where a bead sits on the desk. Settings put away is the corner bead
    /// on the first page, whichever page its drop was on.
    pub fn bead_position(&self, id: WindowId) -> Option<Point> {
        let m = &self.monitors[self.index_of(id)?];
        let p = m.page.bead_position(id)?;
        Some(if self.is_settings(id) {
            self.corner_bead_point()
        } else {
            m.to_desk(p)
        })
    }

    pub fn bead_anchor(&self, id: WindowId) -> Option<WindowId> {
        self.monitors[self.index_of(id)?].page.bead_anchor(id)
    }

    pub fn bead_at(&self, p: Point) -> Option<WindowId> {
        let settings = self.settings_window().filter(|&id| self.is_away(id));
        if settings.is_some() && self.corner_bead_at(p) {
            return settings;
        }
        self.monitors
            .iter()
            .rev()
            .find_map(|m| m.page.bead_at(m.to_page(p)))
            .filter(|&id| Some(id) != self.settings)
    }

    /// The topmost drop under a point, and which part of it. A drop that
    /// hangs over its page's edge onto the next monitor is there too.
    pub fn region_at(&self, p: Point) -> Option<(WindowId, super::Region)> {
        self.windows_bottom_to_top()
            .into_iter()
            .rev()
            .find_map(|id| {
                let m = &self.monitors[self.index_of(id)?];
                let region = m.page.region_of(id, m.to_page(p))?;
                (region != super::Region::Outside).then_some((id, region))
            })
    }

    /// Which part of drop `id` a desk point is on.
    pub fn region_of(&self, id: WindowId, p: Point) -> Option<super::Region> {
        let m = &self.monitors[self.index_of(id)?];
        m.page.region_of(id, m.to_page(p))
    }

    pub fn window_at(&self, p: Point) -> Option<WindowId> {
        self.region_at(p).map(|(id, _)| id)
    }

    pub fn wire_paths(&self) -> Vec<super::WirePath> {
        self.monitors
            .iter()
            .flat_map(|m| {
                m.page.wire_paths().into_iter().map(|mut w| {
                    w.curve = super::Curve {
                        from: m.to_desk(w.curve.from),
                        control: m.to_desk(w.curve.control),
                        to: m.to_desk(w.curve.to),
                    };
                    w
                })
            })
            .collect()
    }

    /// Where the wheel's wires start, on the desk.
    pub fn wheel_point(&self) -> Option<Point> {
        let m = self.monitors.first()?;
        Some(m.to_desk(m.page.wheel_point()))
    }

    /// Where a window (or the wheel) shows: drop centre, bead or corner.
    pub fn anchor(&self, id: WindowId) -> Option<Point> {
        let m = &self.monitors[self.index_of(id)?];
        m.page.anchor(id).map(|p| m.to_desk(p))
    }

    /// The windows wired to the wheel.
    pub fn on_wheel(&self) -> Vec<WindowId> {
        self.monitors
            .first()
            .map_or(Vec::new(), |m| m.page.on_wheel())
    }

    pub fn wire_at(&self, p: Point) -> Option<(WindowId, WindowId)> {
        self.monitors
            .iter()
            .rev()
            .find_map(|m| m.page.wire_at(m.to_page(p)))
    }

    /// Link two windows. Only windows on the same page can be wired.
    pub fn link(&mut self, a: WindowId, b: WindowId, kind: super::WireKind) -> bool {
        match (self.index_of(a), self.index_of(b)) {
            (Some(i), Some(j)) if i == j => self.monitors[i].page.link(a, b, kind),
            _ => false,
        }
    }

    pub fn cut(&mut self, a: WindowId, b: WindowId) -> bool {
        self.index_of(a)
            .is_some_and(|i| self.monitors[i].page.cut(a, b))
    }

    /// The windows wired to `id`.
    pub fn partners(&self, id: WindowId) -> Vec<WindowId> {
        self.index_of(id).map_or(Vec::new(), |i| {
            self.monitors[i].page.signal().partners(id).collect()
        })
    }

    pub fn put_away(&mut self, id: WindowId) -> bool {
        self.index_of(id)
            .is_some_and(|i| self.monitors[i].page.put_away(id))
    }

    pub fn restore(&mut self, id: WindowId) -> bool {
        let Some(i) = self.index_of(id) else {
            return false;
        };
        let back = self.monitors[i].page.restore(id);
        if back {
            self.active = i;
        }
        back
    }

    pub fn set_content(&mut self, id: WindowId, content: Size) {
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.set_content(id, content);
        }
    }

    pub fn resize_by_notches(&mut self, id: WindowId, notches: f64) {
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.resize_by_notches(id, notches);
        }
    }

    /// Whether drop `id` fills its page, edge to edge.
    pub fn is_full(&self, id: WindowId) -> bool {
        self.index_of(id)
            .is_some_and(|i| self.monitors[i].page.is_full(id))
    }

    pub fn set_full(&mut self, id: WindowId, on: bool) {
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.set_full(id, on);
        }
    }

    pub fn toggle_puddle(&mut self, id: WindowId) {
        if let Some(i) = self.index_of(id) {
            self.monitors[i].page.toggle_puddle(id);
        }
    }

    /// Put a window's drop near `drop` (desk coordinates) in free space, on
    /// the page under its centre, or on monitor `on` when that one exists
    /// (then `drop` is page-local, as memory keeps it). On top and focused.
    pub fn place_free(&mut self, id: WindowId, mut drop: super::Drop, on: Option<&str>) {
        let to = match on.and_then(|n| self.monitors.iter().position(|m| m.name == n)) {
            Some(to) => to,
            None => {
                let Some(to) = self.index_at(drop.centre) else {
                    return;
                };
                drop.centre = self.monitors[to].to_page(drop.centre);
                to
            }
        };
        if let Some(from) = self.index_of(id).filter(|&from| from != to) {
            if self.monitors[from].page.is_away(id) {
                return;
            }
            self.monitors[from].page.remove(id);
        }
        self.monitors[to].page.place_free(id, drop);
        self.active = to;
        self.remark(id);
    }

    fn index_of(&self, id: WindowId) -> Option<usize> {
        if id == WindowId::WHEEL {
            // The wheel lives on the first page.
            return (!self.monitors.is_empty()).then_some(0);
        }
        self.monitors
            .iter()
            .position(|m| m.page.index(id).is_some() || m.page.is_away(id))
    }

    fn index_at(&self, p: Point) -> Option<usize> {
        if let Some(i) = self.monitors.iter().position(|m| m.contains(p)) {
            return Some(i);
        }
        let dist = |m: &Monitor| {
            let s = m.page.size();
            let dx = (m.origin.x - p.x).max(p.x - (m.origin.x + s.w)).max(0.0);
            let dy = (m.origin.y - p.y).max(p.y - (m.origin.y + s.h)).max(0.0);
            dx.hypot(dy)
        };
        (0..self.monitors.len())
            .min_by(|&a, &b| dist(&self.monitors[a]).total_cmp(&dist(&self.monitors[b])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WireKind;

    const HD: Size = Size::new(1920.0, 1080.0);
    const MAC: Size = Size::new(1280.0, 800.0);
    const APP: Size = Size::new(400.0, 250.0);

    /// The Mac's panel on the left, a 1080p monitor to its right.
    fn two() -> Desk {
        let mut d = Desk::default();
        d.add_monitor("eDP-1", Point::new(0.0, 0.0), MAC);
        d.add_monitor("DP-1", Point::new(1280.0, 0.0), HD);
        d
    }

    #[test]
    fn single_is_one_page_at_the_origin() {
        let mut d = Desk::single("main", HD);
        d.add(WindowId(1), APP, Point::new(10.0, 10.0));
        assert_eq!(d.monitors().len(), 1);
        assert_eq!(d.monitor_of(WindowId(1)), Some("main"));
        assert_eq!(
            d.drop(WindowId(1)),
            d.page("main").unwrap().drop(WindowId(1))
        );
        assert_eq!(d.focused(), Some(WindowId(1)));
    }

    #[test]
    fn a_new_window_opens_on_the_page_under_the_pointer() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.add(WindowId(2), APP, Point::new(2000.0, 500.0));
        assert_eq!(d.monitor_of(WindowId(1)), Some("eDP-1"));
        assert_eq!(d.monitor_of(WindowId(2)), Some("DP-1"));
        // Desk coordinates: the second drop is right of the panel.
        assert!(d.drop(WindowId(2)).unwrap().centre.x > 1280.0);
        assert_eq!(d.focused(), Some(WindowId(2)));
    }

    #[test]
    fn a_pointer_in_a_gap_picks_the_nearest_monitor() {
        let mut d = two();
        // Below the short panel: 100 below eDP-1, 80 left of DP-1.
        assert_eq!(d.monitor_at(Point::new(1200.0, 900.0)), Some("DP-1"));
        d.add(WindowId(1), APP, Point::new(1200.0, 900.0));
        assert_eq!(d.monitor_of(WindowId(1)), Some("DP-1"));
    }

    #[test]
    fn dragging_past_the_edge_moves_to_the_neighbouring_page() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.add(WindowId(2), APP, Point::new(100.0, 100.0));
        d.page_mut("eDP-1")
            .unwrap()
            .link(WindowId(1), WindowId(2), WireKind::Manual);
        let before = d.drop(WindowId(1)).unwrap().centre;
        let dx = 1400.0 - before.x;
        d.move_by(WindowId(1), dx, 0.0);
        assert_eq!(d.monitor_of(WindowId(1)), Some("DP-1"));
        let after = d.drop(WindowId(1)).unwrap().centre;
        assert!((after.x - 1400.0).abs() < 1e-6, "{after:?}");
        assert!((after.y - before.y).abs() < 1e-6);
        // Its wire stayed behind: cut.
        assert!(d.page("eDP-1").unwrap().signal().wires().is_empty());
        assert!(d.page("DP-1").unwrap().signal().wires().is_empty());
        assert_eq!(d.focused(), Some(WindowId(1)));
        // Gone from the old page.
        assert_eq!(
            d.page("eDP-1").unwrap().windows_bottom_to_top(),
            vec![WindowId(2)]
        );
    }

    #[test]
    fn dragging_off_the_outer_edge_still_keeps_the_drop_in_reach() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.move_by(WindowId(1), -5000.0, 0.0);
        assert_eq!(d.monitor_of(WindowId(1)), Some("eDP-1"));
        let c = d.drop(WindowId(1)).unwrap();
        assert!(c.centre.x > -c.outline_half(MAC).w);
    }

    #[test]
    fn removing_a_monitor_moves_its_drops_beads_and_wires_to_the_first_page() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.add(WindowId(2), APP, Point::new(2000.0, 500.0));
        d.add(WindowId(3), APP, Point::new(2000.0, 500.0));
        let dp = d.page_mut("DP-1").unwrap();
        dp.link(WindowId(2), WindowId(3), WireKind::Opened);
        dp.put_away(WindowId(3));
        d.focus(WindowId(2));
        d.remove_monitor("DP-1");
        assert_eq!(d.monitors().len(), 1);
        assert_eq!(d.monitor_of(WindowId(2)), Some("eDP-1"));
        assert_eq!(d.monitor_of(WindowId(3)), Some("eDP-1"));
        let page = d.page("eDP-1").unwrap();
        assert!(page.is_away(WindowId(3)));
        assert_eq!(page.signal().wires().len(), 1);
        // It landed on the page, not over drop 1.
        let (a, b) = (d.drop(WindowId(1)).unwrap(), d.drop(WindowId(2)).unwrap());
        let (ao, asz) = a.bounds(MAC);
        let (bo, bsz) = b.bounds(MAC);
        let apart = ao.x + asz.w <= bo.x
            || bo.x + bsz.w <= ao.x
            || ao.y + asz.h <= bo.y
            || bo.y + bsz.h <= ao.y;
        assert!(apart, "{a:?} {b:?}");
        assert!(b.centre.x < 1280.0);
        assert_eq!(d.focused(), Some(WindowId(2)));
    }

    #[test]
    fn a_gadget_stays_a_gadget_on_another_page() {
        let mut d = two();
        d.add(
            WindowId(1),
            Size::new(300.0, 300.0),
            Point::new(100.0, 100.0),
        );
        d.set_gadget(WindowId(1));
        // Dragged onto the second monitor.
        let before = d.drop(WindowId(1)).unwrap().centre;
        d.move_by(WindowId(1), 1700.0 - before.x, 0.0);
        assert_eq!(d.monitor_of(WindowId(1)), Some("DP-1"));
        assert!(d.is_gadget(WindowId(1)));
        // One opened there too; both go to the first page with the monitor.
        d.add(
            WindowId(2),
            Size::new(300.0, 300.0),
            Point::new(2600.0, 800.0),
        );
        d.set_gadget(WindowId(2));
        d.remove_monitor("DP-1");
        for id in [WindowId(1), WindowId(2)] {
            assert_eq!(d.monitor_of(id), Some("eDP-1"));
            assert!(d.is_gadget(id), "{id:?}");
            assert!(d.drop(id).unwrap().round);
        }
    }

    #[test]
    fn the_settings_drop_stays_settings_on_another_page() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.set_settings(WindowId(1));
        let before = d.drop(WindowId(1)).unwrap().centre;
        d.move_by(WindowId(1), 1700.0 - before.x, 0.0);
        assert_eq!(d.monitor_of(WindowId(1)), Some("DP-1"));
        assert!(d.is_settings(WindowId(1)));
        d.remove_monitor("DP-1");
        assert!(d.is_settings(WindowId(1)));
        d.put_away(WindowId(1));
        assert_eq!(d.bead_position(WindowId(1)), Some(d.corner_bead_point()));
    }

    #[test]
    fn settings_on_the_second_monitor_goes_away_into_the_first_pages_corner() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(1700.0, 300.0));
        d.set_settings(WindowId(1));
        assert_eq!(d.monitor_of(WindowId(1)), Some("DP-1"));
        assert!(d.put_away(WindowId(1)));
        // The one corner bead, on the first page: not DP-1's own corner.
        let c = d.corner_bead_point();
        assert_eq!(d.bead_position(WindowId(1)), Some(c));
        assert_eq!(d.bead_at(c), Some(WindowId(1)));
        let dp1 = d.page("DP-1").unwrap().corner_bead_point();
        assert_eq!(d.bead_at(Point::new(dp1.x + 1280.0, dp1.y)), None);
    }

    #[test]
    fn a_prompt_stays_a_prompt_on_another_page() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.add(
            WindowId(2),
            Size::new(360.0, 360.0),
            Point::new(100.0, 100.0),
        );
        d.place_centre(WindowId(2));
        let before = d.drop(WindowId(2)).unwrap().centre;
        d.move_by(WindowId(2), 1700.0 - before.x, 0.0);
        assert_eq!(d.monitor_of(WindowId(2)), Some("DP-1"));
        assert!(d.is_prompt(WindowId(2)));
        assert!(!d.is_gadget(WindowId(2)));
        assert!(!d.put_away(WindowId(2)));
        d.set_full(WindowId(2), true);
        assert!(!d.is_full(WindowId(2)));
        assert!(d.drop(WindowId(2)).unwrap().round);
        // Its monitor goes: back on the first page, still a prompt, on top.
        d.remove_monitor("DP-1");
        assert!(d.is_prompt(WindowId(2)));
        assert!(!d.put_away(WindowId(2)));
        d.focus(WindowId(1));
        assert_eq!(d.windows_bottom_to_top().last(), Some(&WindowId(2)));
    }

    #[test]
    fn the_settings_drop_stays_settings_when_memory_puts_it_on_another_page() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.set_settings(WindowId(1));
        let drop = d.drop(WindowId(1)).unwrap();
        d.place_free(WindowId(1), drop, Some("DP-1"));
        assert_eq!(d.monitor_of(WindowId(1)), Some("DP-1"));
        assert!(d.page("DP-1").unwrap().is_settings(WindowId(1)));
    }

    #[test]
    fn the_corner_bead_is_on_the_first_page() {
        let d = two();
        let c = d.corner_bead_point();
        assert!(d.corner_bead_at(c));
        assert!(d.corner_bead_at(Point::new(c.x - 15.0, c.y)));
        assert!(!d.corner_bead_at(Point::new(c.x - 20.0, c.y)));
        let w = d.primary_size().w;
        assert!(c.x < w && c.x > w - 60.0, "{c:?}");
    }

    #[test]
    fn the_last_monitor_is_never_removed() {
        let mut d = Desk::single("main", HD);
        d.add(WindowId(1), APP, Point::new(10.0, 10.0));
        d.remove_monitor("main");
        assert_eq!(d.monitor_of(WindowId(1)), Some("main"));
    }

    #[test]
    fn adding_a_known_monitor_resizes_it() {
        let mut d = two();
        d.add_monitor("DP-1", Point::new(1280.0, 0.0), Size::new(2560.0, 1440.0));
        assert_eq!(d.monitors().len(), 2);
        assert_eq!(d.page("DP-1").unwrap().size(), Size::new(2560.0, 1440.0));
    }

    #[test]
    fn focus_moves_across_pages() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(640.0, 400.0));
        d.add(WindowId(2), APP, Point::new(2240.0, 540.0));
        d.focus(WindowId(1));
        assert_eq!(d.focused(), Some(WindowId(1)));
        assert_eq!(d.nearest(WindowId(1), Direction::Right), Some(WindowId(2)));
        assert_eq!(d.nearest(WindowId(2), Direction::Left), Some(WindowId(1)));
        d.focus(WindowId(2));
        assert_eq!(d.focused(), Some(WindowId(2)));
    }

    #[test]
    fn an_opened_window_goes_beside_its_opener_on_the_openers_page() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        d.add(WindowId(2), APP, Point::new(2000.0, 500.0));
        assert!(d.place_beside(WindowId(2), WindowId(1)));
        assert_eq!(d.monitor_of(WindowId(2)), Some("eDP-1"));
        assert!(
            d.page_mut("eDP-1")
                .unwrap()
                .link(WindowId(1), WindowId(2), WireKind::Opened)
        );
    }

    #[test]
    fn the_page_api_works_in_desk_coordinates() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(2000.0, 500.0));
        d.add(WindowId(2), APP, Point::new(2000.0, 500.0));
        let c = d.drop(WindowId(1)).unwrap().centre;
        assert_eq!(d.window_at(c), Some(WindowId(1)));
        assert_eq!(d.size_of(WindowId(1)), Some(HD));
        assert!(d.link(WindowId(1), WindowId(2), WireKind::Manual));
        let path = d.wire_paths()[0];
        assert_eq!(path.curve.from, c);
        let mid = path.curve.at(0.5);
        assert!(d.wire_at(mid).is_some());
        assert!(d.put_away(WindowId(2)));
        let bead = d.bead_position(WindowId(2)).unwrap();
        assert!(bead.x > 1280.0, "{bead:?}");
        assert_eq!(d.bead_at(bead), Some(WindowId(2)));
        assert_eq!(d.partners(WindowId(1)), vec![WindowId(2)]);
        // Different pages can't be wired.
        d.add(WindowId(3), APP, Point::new(100.0, 100.0));
        assert!(!d.link(WindowId(1), WindowId(3), WireKind::Manual));
        // The pointer is kept on a monitor.
        assert_eq!(
            d.clamp_point(Point::new(-50.0, 900.0)),
            Point::new(0.0, 799.999)
        );
    }

    #[test]
    fn place_free_moves_between_pages() {
        let mut d = two();
        d.add(WindowId(1), APP, Point::new(100.0, 100.0));
        let drop = d.drop(WindowId(1)).unwrap();
        // By desk position…
        d.place_free(
            WindowId(1),
            crate::model::Drop::new(Point::new(2200.0, 500.0), drop.content),
            None,
        );
        assert_eq!(d.monitor_of(WindowId(1)), Some("DP-1"));
        // …or by remembered monitor, page-local.
        d.place_free(
            WindowId(1),
            crate::model::Drop::new(Point::new(640.0, 400.0), drop.content),
            Some("eDP-1"),
        );
        assert_eq!(d.monitor_of(WindowId(1)), Some("eDP-1"));
        assert_eq!(d.page("DP-1").unwrap().windows_bottom_to_top(), vec![]);
    }

    #[test]
    fn every_page_keeps_the_page_rules() {
        // Each page is an ordinary Page: placing on one never overlaps.
        let mut d = two();
        for i in 1..=4 {
            d.add(WindowId(i), APP, Point::new(2000.0, 500.0));
        }
        let page = d.page("DP-1").unwrap();
        let ids = page.windows_bottom_to_top();
        assert_eq!(ids.len(), 4);
        for (n, &a) in ids.iter().enumerate() {
            for &b in &ids[n + 1..] {
                let (ao, asz) = page.drop(a).unwrap().bounds(HD);
                let (bo, bsz) = page.drop(b).unwrap().bounds(HD);
                assert!(
                    ao.x + asz.w <= bo.x
                        || bo.x + bsz.w <= ao.x
                        || ao.y + asz.h <= bo.y
                        || bo.y + bsz.h <= ao.y
                );
            }
        }
    }
}
