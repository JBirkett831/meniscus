//! Installed apps, from freedesktop `.desktop` files.
//!
//! Only what the half-ring needs: a name to show and a command to run. The
//! command is split into arguments here following the Desktop Entry spec's
//! quoting rules and run directly, never through a shell, so a desktop file
//! can't smuggle in shell syntax.

/// The terminal that `Terminal=true` apps run in.
pub const TERMINAL: &[&str] = &["kitty", "-e"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntry {
    /// Desktop file id, e.g. `org.mozilla.firefox.desktop`.
    pub id: String,
    pub name: String,
    /// The command, ready to run (no shell).
    pub argv: Vec<String>,
    /// If set, the app is only shown when this program exists.
    pub try_exec: Option<String>,
}

/// Read one desktop file. `None` for anything that isn't a visible,
/// runnable application.
pub fn parse(id: &str, text: &str) -> Option<DesktopEntry> {
    let mut in_entry = false;
    let (mut name, mut exec, mut kind, mut try_exec) = (None, None, None, None);
    let (mut hidden, mut terminal) = (false, false);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" => name = Some(unescape(value)),
            "Exec" => exec = Some(unescape(value)),
            "Type" => kind = Some(value.to_string()),
            "TryExec" => try_exec = Some(unescape(value)),
            "NoDisplay" | "Hidden" => hidden |= value == "true",
            "Terminal" => terminal = value == "true",
            _ => {}
        }
    }
    if kind.as_deref() != Some("Application") || hidden {
        return None;
    }
    let name = name.filter(|n| !n.trim().is_empty())?;
    let mut argv = split_exec(&exec?, &name)?;
    if terminal {
        let mut wrapped: Vec<String> = TERMINAL.iter().map(|s| s.to_string()).collect();
        wrapped.append(&mut argv);
        argv = wrapped;
    }
    Some(DesktopEntry {
        id: id.to_string(),
        name,
        argv,
        try_exec: try_exec.filter(|t| !t.is_empty()),
    })
}

/// The general string escapes: `\s \n \t \r \\`. Anything else is kept as is
/// (the Exec quoting rules below handle their own escapes).
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Split an `Exec` value into arguments: spaces separate arguments, double
/// quotes group them (inside, `\"`, `` \` ``, `\$` and `\\` are escapes),
/// `%%` is a literal `%`, `%c` is the app's `name`, and the other field codes
/// (`%f`, `%U`, …) are dropped, since the ring launches apps with nothing to
/// open. `None` if the quoting is broken or there is no program.
pub fn split_exec(exec: &str, name: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_arg = false;
    let mut chars = exec.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has_arg = true;
            }
            '\\' if quoted => match chars.next() {
                Some(e @ ('"' | '`' | '$' | '\\')) => current.push(e),
                _ => return None,
            },
            ' ' | '\t' if !quoted => {
                if has_arg {
                    args.push(std::mem::take(&mut current));
                    has_arg = false;
                }
            }
            '%' => match chars.next() {
                Some('%') => {
                    current.push('%');
                    has_arg = true;
                }
                Some('c') => {
                    current.push_str(name);
                    has_arg = true;
                }
                Some('f' | 'F' | 'u' | 'U' | 'i' | 'k' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm') => {}
                _ => return None,
            },
            other => {
                current.push(other);
                has_arg = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if has_arg {
        args.push(current);
    }
    // A field code alone as an argument leaves an empty argument behind only
    // if it was quoted; drop those, and require a program.
    args.retain(|a| !a.is_empty());
    if args.first().is_none_or(|p| p.is_empty()) {
        return None;
    }
    Some(args)
}

/// Combine apps found in several directories, most important first (the
/// user's own before the system's): the first file with an id wins. Sorted
/// by name, ignoring case.
pub fn merge(found: impl IntoIterator<Item = DesktopEntry>) -> Vec<DesktopEntry> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<DesktopEntry> = found
        .into_iter()
        .filter(|e| seen.insert(e.id.clone()))
        .collect();
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// The desktop file id for a file at `relative` (path under an
/// `applications` directory): subdirectories join with `-`.
pub fn file_id(relative: &str) -> String {
    relative.replace('/', "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    const FIREFOX: &str = "\
[Desktop Entry]
Version=1.0
Name=Firefox
Name[fr]=Firefox (fr)
Exec=firefox %u
Type=Application
Icon=firefox

[Desktop Action new-window]
Name=New Window
Exec=firefox --new-window %u
";

    #[test]
    fn reads_name_and_command_from_the_main_group_only() {
        let e = parse("firefox.desktop", FIREFOX).unwrap();
        assert_eq!(e.name, "Firefox");
        assert_eq!(e.argv, args(&["firefox"]));
        assert_eq!(e.id, "firefox.desktop");
    }

    #[test]
    fn skips_what_is_not_a_visible_app() {
        let link = "[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.org\n";
        assert!(parse("l.desktop", link).is_none());
        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n";
        assert!(parse("x.desktop", hidden).is_none());
        let deleted = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nHidden=true\n";
        assert!(parse("x.desktop", deleted).is_none());
        let no_exec = "[Desktop Entry]\nType=Application\nName=X\n";
        assert!(parse("x.desktop", no_exec).is_none());
        let no_name = "[Desktop Entry]\nType=Application\nExec=x\n";
        assert!(parse("x.desktop", no_name).is_none());
        assert!(parse("junk.desktop", "\u{0}\u{1}garbage = = =\n[[[").is_none());
        let other_group = "[Something Else]\nType=Application\nName=X\nExec=x\n";
        assert!(parse("x.desktop", other_group).is_none());
    }

    #[test]
    fn exec_quoting_follows_the_spec() {
        assert_eq!(
            split_exec(r#"app --title "two words" plain"#, "App").unwrap(),
            args(&["app", "--title", "two words", "plain"])
        );
        assert_eq!(
            split_exec(r#""/opt/My App/run" "a \"quote\" and \$x \\ \`""#, "App").unwrap(),
            args(&["/opt/My App/run", "a \"quote\" and $x \\ `"])
        );
        assert_eq!(
            split_exec("app 100%%", "App").unwrap(),
            args(&["app", "100%"])
        );
        assert_eq!(
            split_exec("app %f %F %u %U %i %k --x=%u", "App").unwrap(),
            args(&["app", "--x="])
        );
        // %c is the app's name (KDE apps pass it as their window title).
        assert_eq!(
            split_exec("kcalc -qwindowtitle %c", "KCalc").unwrap(),
            args(&["kcalc", "-qwindowtitle", "KCalc"])
        );
        assert_eq!(
            split_exec("app  \t  spaced", "App").unwrap(),
            args(&["app", "spaced"])
        );
    }

    #[test]
    fn broken_exec_lines_are_rejected() {
        assert!(split_exec(r#"app "unclosed"#, "App").is_none());
        assert!(split_exec(r#""bad \q escape""#, "App").is_none());
        assert!(split_exec("app %z", "App").is_none());
        assert!(split_exec("", "App").is_none());
        assert!(split_exec("%U", "App").is_none(), "no program left");
        assert!(split_exec(r#""""#, "App").is_none());
    }

    #[test]
    fn shell_syntax_stays_literal() {
        // Nothing is interpreted by meniscus: these are just arguments.
        assert_eq!(
            split_exec(r#"sh -c "rm -rf ~""#, "App").unwrap(),
            args(&["sh", "-c", "rm -rf ~"])
        );
        assert_eq!(
            split_exec("app; reboot && $(evil) | `x` > /tmp/y", "App").unwrap(),
            args(&["app;", "reboot", "&&", "$(evil)", "|", "`x`", ">", "/tmp/y"])
        );
    }

    #[test]
    fn string_escapes_in_values() {
        let text = "[Desktop Entry]\nType=Application\nName=A\\sB\nExec=run\\sit\n";
        let e = parse("a.desktop", text).unwrap();
        assert_eq!(e.name, "A B");
        assert_eq!(e.argv, args(&["run", "it"]));
    }

    #[test]
    fn terminal_apps_run_in_kitty() {
        let text = "[Desktop Entry]\nType=Application\nName=Top\nExec=htop\nTerminal=true\n";
        assert_eq!(
            parse("htop.desktop", text).unwrap().argv,
            args(&["kitty", "-e", "htop"])
        );
    }

    #[test]
    fn try_exec_is_kept_for_the_caller_to_check() {
        let text = "[Desktop Entry]\nType=Application\nName=A\nExec=a\nTryExec=/usr/bin/a\n";
        assert_eq!(
            parse("a.desktop", text).unwrap().try_exec.as_deref(),
            Some("/usr/bin/a")
        );
    }

    #[test]
    fn the_users_own_file_wins_and_the_list_is_sorted() {
        let entry = |id: &str, name: &str| DesktopEntry {
            id: id.into(),
            name: name.into(),
            argv: args(&["x"]),
            try_exec: None,
        };
        let merged = merge([
            entry("b.desktop", "beta (mine)"),
            entry("a.desktop", "Alpha"),
            entry("b.desktop", "Beta (system)"),
            entry("c.desktop", "charlie"),
        ]);
        let names: Vec<_> = merged.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta (mine)", "charlie"]);
        assert_eq!(
            file_id("kde/org.kde.dolphin.desktop"),
            "kde-org.kde.dolphin.desktop"
        );
    }
}
