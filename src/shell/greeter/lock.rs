//! The lock screen: the login screen's look, drawn by meniscus itself over
//! a running session. Apps keep running underneath but are not drawn and
//! hear nothing; the password is checked by PAM (see `pam`).
//!
//! swayidle asks for it through the lock socket
//! (`$XDG_RUNTIME_DIR/meniscus-lock.sock`) by running `meniscus --lock`:
//! connecting locks, and the reply line `locked` comes once the lock screen
//! is on screen (so sleeping right after never shows the apps on waking).
//! If the lock screen can't work (no libpam, no drop shaders) swaylock
//! locks instead: the screen is never left open.

use std::{
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

use smithay::reexports::calloop::{
    Interest, Mode, PostAction,
    channel::{self, Event},
    generic::Generic,
    timer::{TimeoutAction, Timer},
};

use super::{GreeterMode, pam};
use crate::{
    model::greeter::{Greeter, clock_at, users},
    shell::MeniscusState,
};

/// The lock used when meniscus's own can't be: black, the password ring
/// always showing.
pub const FALLBACK_LOCK: &str = "swaylock -f -c 000000 --indicator-idle-visible -F";

/// What swayidle runs to lock: meniscus's lock screen, else swaylock.
pub fn lock_command() -> String {
    format!("meniscus --lock || {FALLBACK_LOCK}")
}

/// `$XDG_RUNTIME_DIR/meniscus-lock.sock`.
pub fn socket_path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?;
    Some(PathBuf::from(dir).join("meniscus-lock.sock"))
}

/// `meniscus --lock`: ask the running meniscus to lock, and wait (at most
/// 5 s) until the lock screen shows.
pub fn request_lock() -> Result<(), String> {
    let path = socket_path().ok_or("XDG_RUNTIME_DIR is not set")?;
    let stream = UnixStream::connect(&path)
        .map_err(|e| format!("no meniscus at {}: {e}", path.display()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| format!("no answer: {e}"))?;
    match line.trim() {
        "locked" => Ok(()),
        other => Err(format!("meniscus could not lock: {other:?}")),
    }
}

fn reply(mut stream: UnixStream, line: &str) {
    // The asker may be gone: nothing to do about it.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.write_all(format!("{line}\n").as_bytes());
}

impl MeniscusState {
    /// Serve the lock socket (a real session only).
    pub fn serve_lock_socket(&mut self) {
        let Some(path) = socket_path() else {
            tracing::warn!("no XDG_RUNTIME_DIR: no lock socket");
            return;
        };
        match std::fs::remove_file(&path) {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                tracing::warn!(%err, "could not replace the lock socket");
                return;
            }
            _ => {}
        }
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(err) => {
                tracing::warn!(%err, path = %path.display(), "could not serve the lock socket");
                return;
            }
        };
        if let Err(err) = listener.set_nonblocking(true) {
            tracing::warn!(%err, "lock socket: could not make non-blocking");
            return;
        }
        let inserted = self.loop_handle.insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            |_, listener, state| {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => state.lock_requested(stream),
                        Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                        Err(err) if err.kind() == ErrorKind::Interrupted => {}
                        Err(err) => {
                            tracing::warn!(%err, "lock socket: accept failed");
                            break;
                        }
                    }
                }
                Ok(PostAction::Continue)
            },
        );
        match inserted {
            Ok(_) => tracing::info!(path = %path.display(), "lock socket listening"),
            Err(err) => tracing::warn!(%err, "could not listen on the lock socket"),
        }
    }

    fn lock_requested(&mut self, stream: UnixStream) {
        if let Err(why) = self.start_lock() {
            tracing::warn!(why, "meniscus can't lock; the asker falls back");
            reply(stream, "failed");
            return;
        }
        match self.greeter.as_mut() {
            // Answered once the lock screen is on screen.
            Some(g) if !g.frame_shown => g.lock_waiting.push(stream),
            _ => reply(stream, "locked"),
        }
        self.needs_redraw = true;
    }

    /// Whether meniscus's own lock screen is up.
    pub fn lock_screen_up(&self) -> bool {
        self.greeter.as_ref().is_some_and(|g| g.greeter.locking)
    }

    /// Put up the lock screen. Already locked (by meniscus or a lock
    /// client) is fine.
    pub fn start_lock(&mut self) -> Result<(), String> {
        if self.greeter.is_some() || self.is_locked() {
            return Ok(());
        }
        let uid = rustix::process::getuid().as_raw();
        let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        let user = users::user_with_uid(&passwd, uid)
            .ok_or_else(|| format!("uid {uid} is not in /etc/passwd"))?;
        let mut greeter = Greeter::for_lock(user);
        greeter.clock = clock_at(&jiff::Zoned::now());

        let (replies, from_worker) = channel::channel();
        let mut sources = Vec::new();
        sources.push(
            self.loop_handle
                .insert_source(from_worker, |event, _, state| {
                    if let Event::Msg(reply) = event {
                        state.greeter_reply(reply);
                    }
                })
                .map_err(|e| format!("could not listen to PAM: {e}"))?,
        );
        let requests: mpsc::Sender<_> = pam::spawn_worker(pam::service(), replies);
        let clock = Timer::from_duration(Duration::from_secs(10));
        match self.loop_handle.insert_source(clock, |_, _, state| {
            if let Some(g) = state.greeter.as_mut() {
                g.greeter.clock = clock_at(&jiff::Zoned::now());
                state.needs_redraw = true;
            }
            TimeoutAction::ToDuration(Duration::from_secs(10))
        }) {
            Ok(token) => sources.push(token),
            Err(err) => tracing::warn!(%err, "lock screen: no clock ticking"),
        }
        tracing::info!("locked");
        self.greeter = Some(GreeterMode {
            greeter,
            // The lock screen never shows first-start setup.
            setup: None,
            paths: super::GreeterPaths::system(),
            remembered: Default::default(),
            state_path: PathBuf::new(),
            default_wallpaper: super::GreeterPaths::system().wallpaper,
            requests: Some(requests),
            ready: None,
            frame_shown: false,
            keyboard_ready: true,
            ready_sent: true,
            hardware: true,
            inhibit: None,
            result: None,
            sources,
            lock_waiting: Vec::new(),
        });
        // The login screen's wallpaper, unless the session has its own.
        let wallpaper = self.greeter_wallpaper(self.settings.look.wallpaper.as_deref());
        self.set_wallpaper(wallpaper.as_deref());
        self.needs_redraw = true;
        Ok(())
    }

    /// Take the lock screen down (the password was right).
    pub(crate) fn end_lock(&mut self) {
        if !self.lock_screen_up() {
            return;
        }
        if let Some(mut g) = self.greeter.take() {
            for token in g.sources.drain(..) {
                self.loop_handle.remove(token);
            }
            for stream in g.lock_waiting.drain(..) {
                reply(stream, "locked");
            }
            // Dropping `requests` ends the PAM thread.
        }
        tracing::info!("unlocked");
        let wallpaper = self.settings.look.wallpaper.clone();
        self.set_wallpaper(wallpaper.as_deref());
        self.backdrops.clear();
        self.needs_redraw = true;
    }

    /// The lock screen can't work: swaylock locks instead, so the screen
    /// is never left open.
    pub(crate) fn lock_fail(&mut self, why: &str) {
        tracing::error!(why, "the lock screen can't be shown; using swaylock");
        let waiting = self
            .greeter
            .as_mut()
            .map(|g| std::mem::take(&mut g.lock_waiting))
            .unwrap_or_default();
        self.end_lock();
        if waiting.is_empty() {
            let argv: Vec<String> = FALLBACK_LOCK.split(' ').map(str::to_string).collect();
            let _ = self.spawn(&argv);
        }
        // Whoever asked runs swaylock themselves (`lock_command`) and waits
        // for it to lock.
        for stream in waiting {
            reply(stream, "failed");
        }
    }

    /// The lock screen is on screen: answer whoever asked for it.
    pub(crate) fn lock_shown(&mut self) {
        if let Some(g) = self.greeter.as_mut()
            && g.greeter.locking
        {
            for stream in g.lock_waiting.drain(..) {
                reply(stream, "locked");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn swayidle_falls_back_to_swaylock() {
        assert_eq!(
            super::lock_command(),
            "meniscus --lock || swaylock -f -c 000000 --indicator-idle-visible -F"
        );
    }
}
