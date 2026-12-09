//! Where wires come from on the Wayland side: activation tokens passed from
//! one app to another, and dialogs naming their parent window.

use std::time::Duration;

use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::xdg_activation::{XdgActivationToken, XdgActivationTokenData},
};

use smithay::{reexports::wayland_server::Resource, wayland::seat::WaylandFocus};

use super::MeniscusState;
use crate::model::{WindowId, WireKind};

/// Tokens older than this are ignored.
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(10);
/// Activations waiting for their window to appear, at most.
const MAX_PENDING: usize = 64;

/// An activation whose target hasn't been shown yet (a freshly launched app
/// often activates before its first frame).
#[derive(Debug, Clone)]
pub(crate) struct PendingLink {
    pub surface: WlSurface,
    pub source: WindowId,
}

impl MeniscusState {
    /// A window asked to be brought forward with a token. Tokens work once.
    /// A token made by a window on the page links the two and focuses the
    /// target; any other token is ignored (no focus stealing).
    pub(crate) fn activation_requested(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.xdg_activation_state.remove_token(&token);
        if data.timestamp.elapsed() > TOKEN_LIFETIME {
            tracing::debug!("activation token expired");
            return;
        }
        let Some(source) = data
            .surface
            .as_ref()
            .and_then(|s| self.window_id_for_surface(s))
        else {
            tracing::debug!(app_id = ?data.app_id, "activation token from no window: ignored");
            return;
        };
        match self.window_id_for_surface(&surface) {
            Some(target) => self.link_and_focus(source, target, WireKind::Opened),
            None => {
                if self.pending_links.len() >= MAX_PENDING {
                    self.pending_links.remove(0);
                }
                self.pending_links.push(PendingLink { surface, source });
            }
        }
    }

    /// A window just appeared on the page: finish any activation that was
    /// waiting for it, and wire it to its parent.
    pub(crate) fn link_new_window(&mut self, id: WindowId) {
        let Some(surface) = self
            .window(id)
            .and_then(|w| w.wl_surface().map(|s| s.into_owned()))
        else {
            return;
        };
        let waiting: Vec<WindowId> = self
            .pending_links
            .iter()
            .filter(|p| p.surface == surface)
            .map(|p| p.source)
            .collect();
        self.pending_links
            .retain(|p| p.surface != surface && p.surface.is_alive());
        if self.desk.is_gadget(id) || self.desk.is_settings(id) || self.desk.is_prompt(id) {
            // A gadget, Settings or a prompt is never wired; only its wheel
            // launch is used up, so no other window gets that wire.
            self.link_to_wheel(id);
            return;
        }
        for source in waiting {
            self.link_and_focus(source, id, WireKind::Opened);
        }
        self.link_parent(id);
        self.link_to_wheel(id);
        self.link_by_ancestry(id);
    }

    /// A new window from an app started on the wheel hangs from the wheel,
    /// and arrives as a bead running out along that wire. It is the
    /// launch's if its process (or a parent of it) is the one started;
    /// failing that, a window with no other wire takes the oldest launch
    /// still waiting (apps like Firefox hand the window to a process that
    /// was already running).
    pub(crate) fn link_to_wheel(&mut self, id: WindowId) {
        use super::launcher::WHEEL_LAUNCH_WAIT;
        self.wheel_launches
            .retain(|(_, at)| at.elapsed() < WHEEL_LAUNCH_WAIT);
        if self.wheel_launches.is_empty() {
            return;
        }
        let by_pid = self
            .window_pid(id)
            .and_then(|pid| self.wheel_launch_of(pid));
        // A gadget only takes a launch that is truly its own.
        let pick = by_pid.or_else(|| {
            (!self.desk.is_gadget(id)
                && !self.desk.is_settings(id)
                && !self.desk.is_prompt(id)
                && self.desk.partners(id).is_empty())
            .then_some(0)
        });
        let Some(i) = pick else {
            return;
        };
        self.wheel_launches.remove(i);
        if self.desk.is_gadget(id) || self.desk.is_settings(id) || self.desk.is_prompt(id) {
            return;
        }
        if self.desk.link(WindowId::WHEEL, id, WireKind::Opened) {
            tracing::info!(?id, "opened from the wheel");
            self.start_launch(id);
            self.needs_redraw = true;
        }
    }

    /// Wire a window to the window it names as its parent.
    pub(crate) fn link_parent(&mut self, id: WindowId) {
        let parent = self
            .window(id)
            .and_then(|w| w.toplevel().and_then(|t| t.parent()))
            .and_then(|p| self.window_id_for_surface(&p));
        if let Some(parent) = parent
            && self.desk.link(parent, id, WireKind::Parent)
        {
            self.needs_redraw = true;
        }
    }

    fn link_and_focus(&mut self, source: WindowId, target: WindowId, kind: WireKind) {
        if self.desk.link(source, target, kind) {
            tracing::info!(?source, ?target, "wired");
        }
        if kind == WireKind::Opened && !self.desk.is_gadget(source) && !self.desk.is_gadget(target)
        {
            self.start_travel(source, target);
        }
        if self.desk.is_away(target) {
            self.restore(target);
        }
        self.desk.focus(target);
        self.sync_focus();
    }
}

// ---- Wires from process ancestry ----

/// How far up the process tree to look.
const MAX_ANCESTORS: usize = 64;

/// The parent of process `pid`, from `/proc/<pid>/stat`.
fn parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // "pid (comm) state ppid ...": comm may hold spaces or parentheses, so
    // read from after the last ')'.
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The window whose app is the nearest ancestor of process `pid`: `owner`
/// maps a process to its window. Stops at `stop` (meniscus itself, which
/// starts every app) and at the top of the tree.
pub(crate) fn opener_by_ancestry(
    pid: u32,
    owner: impl Fn(u32) -> Option<WindowId>,
    parent: impl Fn(u32) -> Option<u32>,
    stop: u32,
) -> Option<WindowId> {
    let mut current = pid;
    for _ in 0..MAX_ANCESTORS {
        current = parent(current)?;
        if current <= 1 || current == stop {
            return None;
        }
        if let Some(id) = owner(current) {
            return Some(id);
        }
    }
    None
}

impl MeniscusState {
    /// The process id of the app that owns window `id` (from the kernel, so
    /// it can't be faked by the app).
    pub(crate) fn window_pid(&self, id: WindowId) -> Option<u32> {
        let surface = self.window(id)?.wl_surface()?.into_owned();
        self.surface_pid(&surface)
    }

    /// The process of the client behind a surface.
    pub(crate) fn surface_pid(&self, surface: &WlSurface) -> Option<u32> {
        surface
            .client()?
            .get_credentials(&self.dh)
            .ok()
            .and_then(|c| u32::try_from(c.pid).ok())
    }

    /// The waiting wheel launch that started `pid` (or a parent of it).
    pub(crate) fn wheel_launch_of(&self, pid: u32) -> Option<usize> {
        let mut current = pid;
        for _ in 0..MAX_ANCESTORS {
            if let Some(i) = self.wheel_launches.iter().position(|(p, _)| *p == current) {
                return Some(i);
            }
            current = parent_pid(current)?;
            if current <= 1 {
                return None;
            }
        }
        None
    }

    /// A new window that no token linked: if an app on the page started its
    /// process (say, `firefox &` typed in kitty), wire them.
    pub(crate) fn link_by_ancestry(&mut self, id: WindowId) {
        if !self.desk.partners(id).is_empty() {
            return;
        }
        let Some(pid) = self.window_pid(id) else {
            return;
        };
        // The topmost window of each other process on the page.
        let mut owners = std::collections::HashMap::new();
        for other in self.desk.windows_bottom_to_top() {
            if other == id {
                continue;
            }
            if let Some(p) = self.window_pid(other)
                && p != pid
            {
                owners.insert(p, other);
            }
        }
        if let Some(source) = opener_by_ancestry(
            pid,
            |p| owners.get(&p).copied(),
            parent_pid,
            std::process::id(),
        ) {
            tracing::info!(?source, target = ?id, "opened by an app on the page (process tree)");
            self.link_and_focus(source, id, WireKind::Opened);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake process tree: child -> parent.
    fn tree(pairs: &[(u32, u32)]) -> impl Fn(u32) -> Option<u32> + '_ {
        move |pid| pairs.iter().find(|(c, _)| *c == pid).map(|(_, p)| *p)
    }

    #[test]
    fn finds_the_nearest_ancestor_with_a_window() {
        // meniscus 100 -> kitty 200 -> bash 300 -> firefox 400
        let parents = [(400, 300), (300, 200), (200, 100), (100, 1)];
        let owner = |p: u32| (p == 200).then_some(WindowId(7));
        assert_eq!(
            opener_by_ancestry(400, owner, tree(&parents), 100),
            Some(WindowId(7))
        );
    }

    #[test]
    fn stops_at_meniscus_and_the_top() {
        // Started by meniscus itself (the ring, Alt+Return): no opener.
        let parents = [(400, 100), (100, 1)];
        let owner = |p: u32| (p == 100).then_some(WindowId(1));
        assert_eq!(opener_by_ancestry(400, owner, tree(&parents), 100), None);
        // A process nobody on the page started.
        let parents = [(400, 50), (50, 1)];
        assert_eq!(opener_by_ancestry(400, |_| None, tree(&parents), 100), None);
        // A loop in a broken tree ends.
        let parents = [(400, 500), (500, 400)];
        assert_eq!(opener_by_ancestry(400, |_| None, tree(&parents), 100), None);
    }

    #[test]
    fn reads_parents_from_proc() {
        let me = std::process::id();
        let parent = parent_pid(me).expect("our own parent");
        assert!(parent > 0 && parent != me);
        assert_eq!(parent_pid(u32::MAX - 1), None);
    }
}
