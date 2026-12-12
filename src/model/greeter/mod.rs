pub mod flow;
pub mod look;
pub mod memory;
pub mod protocol;
pub mod sessions;
pub mod users;

use std::collections::BTreeMap;

use flow::{Flow, Key, Phase};
use memory::Remembered;
use protocol::{Request, Response};
use sessions::Session;
use users::User;

pub const ARM_MS: u64 = 3000;
pub const WRONG_MS: u64 = 600;
pub const SWELL_MS: u64 = 500;
pub const FADE_MS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Restart,
    ShutDown,
}

pub fn power_command(a: PowerAction) -> [&'static str; 2] {
    match a {
        PowerAction::Sleep => ["systemctl", "suspend"],
        PowerAction::Restart => ["systemctl", "reboot"],
        PowerAction::ShutDown => ["systemctl", "poweroff"],
    }
}

/// A click on power bead `a`: the first click arms it, a second on the same
/// bead within `ARM_MS` fires it. Shared by the login and setup screens.
pub fn press_power(
    armed: &mut Option<(PowerAction, u64)>,
    a: PowerAction,
    now: u64,
) -> Option<Effect> {
    if let Some((was, at)) = *armed
        && was == a
        && now.saturating_sub(at) < ARM_MS
    {
        *armed = None;
        return Some(Effect::Power(a));
    }
    *armed = Some((a, now));
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    User(usize),
    Session(usize),
    Power(PowerAction),
}

/// What the shell must do. `Send` carries a password at times: `Request`'s
/// Debug hides it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Send(Request),
    Wrong,
    Started,
    Power(PowerAction),
    Exit { after_ms: u64, code: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    pub time: String,
    pub date: String,
}

/// `3:42 PM` and `Wednesday 9 December`.
pub fn clock_at(z: &jiff::Zoned) -> Clock {
    Clock {
        time: z.strftime("%-I:%M %p").to_string(),
        date: z.strftime("%A %-d %B").to_string(),
    }
}

#[derive(Debug)]
pub struct Greeter {
    pub users: Vec<User>,
    pub user: usize,
    pub sessions: Vec<Session>,
    pub session: usize,
    pub flow: Flow,
    pub wrong_at: Option<u64>,
    pub started_at: Option<u64>,
    pub armed: Option<(PowerAction, u64)>,
    pub hover: Option<Target>,
    pub clock: Clock,
    /// The lock screen, not the login screen: one user, no session row,
    /// and logging in unlocks.
    pub locking: bool,
    /// user -> session id, as remembered plus changes made here.
    memory: BTreeMap<String, String>,
}

impl Greeter {
    pub fn new(
        users: Vec<User>,
        sessions: Vec<Session>,
        remembered: &Remembered,
    ) -> Option<Greeter> {
        if users.is_empty() || sessions.is_empty() {
            return None;
        }
        let user = remembered
            .last_user
            .as_ref()
            .and_then(|n| users.iter().position(|u| &u.name == n))
            .unwrap_or(0);
        let mut g = Greeter {
            users,
            user,
            sessions,
            session: 0,
            flow: Flow::new(),
            wrong_at: None,
            started_at: None,
            armed: None,
            hover: None,
            clock: Clock {
                time: String::new(),
                date: String::new(),
            },
            memory: remembered.sessions.clone(),
            locking: false,
        };
        g.session = g.session_for(user);
        Some(g)
    }

    /// The stand-in login screen while first-start setup shows instead:
    /// nobody to log in, only the sessions kept for the first person.
    /// Nothing may ask it for its user (setup takes the keys and clicks).
    pub fn for_setup(sessions: Vec<Session>) -> Greeter {
        Greeter {
            users: Vec::new(),
            user: 0,
            sessions,
            session: 0,
            flow: Flow::new(),
            wrong_at: None,
            started_at: None,
            armed: None,
            hover: None,
            clock: Clock {
                time: String::new(),
                date: String::new(),
            },
            locking: false,
            memory: BTreeMap::new(),
        }
    }

    /// The lock screen for `user`: the login screen's look and password
    /// conversation, with nothing to choose but the power beads.
    pub fn for_lock(user: User) -> Greeter {
        let unlock = Session {
            id: "unlock".into(),
            name: "Unlock".into(),
            argv: vec!["unlock".into()],
            desktop_names: String::new(),
        };
        let mut g = Greeter::new(vec![user], vec![unlock], &Remembered::default())
            .expect("one user and one session");
        g.locking = true;
        g
    }

    /// Log `user` straight in with `password` (just made by first-start
    /// setup): a login screen with only that user, the password typed and
    /// Enter pressed. The effects open the greetd session; the password
    /// then goes as the answer to greetd's prompt and the default session
    /// (`safyre`) starts, as for any login. `password` is wiped here. `None`
    /// without sessions.
    pub fn login_now(
        user: User,
        sessions: Vec<Session>,
        mut password: String,
    ) -> Option<(Greeter, Vec<Effect>)> {
        let name = user.name.clone();
        let Some(mut g) = Greeter::new(vec![user], sessions, &Remembered::default()) else {
            flow::wipe(&mut password);
            return None;
        };
        // The flow keeps its own copy, typed in as the person would.
        for c in password.chars() {
            g.flow.key(Key::Char(c), &name);
        }
        flow::wipe(&mut password);
        let fx = g.flow.key(Key::Enter, &name);
        Some((g, fx))
    }

    /// The remembered session for a user, else `safyre`, else the first.
    fn session_for(&self, user: usize) -> usize {
        let find = |id: &str| self.sessions.iter().position(|s| s.id == id);
        self.memory
            .get(&self.users[user].name)
            .and_then(|id| find(id))
            .or_else(|| find("safyre"))
            .unwrap_or(0)
    }

    pub fn key(&mut self, k: Key, now: u64) -> Vec<Effect> {
        self.armed = None;
        let editing = matches!(self.flow.phase, Phase::Typing | Phase::Prompt { .. });
        match k {
            Key::Left | Key::Right if editing => {
                let n = self.users.len();
                if n < 2 {
                    return vec![];
                }
                let to = if k == Key::Right {
                    (self.user + 1) % n
                } else {
                    (self.user + n - 1) % n
                };
                self.choose(Target::User(to), now)
            }
            Key::Tab if editing && !self.locking => {
                let to = (self.session + 1) % self.sessions.len();
                self.choose(Target::Session(to), now)
            }
            _ => {
                let name = self.users[self.user].name.clone();
                self.flow.key(k, &name)
            }
        }
    }

    pub fn choose(&mut self, t: Target, now: u64) -> Vec<Effect> {
        match t {
            Target::Power(a) => press_power(&mut self.armed, a, now).into_iter().collect(),
            Target::User(i) => {
                if i >= self.users.len()
                    || i == self.user
                    || !matches!(self.flow.phase, Phase::Typing | Phase::Prompt { .. })
                {
                    return vec![];
                }
                let fx = self.flow.cancel();
                self.user = i;
                self.session = self.session_for(i);
                fx
            }
            Target::Session(i) => {
                if i >= self.sessions.len()
                    || i == self.session
                    || !matches!(self.flow.phase, Phase::Typing | Phase::Prompt { .. })
                {
                    return vec![];
                }
                let fx = self.flow.cancel();
                self.session = i;
                self.memory.insert(
                    self.users[self.user].name.clone(),
                    self.sessions[i].id.clone(),
                );
                fx
            }
        }
    }

    pub fn reply(&mut self, r: Response, now: u64) -> Vec<Effect> {
        let fx = self.flow.reply(r, &self.sessions[self.session]);
        for e in &fx {
            match e {
                Effect::Wrong => self.wrong_at = Some(now),
                Effect::Started => self.started_at = Some(now),
                _ => {}
            }
        }
        fx
    }

    /// What to save: the user and session chosen here, over what was there.
    pub fn remembered(&self, previous: &Remembered) -> Remembered {
        let mut r = previous.clone();
        r.last_user = Some(self.users[self.user].name.clone());
        r.sessions.insert(
            self.users[self.user].name.clone(),
            self.sessions[self.session].id.clone(),
        );
        r
    }

    pub fn animating(&self, now: u64) -> bool {
        let within = |t: Option<u64>, ms: u64| t.is_some_and(|t| now.saturating_sub(t) < ms);
        within(self.wrong_at, WRONG_MS)
            || within(self.started_at, SWELL_MS + FADE_MS)
            || within(self.armed.map(|(_, t)| t), ARM_MS)
            || matches!(self.flow.phase, Phase::Checking | Phase::Starting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{AuthMessageType, ErrorType};

    fn user(n: &str) -> User {
        User {
            name: n.into(),
            display: n.into(),
            uid: 1000,
        }
    }
    fn session(id: &str) -> Session {
        Session {
            id: id.into(),
            name: id.into(),
            argv: vec![format!("/usr/bin/{id}")],
            desktop_names: String::new(),
        }
    }
    fn greeter(r: &Remembered) -> Greeter {
        Greeter::new(
            vec![user("safyre"), user("ana")],
            vec![session("safyre"), session("safyre-niri")],
            r,
        )
        .unwrap()
    }
    fn secret(t: &str) -> Response {
        Response::AuthMessage {
            auth_message_type: AuthMessageType::Secret,
            auth_message: t.into(),
        }
    }

    #[test]
    fn switching_user_mid_conversation_cancels_and_uses_their_session() {
        let mut r = Remembered::default();
        r.sessions.insert("ana".into(), "safyre-niri".into());
        let mut g = greeter(&r);
        assert_eq!(g.session, 0);
        for c in "pw".chars() {
            g.key(Key::Char(c), 0);
        }
        g.key(Key::Enter, 0);
        g.reply(secret("Password:"), 0);
        g.reply(secret("New password:"), 0);
        g.key(Key::Char('x'), 0);
        assert_eq!(
            g.key(Key::Right, 0),
            vec![Effect::Send(Request::CancelSession)]
        );
        assert_eq!(g.users[g.user].name, "ana");
        assert_eq!(g.sessions[g.session].id, "safyre-niri");
        assert_eq!(g.flow.typed_len(), 0);
        assert_eq!(g.flow.phase, Phase::Typing);
    }

    #[test]
    fn tab_cycles_sessions_and_cancels() {
        let mut g = greeter(&Remembered::default());
        g.key(Key::Char('a'), 0);
        assert!(g.key(Key::Tab, 0).is_empty());
        assert_eq!(g.sessions[g.session].id, "safyre-niri");
        assert_eq!(g.flow.typed_len(), 0);
        g.key(Key::Tab, 0);
        assert_eq!(g.session, 0);
    }

    #[test]
    fn re_choosing_the_session_keeps_the_field() {
        let mut g = greeter(&Remembered::default());
        g.key(Key::Char('a'), 0);
        assert!(g.choose(Target::Session(0), 0).is_empty());
        assert_eq!((g.session, g.flow.typed_len()), (0, 1));
        // Tab with only one session does nothing
        let mut g = Greeter::new(
            vec![user("safyre")],
            vec![session("safyre")],
            &Remembered::default(),
        )
        .unwrap();
        g.key(Key::Char('a'), 0);
        assert!(g.key(Key::Tab, 0).is_empty());
        assert_eq!((g.session, g.flow.typed_len()), (0, 1));
    }

    #[test]
    fn a_session_choice_survives_switching_user_away_and_back() {
        let mut g = greeter(&Remembered::default());
        g.choose(Target::Session(1), 0);
        g.key(Key::Right, 0);
        assert_eq!(g.users[g.user].name, "ana");
        assert_eq!(g.session, 0);
        g.key(Key::Left, 0);
        assert_eq!(g.users[g.user].name, "safyre");
        assert_eq!(g.sessions[g.session].id, "safyre-niri");
    }

    #[test]
    fn keys_do_not_switch_user_while_checking() {
        let mut g = greeter(&Remembered::default());
        g.key(Key::Char('a'), 0);
        g.key(Key::Enter, 0);
        assert!(g.key(Key::Right, 0).is_empty());
        assert_eq!(g.user, 0);
    }

    #[test]
    fn one_user_ignores_left_and_right() {
        let mut g = Greeter::new(
            vec![user("safyre")],
            vec![session("safyre")],
            &Remembered::default(),
        )
        .unwrap();
        assert!(g.key(Key::Left, 0).is_empty());
        assert_eq!(g.user, 0);
    }

    #[test]
    fn last_user_and_session_are_preselected_and_saved() {
        let g = greeter(&Remembered::default());
        assert_eq!((g.user, g.session), (0, 0));
        let mut r = Remembered {
            last_user: Some("ana".into()),
            ..Remembered::default()
        };
        r.sessions.insert("ana".into(), "safyre-niri".into());
        r.sessions.insert("safyre".into(), "safyre".into());
        let mut g = greeter(&r);
        assert_eq!((g.user, g.session), (1, 1));
        g.choose(Target::Session(0), 0);
        let saved = g.remembered(&r);
        assert_eq!(saved.last_user.as_deref(), Some("ana"));
        assert_eq!(saved.sessions["ana"], "safyre");
        assert_eq!(saved.sessions["safyre"], "safyre");
        // an unlisted remembered user or session falls back
        let r = Remembered {
            last_user: Some("gone".into()),
            sessions: [("safyre".to_string(), "gone".to_string())].into(),
        };
        let g = greeter(&r);
        assert_eq!((g.user, g.session), (0, 0));
    }

    #[test]
    fn the_lock_screen_has_one_user_and_ignores_tab() {
        let mut g = Greeter::for_lock(user("safyre"));
        assert!(g.locking);
        assert_eq!(g.users.len(), 1);
        g.key(Key::Char('a'), 0);
        assert!(g.key(Key::Tab, 0).is_empty());
        assert_eq!(g.flow.typed_len(), 1, "tab is not a session change");
        assert!(g.choose(Target::Session(0), 0).is_empty());
    }

    #[test]
    fn no_users_or_no_sessions_is_no_greeter() {
        let r = Remembered::default();
        assert!(Greeter::new(vec![], vec![session("safyre")], &r).is_none());
        assert!(Greeter::new(vec![user("a")], vec![], &r).is_none());
    }

    #[test]
    fn wrong_and_started_stamp_the_time() {
        let mut g = greeter(&Remembered::default());
        g.key(Key::Char('a'), 0);
        g.key(Key::Enter, 0);
        g.reply(
            Response::Error {
                error_type: ErrorType::AuthError,
                description: String::new(),
            },
            1000,
        );
        assert_eq!(g.wrong_at, Some(1000));
        assert!(g.animating(1200));
        assert!(!g.animating(1000 + WRONG_MS));
    }

    #[test]
    fn power_needs_a_second_click_within_three_seconds() {
        let mut g = greeter(&Remembered::default());
        let p = Target::Power(PowerAction::Restart);
        assert!(g.choose(p, 0).is_empty());
        assert_eq!(g.choose(p, 2000), vec![Effect::Power(PowerAction::Restart)]);
        assert!(g.choose(p, 0).is_empty());
        assert!(g.choose(p, 3500).is_empty()); // re-armed, not fired
        assert_eq!(g.armed, Some((PowerAction::Restart, 3500)));
        // another bead re-arms instead of firing
        assert!(
            g.choose(Target::Power(PowerAction::ShutDown), 3600)
                .is_empty()
        );
        // any key disarms
        g.key(Key::Char('a'), 3700);
        assert_eq!(g.armed, None);
        assert_eq!(
            power_command(PowerAction::ShutDown),
            ["systemctl", "poweroff"]
        );
        assert_eq!(power_command(PowerAction::Sleep), ["systemctl", "suspend"]);
        assert_eq!(power_command(PowerAction::Restart), ["systemctl", "reboot"]);
    }

    #[test]
    fn login_now_sends_create_then_answer() {
        let (mut g, fx) = Greeter::login_now(
            user("ada"),
            vec![session("safyre-niri"), session("safyre")],
            "hunter2".into(),
        )
        .expect("a greeter");
        assert_eq!(g.users, vec![user("ada")]);
        assert_eq!(g.sessions[g.session].id, "safyre");
        assert!(!g.locking);
        assert_eq!(
            fx,
            vec![Effect::Send(Request::CreateSession {
                username: "ada".into()
            })]
        );
        assert_eq!(g.flow.phase, Phase::Checking);
        assert_eq!(
            g.reply(secret("Password:"), 0),
            vec![Effect::Send(Request::PostAuthMessageResponse {
                response: Some("hunter2".into())
            })]
        );
        let start = g.reply(Response::Success, 0);
        assert_eq!(start, vec![Effect::Send(session("safyre").start_request())]);
        assert_eq!(
            g.reply(Response::Success, 7),
            vec![
                Effect::Started,
                Effect::Exit {
                    after_ms: SWELL_MS + FADE_MS,
                    code: 0
                }
            ]
        );
    }

    #[test]
    fn login_now_none_without_sessions() {
        assert!(Greeter::login_now(user("ada"), vec![], "hunter2".into()).is_none());
    }

    #[test]
    fn effect_debug_hides_the_password() {
        let e = Effect::Send(Request::PostAuthMessageResponse {
            response: Some("hunter2".into()),
        });
        assert!(!format!("{e:?}").contains("hunter2"));
    }

    #[test]
    fn the_clock_reads_like_settings() {
        let tz = jiff::tz::TimeZone::UTC;
        let at = |h, m| {
            jiff::civil::date(2026, 12, 9)
                .at(h, m, 0, 0)
                .to_zoned(tz.clone())
                .unwrap()
        };
        let c = clock_at(&at(15, 42));
        assert_eq!(c.time, "3:42 PM");
        assert_eq!(c.date, "Wednesday 9 December");
        assert_eq!(clock_at(&at(0, 5)).time, "12:05 AM");
    }
}
