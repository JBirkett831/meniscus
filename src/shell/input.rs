//! Keyboard and pointer input. Backends turn their own events into calls to
//! these methods, so the rules live in one place and tests can drive them.

use std::collections::HashSet;

use smithay::{
    backend::input::{ButtonState, KeyState},
    input::{
        keyboard::{FilterResult, Keycode},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};

use super::MeniscusState;
use crate::model::{
    WindowId,
    bindings::{Action, Mods},
};

/// The left mouse button (Linux input event code BTN_LEFT).
pub const BTN_LEFT: u32 = 0x110;

#[derive(Debug, Default)]
pub(crate) struct InputState {
    pub pointer: Point<f64, Logical>,
    /// A window being moved with Mod+drag.
    drag: Option<WindowId>,
    /// Keys whose press was a meniscus shortcut; their release is kept from apps too.
    swallowed: HashSet<u32>,
}

impl MeniscusState {
    pub fn pointer_location(&self) -> Point<f64, Logical> {
        self.input.pointer
    }

    fn mods(&self) -> Mods {
        let m = self
            .seat
            .get_keyboard()
            .map(|k| k.modifier_state())
            .unwrap_or_default();
        Mods {
            alt: m.alt,
            ctrl: m.ctrl,
            shift: m.shift,
            logo: m.logo,
        }
    }

    /// A key was pressed or released. Shortcuts are handled here; every other
    /// key goes to the focused app.
    pub fn key(&mut self, keycode: Keycode, pressed: bool, time: u32) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let bindings = self.bindings;
        let serial = SERIAL_COUNTER.next_serial();
        let state = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        let raw = keycode.raw();
        let action = keyboard
            .input::<Option<Action>, _>(self, keycode, state, serial, time, |me, m, keysym| {
                if !pressed {
                    return if me.input.swallowed.remove(&raw) {
                        FilterResult::Intercept(None)
                    } else {
                        FilterResult::Forward
                    };
                }
                let mods = Mods {
                    alt: m.alt,
                    ctrl: m.ctrl,
                    shift: m.shift,
                    logo: m.logo,
                };
                match bindings.action(mods, keysym.modified_sym().raw()) {
                    Some(action) => {
                        me.input.swallowed.insert(raw);
                        FilterResult::Intercept(Some(action))
                    }
                    None => FilterResult::Forward,
                }
            })
            .flatten();
        if let Some(action) = action {
            self.run_action(action);
        }
    }

    pub fn run_action(&mut self, action: Action) {
        tracing::debug!(?action, "shortcut");
        match action {
            Action::SpawnTerminal => self.spawn(&["kitty".to_string()]),
            Action::CloseFocused => self.close_focused(),
            Action::Quit => self.quit(),
        }
    }

    /// The pointer moved to `pos` on the page.
    pub fn pointer_motion(&mut self, pos: Point<f64, Logical>, time: u32) {
        let page = self.page.size();
        let pos: Point<f64, Logical> = (pos.x.clamp(0.0, page.w), pos.y.clamp(0.0, page.h)).into();
        let delta = pos - self.input.pointer;
        self.input.pointer = pos;

        if let Some(id) = self.input.drag {
            self.page.move_by(id, delta.x, delta.y);
            self.needs_redraw = true;
            return;
        }

        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let under = self.surface_under(pos).map(|(s, loc, _)| (s, loc));
        let serial = SERIAL_COUNTER.next_serial();
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location: pos,
                serial,
                time,
            },
        );
        pointer.frame(self);
    }

    /// A pointer button was pressed or released.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();

        if !pressed && self.input.drag.take().is_some() && button == BTN_LEFT {
            return; // end of a Mod+drag: the app never saw the press either
        }

        if pressed && !pointer.is_grabbed() {
            let under = self.surface_under(self.input.pointer).map(|(_, _, id)| id);
            if let Some(id) = under {
                if button == BTN_LEFT && self.bindings.modifier_held(self.mods()) {
                    self.page.focus(id);
                    self.sync_focus();
                    self.input.drag = Some(id);
                    return;
                }
                if self.page.focused() != Some(id)
                    || self.page.windows_bottom_to_top().last() != Some(&id)
                {
                    self.page.focus(id);
                    self.sync_focus();
                }
            }
        }

        let state = if pressed {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        };
        pointer.button(
            self,
            &ButtonEvent {
                button,
                state,
                serial,
                time,
            },
        );
        pointer.frame(self);
    }

    /// Scrolling: always goes to the app under the pointer in milestone 1.
    pub fn pointer_axis(&mut self, frame: AxisFrame) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        pointer.axis(self, frame);
        pointer.frame(self);
    }
}
