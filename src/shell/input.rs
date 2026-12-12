//! Keyboard and pointer input. Backends turn their own events into calls to
//! these methods, so the rules live in one place and tests can drive them.

use std::collections::HashSet;

use smithay::{
    backend::input::{AxisRelativeDirection, ButtonState, KeyState},
    input::{
        keyboard::{FilterResult, KeyboardTarget, Keycode},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

use super::MeniscusState;
use crate::model::{
    Region, WindowId, WireKind,
    bindings::{Action, Mods},
};

/// Below this content width a drop resizes from anywhere: there's no app
/// left to scroll.
pub const TINY_DROP: f64 = 48.0;
/// Trackpad scroll distance (logical px) that counts as one notch.
pub const PX_PER_NOTCH: f64 = 15.0;

/// Scroll notches as an app sees them: positive scrolls the content down.
pub fn scroll_notches(frame: &AxisFrame) -> f64 {
    let (h, v) = frame.axis;
    let amount = if v != 0.0 { v } else { h };
    match frame.v120 {
        Some((h120, v120)) if v120 != 0 || h120 != 0 => {
            let v = if v120 != 0 { v120 } else { h120 };
            v as f64 / 120.0
        }
        _ => amount / PX_PER_NOTCH,
    }
}

/// How many notches to grow (positive) or shrink (negative) a drop: the
/// fingers (or wheel) moving up or away grow it, down shrinks it, whether or
/// not the device scrolls "naturally".
pub fn resize_notches(frame: &AxisFrame) -> f64 {
    let vertical = frame.axis.1 != 0.0 || frame.v120.is_some_and(|(_, v120)| v120 != 0);
    let direction = if vertical {
        frame.relative_direction.1
    } else {
        frame.relative_direction.0
    };
    let notches = scroll_notches(frame);
    match direction {
        AxisRelativeDirection::Inverted => notches,
        AxisRelativeDirection::Identical => -notches,
    }
}

/// What a key press turned out to be.
enum KeyOutcome {
    Action(Action),
    /// A shortcut pressed on the wheel: for every drop wired to it.
    Wheel(Action),
    /// A key for the open ring: its keysym and the character it types.
    Ring(u32, Option<char>),
    /// Switch to text console N.
    SwitchVt(i32),
    /// The power key, while meniscus is the session: sleep.
    Sleep,
    /// A media key: run its command.
    Media(&'static [&'static str]),
    /// Mod+C / Mod+V: send the app Ctrl+C / Ctrl+V instead.
    Clipboard(Keycode),
    /// Print / Alt+Print.
    Screenshot(crate::model::screenshot::Shot),
    /// A key for the login screen (`None`: one it ignores).
    Greeter(Option<crate::model::greeter::flow::Key>),
}

/// What a key means on the login screen.
/// A key on the login screen. With Ctrl or Logo held a letter is a
/// shortcut, not text, so it types nothing.
fn login_key(
    sym: smithay::input::keyboard::Keysym,
    mods: Mods,
) -> Option<crate::model::greeter::flow::Key> {
    use crate::model::greeter::flow::Key;
    use smithay::input::keyboard::keysyms as k;
    Some(match sym.raw() {
        k::KEY_Return | k::KEY_KP_Enter => Key::Enter,
        k::KEY_Escape => Key::Escape,
        k::KEY_BackSpace => Key::Backspace,
        k::KEY_Left => Key::Left,
        k::KEY_Right => Key::Right,
        k::KEY_Tab => Key::Tab,
        _ if mods.ctrl || mods.logo => return None,
        _ => Key::Char(sym.key_char().filter(|c| !c.is_control())?),
    })
}

/// Run a media key's command in the background. It isn't an app, so it
/// gets no drop, no wire and no launch.
fn run_media(argv: &'static [&'static str]) {
    let (program, args) = argv.split_first().expect("media command is never empty");
    tracing::debug!(?argv, "media key");
    match std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(err) => tracing::warn!(program, %err, "media key: could not run"),
    }
}

/// The shortcuts that, pressed on the wheel, act on all its drops.
fn for_wheel(action: Action) -> bool {
    matches!(
        action,
        Action::PutAway | Action::CloseFocused | Action::TogglePuddle
    )
}

/// XF86PowerOff, the power key (the Touch ID key on a Mac).
const POWER_KEY: u32 = 0x1008_FF2A;

/// The left mouse button (Linux input event code BTN_LEFT).
pub const BTN_LEFT: u32 = 0x110;

#[derive(Debug, Default)]
pub(crate) struct InputState {
    pub pointer: Point<f64, Logical>,
    /// Where the input device last put the pointer (it differs from
    /// `pointer` while an app locks or confines it).
    pub raw_pointer: Point<f64, Logical>,
    /// A window being moved with Mod+drag.
    drag: Option<WindowId>,
    /// A wire being drawn by hand, from this window to the pointer.
    pub wiring: Option<WindowId>,
    /// Keys whose press was a meniscus shortcut; their release is kept from apps too.
    swallowed: HashSet<u32>,
    /// Pointer buttons currently held down.
    buttons: HashSet<u32>,
    /// Buttons whose press only focused a drop; their release stays hidden too.
    focus_only: HashSet<u32>,
    /// The drop a scroll is resizing and when it last moved (ms). Until
    /// the scroll pauses, it keeps resizing that drop, even when the
    /// shrinking ring leaves the pointer over another one.
    resizing: Option<(WindowId, u32)>,
}

/// A pause this long (ms) in scrolling ends a resize.
const RESIZE_GESTURE_GAP: u32 = 300;

impl MeniscusState {
    pub fn pointer_location(&self) -> Point<f64, Logical> {
        self.input.pointer
    }

    /// Where the input device last put the pointer (relative mice add to it).
    pub fn raw_pointer_location(&self) -> Point<f64, Logical> {
        self.input.raw_pointer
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
        self.user_active();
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
        let outcome = keyboard
            .input::<Option<KeyOutcome>, _>(self, keycode, state, serial, time, |me, m, keysym| {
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
                // Ctrl+Alt+F1…F12 switch consoles, always (even locked).
                if let Some(vt) = crate::backend::tty::vt_for_keysym(keysym.modified_sym().raw())
                    && me.vt_switch.is_some()
                {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(KeyOutcome::SwitchVt(vt)));
                }
                // The power key sleeps, even locked, but only when meniscus
                // is the session or the login screen holding logind's
                // power-key lock.
                if keysym.modified_sym().raw() == POWER_KEY
                    && (me.session.is_some() || me.greeter_holds_power_key())
                {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(KeyOutcome::Sleep));
                }
                // Media keys work everywhere, the lock screen included.
                if let Some(argv) =
                    crate::model::bindings::media_command(keysym.modified_sym().raw())
                {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(KeyOutcome::Media(argv)));
                }
                // The login screen takes every other key; no app gets any.
                if me.greeter.is_some() {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(KeyOutcome::Greeter(login_key(
                        keysym.modified_sym(),
                        mods,
                    ))));
                }
                // Locked: every key is the lock screen's, no shortcut works.
                if me.is_locked() {
                    return FilterResult::Forward;
                }
                // Print / Alt+Print, matched on the key itself (with Alt
                // held, xkb reports Print as Sys_Req).
                if let Some(shot) = keysym
                    .raw_syms()
                    .first()
                    .and_then(|sym| crate::model::bindings::screenshot_key(mods, sym.raw()))
                {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(KeyOutcome::Screenshot(shot)));
                }
                let sym = keysym.modified_sym();
                // Mod+Shift+3/4 (the Mac's screenshot keys): with Shift held
                // xkb reports the shifted symbol (`#`, `$`, or whatever the
                // layout puts there), so also try the key's unshifted one.
                let action = bindings.action(mods, sym.raw()).or_else(|| {
                    keysym
                        .raw_latin_sym_or_raw_current_sym()
                        .and_then(|unshifted| bindings.action(mods, unshifted.raw()))
                        .filter(|a| matches!(a, Action::Screenshot(_)))
                });
                // While the ring is open every key is the ring's; only
                // toggling it and quitting still work as shortcuts.
                if me.launcher.is_some() {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(match action {
                        Some(a @ (Action::ToggleRing | Action::Quit | Action::Screenshot(_))) => {
                            KeyOutcome::Action(a)
                        }
                        Some(a) if for_wheel(a) => KeyOutcome::Wheel(a),
                        _ => KeyOutcome::Ring(sym.raw(), sym.key_char()),
                    }));
                }
                // With the pointer on the wheel, a shortcut for a drop is
                // for every drop wired to the wheel.
                if let Some(a) = action.filter(|&a| for_wheel(a))
                    && me.pointer_on_wheel()
                {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(KeyOutcome::Wheel(a)));
                }
                // Mod+C / Mod+V / Mod+A: copy, paste, select all, like on a Mac.
                if action.is_none()
                    && !mods.shift
                    && bindings.modifier_held(mods)
                    && crate::model::bindings::is_clipboard_key(sym.raw())
                {
                    me.input.swallowed.insert(raw);
                    return FilterResult::Intercept(Some(KeyOutcome::Clipboard(keycode)));
                }
                match action {
                    Some(action) => {
                        me.input.swallowed.insert(raw);
                        FilterResult::Intercept(Some(KeyOutcome::Action(action)))
                    }
                    None => FilterResult::Forward,
                }
            })
            .flatten();
        match outcome {
            Some(KeyOutcome::Action(action)) => self.run_action(action),
            Some(KeyOutcome::Wheel(action)) => self.run_wheel_action(action),
            Some(KeyOutcome::Ring(sym, text)) => self.ring_key(sym, text),
            Some(KeyOutcome::SwitchVt(vt)) => {
                self.release_all_input(time);
                if let Some(switch) = self.vt_switch.as_mut() {
                    switch(vt);
                }
            }
            Some(KeyOutcome::Media(argv)) => run_media(argv),
            Some(KeyOutcome::Clipboard(keycode)) => self.send_as_ctrl(keycode, time),
            Some(KeyOutcome::Screenshot(shot)) => self.take_screenshot(shot),
            Some(KeyOutcome::Greeter(Some(k))) => self.greeter_key(k),
            Some(KeyOutcome::Greeter(None)) => {}
            Some(KeyOutcome::Sleep) => {
                tracing::info!("power key: going to sleep");
                // Off the main loop: systemctl waits on logind.
                std::thread::spawn(|| {
                    if let Err(err) = std::process::Command::new("systemctl")
                        .arg("suspend")
                        .stdin(std::process::Stdio::null())
                        .status()
                    {
                        tracing::warn!(%err, "could not sleep");
                    }
                });
            }
            None => {}
        }
    }

    /// Send the focused app a tap of `keycode` with Ctrl (Ctrl+Shift in a
    /// terminal) held in place of the meniscus modifier, then put the real
    /// modifiers back.
    fn send_as_ctrl(&mut self, keycode: Keycode, time: u32) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let Some(focus) = keyboard.current_focus() else {
            return;
        };
        let terminal = with_states(&focus, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok().and_then(|d| d.app_id.clone()))
        })
        .is_some_and(|id| crate::model::bindings::is_terminal(&id));
        let real = keyboard.modifier_state();
        let mut fake = real;
        // xkb's real modifiers have fixed bits: Shift 0, Control 2,
        // Mod1 (Alt) 3, Mod4 (Super) 6.
        let (shift, ctrl, alt, logo) = (1 << 0, 1 << 2, 1 << 3, 1 << 6);
        fake.serialized.depressed &= !(alt | logo);
        fake.serialized.depressed |= ctrl | if terminal { shift } else { 0 };
        fake.alt = false;
        fake.logo = false;
        fake.ctrl = true;
        fake.shift = terminal;
        let seat = self.seat.clone();
        focus.modifiers(&seat, self, fake, SERIAL_COUNTER.next_serial());
        for state in [KeyState::Pressed, KeyState::Released] {
            keyboard.input_forward(
                self,
                keycode,
                state,
                SERIAL_COUNTER.next_serial(),
                time,
                false,
            );
        }
        focus.modifiers(&seat, self, real, SERIAL_COUNTER.next_serial());
    }

    pub fn run_action(&mut self, action: Action) {
        tracing::debug!(?action, "shortcut");
        match action {
            Action::SpawnTerminal => {
                let _ = self.spawn(&[crate::model::desktop::terminal_here()]);
            }
            Action::CloseFocused => self.close_focused(),
            Action::TogglePuddle => {
                if let Some(id) = self.desk.focused() {
                    self.desk.toggle_puddle(id);
                    self.needs_redraw = true;
                    let time = self.now_ms();
                    self.refresh_pointer_focus(time);
                }
            }
            Action::PutAway => {
                if let Some(id) = self.desk.focused() {
                    self.put_away(id);
                }
            }
            Action::ToggleRing => self.toggle_ring(),
            Action::Focus(dir) => {
                if self.layer_focus.take().is_some() {
                    self.sync_focus();
                }
                if let Some(next) = self.desk.focused().and_then(|f| self.desk.nearest(f, dir)) {
                    self.desk.focus(next);
                    self.sync_focus();
                    let time = self.now_ms();
                    self.refresh_pointer_focus(time);
                }
            }
            Action::ReopenClosed => self.reopen_closed(),
            Action::OpenSettings => self.open_settings(),
            Action::Quit => self.quit(),
            Action::Screenshot(shot) => self.take_screenshot(shot),
        }
    }

    /// Whether the pointer is on the wheel in the bottom-left corner.
    pub(crate) fn pointer_on_wheel(&self) -> bool {
        let p = crate::model::Point::new(self.input.pointer.x, self.input.pointer.y);
        crate::model::ring::in_corner(p, self.desk.primary_size())
    }

    /// A shortcut pressed on the wheel: it acts on every drop wired to the
    /// wheel at once. Putting away puts them all away, or, when they are
    /// all beads already, brings them all back.
    pub fn run_wheel_action(&mut self, action: Action) {
        self.close_ring();
        let group = self.desk.on_wheel();
        if group.is_empty() {
            return self.run_action(action);
        }
        tracing::info!(?action, drops = group.len(), "shortcut on the wheel");
        match action {
            Action::PutAway => {
                let shown: Vec<WindowId> = group
                    .iter()
                    .copied()
                    .filter(|&id| !self.desk.is_away(id))
                    .collect();
                // All at once, so each bead's place on the wheel's arc is
                // known before any starts moving.
                if shown.is_empty() {
                    let from: Vec<_> = group
                        .iter()
                        .map(|&id| (id, self.desk.bead_position(id)))
                        .collect();
                    for (id, from) in from {
                        if self.desk.restore(id) {
                            self.start_restore(id, from);
                            self.set_suspended(id, false);
                        }
                    }
                } else {
                    let drops: Vec<_> = shown
                        .into_iter()
                        .filter_map(|id| Some((id, self.desk.drop(id)?)))
                        .collect();
                    let drops: Vec<_> = drops
                        .into_iter()
                        .filter(|&(id, _)| self.desk.put_away(id))
                        .collect();
                    for (id, drop) in drops {
                        self.start_put_away(id, drop);
                        self.set_suspended(id, true);
                    }
                }
                self.needs_redraw = true;
                self.sync_focus();
                let time = self.now_ms();
                self.refresh_pointer_focus(time);
            }
            Action::CloseFocused => {
                for id in group {
                    if let Some(toplevel) = self.window(id).and_then(|w| w.toplevel()) {
                        toplevel.send_close();
                    }
                }
            }
            Action::TogglePuddle => {
                for id in group {
                    if !self.desk.is_away(id) {
                        self.desk.toggle_puddle(id);
                    }
                }
                self.needs_redraw = true;
                let time = self.now_ms();
                self.refresh_pointer_focus(time);
            }
            other => self.run_action(other),
        }
    }

    /// Drop any move or wire being made (the screen just locked).
    pub(crate) fn cancel_gestures(&mut self) {
        self.input.drag = None;
        self.input.wiring = None;
    }

    /// The pointer moved to `pos` on the page.
    pub fn pointer_motion(&mut self, pos: Point<f64, Logical>, time: u32) {
        self.user_active();
        // Kept on a monitor (gaps between monitors of different heights too).
        let kept = self
            .desk
            .clamp_point(crate::model::Point::new(pos.x, pos.y));
        let pos: Point<f64, Logical> = (kept.x, kept.y).into();
        // The login screen: no apps, only its beads.
        if self.greeter.is_some() {
            self.input.raw_pointer = pos;
            self.input.pointer = pos;
            self.greeter_motion(kept);
            return;
        }
        // How far the device moved, whatever the pointer may do.
        let moved = pos - self.input.raw_pointer;
        self.input.raw_pointer = pos;
        if self.input.drag.is_none() && self.input.wiring.is_none() {
            // Apps that asked for raw motion (Blender, games) get it.
            if let Some(pointer) = self.seat.get_pointer() {
                let focus = self.surface_under(self.input.pointer);
                // In the app's own space, like every pointer position.
                let scale = self
                    .pointer_target(focus.as_ref().map(|(s, _)| s))
                    .and_then(|s| self.view_of_surface(&s))
                    .map_or(1.0, |(_, scale)| scale);
                let moved = Point::from((moved.x / scale, moved.y / scale));
                pointer.relative_motion(
                    self,
                    focus,
                    &smithay::input::pointer::RelativeMotionEvent {
                        delta: moved,
                        delta_unaccel: moved,
                        utime: time as u64 * 1000,
                    },
                );
                pointer.frame(self);
            }
            // An app that locked the pointer keeps it where it is.
            if self.pointer_locked() {
                return;
            }
        }
        let pos = if self.input.drag.is_none() && self.input.wiring.is_none() {
            self.confine(pos)
        } else {
            pos
        };
        let delta = pos - self.input.pointer;
        self.input.pointer = pos;
        // On a real screen we draw the cursor ourselves: every move is a frame.
        if self.draw_cursor && delta != Point::from((0.0, 0.0)) {
            self.needs_redraw = true;
        }

        if let Some(id) = self.input.drag {
            self.desk.move_by(id, delta.x, delta.y);
            self.needs_redraw = true;
            return;
        }
        if self.input.wiring.is_some() {
            // The wire being drawn follows the pointer.
            self.needs_redraw = true;
            return;
        }
        if self.launcher.is_some() {
            self.ring_motion();
        }
        self.update_bead_hover();
        self.refresh_pointer_focus(time);
    }

    /// Note the put-away bead under the pointer (Settings' corner bead
    /// aside), so its app's name is drawn above it.
    pub(crate) fn update_bead_hover(&mut self) {
        let p = self.input.pointer;
        let p = crate::model::Point::new(p.x, p.y);
        let under = (self.launcher.is_none() && !self.desk.covered_at(p))
            .then_some(p)
            .and_then(|p| self.desk.bead_at(p))
            .filter(|&id| !self.desk.is_settings(id));
        if under == self.bead_hover.as_ref().map(|(id, _)| *id) {
            return;
        }
        self.bead_hover = under.map(|id| (id, self.app_name(id)));
        self.needs_redraw = true;
    }

    /// Tell Smithay (and so the apps) what is under the pointer right now.
    /// Needed whenever windows move, appear or vanish under a still pointer,
    /// or clicks would go to whatever was there before.
    pub fn refresh_pointer_focus(&mut self, time: u32) {
        if self.input.drag.is_some() || self.input.wiring.is_some() {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let pos = self.input.pointer;
        let under = self.surface_under(pos);
        // An app's pointer lock or confinement starts when the pointer is over it.
        if let Some((surface, _)) = &under {
            self.activate_constraint(surface);
        }
        let location = self.app_location(pos, under.as_ref().map(|(s, _)| s));
        let serial = SERIAL_COUNTER.next_serial();
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location,
                serial,
                time,
            },
        );
        pointer.frame(self);
    }

    /// The surface pointer motion goes to: the one a held button was
    /// pressed on (Smithay keeps it until release), else `under`.
    fn pointer_target(
        &self,
        under: Option<&smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    ) -> Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
        self.seat
            .get_pointer()
            .filter(|p| p.is_grabbed() && !self.input.buttons.is_empty())
            .and_then(|p| p.current_focus())
            .or_else(|| under.cloned())
    }

    /// The pointer at `pos` as the app that gets it sees it: in the space of
    /// its window, which is drawn scaled into its drop (see `model::view`).
    /// Every surface of a window (subsurfaces and menus too) shares that
    /// space, so Smithay's "position minus surface position" is right for
    /// all of them. While a button is held, Smithay keeps sending motion to
    /// the surface it was pressed on, so that window's space is used.
    pub(crate) fn app_location(
        &self,
        pos: Point<f64, Logical>,
        under: Option<&smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    ) -> Point<f64, Logical> {
        match self
            .pointer_target(under)
            .and_then(|s| self.view_of_surface(&s))
        {
            Some((origin, scale)) => super::to_spoint(crate::model::view::to_app(
                super::from_spoint(pos),
                origin,
                scale,
            )),
            None => pos,
        }
    }

    /// A pointer button was pressed or released.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        self.user_active();
        self.input.resizing = None;
        // The login screen: a left click picks a bead.
        if self.greeter.is_some() {
            if pressed && button == BTN_LEFT {
                let p = self.input.pointer;
                self.greeter_click(crate::model::Point::new(p.x, p.y));
            }
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        // Locked: buttons go straight to the lock screen (if under the pointer).
        if self.is_locked() {
            self.input.drag = None;
            self.input.wiring = None;
            let serial = SERIAL_COUNTER.next_serial();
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
            return;
        }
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
        // Drawing a wire: letting go over another drop links the two.
        if let Some(from) = self.input.wiring {
            if !pressed && button == BTN_LEFT {
                self.input.wiring = None;
                self.input.focus_only.remove(&button);
                let over = crate::model::Point::new(self.input.pointer.x, self.input.pointer.y);
                let to = if self.pointer_on_wheel() {
                    Some(WindowId::WHEEL)
                } else {
                    self.desk.window_at(over)
                };
                if let Some(to) = to {
                    if self.desk.link(from, to, WireKind::Manual) {
                        tracing::info!(?from, ?to, "wired by hand");
                    } else {
                        tracing::info!(?from, ?to, "no wire: same drop or already wired");
                    }
                } else {
                    tracing::info!(?from, "no wire: let go over the page");
                }
                self.needs_redraw = true;
                self.refresh_pointer_focus(time);
            }
            return;
        }

        // While the ring is open, every button is the ring's.
        if self.launcher.is_some() {
            if pressed {
                self.input.focus_only.insert(button);
            }
            self.ring_button(button, pressed);
            if !pressed {
                self.input.focus_only.remove(&button);
            }
            return;
        }

        if pressed && !pointer.is_grabbed() {
            // Windows may have moved or appeared since the pointer last moved.
            self.refresh_pointer_focus(time);
            // A click on a bead brings its drop back.
            let p = crate::model::Point::new(self.input.pointer.x, self.input.pointer.y);
            // Shift+Mod+drag from anywhere in a drop (or from the wheel)
            // draws a wire; it becomes one if let go over another drop or
            // the wheel.
            let mods = self.mods();
            if button == BTN_LEFT && mods.shift && self.bindings.modifier_held(mods) {
                let from = if self.pointer_on_wheel() {
                    Some(WindowId::WHEEL)
                } else {
                    self.desk.window_at(p)
                };
                if let Some(from) = from {
                    tracing::info!(?from, "drawing a wire (Shift+Mod)");
                    if from != WindowId::WHEEL {
                        self.desk.focus(from);
                        self.sync_focus();
                    }
                    self.input.wiring = Some(from);
                    self.input.focus_only.insert(button);
                    return;
                }
            }
            // A click in the bottom-left corner (not on an app) opens the ring.
            if button == BTN_LEFT
                && crate::model::ring::in_corner(p, self.desk.primary_size())
                && self
                    .hit(self.input.pointer)
                    .is_none_or(|h| h.surface.is_none())
            {
                self.input.focus_only.insert(button);
                self.open_ring();
                return;
            }
            // The Settings bead in the bottom-right corner (not under an app
            // or a notification or panel).
            if self.desk.corner_bead_at(p)
                && !self.desk.covered_at(p)
                && self
                    .hit(self.input.pointer)
                    .is_none_or(|h| h.surface.is_none())
                && self
                    .layer_surface_under(self.input.pointer, &super::layers::ABOVE)
                    .is_none()
            {
                if button == BTN_LEFT {
                    self.open_settings();
                }
                self.input.focus_only.insert(button);
                return;
            }
            if let Some(bead) = self.desk.bead_at(p).filter(|_| !self.desk.covered_at(p)) {
                if button == BTN_LEFT {
                    self.restore(bead);
                }
                self.input.focus_only.insert(button);
                return;
            }
            // Mod+click on a wire, out on the page, cuts it.
            if button == BTN_LEFT
                && self.bindings.modifier_held(self.mods())
                && self.hit(self.input.pointer).is_none()
            {
                let p = crate::model::Point::new(self.input.pointer.x, self.input.pointer.y);
                if let Some((a, b)) = self.desk.wire_at(p) {
                    self.desk.cut(a, b);
                    tracing::info!(?a, ?b, "wire cut");
                    self.needs_redraw = true;
                }
                self.input.focus_only.insert(button);
                return;
            }
            // A click on a notification (or other layer above the drops).
            if let Some((_, _, layer)) =
                self.layer_surface_under(self.input.pointer, &super::layers::ABOVE)
            {
                self.click_layer(&layer);
            } else if let Some(hit) = self.hit(self.input.pointer) {
                let id = hit.id;
                if self.layer_focus.take().is_some() {
                    self.sync_focus();
                }
                if button == BTN_LEFT
                    && (self.bindings.modifier_held(self.mods()) || self.desk.is_gadget(id))
                {
                    // (A gadget moves on a plain drag; the app never sees it.)
                    self.desk.focus(id);
                    self.sync_focus();
                    self.input.drag = Some(id);
                    return;
                }
                if self.desk.focused() != Some(id)
                    || self.desk.windows_bottom_to_top().last() != Some(&id)
                {
                    self.desk.focus(id);
                    self.sync_focus();
                }
                // A left press on the water starts drawing a wire (it only
                // becomes one if released over another drop).
                if button == BTN_LEFT && hit.region == Region::Water {
                    tracing::info!(from = ?id, "drawing a wire");
                    self.input.wiring = Some(id);
                    self.input.focus_only.insert(button);
                    return;
                }
                // Other clicks on the water only focus the drop.
                if hit.surface.is_none() {
                    self.input.focus_only.insert(button);
                    return;
                }
            }
        }
        if !pressed && self.input.focus_only.remove(&button) {
            return;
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
        self.input.wiring = None;
        self.input.resizing = None;
        self.input.focus_only.clear();
        let buttons: Vec<u32> = self.input.buttons.iter().copied().collect();
        for button in buttons {
            self.pointer_button(button, false, time);
        }
    }

    /// Scrolling: over the water ring (or anywhere with Mod held, or over a
    /// drop too small to use) it resizes the drop; otherwise it goes to the app.
    pub fn pointer_axis(&mut self, frame: AxisFrame) {
        self.user_active();
        // The login screen does nothing with scrolling.
        if self.greeter.is_some() {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if self.is_locked() {
            pointer.axis(self, frame);
            pointer.frame(self);
            return;
        }
        // While the ring is open, scrolling turns it; nothing reaches apps.
        if self.launcher.is_some() {
            self.ring_scroll(scroll_notches(&frame));
            return;
        }
        // A resize under way keeps going on the same drop.
        if let Some((id, last)) = self.input.resizing
            && frame.time.wrapping_sub(last) < RESIZE_GESTURE_GAP
            && self.desk.drop(id).is_some()
        {
            self.resize_scroll(id, &frame);
            return;
        }
        self.input.resizing = None;
        if !pointer.is_grabbed()
            && let Some(hit) = self.hit(self.input.pointer)
        {
            let tiny = self
                .desk
                .drop(hit.id)
                .is_some_and(|d| d.content.w < TINY_DROP);
            let resize = hit.region == Region::Water
                || hit.surface.is_none()
                || tiny
                || self.bindings.modifier_held(self.mods());
            if resize {
                self.resize_scroll(hit.id, &frame);
                return;
            }
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    fn resize_scroll(&mut self, id: WindowId, frame: &AxisFrame) {
        self.input.resizing = Some((id, frame.time));
        let notches = resize_notches(frame);
        if notches != 0.0 {
            self.desk.resize_by_notches(id, notches);
            self.needs_redraw = true;
            self.refresh_pointer_focus(frame.time);
        }
    }
}

#[cfg(test)]
mod tests {
    use smithay::backend::input::{Axis, AxisRelativeDirection, AxisSource};
    use smithay::input::pointer::AxisFrame;

    use super::{resize_notches, scroll_notches};

    fn finger(value: f64, direction: AxisRelativeDirection) -> AxisFrame {
        AxisFrame::new(0)
            .source(AxisSource::Finger)
            .relative_direction(Axis::Vertical, direction)
            .value(Axis::Vertical, value)
    }

    #[test]
    fn fingers_up_grow_and_down_shrink_with_natural_scrolling() {
        // Natural scrolling: fingers moving up scroll the content down (+).
        let up = finger(15.0, AxisRelativeDirection::Inverted);
        assert_eq!(resize_notches(&up), 1.0);
        let down = finger(-15.0, AxisRelativeDirection::Inverted);
        assert_eq!(resize_notches(&down), -1.0);
    }

    #[test]
    fn fingers_up_grow_and_down_shrink_with_traditional_scrolling() {
        // Natural scrolling off: fingers moving up scroll the content up (-).
        let up = finger(-15.0, AxisRelativeDirection::Identical);
        assert_eq!(resize_notches(&up), 1.0);
        let down = finger(15.0, AxisRelativeDirection::Identical);
        assert_eq!(resize_notches(&down), -1.0);
    }

    #[test]
    fn wheel_up_grows_and_down_shrinks() {
        let up = AxisFrame::new(0)
            .source(AxisSource::Wheel)
            .value(Axis::Vertical, -15.0)
            .v120(Axis::Vertical, -120);
        assert_eq!(resize_notches(&up), 1.0);
        assert_eq!(scroll_notches(&up), -1.0, "the content scrolls up");
    }
}
