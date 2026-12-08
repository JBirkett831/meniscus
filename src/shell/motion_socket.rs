//! The motion socket: gadgets can't know where their window is, so meniscus
//! tells them. Each connection hears, one line per changed frame, where the
//! drops of its own gadget windows are drawn (see `model::motion_feed`).
//! A connection that stops reading is dropped: meniscus never waits on it.

use std::{
    collections::HashMap,
    io::ErrorKind,
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
};

use smithay::reexports::calloop::{Interest, Mode, PostAction, generic::Generic};

use super::MeniscusState;
use crate::model::{Point, WindowId, motion_feed::MotionFeed};

/// Most bytes kept for a connection that isn't reading before it is dropped.
const MAX_UNSENT: usize = 64 * 1024;

/// A gadget window: its process, and its centre on its page and diameter.
type Gadget = (WindowId, Option<u32>, Option<(Point, f64)>);

/// One connection: its process, its windows' numbers, and what it hasn't
/// taken yet.
pub(crate) struct Subscriber {
    stream: UnixStream,
    pid: u32,
    feed: MotionFeed,
    numbers: HashMap<WindowId, usize>,
    next: usize,
    unsent: Vec<u8>,
}

impl Subscriber {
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

/// Where a real session serves the motion socket: `$XDG_RUNTIME_DIR/meniscus-motion.sock`.
pub fn default_path() -> Option<std::path::PathBuf> {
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
        self.motion_subscribers.push(Subscriber {
            stream,
            pid,
            feed: MotionFeed::new(),
            numbers: HashMap::new(),
            next: 0,
            unsent: Vec::new(),
        });
        // Its first line comes with the next frame.
        self.needs_redraw = true;
    }

    /// Tell every subscriber where its gadget drops are drawn this frame.
    pub(crate) fn feed_motion(&mut self) {
        if self.motion_subscribers.is_empty() {
            return;
        }
        let time = self.motion_now();
        // Gadget windows, in mapping order, with their process and where
        // they are drawn.
        let mut gadgets: Vec<Gadget> = self
            .windows
            .iter()
            .map(|(id, _)| *id)
            .filter(|&id| self.desk.is_gadget(id))
            .map(|id| (id, self.window_pid(id), self.page_circle(id)))
            .collect();
        gadgets.sort_by_key(|(id, _, _)| *id);
        let mut subscribers = std::mem::take(&mut self.motion_subscribers);
        subscribers.retain_mut(|s| {
            // Windows that went away are forgotten, their numbers not reused.
            let gone: Vec<WindowId> = s
                .numbers
                .keys()
                .filter(|id| !gadgets.iter().any(|(g, _, _)| g == *id))
                .copied()
                .collect();
            for id in gone {
                if let Some(n) = s.numbers.remove(&id) {
                    s.feed.forget(n);
                }
            }
            let mut drops = Vec::new();
            for &(id, pid, circle) in &gadgets {
                if pid != Some(s.pid) {
                    continue;
                }
                let number = *s.numbers.entry(id).or_insert_with(|| {
                    s.next += 1;
                    s.next - 1
                });
                if let Some((centre, diameter)) = circle {
                    drops.push((number, centre, diameter));
                }
            }
            for line in s.feed.lines(time, &drops) {
                s.unsent.extend_from_slice(line.as_bytes());
            }
            let keep = s.send();
            if !keep {
                tracing::debug!(pid = s.pid, "motion socket: subscriber dropped");
            }
            keep
        });
        self.motion_subscribers = subscribers;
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
