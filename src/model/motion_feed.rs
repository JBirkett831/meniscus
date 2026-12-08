//! The motion feed: each frame's gadget drop positions as text lines for a
//! socket. A line is written only when a window's centre or diameter has moved
//! since its last line, so an idle page sends nothing.

use std::collections::HashMap;

use super::shape::Point;

/// Smallest change (in px) that counts as movement.
const MOVED: f64 = 0.01;

/// Remembers the last (centre, diameter) sent for each window.
#[derive(Debug, Default)]
pub struct MotionFeed {
    last: HashMap<usize, (Point, f64)>,
}

impl MotionFeed {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lines for this frame: one per window whose centre or diameter moved
    /// more than 0.01 px since the last line for it.
    pub fn lines(&mut self, time_ms: u64, drops: &[(usize, Point, f64)]) -> Vec<String> {
        let mut out = Vec::new();
        for &(number, centre, diameter) in drops {
            let moved = match self.last.get(&number) {
                None => true,
                Some(&(last, last_d)) => {
                    (centre.x - last.x).abs() > MOVED
                        || (centre.y - last.y).abs() > MOVED
                        || (diameter - last_d).abs() > MOVED
                }
            };
            if moved {
                self.last.insert(number, (centre, diameter));
                out.push(format!(
                    "{number} {time_ms} {:.2} {:.2} {:.2}\n",
                    centre.x, centre.y, diameter
                ));
            }
        }
        out
    }

    /// Drops the memory of a window, so its next line is always sent.
    pub fn forget(&mut self, number: usize) {
        self.last.remove(&number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_call_emits_a_line_per_window() {
        let mut feed = MotionFeed::new();
        let drops = [
            (0, Point::new(10.0, 20.0), 30.0),
            (1, Point::new(5.0, 6.0), 7.0),
        ];
        let lines = feed.lines(1000, &drops);
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn unchanged_second_call_emits_nothing() {
        let mut feed = MotionFeed::new();
        let drops = [(0, Point::new(10.0, 20.0), 30.0)];
        feed.lines(1000, &drops);
        assert!(feed.lines(1016, &drops).is_empty());
    }

    #[test]
    fn moved_window_emits_only_its_own_line() {
        let mut feed = MotionFeed::new();
        let still = (0, Point::new(10.0, 20.0), 30.0);
        let moving = (1, Point::new(5.0, 6.0), 7.0);
        feed.lines(1000, &[still, moving]);
        let moved = (1, Point::new(9.0, 6.0), 7.0);
        let lines = feed.lines(1016, &[still, moved]);
        assert_eq!(lines, vec!["1 1016 9.00 6.00 7.00\n".to_string()]);
    }

    #[test]
    fn exact_line_text() {
        let mut feed = MotionFeed::new();
        let lines = feed.lines(1000, &[(0, Point::new(10.0, 20.0), 30.0)]);
        assert_eq!(lines, vec!["0 1000 10.00 20.00 30.00\n".to_string()]);
    }

    #[test]
    fn change_below_threshold_emits_nothing() {
        let mut feed = MotionFeed::new();
        feed.lines(1000, &[(0, Point::new(10.0, 20.0), 30.0)]);
        assert!(
            feed.lines(1016, &[(0, Point::new(10.005, 20.0), 30.0)])
                .is_empty()
        );
    }

    #[test]
    fn diameter_change_emits_a_line() {
        let mut feed = MotionFeed::new();
        feed.lines(1000, &[(0, Point::new(10.0, 20.0), 30.0)]);
        let lines = feed.lines(1016, &[(0, Point::new(10.0, 20.0), 31.0)]);
        assert_eq!(lines, vec!["0 1016 10.00 20.00 31.00\n".to_string()]);
    }

    #[test]
    fn forget_makes_the_next_line_send_again() {
        let mut feed = MotionFeed::new();
        let drops = [(0, Point::new(10.0, 20.0), 30.0)];
        feed.lines(1000, &drops);
        feed.forget(0);
        assert_eq!(feed.lines(1016, &drops).len(), 1);
    }
}
