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
}

#[derive(Debug, Clone, Default)]
pub struct Desk {
    monitors: Vec<Monitor>,
    /// The monitor whose page holds the focused drop (or was last used).
    active: usize,
}

impl Desk {
    /// One page at the origin: the nested backends' whole desk.
    pub fn single(size: Size) -> Self {
        let mut desk = Self::default();
        desk.add_monitor("main", Point::new(0.0, 0.0), size);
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
        }
        self.active = to;
        self.monitors[to].page.place_beside(id, opener)
    }

    fn index_of(&self, id: WindowId) -> Option<usize> {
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
        let mut d = Desk::single(HD);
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
    fn the_last_monitor_is_never_removed() {
        let mut d = Desk::single(HD);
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
