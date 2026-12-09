//! Login sessions from `/usr/share/wayland-sessions/*.desktop`.

use super::protocol::Request;
use crate::model::desktop::split_exec;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub argv: Vec<String>,
    pub desktop_names: String,
}

/// Reads the `[Desktop Entry]` group only (unlocalised keys).
pub fn parse_session(id: &str, text: &str) -> Option<Session> {
    let (mut name, mut exec, mut names) = (None, None, String::new());
    let (mut hidden, mut in_entry) = (false, false);
    for line in text.lines().map(str::trim) {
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
            "Name" => name = Some(value.to_string()),
            "Exec" => exec = Some(value.to_string()),
            "DesktopNames" => names = value.replace(';', ":").trim_end_matches(':').to_string(),
            "Hidden" | "NoDisplay" if value == "true" => hidden = true,
            _ => {}
        }
    }
    if hidden {
        return None;
    }
    let name = name.unwrap_or_else(|| id.to_string());
    let argv = split_exec(&exec?, &name)?;
    Some(Session {
        id: id.to_string(),
        name,
        argv,
        desktop_names: names,
    })
}

/// `safyre` first, then by name; a repeated id keeps the first.
pub fn order_sessions(found: Vec<Session>) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    for s in found {
        if !out.iter().any(|o| o.id == s.id) {
            out.push(s);
        }
    }
    out.sort_by(|a, b| (a.id != "safyre", &a.name).cmp(&(b.id != "safyre", &b.name)));
    out
}

impl Session {
    pub fn start_request(&self) -> Request {
        let mut env = vec![
            "XDG_SESSION_TYPE=wayland".to_string(),
            format!("XDG_SESSION_DESKTOP={}", self.id),
        ];
        if !self.desktop_names.is_empty() {
            env.push(format!("XDG_CURRENT_DESKTOP={}", self.desktop_names));
        }
        Request::StartSession {
            cmd: self.argv.clone(),
            env,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAFYRE: &str = "[Desktop Entry]\nName=Safyre\nComment=The Safyre drop desktop\nExec=/usr/bin/safyre-session\nType=Application\nDesktopNames=meniscus\n";
    const SAFYRE_NIRI: &str = "[Desktop Entry]\nName=Safyre (Niri)\nComment=The Safyre look on the niri compositor (fallback)\nExec=/usr/bin/safyre-session --niri\nType=Application\nDesktopNames=niri\n";
    const NIRI: &str = "[Desktop Entry]\nName=Niri\nComment=A scrollable-tiling Wayland compositor\nExec=niri-session\nType=Application\nDesktopNames=niri\n";
    const MENISCUS_DEV: &str = "[Desktop Entry]\nName=meniscus (dev build)\nComment=meniscus from /home/safyre/meniscus, for testing\nExec=/home/safyre/meniscus/target/release/meniscus --backend tty --session kitty\nType=Application\nDesktopNames=meniscus\n";
    // Localised names trimmed to a few; the real file has ~60 of them.
    const PLASMA: &str = "[Desktop Entry]\nExec=/usr/libexec/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland\nTryExec=/usr/bin/startplasma-wayland\nDesktopNames=KDE\nName=Plasma\nName[ar]=بلازما\nName[he]=פלזמה\nComment=Plasma by KDE\nX-KDE-PluginInfo-Version=6.8.4\n";

    fn all() -> Vec<Session> {
        [
            ("plasma", PLASMA),
            ("niri", NIRI),
            ("safyre-niri", SAFYRE_NIRI),
            ("meniscus-dev", MENISCUS_DEV),
            ("safyre", SAFYRE),
        ]
        .iter()
        .filter_map(|(id, t)| parse_session(id, t))
        .collect()
    }

    #[test]
    fn the_installed_sessions_parse() {
        let sessions = order_sessions(all());
        assert_eq!(sessions.len(), 5);
        assert_eq!(sessions[0].id, "safyre");
        assert_eq!(sessions[0].argv, ["/usr/bin/safyre-session"]);
        assert_eq!(sessions[0].desktop_names, "meniscus");
        let niri = sessions.iter().find(|s| s.id == "safyre-niri").unwrap();
        assert_eq!(niri.name, "Safyre (Niri)");
        assert_eq!(niri.argv, ["/usr/bin/safyre-session", "--niri"]);
        assert_eq!(niri.desktop_names, "niri");
        let plasma = sessions.iter().find(|s| s.id == "plasma").unwrap();
        assert_eq!(plasma.name, "Plasma");
        assert_eq!(plasma.desktop_names, "KDE");
        assert_eq!(plasma.argv.len(), 2);
        // after safyre: by name (case-sensitive: "Niri" < "Plasma" < "Safyre (Niri)" < "meniscus ...")
        let names: Vec<_> = sessions.iter().map(|s| &*s.name).collect();
        assert_eq!(
            names,
            [
                "Safyre",
                "Niri",
                "Plasma",
                "Safyre (Niri)",
                "meniscus (dev build)"
            ]
        );
    }

    #[test]
    fn hidden_and_incomplete_entries_are_skipped() {
        assert!(parse_session("a", "[Desktop Entry]\nName=A\nExec=a\nNoDisplay=true\n").is_none());
        assert!(parse_session("a", "[Desktop Entry]\nName=A\nExec=a\nHidden=true\n").is_none());
        assert!(parse_session("a", "[Desktop Entry]\nName=A\n").is_none());
        // keys in other groups don't count
        assert!(parse_session("a", "[Desktop Entry]\nName=A\n[Other]\nExec=a\n").is_none());
        let s = parse_session("a", "[Desktop Entry]\nName=A\nExec=a\nDesktopNames=X;Y;\n").unwrap();
        assert_eq!(s.desktop_names, "X:Y");
    }

    #[test]
    fn duplicate_ids_keep_the_first() {
        let mut a = parse_session("x", SAFYRE).unwrap();
        a.name = "First".into();
        let mut b = a.clone();
        b.name = "Second".into();
        let out = order_sessions(vec![a, b]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "First");
    }

    #[test]
    fn starting_a_session_tells_greetd_the_command_and_desktop() {
        let niri = parse_session("safyre-niri", SAFYRE_NIRI).unwrap();
        assert_eq!(
            niri.start_request(),
            Request::StartSession {
                cmd: vec!["/usr/bin/safyre-session".into(), "--niri".into()],
                env: vec![
                    "XDG_SESSION_TYPE=wayland".into(),
                    "XDG_SESSION_DESKTOP=safyre-niri".into(),
                    "XDG_CURRENT_DESKTOP=niri".into()
                ],
            }
        );
        let bare = parse_session("b", "[Desktop Entry]\nName=B\nExec=b\n").unwrap();
        let Request::StartSession { env, .. } = bare.start_request() else {
            panic!()
        };
        assert_eq!(env.len(), 2);
    }
}
