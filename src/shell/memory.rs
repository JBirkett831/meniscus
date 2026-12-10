//! Remembering where each app's drop was, between sessions: loading the
//! state file, placing known apps, and saving when things go quiet.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::MeniscusState;
use crate::model::{WindowId, memory::Memory};

/// Save once nothing has changed for this long.
pub const QUIET: Duration = Duration::from_secs(2);

/// The state file: `$XDG_STATE_HOME/meniscus/drops`, or
/// `~/.local/state/meniscus/drops`.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("meniscus").join("drops"))
}

#[derive(Debug, Default)]
pub(crate) struct MemoryState {
    memory: Memory,
    /// Where to keep it; `None` (tests, screenshots) keeps nothing.
    path: Option<PathBuf>,
    /// The text last written, and the text last seen with when it changed.
    saved: String,
    seen: String,
    changed_at: Option<Instant>,
    /// Each window's app id, as it was when the window appeared.
    pub app_ids: HashMap<WindowId, String>,
    /// Windows placed where their app was last time (left there).
    pub recalled: std::collections::HashSet<WindowId>,
}

impl MeniscusState {
    /// Keep drop memory in `path` (reading what is there now), or nowhere.
    pub fn use_memory_file(&mut self, path: Option<PathBuf>) {
        let memory = path
            .as_deref()
            .and_then(read_capped)
            .map(|text| Memory::parse(&text))
            .unwrap_or_default();
        tracing::debug!(?path, apps = memory.len(), "drop memory");
        let text = memory.format();
        self.memory = MemoryState {
            memory,
            path,
            saved: text.clone(),
            seen: text,
            changed_at: None,
            app_ids: std::mem::take(&mut self.memory.app_ids),
            recalled: std::mem::take(&mut self.memory.recalled),
        };
    }

    /// A window just appeared with this app id: if it's the app's only window,
    /// put its drop where the app's drop was last time.
    /// A password prompt is never remembered (nor recalled): it always opens
    /// in the middle. Nor is a window of a fixed small size: its small drop
    /// isn't the app's.
    pub(crate) fn recall_drop(&mut self, id: WindowId, app_id: Option<String>) {
        let Some(app_id) = app_id else { return };
        let fixed = self
            .window(id)
            .and_then(|w| w.toplevel())
            .and_then(|t| crate::shell::fixed_size_of(t.wl_surface()));
        if self.desk.is_prompt(id) || fixed.is_some() {
            return;
        }
        let first = !self.memory.app_ids.values().any(|a| *a == app_id);
        self.memory.app_ids.insert(id, app_id.clone());
        if !first {
            return;
        }
        // On the monitor it was on, if that is still here; else the one
        // under the pointer.
        let pointer = crate::shell::from_spoint(self.input.pointer);
        // (A gadget always opens under the pointer, and only its size is
        // kept: the caller puts it top-left.)
        let remembered = if self.desk.is_gadget(id) {
            None
        } else {
            self.memory.memory.monitor(&app_id)
        };
        let monitor = remembered
            .filter(|m| self.desk.page(m).is_some())
            .or_else(|| self.desk.monitor_at(pointer))
            .map(str::to_string);
        let Some(monitor) = monitor else { return };
        let drop = self
            .desk
            .page(&monitor)
            .and_then(|page| self.memory.memory.recall(&app_id, page));
        if let Some(drop) = drop {
            // Where it was, or the nearest free spot: never over another drop.
            self.desk.place_free(id, drop, Some(&monitor));
            self.memory.recalled.insert(id);
            self.needs_redraw = true;
        }
    }

    /// A window is leaving: keep where its drop was, then forget the window.
    pub(crate) fn forget_window_memory(&mut self, id: WindowId) {
        self.memory.recalled.remove(&id);
        if let (Some(app_id), Some((monitor, drop, page))) =
            (self.memory.app_ids.remove(&id), self.desk.local(id))
        {
            self.memory
                .memory
                .remember(&app_id, &drop, page, Some(monitor));
        }
    }

    /// The memory with every drop on the page as it is now.
    fn current_memory(&self) -> Memory {
        let mut memory = self.memory.memory.clone();
        for id in self.desk.windows_bottom_to_top() {
            if let (Some(app_id), Some((monitor, drop, page))) =
                (self.memory.app_ids.get(&id), self.desk.local(id))
            {
                memory.remember(app_id, &drop, page, Some(monitor));
            }
        }
        memory
    }

    /// Called often: notice changes, and save once they have settled.
    pub(crate) fn memory_tick(&mut self) {
        if self.memory.path.is_none() {
            return;
        }
        let text = self.current_memory().format();
        if text != self.memory.seen {
            self.memory.seen = text;
            self.memory.changed_at = Some(Instant::now());
            return;
        }
        if self.memory.changed_at.is_some_and(|t| t.elapsed() >= QUIET) {
            self.save_memory();
        }
    }

    /// Write the memory now, if it changed since the last write.
    pub(crate) fn save_memory(&mut self) {
        let Some(path) = self.memory.path.clone() else {
            return;
        };
        let memory = self.current_memory();
        let text = memory.format();
        self.memory.memory = memory;
        self.memory.changed_at = None;
        self.memory.seen = text.clone();
        if text == self.memory.saved {
            return;
        }
        match write_atomically(&path, &text) {
            Ok(()) => {
                tracing::debug!(?path, "drop memory saved");
                self.memory.saved = text;
            }
            Err(err) => tracing::warn!(?err, ?path, "could not save drop memory"),
        }
    }
}

/// Read at most `MAX_BYTES` (plus a little, so the cut is the parser's).
fn read_capped(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(crate::model::memory::MAX_BYTES as u64 + 4)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Write to a temporary file next to `path`, then rename it into place, so a
/// crash never leaves half a file.
fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}
