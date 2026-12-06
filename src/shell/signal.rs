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
        for source in waiting {
            self.link_and_focus(source, id, WireKind::Opened);
        }
        self.link_parent(id);
    }

    /// Wire a window to the window it names as its parent.
    pub(crate) fn link_parent(&mut self, id: WindowId) {
        let parent = self
            .window(id)
            .and_then(|w| w.toplevel().and_then(|t| t.parent()))
            .and_then(|p| self.window_id_for_surface(&p));
        if let Some(parent) = parent
            && self.page.link(parent, id, WireKind::Parent)
        {
            self.needs_redraw = true;
        }
    }

    fn link_and_focus(&mut self, source: WindowId, target: WindowId, kind: WireKind) {
        if self.page.link(source, target, kind) {
            tracing::info!(?source, ?target, "wired");
        }
        if kind == WireKind::Opened {
            self.start_travel(source, target);
        }
        if self.page.is_away(target) {
            self.restore(target);
        }
        self.page.focus(target);
        self.sync_focus();
    }
}
