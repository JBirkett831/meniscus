//! The page and everything on it. Plain Rust: this module must never use Smithay
//! (a test below checks), so it can be tested without a screen and reused by the
//! Safyre login screen later.

pub mod bindings;
pub mod drop;
pub mod shape;

pub use shape::{Point, Shape, Size};

/// Identifies a window. The shell hands these out; the model treats them as opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

/// How far each new window is nudged when its spot is already taken.
pub const CASCADE_STEP: f64 = 32.0;
/// How much of a window must always stay on the page when it is dragged.
pub const MIN_VISIBLE: f64 = 48.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Entry {
    id: WindowId,
    origin: Point,
    size: Size,
}

impl Entry {
    fn shape(&self) -> Shape {
        Shape::Rect {
            origin: self.origin,
            size: self.size,
        }
    }
}

/// The page: one per monitor. Holds windows from bottom to top.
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

    /// The page changed size (monitor or nested window resized). Windows that
    /// would end up out of reach are pulled back.
    pub fn set_size(&mut self, size: Size) {
        self.size = size;
        for i in 0..self.stack.len() {
            let e = self.stack[i];
            self.stack[i].origin = self.clamp(e.origin, e.size);
        }
    }

    /// Add a window, placed in the middle of the page (nudged if that spot is
    /// taken), on top of the others and focused. Adding a known id is ignored.
    pub fn add(&mut self, id: WindowId, size: Size) {
        if self.index(id).is_some() {
            return;
        }
        let mut origin = Point::new((self.size.w - size.w) / 2.0, (self.size.h - size.h) / 2.0);
        while self.stack.iter().any(|e| e.origin == origin) {
            origin = Point::new(origin.x + CASCADE_STEP, origin.y + CASCADE_STEP);
        }
        let origin = self.clamp(origin, size);
        self.stack.push(Entry { id, origin, size });
        self.focused = Some(id);
    }

    /// Remove a window. If it had focus, focus goes to the next window down the
    /// stack, or to nothing. Unknown ids are ignored.
    pub fn remove(&mut self, id: WindowId) {
        let Some(i) = self.index(id) else { return };
        self.stack.remove(i);
        if self.focused == Some(id) {
            self.focused = self.stack.last().map(|e| e.id);
        }
    }

    /// Change a window's size (the app resized itself). Its top-left stays put.
    pub fn resize(&mut self, id: WindowId, size: Size) {
        if let Some(i) = self.index(id) {
            self.stack[i].size = size;
        }
    }

    pub fn raise(&mut self, id: WindowId) {
        if let Some(i) = self.index(id) {
            let e = self.stack.remove(i);
            self.stack.push(e);
        }
    }

    /// Focus a window and bring it to the top.
    pub fn focus(&mut self, id: WindowId) {
        if self.index(id).is_some() {
            self.raise(id);
            self.focused = Some(id);
        }
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.focused
    }

    /// Move a window. At least `MIN_VISIBLE` pixels of it stay on the page.
    pub fn move_by(&mut self, id: WindowId, dx: f64, dy: f64) {
        if let Some(i) = self.index(id) {
            let e = self.stack[i];
            self.stack[i].origin = self.clamp(Point::new(e.origin.x + dx, e.origin.y + dy), e.size);
        }
    }

    pub fn shape(&self, id: WindowId) -> Option<Shape> {
        self.index(id).map(|i| self.stack[i].shape())
    }

    /// The topmost window under a point.
    pub fn window_at(&self, p: Point) -> Option<WindowId> {
        self.stack
            .iter()
            .rev()
            .find(|e| e.shape().contains(p))
            .map(|e| e.id)
    }

    /// Windows in drawing order: bottom first.
    pub fn windows_bottom_to_top(&self) -> Vec<WindowId> {
        self.stack.iter().map(|e| e.id).collect()
    }

    fn index(&self, id: WindowId) -> Option<usize> {
        self.stack.iter().position(|e| e.id == id)
    }

    fn clamp(&self, origin: Point, size: Size) -> Point {
        let clamp = |v: f64, lo: f64, hi: f64| if lo > hi { lo } else { v.clamp(lo, hi) };
        Point::new(
            clamp(origin.x, MIN_VISIBLE - size.w, self.size.w - MIN_VISIBLE),
            clamp(origin.y, MIN_VISIBLE - size.h, self.size.h - MIN_VISIBLE),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Size = Size::new(1000.0, 800.0);
    const WIN: Size = Size::new(200.0, 100.0);

    fn origin(page: &Page, id: WindowId) -> Point {
        page.shape(id).unwrap().bounds().0
    }

    #[test]
    fn new_window_is_centred_on_top_and_focused() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        assert_eq!(origin(&page, WindowId(1)), Point::new(400.0, 350.0));
        assert_eq!(page.focused(), Some(WindowId(1)));
        assert_eq!(page.windows_bottom_to_top(), vec![WindowId(1)]);
    }

    #[test]
    fn new_windows_cascade_when_the_spot_is_taken() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.add(WindowId(3), WIN);
        assert_eq!(origin(&page, WindowId(2)), Point::new(432.0, 382.0));
        assert_eq!(origin(&page, WindowId(3)), Point::new(464.0, 414.0));
        assert_eq!(page.focused(), Some(WindowId(3)));
        assert_eq!(
            page.windows_bottom_to_top(),
            vec![WindowId(1), WindowId(2), WindowId(3)]
        );
    }

    #[test]
    fn centre_is_reused_once_its_window_moves_away() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.move_by(WindowId(1), 100.0, 0.0);
        page.add(WindowId(2), WIN);
        assert_eq!(origin(&page, WindowId(2)), Point::new(400.0, 350.0));
    }

    #[test]
    fn focus_raises_and_raise_alone_does_not_focus() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.add(WindowId(3), WIN);
        page.focus(WindowId(1));
        assert_eq!(page.focused(), Some(WindowId(1)));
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
    fn removing_the_focused_window_focuses_the_next_one_down() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.add(WindowId(2), WIN);
        page.add(WindowId(3), WIN);
        page.remove(WindowId(3));
        assert_eq!(page.focused(), Some(WindowId(2)));
        page.remove(WindowId(2));
        assert_eq!(page.focused(), Some(WindowId(1)));
        page.remove(WindowId(1));
        assert_eq!(page.focused(), None);
        assert!(page.windows_bottom_to_top().is_empty());
    }

    #[test]
    fn removing_an_unfocused_window_keeps_focus() {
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
        page.resize(WindowId(9), WIN);
        assert_eq!(page.focused(), Some(WindowId(1)));
        assert_eq!(page.shape(WindowId(9)), None);
    }

    #[test]
    fn move_by_moves_but_keeps_part_of_the_window_on_the_page() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.move_by(WindowId(1), -10.0, 20.0);
        assert_eq!(origin(&page, WindowId(1)), Point::new(390.0, 370.0));
        page.move_by(WindowId(1), -10_000.0, -10_000.0);
        assert_eq!(
            origin(&page, WindowId(1)),
            Point::new(MIN_VISIBLE - WIN.w, MIN_VISIBLE - WIN.h)
        );
        page.move_by(WindowId(1), 10_000.0, 10_000.0);
        assert_eq!(
            origin(&page, WindowId(1)),
            Point::new(PAGE.w - MIN_VISIBLE, PAGE.h - MIN_VISIBLE)
        );
    }

    #[test]
    fn window_at_finds_the_topmost() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN); // 400..600 x 350..450
        page.add(WindowId(2), WIN); // 432..632 x 382..482
        assert_eq!(page.window_at(Point::new(420.0, 360.0)), Some(WindowId(1)));
        assert_eq!(page.window_at(Point::new(500.0, 400.0)), Some(WindowId(2)));
        page.raise(WindowId(1));
        assert_eq!(page.window_at(Point::new(500.0, 400.0)), Some(WindowId(1)));
        assert_eq!(page.window_at(Point::new(5.0, 5.0)), None);
    }

    #[test]
    fn resize_keeps_the_top_left_corner() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.resize(WindowId(1), Size::new(300.0, 300.0));
        assert_eq!(
            page.shape(WindowId(1)),
            Some(Shape::Rect {
                origin: Point::new(400.0, 350.0),
                size: Size::new(300.0, 300.0)
            })
        );
    }

    #[test]
    fn shrinking_the_page_pulls_windows_back_into_reach() {
        let mut page = Page::new(PAGE);
        page.add(WindowId(1), WIN);
        page.move_by(WindowId(1), 10_000.0, 10_000.0);
        page.set_size(Size::new(500.0, 400.0));
        assert_eq!(page.size(), Size::new(500.0, 400.0));
        assert_eq!(
            origin(&page, WindowId(1)),
            Point::new(500.0 - MIN_VISIBLE, 400.0 - MIN_VISIBLE)
        );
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
