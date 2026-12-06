//! Geometry of a window on the page.
//!
//! Every hit test and every bound goes through `Shape`. In milestone 1 a window
//! is a plain rectangle; milestone 2 adds drop shapes here, and nothing outside
//! this file has to change.

/// A point in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// A size in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

impl Size {
    pub const fn new(w: f64, h: f64) -> Self {
        Self { w, h }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Rect { origin: Point, size: Size },
}

impl Shape {
    pub fn contains(&self, p: Point) -> bool {
        match *self {
            Shape::Rect { origin, size } => {
                p.x >= origin.x
                    && p.y >= origin.y
                    && p.x < origin.x + size.w
                    && p.y < origin.y + size.h
            }
        }
    }

    /// The smallest rectangle around the shape: (top-left corner, size).
    pub fn bounds(&self) -> (Point, Size) {
        match *self {
            Shape::Rect { origin, size } => (origin, size),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_contains_inside_and_top_left_edge_but_not_bottom_right_edge() {
        let r = Shape::Rect {
            origin: Point::new(10.0, 20.0),
            size: Size::new(100.0, 50.0),
        };
        assert!(r.contains(Point::new(10.0, 20.0)));
        assert!(r.contains(Point::new(60.0, 40.0)));
        assert!(!r.contains(Point::new(110.0, 40.0)));
        assert!(!r.contains(Point::new(60.0, 70.0)));
        assert!(!r.contains(Point::new(9.9, 40.0)));
    }

    #[test]
    fn rect_bounds_are_itself() {
        let r = Shape::Rect {
            origin: Point::new(1.0, 2.0),
            size: Size::new(3.0, 4.0),
        };
        assert_eq!(r.bounds(), (Point::new(1.0, 2.0), Size::new(3.0, 4.0)));
    }
}
