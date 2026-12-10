//! The motion socket: gadgets can't know where their window is, so meniscus
//! tells them. Each connection hears, one line per changed frame, where the
//! drops of its own gadget windows are drawn (see `model::motion_feed`).
//! A connection that stops reading is dropped: meniscus never waits on it.
//!
//! Any app may also ask for its windows' visible outlines by sending the line
//! `shape`: from then on it hears `shape <n> <a> <b> <exponent>` lines for
//! all its windows (see `model::shape_feed`).
//!
//! Such an app may then send `rise <n> <x> <y>` just before it shows a new
//! window: that window grows out of point (`x`, `y`) (surface px) of its
//! window `n` (numbered as in its shape lines) instead of falling.

use std::{
    collections::HashMap,
    io::ErrorKind,
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
};

use smithay::reexports::calloop::{Interest, Mode, PostAction, generic::Generic};

use super::{MeniscusState, motion::PendingRise};
use crate::model::{
    Point, Size, WindowId, motion::RISE_WAIT, motion_feed::MotionFeed, shape_feed::ShapeFeed,
    surface_to_page,
};

/// Most bytes kept for a connection that isn't reading before it is dropped.
const MAX_UNSENT: usize = 64 * 1024;

/// Most bytes read from a connection per frame.
const MAX_READ: usize = 4 * 1024;
/// Longest line a connection may send; longer ones are ignored.
const MAX_LINE: usize = 64;

/// A window this frame: its process, whether it is a gadget or a dialog,
/// its centre on its page and diameter, and its outline in its app's
/// surface px.
struct Shown {
    id: WindowId,
    pid: Option<u32>,
    gadget: bool,
    /// Has a parent (a dialog): never numbered for shape, so toolkit
    /// dialogs an app doesn't count don't shift its windows' numbers.
    child: bool,
    circle: Option<(Point, f64)>,
    outline: Option<(f64, f64, f64)>,
}

/// One connection: its process, its windows' numbers, and what it hasn't
/// taken yet.
pub(crate) struct Subscriber {
    stream: UnixStream,
    pid: u32,
    feed: MotionFeed,
    /// Asked for shape lines (all its windows, not only gadgets).
    wants_shape: bool,
    shapes: ShapeFeed,
    numbers: HashMap<WindowId, usize>,
    next: usize,
    unsent: Vec<u8>,
    /// The start of a line it is still sending.
    unread: Vec<u8>,
    /// `rise` lines read and not yet used: window number and point.
    rises: Vec<(usize, f64, f64)>,
}

/// A `rise <n> <x> <y>` line: window number and a point in its surface
/// (finite, not negative).
pub fn parse_rise(line: &[u8]) -> Option<(usize, f64, f64)> {
    let mut fields = std::str::from_utf8(line).ok()?.split(' ');
    if fields.next()? != "rise" {
        return None;
    }
    let n = fields.next()?.parse().ok()?;
    let mut coord = || {
        fields
            .next()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
    };
    let (x, y) = (coord()?, coord()?);
    fields.next().is_none().then_some((n, x, y))
}

impl Subscriber {
    fn new(stream: UnixStream, pid: u32) -> Self {
        Self {
            stream,
            pid,
            feed: MotionFeed::new(),
            wants_shape: false,
            shapes: ShapeFeed::new(),
            numbers: HashMap::new(),
            next: 0,
            unsent: Vec::new(),
            unread: Vec::new(),
            rises: Vec::new(),
        }
    }

    /// The other end closed (or the connection failed).
    fn hung_up(&self) -> bool {
        let mut byte = [0u8; 1];
        let flags = rustix::net::RecvFlags::PEEK | rustix::net::RecvFlags::DONTWAIT;
        match rustix::net::recv(&self.stream, &mut byte[..], flags) {
            Ok((0, _)) => true,
            Ok(_) => false,
            Err(err) => err != rustix::io::Errno::AGAIN && err != rustix::io::Errno::INTR,
        }
    }

    /// Reads what it sent without waiting (at most `MAX_READ` bytes), and
    /// notes a `shape` line, and after it `rise` lines. Anything else is
    /// ignored.
    fn read(&mut self) {
        let mut buf = [0u8; MAX_READ];
        let n =
            match rustix::net::recv(&self.stream, &mut buf[..], rustix::net::RecvFlags::DONTWAIT) {
                Ok((n, _)) => n,
                Err(_) => return,
            };
        for &byte in &buf[..n] {
            if byte != b'\n' {
                // A line too long is kept short; it can't match.
                if self.unread.len() <= MAX_LINE {
                    self.unread.push(byte);
                }
                continue;
            }
            if self.unread == b"shape" {
                self.wants_shape = true;
            } else if self.wants_shape
                && self.unread.len() <= MAX_LINE
                && let Some(rise) = parse_rise(&self.unread)
            {
                self.rises.push(rise);
            }
            self.unread.clear();
        }
    }

    /// Sends what it can without waiting. False if the connection should go:
    /// it failed, or it is too far behind.
    fn send(&mut self) -> bool {
        while !self.unsent.is_empty() {
            match rustix::net::send(&self.stream, &self.unsent, rustix::net::SendFlags::NOSIGNAL) {
                Ok(0) => return false,
                Ok(n) => {
                    self.unsent.drain(..n);
                }
                Err(rustix::io::Errno::INTR) => {}
                Err(rustix::io::Errno::AGAIN) => return self.unsent.len() <= MAX_UNSENT,
                Err(_) => return false,
            }
        }
        true
    }
}

/// The socket file meniscus bound. Dropping it removes the file, unless
/// someone else's socket has replaced it since.
pub(crate) struct SocketFile {
    path: std::path::PathBuf,
    /// Device and inode of the file bound.
    id: (u64, u64),
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::symlink_metadata(&self.path)
            && (m.dev(), m.ino()) == self.id
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Where a real session serves the motion socket: `$XDG_RUNTIME_DIR/meniscus-motion.sock`,
/// or `$MENISCUS_MOTION_SOCKET` if set (so a test meniscus can sit beside a
/// live one; apps honour the same variable).
pub fn default_path() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("MENISCUS_MOTION_SOCKET") {
        return Some(path.into());
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(std::path::PathBuf::from(dir).join("meniscus-motion.sock"))
}

impl MeniscusState {
    /// Serve the motion socket where a real session keeps it. Failing only
    /// costs gadgets their slosh, so it is logged, never fatal.
    pub fn serve_motion_default(&mut self) {
        match default_path() {
            Some(path) => {
                if let Err(err) = self.serve_motion(&path) {
                    tracing::warn!(?err, path = %path.display(), "could not serve the motion socket");
                }
            }
            None => tracing::warn!("no XDG_RUNTIME_DIR: no motion socket"),
        }
    }

    /// Listen for gadgets at `path` (a stale socket file there is replaced).
    pub fn serve_motion(&mut self, path: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(path) {
            Err(err) if err.kind() != ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        let listener = UnixListener::bind(path)?;
        let bound = {
            use std::os::unix::fs::MetadataExt;
            let m = std::fs::symlink_metadata(path)?;
            SocketFile {
                path: path.to_path_buf(),
                id: (m.dev(), m.ino()),
            }
        };
        listener.set_nonblocking(true)?;
        self.loop_handle
            .insert_source(
                Generic::new(listener, Interest::READ, Mode::Level),
                |_, listener, state| {
                    loop {
                        match listener.accept() {
                            Ok((stream, _)) => state.motion_subscribe(stream),
                            Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                            Err(err) if err.kind() == ErrorKind::Interrupted => {}
                            Err(err) => {
                                tracing::warn!(?err, "motion socket: accept failed");
                                break;
                            }
                        }
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        self.motion_socket_file = Some(bound);
        tracing::info!(path = %path.display(), "motion socket listening");
        Ok(())
    }

    fn motion_subscribe(&mut self, stream: UnixStream) {
        let pid = match rustix::net::sockopt::socket_peercred(&stream) {
            Ok(cred) => cred.pid.as_raw_nonzero().get() as u32,
            Err(err) => {
                tracing::debug!(?err, "motion socket: no peer credentials");
                return;
            }
        };
        if let Err(err) = stream.set_nonblocking(true) {
            tracing::debug!(?err, "motion socket: could not make non-blocking");
            return;
        }
        // Connections whose gadget never moved are only noticed gone here.
        self.motion_subscribers.retain(|s| !s.hung_up());
        self.motion_subscribers.push(Subscriber::new(stream, pid));
        // Its first line comes with the next frame.
        self.needs_redraw = true;
    }

    /// Tell every subscriber where its gadget drops are drawn this frame,
    /// and those that asked the outlines of all their windows.
    pub(crate) fn feed_motion(&mut self) {
        if self.motion_subscribers.is_empty() {
            return;
        }
        let time = self.motion_now();
        let mut subscribers = std::mem::take(&mut self.motion_subscribers);
        for s in &mut subscribers {
            s.read();
        }
        let any_shape = subscribers.iter().any(|s| s.wants_shape);
        // Windows in mapping order, with their process and where they are
        // drawn.
        let mut shown: Vec<Shown> = self
            .windows
            .iter()
            .map(|(id, _)| *id)
            .map(|id| {
                let gadget = self.desk.is_gadget(id);
                Shown {
                    id,
                    pid: self.window_pid(id),
                    gadget,
                    child: self
                        .window(id)
                        .and_then(|w| w.toplevel().and_then(|t| t.parent()))
                        .is_some(),
                    circle: if gadget { self.page_circle(id) } else { None },
                    outline: if any_shape {
                        self.surface_outline(id)
                    } else {
                        None
                    },
                }
            })
            .filter(|w| w.gadget || any_shape)
            .collect();
        shown.sort_by_key(|w| w.id);
        // `rise` lines, as (process, window, point in its surface).
        let mut rises = Vec::new();
        subscribers.retain_mut(|s| {
            // A subscriber's windows: its gadgets, and if it asked for
            // shape all its windows without a parent.
            let mine =
                |w: &Shown| w.pid == Some(s.pid) && (w.gadget || (s.wants_shape && !w.child));
            // Windows that went away are forgotten, their numbers not reused.
            let gone: Vec<WindowId> = s
                .numbers
                .keys()
                .filter(|id| !shown.iter().any(|w| w.id == **id && mine(w)))
                .copied()
                .collect();
            for id in gone {
                if let Some(n) = s.numbers.remove(&id) {
                    s.feed.forget(n);
                    s.shapes.forget(n);
                }
            }
            let mut drops = Vec::new();
            let mut shapes = Vec::new();
            for w in shown.iter().filter(|w| mine(w)) {
                let number = *s.numbers.entry(w.id).or_insert_with(|| {
                    s.next += 1;
                    s.next - 1
                });
                if let Some((centre, diameter)) = w.circle {
                    drops.push((number, centre, diameter));
                }
                if s.wants_shape
                    && !w.child
                    && let Some((a, b, n)) = w.outline
                {
                    shapes.push((number, a, b, n));
                }
            }
            for (n, x, y) in s.rises.drain(..) {
                // An unknown number is ignored.
                if let Some((&id, _)) = s.numbers.iter().find(|(_, m)| **m == n) {
                    rises.push((s.pid, id, x, y));
                }
            }
            for line in s.feed.lines(time, &drops) {
                s.unsent.extend_from_slice(line.as_bytes());
            }
            for line in s.shapes.lines(&shapes) {
                s.unsent.extend_from_slice(line.as_bytes());
            }
            let keep = s.send();
            if !keep {
                tracing::debug!(pid = s.pid, "motion socket: subscriber dropped");
            }
            keep
        });
        self.motion_subscribers = subscribers;
        self.note_rises(time, rises);
    }

    /// Keep each `rise` for the app's next window (dropping expired ones),
    /// or hand it to a window that showed just before it was read.
    fn note_rises(&mut self, time: u64, rises: Vec<(u32, WindowId, f64, f64)>) {
        self.pending_rises
            .retain(|r| time.saturating_sub(r.at) <= RISE_WAIT);
        if !self.motion_enabled {
            // Nothing moves: the rise is simply used up.
            return;
        }
        for (pid, opener, x, y) in rises {
            let (Some(drop), Some(app)) = (self.drawn_drop(opener), self.app_size(opener)) else {
                continue;
            };
            if app.w < 1.0 || app.h < 1.0 {
                continue;
            }
            // Only an app's newest rise is ever used.
            self.pending_rises.retain(|r| r.pid != pid);
            self.pending_rises.push(PendingRise {
                pid,
                opener,
                // Kept inside the opener's surface, so the point stays on it.
                from: surface_to_page(&drop, app, x.min(app.w), y.min(app.h)),
                at: time,
            });
        }
        if !self.pending_rises.is_empty() {
            self.rise_late_windows();
        }
    }

    /// The part of an app that shows, in the app's own surface px: the
    /// half-width and half-height of the superellipse centred on its
    /// surface, and its exponent.
    pub fn surface_outline(&self, id: WindowId) -> Option<(f64, f64, f64)> {
        let drop = self.drawn_drop(id)?;
        let page = self.desk.size_of(id)?;
        let app = self.app_size(id)?;
        if app.w < 1.0 || app.h < 1.0 || drop.content.w <= 0.0 || drop.content.h <= 0.0 {
            return None;
        }
        let inner: Size = drop.inner_half(page);
        Some((
            inner.w * app.w / drop.content.w,
            inner.h * app.h / drop.content.h,
            drop.exponent(page),
        ))
    }

    /// Where a drop is drawn on its own page: centre and diameter.
    fn page_circle(&self, id: WindowId) -> Option<(Point, f64)> {
        let drop = self.drawn_drop(id)?;
        let page = self.desk.size_of(id)?;
        let monitor = self.desk.monitor_of(id)?;
        let origin = self
            .desk
            .monitors()
            .iter()
            .find(|m| m.name == monitor)?
            .origin;
        let centre = Point::new(drop.centre.x - origin.x, drop.centre.y - origin.y);
        Some((centre, 2.0 * drop.outline_half(page).w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_rise_lines() {
        assert_eq!(parse_rise(b"rise 3 120.5 40"), Some((3, 120.5, 40.0)));
        for bad in [
            &b"rise 3 1 2 4"[..],
            b"rise x 1 2",
            b"rise 3 -1 2",
            b"rise 3 NaN 2",
            b"rise 3 inf 2",
            b"rise 3 1",
            b"rose 3 1 2",
            b"",
        ] {
            assert_eq!(parse_rise(bad), None, "{:?}", String::from_utf8_lossy(bad));
        }
    }

    fn subscriber() -> (Subscriber, UnixStream) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        (Subscriber::new(ours, 1), theirs)
    }

    #[test]
    fn rise_needs_shape_first() {
        let (mut s, mut app) = subscriber();
        app.write_all(b"rise 0 1 2\n").unwrap();
        s.read();
        assert!(s.rises.is_empty());
        app.write_all(b"shape\nrise 0 1 2\nrise 0 3").unwrap();
        s.read();
        assert_eq!(s.rises, vec![(0, 1.0, 2.0)], "only complete lines");
        app.write_all(b" 4\n").unwrap();
        s.read();
        assert_eq!(s.rises, vec![(0, 1.0, 2.0), (0, 3.0, 4.0)]);
    }
}
