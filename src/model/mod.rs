//! The page and everything on it. Plain Rust: this module must never use Smithay
//! (a test below checks), so it can be tested without a screen and reused by the
//! Safyre login screen later.

pub mod bindings;
pub mod drop;
pub mod shape;

pub use drop::{Drop, Region};
pub use shape::{Point, Size};

/// Identifies a window. The shell hands these out; the model treats them as opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

/// How far each new drop is nudged when its spot is already taken.
pub const CASCADE_STEP: f64 = 32.0;
/// How much of a drop must always stay on the page when it is dragged.
pub const MIN_VISIBLE: f64 = 48.0;
/// A new drop is at most this share of the page in each direction.
pub const NEW_DROP_MAX: f64 = 0.6;
/// A newly opened app is first offered this share of the page's width...
pub const NEW_APP_WIDTH: f64 = 0.5;
/// ...in these proportions (width / height).
pub const NEW_APP_ASPECT: f64 = 1.6;
/// One scroll notch changes a drop's size by this factor.
pub const NOTCH_FACTOR: f64 = 1.08;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Entry {
    id: WindowId,
    drop: Drop,
    /// The size before spreading into a puddle, to go back to.
    before_puddle: Option<Size>,
}

/// The page: one per monitor. Holds drops from bottom to top.
#[derive(Debug, Clone)]
pub struct Page {
    size: Size,
    /// Bottom first.
    stack: Vec<Entry>,
    focused: Option<WindowId>,
}

impl Page {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            stack: Vec::new(),
            focused: None,
        }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// The size to offer an app that has just opened: half the page wide in
    /// 16:10, never more than NEW_DROP_MAX of the page's height. Apps may
    /// pick another size; this just stops them from guessing (kitty, for
    /// one, reuses whatever size it last closed at).
    pub fn new_app_size(&self) -> Size {
        let mut w = self.size.w * NEW_APP_WIDTH;
        let mut h = w / NEW_APP_ASPECT;
        let max_h = self.size.h * NEW_DROP_MAX;
        if h > max_h {
            h = max_h;
            w = h * NEW_APP_ASPECT;
        }
        Size::new(w.floor(), h.floor())
    }

    /// The page changed size (monitor or nested window resized). Drops that
    /// would end up out of reach are pulled back.
    pub fn set_size(&mut self, size: Size) {
        self.size = size;
        for i in 0..self.stack.len() {
            self.stack[i].drop.centre = self.clamp(self.stack[i].drop);
        }
    }

    /// Add a drop for a window whose app wants `app_size`. It is centred on
    /// the page (nudged if that spot is taken), at most `NEW_DROP_MAX` of the
    /// page, on top and focused. Adding a known id is ignored.
    pub fn add(&mut self, id: WindowId, app_size: Size) {
        if self.index(id).is_some() {
            return;
        }
        let w = app_size.w.max(1.0);
        let h = app_size.h.max(1.0);
        let fit = (self.size.w * NEW_DROP_MAX / w)
            .min(self.size.h * NEW_DROP_MAX / h)
            .min(1.0);
        let content = Size::new(w * fit, h * fit);
        let mut centre = Point::new(self.size.w / 2.0, self.size.h / 2.0);
        while self.stack.iter().any(|e| e.drop.centre == centre) {
            centre = Point::new(centre.x + CASCADE_STEP, centre.y + CASCADE_STEP);
        }
        let mut drop = Drop::new(centre, content);
        drop.centre = self.clamp(drop);
        self.stack.push(Entry {
            id,
            drop,
            before_puddle: None,
        });
        self.focused = Some(id);
    }

    /// Remove a drop. If it had focus, focus goes to the next one down the
    /// stack, or to nothing. Unknown ids are ignored.
    pub fn remove(&mut self, id: WindowId) {
        let Some(i) = self.index(id) else { return };
        self.stack.remove(i);
        if self.focused == Some(id) {
            self.focused = self.stack.last().map(|e| e.id);
        }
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
            self.stack[i].drop.centre = self.clamp(drop);
        }
    }

    /// Spread a drop into a puddle in the middle of the page, or bring a
    /// puddle back to the size and place it had.
    pub fn toggle_puddle(&mut self, id: WindowId) {
        let page = self.size;
        let Some(i) = self.index(id) else { return };
        let e = self.stack[i];
        match e.before_puddle {
            Some(size) => {
                self.stack[i].drop.content = size;
                self.stack[i].before_puddle = None;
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
        if let Some(i) = self.index(id) {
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
            .find_map(|e| match e.drop.region(p, self.size) {
                Region::Outside => None,
                region => Some((e.id, region)),
            })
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

    #[test]
    fn new_drops_cascade_when_the_spot_is_taken() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.add(WindowId(3), WIN);
        assert_eq!(centre(&page, WindowId(2)), Point::new(532.0, 432.0));
        assert_eq!(centre(&page, WindowId(3)), Point::new(564.0, 464.0));
        assert_eq!(page.focused(), Some(WindowId(3)));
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
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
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
        page.toggle_puddle(WindowId(1));
        assert_eq!(content(&page, WindowId(1)), WIN);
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
    fn new_apps_are_offered_half_the_page_in_16_by_10() {
        let page = Page::new(PAGE);
        let size = page.new_app_size();
        assert_eq!(size.w, (PAGE.w * NEW_APP_WIDTH).floor());
        assert!((size.w / size.h - NEW_APP_ASPECT).abs() < 0.02);
        // A short, wide page limits the height instead.
        let wide = Page::new(Size::new(3000.0, 600.0)).new_app_size();
        assert!(wide.h <= 600.0 * NEW_DROP_MAX);
    }

    /// Review focus 5: the model must stay free of Smithay.
    #[test]
    fn model_does_not_use_smithay() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/model");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            let needle = ["smith", "ay::"].concat();
            assert!(
                !text.contains(&needle),
                "{} mentions {needle}",
                path.display()
            );
        }
    }
}
