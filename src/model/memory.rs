//! Where each app's drop was, kept between sessions.
//!
//! One line per app: `app_id<TAB>cx<TAB>cy<TAB>w<TAB>h[<TAB>monitor]`. `cx`
//! and `cy` are the drop's centre as a fraction of the page (so a different
//! screen size still puts it in the same place); `w` and `h` are its content
//! size in logical px; `monitor` is the connector it was on (e.g. `DP-1`), if
//! known. The file is treated as untrusted: bad lines are skipped,
//! values are clamped, and only the first `MAX_BYTES` are read.

use super::{
    Page,
    drop::Drop,
    shape::{Point, Size},
};

/// Read at most this much of the file.
pub const MAX_BYTES: usize = 1024 * 1024;
/// Remember at most this many apps (the most recently changed win).
pub const MAX_ENTRIES: usize = 1000;
/// App ids longer than this are ignored.
const MAX_ID: usize = 255;
/// Sizes beyond this are nonsense.
const MAX_SIZE: f64 = 100_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// Centre as a fraction of the page, each in [0, 1].
    pub cx: f64,
    pub cy: f64,
    /// Content size, logical px.
    pub w: f64,
    pub h: f64,
}

/// Remembered spots (and monitors), oldest change first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Memory {
    entries: Vec<(String, Spot, Option<String>)>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && !id.chars().any(|c| c.is_control())
}

impl Memory {
    pub fn parse(text: &str) -> Self {
        let mut end = text.len().min(MAX_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let mut memory = Memory::default();
        for line in text[..end].lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let (id, cx, cy, w, h, monitor) = match fields[..] {
                [id, cx, cy, w, h] => (id, cx, cy, w, h, None),
                [id, cx, cy, w, h, m] => (id, cx, cy, w, h, Some(m).filter(|m| valid_id(m))),
                _ => continue,
            };
            let nums: Option<Vec<f64>> = [cx, cy, w, h]
                .iter()
                .map(|v| v.trim().parse::<f64>().ok().filter(|n| n.is_finite()))
                .collect();
            let (Some(nums), true) = (nums, valid_id(id)) else {
                continue;
            };
            if nums[2] <= 0.0 || nums[3] <= 0.0 {
                continue;
            }
            memory.set_on(
                id,
                Spot {
                    cx: nums[0].clamp(0.0, 1.0),
                    cy: nums[1].clamp(0.0, 1.0),
                    w: nums[2].min(MAX_SIZE),
                    h: nums[3].min(MAX_SIZE),
                },
                monitor,
            );
        }
        memory
    }

    pub fn format(&self) -> String {
        self.entries
            .iter()
            .map(|(id, s, monitor)| {
                let mut line = format!("{id}\t{:.5}\t{:.5}\t{:.1}\t{:.1}", s.cx, s.cy, s.w, s.h);
                if let Some(m) = monitor {
                    line.push('\t');
                    line.push_str(m);
                }
                line.push('\n');
                line
            })
            .collect()
    }

    /// Remember `spot` for `id` (as the newest change). Invalid ids are ignored.
    pub fn set(&mut self, id: &str, spot: Spot) {
        self.set_on(id, spot, None);
    }

    /// Like `set`, also remembering the monitor (dropped if not a valid name).
    pub fn set_on(&mut self, id: &str, spot: Spot, monitor: Option<&str>) {
        if !valid_id(id) {
            return;
        }
        let monitor = monitor.filter(|m| valid_id(m)).map(str::to_string);
        self.entries.retain(|(e, _, _)| e != id);
        self.entries.push((id.to_string(), spot, monitor));
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
    }

    pub fn get(&self, id: &str) -> Option<Spot> {
        self.entries
            .iter()
            .find(|(e, _, _)| e == id)
            .map(|(_, s, _)| *s)
    }

    /// The monitor app `id` was last on, if known.
    pub fn monitor(&self, id: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(e, _, _)| e == id)
            .and_then(|(_, _, m)| m.as_deref())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remember where `drop` is on `page` (on `monitor`) for app `id`.
    pub fn remember(&mut self, id: &str, drop: &Drop, page: Size, monitor: Option<&str>) {
        if page.w <= 0.0 || page.h <= 0.0 {
            return;
        }
        self.set_on(
            id,
            Spot {
                cx: (drop.centre.x / page.w).clamp(0.0, 1.0),
                cy: (drop.centre.y / page.h).clamp(0.0, 1.0),
                w: drop.content.w,
                h: drop.content.h,
            },
            monitor,
        );
    }

    /// The drop app `id` had, placed on `page` (the page keeps it in reach
    /// and between a droplet and a puddle when it is placed).
    pub fn recall(&self, id: &str, page: &Page) -> Option<Drop> {
        let s = self.get(id)?;
        let size = page.size();
        Some(Drop::new(
            Point::new(s.cx * size.w, s.cy * size.h),
            Size::new(s.w, s.h),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowId;

    const PAGE: Size = Size::new(1920.0, 1080.0);

    #[test]
    fn round_trip() {
        let mut m = Memory::default();
        m.set(
            "org.mozilla.firefox",
            Spot {
                cx: 0.25,
                cy: 0.5,
                w: 800.0,
                h: 500.0,
            },
        );
        m.set(
            "kitty",
            Spot {
                cx: 0.75,
                cy: 0.4,
                w: 640.0,
                h: 400.0,
            },
        );
        let text = m.format();
        assert_eq!(text.lines().count(), 2);
        assert_eq!(Memory::parse(&text), m);
    }

    #[test]
    fn bad_lines_are_skipped_and_values_clamped() {
        let text = "\
good\t0.5\t0.5\t300\t200
too\tfew\tfields
nan\tNaN\t0.5\t300\t200
inf\t0.5\tinf\t300\t200
negative\t0.5\t0.5\t-3\t200

\t0.5\t0.5\t300\t200
bell\u{7}\t0.5\t0.5\t300\t200
wild\t-4\t9\t1e12\t200
";
        let m = Memory::parse(text);
        assert_eq!(m.len(), 2);
        assert!(m.get("good").is_some());
        let wild = m.get("wild").unwrap();
        assert_eq!((wild.cx, wild.cy), (0.0, 1.0));
        assert_eq!(wild.w, MAX_SIZE);
    }

    #[test]
    fn only_the_first_megabyte_is_read() {
        let mut text = "first\t0.5\t0.5\t300\t200\n".to_string();
        text.push_str(&"#".repeat(MAX_BYTES));
        text.push_str("\nlate\t0.5\t0.5\t300\t200\n");
        let m = Memory::parse(&text);
        assert!(m.get("first").is_some());
        assert!(m.get("late").is_none());
        // A cut inside a multi-byte character doesn't panic.
        let mut text = "é".repeat(MAX_BYTES / 2 + 3);
        text.push('\n');
        let _ = Memory::parse(&text);
    }

    #[test]
    fn keeps_the_newest_entries() {
        let mut m = Memory::default();
        for i in 0..MAX_ENTRIES + 5 {
            m.set(
                &format!("app{i}"),
                Spot {
                    cx: 0.5,
                    cy: 0.5,
                    w: 10.0,
                    h: 10.0,
                },
            );
        }
        assert_eq!(m.len(), MAX_ENTRIES);
        assert!(m.get("app0").is_none());
        assert!(m.get(&format!("app{}", MAX_ENTRIES + 4)).is_some());
        // Setting an old one again makes it the newest.
        m.set(
            "app10",
            Spot {
                cx: 0.1,
                cy: 0.1,
                w: 10.0,
                h: 10.0,
            },
        );
        m.set(
            "new",
            Spot {
                cx: 0.1,
                cy: 0.1,
                w: 10.0,
                h: 10.0,
            },
        );
        assert!(m.get("app10").is_some());
    }

    #[test]
    fn remembers_the_monitor() {
        let drop = Drop::new(Point::new(480.0, 270.0), Size::new(600.0, 400.0));
        let mut m = Memory::default();
        m.remember("kitty", &drop, PAGE, Some("DP-1"));
        m.remember("foot", &drop, PAGE, None);
        let back = Memory::parse(&m.format());
        assert_eq!(back, m);
        assert_eq!(back.monitor("kitty"), Some("DP-1"));
        assert_eq!(back.monitor("foot"), None);
        // Older five-field lines still read; a bad monitor name is dropped.
        let m = Memory::parse(
            "a\t0.5\t0.5\t300\t200\nb\t0.5\t0.5\t300\t200\tHDMI-A-1\nc\t0.5\t0.5\t300\t200\tbad\u{7}\n",
        );
        assert_eq!(m.len(), 3);
        assert_eq!(m.monitor("a"), None);
        assert_eq!(m.monitor("b"), Some("HDMI-A-1"));
        assert_eq!(m.monitor("c"), None);
    }

    #[test]
    fn remember_and_recall_on_a_different_page() {
        let mut page = Page::new(PAGE);
        let drop = Drop::new(Point::new(480.0, 270.0), Size::new(600.0, 400.0));
        let mut m = Memory::default();
        m.remember("kitty", &drop, PAGE, None);
        let small = Page::new(Size::new(960.0, 540.0));
        let back = m.recall("kitty", &small).unwrap();
        assert_eq!(
            back.centre,
            Point::new(240.0, 135.0),
            "same place on the page"
        );
        assert_eq!(back.content, Size::new(600.0, 400.0));
        // A remembered spot off the page or oversized is pulled back in reach.
        m.set(
            "far",
            Spot {
                cx: 1.0,
                cy: 1.0,
                w: 50_000.0,
                h: 30_000.0,
            },
        );
        page.place(WindowId(1), m.recall("far", &page).unwrap());
        let placed = page.drop(WindowId(1)).unwrap();
        assert!(placed.content.w <= Drop::puddle_content(placed.aspect(), PAGE).w + 1e-6);
        assert!(placed.centre.x <= PAGE.w + placed.outline_half(PAGE).w);
        assert!(m.recall("unknown", &page).is_none());
    }
}
