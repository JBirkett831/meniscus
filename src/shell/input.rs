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
    /// Pointer buttons currently held down.
    buttons: HashSet<u32>,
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
        self.refresh_pointer_focus(time);
    }

    /// Tell Smithay (and so the apps) what is under the pointer right now.
    /// Needed whenever windows move, appear or vanish under a still pointer,
    /// or clicks would go to whatever was there before.
    pub fn refresh_pointer_focus(&mut self, time: u32) {
        if self.input.drag.is_some() {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let pos = self.input.pointer;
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
        if pressed {
            self.input.buttons.insert(button);
        } else {
            self.input.buttons.remove(&button);
        }

        // While a window is being moved, no button reaches any app; letting
        // go of the left button ends the move.
        if self.input.drag.is_some() {
            if !pressed && button == BTN_LEFT {
                self.input.drag = None;
                self.refresh_pointer_focus(time);
            }
            return;
        }

        if pressed && !pointer.is_grabbed() {
            // Windows may have moved or appeared since the pointer last moved.
            self.refresh_pointer_focus(time);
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
        let serial = SERIAL_COUNTER.next_serial();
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

    /// meniscus lost the keyboard and pointer to its host (e.g. Alt+Tab in
    /// Plasma). The host won't tell us about keys and buttons let go while
    /// we're away, so let go of everything now; otherwise Alt would stay
    /// "held" and every click would become a move.
    pub fn release_all_input(&mut self, time: u32) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            for code in keyboard.pressed_keys() {
                self.key(code, false, time);
            }
        }
        self.input.swallowed.clear();
        self.input.drag = None;
        let buttons: Vec<u32> = self.input.buttons.iter().copied().collect();
        for button in buttons {
            self.pointer_button(button, false, time);
        }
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
