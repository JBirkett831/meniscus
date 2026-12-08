//! Mod+Shift+T: start the most recently closed app again, like reopening a
//! closed browser tab. Its drop comes back where it was (drop memory).

use std::collections::HashMap;

use crate::model::WindowId;

use super::MeniscusState;

/// At most this many closed windows are kept.
const MAX_CLOSED: usize = 16;

/// What it takes to start a window's app again.
#[derive(Debug, Clone, Default)]
pub(crate) struct Relaunch {
    app_id: Option<String>,
    /// The command line its process was started with (read while it runs:
    /// it may be gone by the time the window closes).
    cmdline: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Reopen {
    open: HashMap<WindowId, Relaunch>,
    /// Newest last.
    closed: Vec<Relaunch>,
}

/// A process's command line, from `/proc`.
fn cmdline(pid: u32) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|bytes| {
            bytes
                .split(|&b| b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect()
        })
        .unwrap_or_default()
}

impl MeniscusState {
    /// A window just appeared: note how to start its app again.
    pub(crate) fn note_for_reopen(&mut self, id: WindowId, app_id: Option<String>) {
        let cmdline = self.window_pid(id).map(cmdline).unwrap_or_default();
        self.reopen.open.insert(id, Relaunch { app_id, cmdline });
    }

    /// What to call window `id`'s app (its installed name, else its title).
    pub(crate) fn app_name(&self, id: WindowId) -> String {
        let app_id = self.reopen.open.get(&id).and_then(|r| r.app_id.clone());
        let title = self
            .window(id)
            .and_then(|w| w.toplevel().cloned())
            .and_then(|t| {
                smithay::wayland::compositor::with_states(t.wl_surface(), |states| {
                    states
                        .data_map
                        .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                        .and_then(|d| d.lock().ok().and_then(|d| d.title.clone()))
                })
            });
        let apps = super::launcher::scan(&self.app_dirs);
        crate::model::desktop::app_name(app_id.as_deref(), title.as_deref(), &apps)
    }

    /// A window is closing; `keep` says whether Mod+Shift+T may reopen it.
    pub(crate) fn closed_for_reopen(&mut self, id: WindowId, keep: bool) {
        let Some(relaunch) = self.reopen.open.remove(&id) else {
            return;
        };
        if keep {
            let closed = &mut self.reopen.closed;
            if closed.len() >= MAX_CLOSED {
                closed.remove(0);
            }
            closed.push(relaunch);
        }
    }

    /// Start the most recently closed app again. One that can't be started
    /// any more is skipped for the one closed before it.
    pub(crate) fn reopen_closed(&mut self) {
        let apps = super::launcher::scan(&self.app_dirs);
        while let Some(last) = self.reopen.closed.pop() {
            let argv = crate::model::desktop::reopen_argv(
                last.app_id.as_deref(),
                &last.cmdline,
                &apps,
                super::launcher::program_exists,
            );
            match argv {
                Some(argv) => {
                    tracing::info!(app_id = ?last.app_id, ?argv, "reopening");
                    self.spawn(&argv);
                    return;
                }
                None => {
                    tracing::info!(app_id = ?last.app_id, "can't reopen; trying the one before")
                }
            }
        }
        tracing::info!("nothing closed to reopen");
    }
}
