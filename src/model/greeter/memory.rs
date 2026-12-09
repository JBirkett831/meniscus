//! What was used last: our own state file and ReGreet's old one.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::sessions::Session;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remembered {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user: Option<String>,
    /// user -> session id
    #[serde(default, rename = "last_session")]
    pub sessions: BTreeMap<String, String>,
}

/// Garbage reads as nothing remembered.
pub fn parse_state(text: &str) -> Remembered {
    toml::from_str(text).unwrap_or_default()
}

pub fn state_text(r: &Remembered) -> String {
    toml::to_string(r).unwrap_or_default()
}

#[derive(Default, Deserialize)]
struct Regreet {
    last_user: Option<String>,
    #[serde(default)]
    user_to_last_sess: BTreeMap<String, String>,
}

/// ReGreet's state keeps the session *name*; map it to our ids by name.
pub fn import_regreet(text: &str, sessions: &[Session]) -> Remembered {
    let old: Regreet = toml::from_str(text).unwrap_or_default();
    let sessions = old
        .user_to_last_sess
        .into_iter()
        .filter_map(|(user, name)| {
            let s = sessions.iter().find(|s| s.name == name)?;
            Some((user, s.id.clone()))
        })
        .collect();
    Remembered {
        last_user: old.last_user,
        sessions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, name: &str) -> Session {
        Session {
            id: id.into(),
            name: name.into(),
            argv: vec!["x".into()],
            desktop_names: String::new(),
        }
    }

    #[test]
    fn our_state_round_trips_and_garbage_is_empty() {
        let mut r = Remembered {
            last_user: Some("safyre".into()),
            ..Default::default()
        };
        r.sessions.insert("safyre".into(), "safyre-niri".into());
        r.sessions.insert("ana".into(), "plasma".into());
        assert_eq!(parse_state(&state_text(&r)), r);
        assert_eq!(
            parse_state("last_user = \"safyre\"\n\n[last_session]\nsafyre = \"safyre\"\n").sessions
                ["safyre"],
            "safyre"
        );
        assert_eq!(parse_state("{{ not toml"), Remembered::default());
        assert_eq!(parse_state("last_user = 5"), Remembered::default());
        assert_eq!(parse_state(""), Remembered::default());
        assert_eq!(
            parse_state(&state_text(&Remembered::default())),
            Remembered::default()
        );
    }

    #[test]
    fn regreet_state_is_imported_by_session_name() {
        let found = [
            session("safyre", "Safyre"),
            session("safyre-niri", "Safyre (Niri)"),
        ];
        let r = import_regreet(
            "last_user = \"safyre\"\n\n[user_to_last_sess]\nsafyre = \"Safyre\"\n",
            &found,
        );
        assert_eq!(r.last_user.as_deref(), Some("safyre"));
        assert_eq!(r.sessions.len(), 1);
        assert_eq!(r.sessions["safyre"], "safyre");

        let r = import_regreet(
            "[user_to_last_sess]\nsafyre = \"Safyre (Niri)\"\nana = \"Gone\"\n",
            &found,
        );
        assert_eq!(r.last_user, None);
        assert_eq!(r.sessions["safyre"], "safyre-niri");
        assert!(!r.sessions.contains_key("ana"));
        assert_eq!(import_regreet("junk {{", &found), Remembered::default());
    }
}
