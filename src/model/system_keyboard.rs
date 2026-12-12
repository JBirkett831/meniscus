//! The keyboard layout the installer chose (`localectl` writes it to
//! `00-keyboard.conf`). A password typed in first-start setup must be typed the
//! same way at login and lock, so meniscus follows this layout whenever the
//! owner hasn't set one. Plain Rust: no Smithay.

/// Where `localectl` and the installers keep the layout.
const PATH: &str = "/etc/X11/xorg.conf.d/00-keyboard.conf";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemLayout {
    pub layouts: Vec<String>,
    /// One per layout ("" = none); empty when none has a variant.
    pub variants: Vec<String>,
    pub options: String,
    pub model: String,
}

/// The system layout, or `None` when there is no (usable) file.
pub fn system_layout() -> Option<SystemLayout> {
    parse_xorg_keyboard(&std::fs::read_to_string(PATH).ok()?)
}

fn split(list: &str) -> Vec<String> {
    if list.trim().is_empty() {
        return Vec::new();
    }
    list.split(',').map(|s| s.trim().to_string()).collect()
}

/// Read the `Xkb*` options of the `InputClass` section. Anything odd (no layout,
/// an empty layout name, more variants than layouts) gives `None`: xkb's default.
pub fn parse_xorg_keyboard(text: &str) -> Option<SystemLayout> {
    let (mut layout, mut variant, mut options, mut model) =
        (String::new(), String::new(), String::new(), String::new());
    let mut in_class = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        match words.next()? {
            w if w.eq_ignore_ascii_case("Section") => {
                in_class = line.contains("\"InputClass\"");
            }
            w if w.eq_ignore_ascii_case("EndSection") => in_class = false,
            w if w.eq_ignore_ascii_case("Option") && in_class => {
                // Option "Name" "value"
                let mut quoted = line.split('"').skip(1).step_by(2);
                let (Some(name), Some(value)) = (quoted.next(), quoted.next()) else {
                    continue;
                };
                let slot = match name {
                    "XkbLayout" => &mut layout,
                    "XkbVariant" => &mut variant,
                    "XkbOptions" => &mut options,
                    "XkbModel" => &mut model,
                    _ => continue,
                };
                *slot = value.trim().to_string();
            }
            _ => {}
        }
    }
    let layouts = split(&layout);
    if layouts.is_empty() || layouts.iter().any(|l| l.is_empty()) {
        return None;
    }
    let mut variants = split(&variant);
    if variants.len() > layouts.len() {
        return None;
    }
    if variants.iter().all(|v| v.is_empty()) {
        variants.clear();
    } else {
        variants.resize(layouts.len(), String::new());
    }
    Some(SystemLayout {
        layouts,
        variants,
        options,
        model,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEDORA: &str = r#"# Written by systemd-localed(8), read by systemd-localed and Xorg.
Section "InputClass"
        Identifier "system-keyboard"
        MatchIsKeyboard "on"
        Option "XkbLayout" "us,de"
        Option "XkbVariant" ",nodeadkeys"
        Option "XkbOptions" "grp:alt_shift_toggle"
        Option "XkbModel" "pc105"
EndSection
"#;

    #[test]
    fn fedoras_file_parses() {
        let s = parse_xorg_keyboard(FEDORA).unwrap();
        assert_eq!(s.layouts, ["us", "de"]);
        assert_eq!(s.variants, ["", "nodeadkeys"]);
        assert_eq!(s.options, "grp:alt_shift_toggle");
        assert_eq!(s.model, "pc105");
    }

    #[test]
    fn a_missing_variant_is_an_empty_list() {
        let s = parse_xorg_keyboard(
            "Section \"InputClass\"\nOption \"XkbLayout\" \"fr\"\nEndSection\n",
        )
        .unwrap();
        assert_eq!(s.layouts, ["fr"]);
        assert!(s.variants.is_empty());
    }

    #[test]
    fn garbage_is_none() {
        assert_eq!(parse_xorg_keyboard("hello\nnot a config"), None);
        assert_eq!(parse_xorg_keyboard(""), None);
        // Layout outside an InputClass section doesn't count.
        assert_eq!(
            parse_xorg_keyboard("Section \"Device\"\nOption \"XkbLayout\" \"us\"\nEndSection\n"),
            None
        );
        // More variants than layouts.
        assert_eq!(
            parse_xorg_keyboard(
                "Section \"InputClass\"\nOption \"XkbLayout\" \"us\"\nOption \"XkbVariant\" \",x\"\nEndSection\n"
            ),
            None
        );
    }
}
