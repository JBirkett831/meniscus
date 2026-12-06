//! The lock screen (ext-session-lock) and idle (ext-idle-notify, idle
//! inhibit).
//!
//! While locked, only the lock client's surface is drawn and it gets all
//! input: no app is drawn or hears anything, and meniscus's own shortcuts
//! are off. If the lock client dies the screen stays locked and black; only
//! an unlock from a lock client ends it.

use std::collections::HashSet;

use smithay::{
    delegate_idle_inhibit, delegate_idle_notify, delegate_session_lock,
    reexports::wayland_server::{
        Resource,
        protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    },
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
    },
};

use super::MeniscusState;

/// Whether the screen is locked, and the lock client's surface if it has one.
#[derive(Debug, Default)]
pub enum Lock {
    #[default]
    Unlocked,
    Locked(Option<LockSurface>),
}

impl MeniscusState {
    pub fn is_locked(&self) -> bool {
        matches!(self.lock, Lock::Locked(_))
    }

    /// The lock client's surface, if locked and it is still there.
    pub fn lock_surface(&self) -> Option<&LockSurface> {
        match &self.lock {
            Lock::Locked(Some(s)) if s.wl_surface().is_alive() => Some(s),
            _ => None,
        }
    }

    /// Any input at all: the user is here.
    pub(crate) fn user_active(&mut self) {
        self.idle_notifier_state.notify_activity(&self.seat);
    }

    /// Something (a video) asks for the screen to stay awake, or stops.
    fn update_inhibit(&mut self) {
        self.inhibitors.retain(|s| s.is_alive());
        let inhibited = !self.inhibitors.is_empty();
        self.idle_notifier_state.set_is_inhibited(inhibited);
    }
}

impl SessionLockHandler for MeniscusState {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        tracing::info!("locking");
        self.close_ring();
        self.cancel_gestures();
        self.lock = Lock::Locked(None);
        // From the next frame nothing but the lock is drawn.
        confirmation.lock();
        self.sync_focus();
        self.needs_redraw = true;
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }

    fn unlock(&mut self) {
        tracing::info!("unlocked");
        self.lock = Lock::Unlocked;
        self.sync_focus();
        self.needs_redraw = true;
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }

    fn new_surface(&mut self, surface: LockSurface, _output: WlOutput) {
        if !self.is_locked() {
            return;
        }
        let size = self
            .output
            .current_mode()
            .map(|m| m.size)
            .unwrap_or_default();
        let scale = self.output.current_scale().fractional_scale();
        let logical = size.to_f64().to_logical(scale).to_i32_round::<i32>();
        surface.with_pending_state(|s| {
            s.size = Some((logical.w.max(1) as u32, logical.h.max(1) as u32).into());
        });
        surface.send_configure();
        self.output.enter(surface.wl_surface());
        self.lock = Lock::Locked(Some(surface));
        self.sync_focus();
        self.needs_redraw = true;
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }
}

impl IdleNotifierHandler for MeniscusState {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}

impl IdleInhibitHandler for MeniscusState {
    fn inhibit(&mut self, surface: WlSurface) {
        self.inhibitors.insert(surface);
        self.update_inhibit();
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibitors.remove(&surface);
        self.update_inhibit();
    }
}

delegate_session_lock!(MeniscusState);
delegate_idle_notify!(MeniscusState);
delegate_idle_inhibit!(MeniscusState);

/// Surfaces keeping the screen awake.
pub type Inhibitors = HashSet<WlSurface>;
