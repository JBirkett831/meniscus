//! The half-ring launcher's layout: which app names show, where, and what a
//! point is over. Plain geometry, no drawing.
//!
//! The ring is a band around the bottom-left corner of the page. App names
//! are a list, one row each, bent along a circle: each row starts where the
//! circle crosses it, so the list fans out toward the bottom and every name
//! reads normally, left to right.

use super::shape::{Point, Size};

/// The circle the names start on, centred on the bottom-left corner.
pub const RADIUS: f64 = 380.0;
/// Height of one row.
pub const ROW: f64 = 34.0;
/// The band reaches this far inside and outside the circle.
pub const BAND_IN: f64 = 36.0;
pub const BAND_OUT: f64 = 230.0;
/// Rows run between these angles (degrees up from the bottom edge).
pub const TOP_ANGLE: f64 = 80.0;
pub const BOTTOM_ANGLE: f64 = 8.0;
/// Clicking this square in the corner opens the ring.
pub const CORNER: f64 = 48.0;
/// While closed, a small half-ring sits in the corner (inside the click
/// square) so you can see where it lives.
pub const RESTING_IN: f64 = 16.0;
pub const RESTING_OUT: f64 = 40.0;

/// What a point is over while the ring is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingHit {
    /// A row, by its index into the current matches.
    Entry(usize),
    /// The band, but not on a row.
    Band,
    Outside,
}

/// A row on screen: which match it shows and where its name starts (the
/// left end of the text's middle line).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub index: usize,
    pub start: Point,
}

/// The open ring: what has been typed, how far the list is turned and which
/// row is picked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ring {
    pub filter: String,
    /// The first match shown.
    pub scroll: usize,
    /// The picked match (Return launches it).
    pub selected: usize,
}

/// How many rows fit on the arc.
pub fn visible_rows() -> usize {
    let top = RADIUS * TOP_ANGLE.to_radians().sin();
    let bottom = RADIUS * BOTTOM_ANGLE.to_radians().sin();
    ((top - bottom) / ROW).floor() as usize + 1
}

/// Height above the bottom edge of row `k` (0 = top row).
fn row_height(k: usize) -> f64 {
    RADIUS * TOP_ANGLE.to_radians().sin() - k as f64 * ROW
}

/// Which of `names` match `filter`, best first: names with a word starting
/// with it, then names containing it anywhere. Case is ignored. An empty
/// filter matches everything in order.
pub fn matches(names: &[&str], filter: &str) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return (0..names.len()).collect();
    }
    let lower: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let word_start = |n: &str| {
        n.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(&filter))
    };
    let mut first: Vec<usize> = (0..names.len())
        .filter(|&i| word_start(&lower[i]))
        .collect();
    let rest = (0..names.len()).filter(|&i| !word_start(&lower[i]) && lower[i].contains(&filter));
    first.extend(rest);
    first
}

impl Ring {
    /// The rows to draw for `count` matches on a page of `page` size.
    pub fn rows(&self, count: usize, page: Size) -> Vec<Row> {
        (0..visible_rows())
            .map(|k| (k, self.scroll + k))
            .take_while(|&(_, index)| index < count)
            .map(|(k, index)| {
                let up = row_height(k);
                let x = (RADIUS * RADIUS - up * up).max(0.0).sqrt();
                Row {
                    index,
                    start: Point::new(x, page.h - up),
                }
            })
            .collect()
    }

    /// Where the typed filter shows: one row above the list.
    pub fn filter_start(&self, page: Size) -> Point {
        let up = row_height(0) + ROW;
        let x = (RADIUS * RADIUS - up * up).max(0.0).sqrt();
        Point::new(x.max(BAND_IN), page.h - up)
    }

    /// Turn the list by `rows` (positive = further down the list), keeping
    /// the picked row on screen.
    pub fn turn(&mut self, rows: i64, count: usize) {
        let last = count.saturating_sub(visible_rows());
        self.scroll = (self.scroll as i64 + rows).clamp(0, last as i64) as usize;
        let shown = self.scroll..self.scroll + visible_rows();
        if !shown.contains(&self.selected) {
            self.selected = self.selected.clamp(
                self.scroll,
                (self.scroll + visible_rows()).saturating_sub(1),
            );
        }
        self.selected = self.selected.min(count.saturating_sub(1));
    }

    /// Pick the next (positive) or previous match, turning the list to keep
    /// it on screen.
    pub fn step(&mut self, by: i64, count: usize) {
        if count == 0 {
            return;
        }
        self.selected = (self.selected as i64 + by).clamp(0, count as i64 - 1) as usize;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible_rows() {
            self.scroll = self.selected + 1 - visible_rows();
        }
    }

    /// The filter changed: start again from the best match.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.scroll = 0;
        self.selected = 0;
    }

    /// What `p` is over, with `count` matches showing.
    pub fn hit(&self, p: Point, count: usize, page: Size) -> RingHit {
        let up = page.h - p.y;
        let r = (p.x * p.x + up * up).sqrt();
        if p.x < 0.0 || up < 0.0 || r < RADIUS - BAND_IN || r > RADIUS + BAND_OUT {
            return RingHit::Outside;
        }
        for row in self.rows(count, page) {
            if (p.y - row.start.y).abs() <= ROW / 2.0 && p.x >= row.start.x - BAND_IN / 2.0 {
                return RingHit::Entry(row.index);
            }
        }
        RingHit::Band
    }
}

/// Whether `p` is in the corner square that opens the ring.
pub fn in_corner(p: Point, page: Size) -> bool {
    p.x <= CORNER && p.y >= page.h - CORNER
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Size = Size::new(1920.0, 1080.0);

    #[test]
    fn rows_fan_out_along_the_circle() {
        let ring = Ring::default();
        let rows = ring.rows(100, PAGE);
        assert_eq!(rows.len(), visible_rows());
        assert!(visible_rows() >= 9);
        for pair in rows.windows(2) {
            assert!(
                (pair[1].start.y - pair[0].start.y - ROW).abs() < 1e-9,
                "one row apart"
            );
            assert!(pair[1].start.x > pair[0].start.x, "further out lower down");
        }
        for row in &rows {
            let up = PAGE.h - row.start.y;
            let r = (row.start.x.powi(2) + up * up).sqrt();
            assert!((r - RADIUS).abs() < 1e-6, "each name starts on the circle");
        }
        assert_eq!(rows[0].index, 0);
    }

    #[test]
    fn fewer_apps_than_rows() {
        assert_eq!(Ring::default().rows(3, PAGE).len(), 3);
        assert!(Ring::default().rows(0, PAGE).is_empty());
    }

    #[test]
    fn filtering_prefers_word_starts() {
        let names = [
            "Firefox",
            "Dolphin",
            "KDE Partition Manager",
            "Profile Editor",
            "Fax",
        ];
        assert_eq!(matches(&names, ""), vec![0, 1, 2, 3, 4]);
        // Word starts (Firefox, Fax) before matches inside a word (Profile).
        assert_eq!(matches(&names, "f"), vec![0, 4, 3]);
        assert_eq!(matches(&names, "PART"), vec![2]);
        assert_eq!(matches(&names, "zzz"), Vec::<usize>::new());
    }

    #[test]
    fn turning_and_stepping_stay_in_range() {
        let mut ring = Ring::default();
        let count = 25;
        ring.turn(100, count);
        assert_eq!(ring.scroll, count - visible_rows());
        assert!(ring.selected >= ring.scroll, "the pick stays on screen");
        ring.turn(-100, count);
        assert_eq!(ring.scroll, 0);
        ring.selected = 0;
        for _ in 0..visible_rows() {
            ring.step(1, count);
        }
        assert_eq!(ring.selected, visible_rows());
        assert_eq!(ring.scroll, 1, "stepping past the bottom turns the list");
        ring.step(-1000, count);
        assert_eq!((ring.selected, ring.scroll), (0, 0));
        ring.step(1, 0);
        ring.turn(3, 2);
        assert_eq!(ring.scroll, 0, "nothing to turn");
    }

    #[test]
    fn a_new_filter_starts_from_the_top() {
        let mut ring = Ring {
            filter: "a".into(),
            scroll: 4,
            selected: 6,
        };
        ring.set_filter("ab".into());
        assert_eq!((ring.scroll, ring.selected), (0, 0));
    }

    #[test]
    fn hit_testing() {
        let ring = Ring::default();
        let rows = ring.rows(20, PAGE);
        let on = |r: &Row| Point::new(r.start.x + 40.0, r.start.y + 3.0);
        assert_eq!(ring.hit(on(&rows[0]), 20, PAGE), RingHit::Entry(0));
        assert_eq!(ring.hit(on(&rows[4]), 20, PAGE), RingHit::Entry(4));
        assert_eq!(
            ring.hit(Point::new(1500.0, 300.0), 20, PAGE),
            RingHit::Outside
        );
        assert_eq!(
            ring.hit(Point::new(10.0, PAGE.h - 10.0), 20, PAGE),
            RingHit::Outside
        );
        let mut turned = ring.clone();
        turned.turn(2, 20);
        assert_eq!(turned.hit(on(&rows[0]), 20, PAGE), RingHit::Entry(2));
        assert!(in_corner(Point::new(5.0, PAGE.h - 5.0), PAGE));
        assert!(!in_corner(Point::new(60.0, PAGE.h - 5.0), PAGE));
    }
}
