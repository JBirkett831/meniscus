//! The shape feed: each frame's visible outline of an app's windows, in the
//! app's own surface pixels, as text lines for the motion socket. A line is
//! written only when a window's outline has changed since its last line.

use std::collections::HashMap;

/// Smallest change of a half-size (surface px) that counts.
const CHANGED: f64 = 0.05;
/// Smallest change of the exponent that counts.
const CHANGED_EXPONENT: f64 = 0.001;

/// Remembers the last (a, b, exponent) sent for each window.
#[derive(Debug, Default)]
pub struct ShapeFeed {
    last: HashMap<usize, (f64, f64, f64)>,
}

impl ShapeFeed {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lines for this frame, `shape <n> <a> <b> <exponent>`: one per window
    /// (number, half width, half height, exponent) whose outline changed.
    pub fn lines(&mut self, shapes: &[(usize, f64, f64, f64)]) -> Vec<String> {
        let mut out = Vec::new();
        for &(number, a, b, n) in shapes {
            let changed = match self.last.get(&number) {
                None => true,
                Some(&(la, lb, ln)) => {
                    (a - la).abs() > CHANGED
                        || (b - lb).abs() > CHANGED
                        || (n - ln).abs() > CHANGED_EXPONENT
                }
            };
            if changed {
                self.last.insert(number, (a, b, n));
                out.push(format!("shape {number} {a:.1} {b:.1} {n:.3}\n"));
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
    fn shape_feed_sends_changes_only() {
        let mut feed = ShapeFeed::new();
        let shape = (0, 300.0, 200.0, 2.0);
        assert_eq!(
            feed.lines(&[shape]),
            vec!["shape 0 300.0 200.0 2.000\n".to_string()]
        );
        assert!(feed.lines(&[shape]).is_empty());
        assert_eq!(
            feed.lines(&[(0, 301.0, 200.0, 2.0)]),
            vec!["shape 0 301.0 200.0 2.000\n".to_string()]
        );
    }

    #[test]
    fn tiny_changes_are_not_sent() {
        let mut feed = ShapeFeed::new();
        feed.lines(&[(0, 300.0, 200.0, 2.0)]);
        assert!(feed.lines(&[(0, 300.04, 199.96, 2.0009)]).is_empty());
        assert_eq!(feed.lines(&[(0, 300.0, 200.0, 2.002)]).len(), 1);
    }

    #[test]
    fn forget_makes_the_next_line_send_again() {
        let mut feed = ShapeFeed::new();
        feed.lines(&[(3, 10.0, 10.0, 2.0)]);
        feed.forget(3);
        assert_eq!(feed.lines(&[(3, 10.0, 10.0, 2.0)]).len(), 1);
    }
}
