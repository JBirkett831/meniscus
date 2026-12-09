//! Key bindings: (modifiers, key) → action.
//!
//! Keys are xkb keysym numbers (plain `u32`), so this file needs no Wayland code.

pub use super::screenshot::Shot;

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
    /// Open Settings out of the corner bead (or bring it forward).
    OpenSettings,
    /// Save a picture of the screen, or of the focused drop.
    Screenshot(Shot),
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
    pub const COMMA: u32 = 0x002c;
    pub const THREE: u32 = 0x0033;
    pub const FOUR: u32 = 0x0034;
    pub const PRINT: u32 = 0xff61;
    pub const SYS_REQ: u32 = 0xff15;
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

/// Safyre Settings: its drop opens from, and goes away into, the corner bead.
pub fn is_settings_app(app_id: &str) -> bool {
    app_id == "safyre-settings"
}

/// Password prompts (Safyre's polkit agent): a round drop in the middle of
/// the page, above everything, never wired, never put away, never remembered.
pub fn is_prompt(app_id: &str) -> bool {
    app_id == "safyre-polkit-agent"
}

/// Helpers that open a window only to be invisible (Plasma hides them):
/// they get no drop.
pub fn is_hidden_helper(app_id: &str) -> bool {
    app_id == "xwaylandvideobridge"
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

/// Print (or Sys_Req) takes a screenshot of the screen; Alt+Print, of the
/// focused drop. Works with no meniscus modifier.
pub fn screenshot_key(mods: Mods, keysym: u32) -> Option<Shot> {
    if mods.ctrl || mods.shift || mods.logo || !matches!(keysym, keysym::PRINT | keysym::SYS_REQ) {
        return None;
    }
    Some(if mods.alt { Shot::Drop } else { Shot::Screen })
}

/// One meniscus shortcut: the meniscus modifier, maybe Shift, and a key.
struct Shortcut {
    shift: bool,
    key: u32,
    /// The key as people call it.
    name: &'static str,
    action: Action,
    what: &'static str,
}

const fn shortcut(
    shift: bool,
    key: u32,
    name: &'static str,
    action: Action,
    what: &'static str,
) -> Shortcut {
    Shortcut {
        shift,
        key,
        name,
        action,
        what,
    }
}

/// meniscus's shortcuts (with its modifier held).
const SHORTCUTS: &[Shortcut] = &[
    shortcut(
        false,
        keysym::RETURN,
        "Enter",
        Action::SpawnTerminal,
        "Open a terminal",
    ),
    shortcut(
        false,
        keysym::SPACE,
        "Space",
        Action::ToggleRing,
        "Open or close the app ring",
    ),
    shortcut(
        false,
        keysym::COMMA,
        ",",
        Action::OpenSettings,
        "Open Settings",
    ),
    shortcut(
        false,
        keysym::Q,
        "Q",
        Action::CloseFocused,
        "Close the drop",
    ),
    shortcut(
        false,
        keysym::F,
        "F",
        Action::TogglePuddle,
        "Spread the drop into a puddle, or back",
    ),
    shortcut(
        false,
        keysym::M,
        "M",
        Action::PutAway,
        "Put the drop away as a bead",
    ),
    shortcut(
        false,
        keysym::LEFT,
        "Left",
        Action::Focus(Direction::Left),
        "Go to the drop on the left",
    ),
    shortcut(
        false,
        keysym::RIGHT,
        "Right",
        Action::Focus(Direction::Right),
        "Go to the drop on the right",
    ),
    shortcut(
        false,
        keysym::UP,
        "Up",
        Action::Focus(Direction::Up),
        "Go to the drop above",
    ),
    shortcut(
        false,
        keysym::DOWN,
        "Down",
        Action::Focus(Direction::Down),
        "Go to the drop below",
    ),
    shortcut(
        true,
        keysym::T,
        "T",
        Action::ReopenClosed,
        "Open the last closed app again",
    ),
    shortcut(true, keysym::E, "E", Action::Quit, "Log out"),
    shortcut(
        true,
        keysym::THREE,
        "3",
        Action::Screenshot(Shot::Screen),
        "Take a screenshot of the screen",
    ),
    shortcut(
        true,
        keysym::FOUR,
        "4",
        Action::Screenshot(Shot::Drop),
        "Take a screenshot of the drop",
    ),
];

/// Keys that work without the meniscus modifier.
const OTHER_KEYS: &[(&str, &str)] = &[
    ("Ctrl+Alt+F1…F12", "Switch to a text console"),
    ("Power", "Sleep"),
    ("Print", "Take a screenshot of the screen"),
    ("Alt+Print", "Take a screenshot of the drop"),
    ("Volume keys", "Change the volume, or mute"),
    ("Brightness keys", "Change the screen brightness"),
    ("Keyboard light keys", "Change the keyboard light"),
    ("Play, Next, Previous", "Control music and videos"),
];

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
            // Shift+3 and Shift+4 report # and $ on a US keyboard.
            0x23 => keysym::THREE,
            0x24 => keysym::FOUR,
            k => k,
        };
        SHORTCUTS
            .iter()
            .find(|s| s.shift == mods.shift && s.key == key)
            .map(|s| s.action)
    }

    /// Every shortcut for people to read: (`Super+Enter`, what it does),
    /// meniscus's own first, then the keys that always work.
    pub fn list(&self) -> Vec<(String, &'static str)> {
        let m = match self.modifier {
            Modifier::Alt => "Alt",
            Modifier::Super => "Super",
        };
        let mut out: Vec<(String, &'static str)> = SHORTCUTS
            .iter()
            .map(|s| {
                let shift = if s.shift { "Shift+" } else { "" };
                (format!("{m}+{shift}{}", s.name), s.what)
            })
            .collect();
        out.push((format!("{m}+C"), "Copy"));
        out.push((format!("{m}+V"), "Paste"));
        out.extend(OTHER_KEYS.iter().map(|(k, w)| (k.to_string(), *w)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_safyre_prompt_is_a_prompt() {
        assert!(is_prompt("safyre-polkit-agent"));
        assert!(!is_prompt("safyre-settings"));
    }

    #[test]
    fn the_list_matches_what_the_keys_do() {
        let b = Bindings::new(Modifier::Super);
        let list = b.list();
        assert_eq!(list[0], ("Super+Enter".to_string(), "Open a terminal"));
        assert!(list.iter().any(|(k, _)| k == "Super+Shift+T"));
        assert!(list.iter().all(|(k, w)| !k.is_empty() && !w.is_empty()));
        assert!(
            list.iter()
                .all(|(k, w)| !k.contains('\t') && !w.contains('\t'))
        );
        for s in SHORTCUTS {
            let mods = Mods {
                logo: true,
                shift: s.shift,
                ..Mods::default()
            };
            assert_eq!(b.action(mods, s.key), Some(s.action), "{}", s.name);
        }
        let alt = Bindings::new(Modifier::Alt).list();
        assert_eq!(alt[0].0, "Alt+Enter");
    }

    #[test]
    fn clipboard_keys() {
        assert!(is_clipboard_key(keysym::C));
        assert!(is_clipboard_key(keysym::V));
        assert!(!is_clipboard_key(keysym::Q));
        assert!(is_terminal("kitty"));
        assert!(is_terminal("safyre-terminal"));
        assert!(!is_terminal("firefox"));
        assert!(is_hidden_helper("xwaylandvideobridge"));
        assert!(is_settings_app("safyre-settings"));
        let logo = Mods {
            logo: true,
            ..Mods::default()
        };
        assert_eq!(
            Bindings::new(Modifier::Super).action(logo, keysym::COMMA),
            Some(Action::OpenSettings)
        );
        assert!(
            Bindings::new(Modifier::Super)
                .list()
                .iter()
                .any(|(keys, _)| keys == "Super+,")
        );
        assert!(!is_settings_app("systemsettings"));
        assert!(!is_hidden_helper("firefox"));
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
    fn print_takes_the_screen_and_alt_print_the_drop() {
        assert_eq!(screenshot_key(NONE, keysym::PRINT), Some(Shot::Screen));
        assert_eq!(screenshot_key(ALT, keysym::PRINT), Some(Shot::Drop));
        assert_eq!(screenshot_key(ALT, keysym::SYS_REQ), Some(Shot::Drop));
        assert_eq!(screenshot_key(SUPER, keysym::PRINT), None);
        assert_eq!(
            screenshot_key(Mods { ctrl: true, ..NONE }, keysym::PRINT),
            None
        );
        assert_eq!(screenshot_key(NONE, keysym::Q), None);
    }

    #[test]
    fn mac_shortcuts_take_screenshots_too() {
        let b = Bindings::new(Modifier::Super);
        assert_eq!(
            b.action(SUPER_SHIFT, keysym::THREE),
            Some(Action::Screenshot(Shot::Screen))
        );
        assert_eq!(
            b.action(SUPER_SHIFT, keysym::FOUR),
            Some(Action::Screenshot(Shot::Drop))
        );
        // Shift turns 3 and 4 into # and $ on a US keyboard.
        assert_eq!(
            b.action(SUPER_SHIFT, 0x23),
            Some(Action::Screenshot(Shot::Screen))
        );
        assert_eq!(b.action(SUPER, keysym::THREE), None, "needs Shift");
        let list = b.list();
        for (keys, what) in [
            ("Print", "Take a screenshot of the screen"),
            ("Alt+Print", "Take a screenshot of the drop"),
            ("Super+Shift+3", "Take a screenshot of the screen"),
            ("Super+Shift+4", "Take a screenshot of the drop"),
        ] {
            assert!(list.iter().any(|(k, w)| k == keys && *w == what), "{keys}");
        }
    }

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
