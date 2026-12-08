//! Key bindings: (modifiers, key) → action.
//!
//! Keys are xkb keysym numbers (plain `u32`), so this file needs no Wayland code.

/// The key that starts every meniscus shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    /// Used when running inside Plasma, which keeps Super for itself.
    Alt,
    /// Used in the real Safyre session.
    Super,
}

/// Which modifier keys are held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub logo: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    SpawnTerminal,
    CloseFocused,
    /// Spread the focused drop into a puddle, or back.
    TogglePuddle,
    /// Put the focused drop away as a bead.
    PutAway,
    /// Open or close the half-ring launcher.
    ToggleRing,
    /// Focus the nearest drop that way.
    Focus(Direction),
    /// Start the most recently closed app again.
    ReopenClosed,
    Quit,
}

pub mod keysym {
    pub const RETURN: u32 = 0xff0d;
    pub const Q: u32 = 0x0071;
    pub const E: u32 = 0x0065;
    pub const F: u32 = 0x0066;
    pub const M: u32 = 0x006d;
    pub const T: u32 = 0x0074;
    pub const C: u32 = 0x0063;
    pub const V: u32 = 0x0076;
    pub const SPACE: u32 = 0x0020;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
}

/// Media keys (volume, brightness, playback; also the Touch Bar's
/// buttons). Each runs a command, with no modifier, even on the lock screen.
pub mod media {
    pub const RAISE_VOLUME: u32 = 0x1008_ff13;
    pub const LOWER_VOLUME: u32 = 0x1008_ff11;
    pub const MUTE: u32 = 0x1008_ff12;
    pub const MIC_MUTE: u32 = 0x1008_ffb2;
    pub const BRIGHTNESS_UP: u32 = 0x1008_ff02;
    pub const BRIGHTNESS_DOWN: u32 = 0x1008_ff03;
    pub const KBD_LIGHT_UP: u32 = 0x1008_ff05;
    pub const KBD_LIGHT_DOWN: u32 = 0x1008_ff06;
    pub const PLAY: u32 = 0x1008_ff14;
    pub const PAUSE: u32 = 0x1008_ff31;
    pub const NEXT: u32 = 0x1008_ff17;
    pub const PREVIOUS: u32 = 0x1008_ff16;
}

/// Mod+C / Mod+V copy and paste, like on a Mac: the key goes to the app as
/// Ctrl+C / Ctrl+V. Returns whether the key is one of them.
pub fn is_clipboard_key(keysym: u32) -> bool {
    matches!(keysym, keysym::C | keysym::V)
}

/// Gadgets: apps whose drops are always round and never wired.
pub fn is_gadget(app_id: &str) -> bool {
    app_id == "safyre-battery"
}

/// Terminals copy and paste with Ctrl+Shift (their Ctrl+C stops the program).
pub fn is_terminal(app_id: &str) -> bool {
    matches!(
        app_id,
        "kitty"
            | "safyre-terminal"
            | "foot"
            | "footclient"
            | "Alacritty"
            | "org.wezfurlong.wezterm"
            | "com.mitchellh.ghostty"
            | "org.gnome.Console"
            | "org.gnome.Ptyxis"
            | "org.gnome.Terminal"
            | "org.kde.konsole"
            | "xterm"
    )
}

/// The command a media key runs, if it is one.
pub fn media_command(keysym: u32) -> Option<&'static [&'static str]> {
    const SINK: &str = "@DEFAULT_AUDIO_SINK@";
    Some(match keysym {
        media::RAISE_VOLUME => &["wpctl", "set-volume", "-l", "1.0", SINK, "5%+"],
        media::LOWER_VOLUME => &["wpctl", "set-volume", SINK, "5%-"],
        media::MUTE => &["wpctl", "set-mute", SINK, "toggle"],
        media::MIC_MUTE => &["wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"],
        media::BRIGHTNESS_UP => &["brightnessctl", "--class=backlight", "set", "+5%"],
        media::BRIGHTNESS_DOWN => &["brightnessctl", "--class=backlight", "set", "5%-"],
        media::KBD_LIGHT_UP => &["brightnessctl", "--device=*kbd_backlight", "set", "+10%"],
        media::KBD_LIGHT_DOWN => &["brightnessctl", "--device=*kbd_backlight", "set", "10%-"],
        media::PLAY | media::PAUSE => &["playerctl", "play-pause"],
        media::NEXT => &["playerctl", "next"],
        media::PREVIOUS => &["playerctl", "previous"],
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct Bindings {
    modifier: Modifier,
}

impl Bindings {
    pub fn new(modifier: Modifier) -> Self {
        Self { modifier }
    }

    pub fn modifier(&self) -> Modifier {
        self.modifier
    }

    /// Is the meniscus modifier held (and is it the only non-Shift modifier)?
    pub fn modifier_held(&self, mods: Mods) -> bool {
        if mods.ctrl {
            return false;
        }
        match self.modifier {
            Modifier::Alt => mods.alt && !mods.logo,
            Modifier::Super => mods.logo && !mods.alt,
        }
    }

    pub fn action(&self, mods: Mods, keysym: u32) -> Option<Action> {
        if !self.modifier_held(mods) {
            return None;
        }
        // With Shift held, xkb reports capital letters; compare in lower case.
        let key = match keysym {
            0x41..=0x5a => keysym + 0x20,
            k => k,
        };
        match (mods.shift, key) {
            (false, keysym::RETURN) => Some(Action::SpawnTerminal),
            (false, keysym::Q) => Some(Action::CloseFocused),
            (false, keysym::F) => Some(Action::TogglePuddle),
            (false, keysym::M) => Some(Action::PutAway),
            (false, keysym::SPACE) => Some(Action::ToggleRing),
            (false, keysym::LEFT) => Some(Action::Focus(Direction::Left)),
            (false, keysym::RIGHT) => Some(Action::Focus(Direction::Right)),
            (false, keysym::UP) => Some(Action::Focus(Direction::Up)),
            (false, keysym::DOWN) => Some(Action::Focus(Direction::Down)),
            (true, keysym::E) => Some(Action::Quit),
            (true, keysym::T) => Some(Action::ReopenClosed),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_keys() {
        assert!(is_clipboard_key(keysym::C));
        assert!(is_clipboard_key(keysym::V));
        assert!(!is_clipboard_key(keysym::Q));
        assert!(is_terminal("kitty"));
        assert!(is_terminal("safyre-terminal"));
        assert!(!is_terminal("firefox"));
        assert!(is_gadget("safyre-battery"));
        assert!(!is_gadget("kitty"));
        // Mod+C/V are not meniscus shortcuts: they go on to the app.
        let b = Bindings::new(Modifier::Super);
        assert_eq!(b.action(SUPER, keysym::C), None);
        assert_eq!(b.action(SUPER, keysym::V), None);
    }

    #[test]
    fn media_keys_run_commands_and_letters_do_not() {
        assert_eq!(media_command(media::RAISE_VOLUME).unwrap()[0], "wpctl");
        assert_eq!(
            media_command(media::BRIGHTNESS_DOWN).unwrap()[0],
            "brightnessctl"
        );
        assert_eq!(media_command(media::PLAY), media_command(media::PAUSE));
        assert_eq!(media_command(keysym::Q), None);
    }

    const ALT: Mods = Mods {
        alt: true,
        ctrl: false,
        shift: false,
        logo: false,
    };
    const ALT_SHIFT: Mods = Mods {
        alt: true,
        ctrl: false,
        shift: true,
        logo: false,
    };
    const SUPER: Mods = Mods {
        alt: false,
        ctrl: false,
        shift: false,
        logo: true,
    };
    const SUPER_SHIFT: Mods = Mods {
        alt: false,
        ctrl: false,
        shift: true,
        logo: true,
    };
    const NONE: Mods = Mods {
        alt: false,
        ctrl: false,
        shift: false,
        logo: false,
    };

    #[test]
    fn alt_bindings() {
        let b = Bindings::new(Modifier::Alt);
        assert_eq!(b.action(ALT, keysym::RETURN), Some(Action::SpawnTerminal));
        assert_eq!(b.action(ALT, keysym::Q), Some(Action::CloseFocused));
        assert_eq!(b.action(ALT, keysym::F), Some(Action::TogglePuddle));
        assert_eq!(b.action(ALT_SHIFT, keysym::E), Some(Action::Quit));
        // With Shift held xkb reports the capital letter.
        assert_eq!(b.action(ALT_SHIFT, 0x0045), Some(Action::Quit));
    }

    #[test]
    fn super_bindings_need_super_not_alt() {
        let b = Bindings::new(Modifier::Super);
        assert_eq!(b.action(SUPER_SHIFT, 0x54), Some(Action::ReopenClosed));
        assert_eq!(b.action(SUPER, keysym::T), None, "reopen needs Shift");
        assert_eq!(b.action(SUPER, keysym::RETURN), Some(Action::SpawnTerminal));
        assert_eq!(b.action(SUPER_SHIFT, keysym::E), Some(Action::Quit));
        assert_eq!(b.action(ALT, keysym::RETURN), None);
    }

    #[test]
    fn keys_without_the_modifier_go_to_the_app() {
        let b = Bindings::new(Modifier::Alt);
        assert_eq!(b.action(NONE, keysym::RETURN), None);
        assert_eq!(b.action(NONE, keysym::Q), None);
    }

    #[test]
    fn extra_modifiers_or_missing_shift_do_not_match() {
        let b = Bindings::new(Modifier::Alt);
        let alt_ctrl = Mods { ctrl: true, ..ALT };
        assert_eq!(b.action(alt_ctrl, keysym::Q), None);
        assert_eq!(b.action(ALT, keysym::E), None, "quit needs Shift");
        assert_eq!(
            b.action(ALT_SHIFT, keysym::Q),
            None,
            "close is without Shift"
        );
        assert_eq!(b.action(ALT, 0x0061), None, "unbound key");
    }

    #[test]
    fn modifier_held() {
        let b = Bindings::new(Modifier::Alt);
        assert!(b.modifier_held(ALT));
        assert!(b.modifier_held(ALT_SHIFT));
        assert!(!b.modifier_held(NONE));
        assert!(!b.modifier_held(Mods { ctrl: true, ..ALT }));
        assert!(!Bindings::new(Modifier::Super).modifier_held(ALT));
    }
}
