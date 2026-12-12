//! The first-start setup conversation as a pure state machine: no drawing,
//! no sockets. The shell sends the effects to the helper and feeds replies
//! back in.

use std::fmt;

use super::account::{valid_display, valid_password};
use super::protocol::{Network, SetupRequest, SetupResponse};
use crate::model::greeter::flow::{Key, MAX_TYPED, wipe};
use crate::model::greeter::{ARM_MS, FADE_MS, PowerAction, SWELL_MS};

pub const SHAKE_MS: u64 = 600;
/// How long a stage takes to rise into view.
pub const RISE_MS: u64 = 420;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Password,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// Asked `Status` (or `WifiList`) and has no answer yet.
    Waiting,
    Wifi {
        networks: Vec<Network>,
        chosen: Option<usize>,
    },
    Name {
        field: Field,
        show: bool,
    },
    Creating,
    Created {
        account: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShakeWhat {
    Field(Field),
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupTarget {
    Network(usize),
    NotNow,
    Eye,
    Finish,
    Field(Field),
}

#[derive(Clone, PartialEq, Eq)]
pub enum SetupEffect {
    Send(SetupRequest),
    Shake(ShakeWhat),
    /// The receiver owns the password now and must wipe it after use.
    LogIn {
        account: String,
        password: String,
    },
}

// Hand-written so a password can never reach a log.
impl fmt::Debug for SetupEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupEffect::Send(r) => f.debug_tuple("Send").field(r).finish(),
            SetupEffect::Shake(w) => f.debug_tuple("Shake").field(w).finish(),
            SetupEffect::LogIn { account, .. } => f
                .debug_struct("LogIn")
                .field("account", account)
                .field("password", &format_args!("<hidden>"))
                .finish(),
        }
    }
}

pub struct Setup {
    pub stage: Stage,
    pub shake: Option<(ShakeWhat, u64)>,
    /// The power bead under the pointer, and the one clicked once (and
    /// when): set by the shell, drawn as on the login screen.
    pub power_hover: Option<PowerAction>,
    pub power_armed: Option<(PowerAction, u64)>,
    name: String,
    password: String,
    wifi_password: String,
    /// A `WifiJoin` is out and unanswered.
    joining: bool,
    since: u64,
}

impl fmt::Debug for Setup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Setup")
            .field("stage", &self.stage)
            .field("shake", &self.shake)
            .field("power_hover", &self.power_hover)
            .field("power_armed", &self.power_armed)
            .field("name", &self.name)
            .field(
                "password",
                &format_args!("<hidden, {} chars>", self.password_len()),
            )
            .field(
                "wifi_password",
                &format_args!("<hidden, {} chars>", self.wifi_password_len()),
            )
            .field("joining", &self.joining)
            .field("since", &self.since)
            .finish()
    }
}

impl Setup {
    pub fn new() -> (Setup, Vec<SetupEffect>) {
        let s = Setup {
            stage: Stage::Waiting,
            shake: None,
            power_hover: None,
            power_armed: None,
            name: String::new(),
            password: String::new(),
            wifi_password: String::new(),
            joining: false,
            since: 0,
        };
        (s, vec![SetupEffect::Send(SetupRequest::Status)])
    }

    pub fn since(&self) -> u64 {
        self.since
    }

    pub fn name_len(&self) -> usize {
        self.name.chars().count()
    }

    pub fn shown_name(&self) -> &str {
        &self.name
    }

    pub fn password_len(&self) -> usize {
        self.password.chars().count()
    }

    pub fn shown_password(&self) -> Option<&str> {
        match self.stage {
            Stage::Name { show: true, .. } => Some(&self.password),
            _ => None,
        }
    }

    pub fn wifi_password_len(&self) -> usize {
        self.wifi_password.chars().count()
    }

    /// Something is moving: a shake, a stage rising in, the drop swelling
    /// away after the account was made, or a power bead waiting for its
    /// second click.
    pub fn animating(&self, now: u64) -> bool {
        let within = |at: u64, ms: u64| now.saturating_sub(at) < ms;
        let stage = match self.stage {
            Stage::Wifi { .. } | Stage::Name { .. } => RISE_MS,
            Stage::Created { .. } => SWELL_MS + FADE_MS,
            Stage::Waiting | Stage::Creating => 0,
        };
        matches!(self.shake, Some((_, at)) if within(at, SHAKE_MS))
            || within(self.since, stage)
            || self.power_armed.is_some_and(|(_, at)| within(at, ARM_MS))
    }

    fn go(&mut self, stage: Stage, now: u64) {
        self.stage = stage;
        self.since = now;
    }

    fn go_name(&mut self, now: u64) {
        wipe(&mut self.wifi_password);
        self.joining = false;
        self.go(
            Stage::Name {
                field: Field::Name,
                show: false,
            },
            now,
        );
    }

    fn shake_now(&mut self, what: ShakeWhat, now: u64) -> Vec<SetupEffect> {
        self.shake = Some((what, now));
        vec![SetupEffect::Shake(what)]
    }

    pub fn helper_gone(&mut self, now: u64) {
        match self.stage {
            Stage::Waiting | Stage::Wifi { .. } => self.go_name(now),
            Stage::Creating => {
                self.go(
                    Stage::Name {
                        field: Field::Password,
                        show: false,
                    },
                    now,
                );
                self.shake = Some((ShakeWhat::Field(Field::Name), now));
            }
            _ => {}
        }
    }

    pub fn reply(&mut self, r: SetupResponse, now: u64) -> Vec<SetupEffect> {
        match (&self.stage, r) {
            (Stage::Waiting, SetupResponse::Status { online: true }) => {
                self.go_name(now);
                vec![]
            }
            (Stage::Waiting, SetupResponse::Status { online: false }) => {
                vec![SetupEffect::Send(SetupRequest::WifiList)]
            }
            (Stage::Waiting, SetupResponse::Networks { mut list }) => {
                if list.is_empty() {
                    self.go_name(now);
                } else {
                    list.sort_by_key(|n| std::cmp::Reverse(n.signal));
                    self.go(
                        Stage::Wifi {
                            networks: list,
                            chosen: None,
                        },
                        now,
                    );
                }
                vec![]
            }
            (Stage::Waiting, SetupResponse::Refused { .. }) => {
                self.go_name(now);
                vec![]
            }
            (Stage::Wifi { .. }, SetupResponse::Joined) if self.joining => {
                self.go_name(now);
                vec![]
            }
            (Stage::Wifi { .. }, SetupResponse::Refused { .. }) if self.joining => {
                self.joining = false;
                wipe(&mut self.wifi_password);
                if let Stage::Wifi { chosen, .. } = &mut self.stage {
                    *chosen = None;
                }
                self.shake_now(ShakeWhat::Network, now)
            }
            (Stage::Creating, SetupResponse::Created { account }) => {
                let password = std::mem::take(&mut self.password);
                wipe(&mut self.name);
                wipe(&mut self.wifi_password);
                self.go(
                    Stage::Created {
                        account: account.clone(),
                    },
                    now,
                );
                vec![SetupEffect::LogIn { account, password }]
            }
            (Stage::Creating, SetupResponse::Refused { .. }) => {
                self.go(
                    Stage::Name {
                        field: Field::Password,
                        show: false,
                    },
                    now,
                );
                self.shake_now(ShakeWhat::Field(Field::Name), now)
            }
            _ => vec![],
        }
    }

    pub fn click(&mut self, t: SetupTarget, now: u64) -> Vec<SetupEffect> {
        match (&self.stage, t) {
            (Stage::Wifi { .. }, SetupTarget::NotNow) => {
                self.go_name(now);
                vec![]
            }
            (Stage::Wifi { networks, .. }, SetupTarget::Network(i)) if !self.joining => {
                let Some(n) = networks.get(i) else {
                    return vec![];
                };
                wipe(&mut self.wifi_password);
                if n.secured {
                    if let Stage::Wifi { chosen, .. } = &mut self.stage {
                        *chosen = Some(i);
                    }
                    vec![]
                } else {
                    let ssid = n.ssid.clone();
                    self.joining = true;
                    vec![SetupEffect::Send(SetupRequest::WifiJoin {
                        ssid,
                        password: None,
                    })]
                }
            }
            (Stage::Name { .. }, SetupTarget::Field(f)) => {
                if let Stage::Name { field, .. } = &mut self.stage {
                    *field = f;
                }
                vec![]
            }
            (Stage::Name { .. }, SetupTarget::Eye) => {
                if let Stage::Name { show, .. } = &mut self.stage {
                    *show = !*show;
                }
                vec![]
            }
            (Stage::Name { .. }, SetupTarget::Finish) => self.finish(now),
            _ => vec![],
        }
    }

    fn finish(&mut self, now: u64) -> Vec<SetupEffect> {
        if !valid_display(&self.name) {
            return self.shake_now(ShakeWhat::Field(Field::Name), now);
        }
        if !valid_password(&self.password) {
            return self.shake_now(ShakeWhat::Field(Field::Password), now);
        }
        self.go(Stage::Creating, now);
        vec![SetupEffect::Send(SetupRequest::CreateAccount {
            display: self.name.clone(),
            password: self.password.clone(),
        })]
    }

    pub fn key(&mut self, k: Key, now: u64) -> Vec<SetupEffect> {
        match &self.stage {
            Stage::Wifi { networks, chosen } => {
                if self.joining {
                    return vec![];
                }
                match (k, *chosen) {
                    (Key::Escape, None) => self.go_name(now),
                    (Key::Escape, Some(_)) => {
                        wipe(&mut self.wifi_password);
                        if let Stage::Wifi { chosen, .. } = &mut self.stage {
                            *chosen = None;
                        }
                    }
                    (Key::Enter, Some(i)) => {
                        let Some(n) = networks.get(i) else {
                            return vec![];
                        };
                        if self.wifi_password.is_empty() {
                            return self.shake_now(ShakeWhat::Network, now);
                        }
                        let ssid = n.ssid.clone();
                        self.joining = true;
                        return vec![SetupEffect::Send(SetupRequest::WifiJoin {
                            ssid,
                            password: Some(self.wifi_password.clone()),
                        })];
                    }
                    (k, Some(_)) => edit(&mut self.wifi_password, k),
                    _ => {}
                }
                vec![]
            }
            Stage::Name { field, .. } => {
                let field = *field;
                match (k, field) {
                    (Key::Enter | Key::Tab, Field::Name) => self.set_field(Field::Password),
                    (Key::Tab, Field::Password) => self.set_field(Field::Name),
                    (Key::Enter, Field::Password) => return self.finish(now),
                    (Key::Escape, _) => {}
                    (k, Field::Name) => edit(&mut self.name, k),
                    (k, Field::Password) => edit(&mut self.password, k),
                }
                vec![]
            }
            _ => vec![],
        }
    }

    fn set_field(&mut self, f: Field) {
        if let Stage::Name { field, .. } = &mut self.stage {
            *field = f;
        }
    }
}

/// Typing into one secret or text field; other keys do nothing.
fn edit(s: &mut String, k: Key) {
    match k {
        Key::Char(c) if !c.is_control() && s.chars().count() < MAX_TYPED => s.push(c),
        Key::Backspace => {
            s.pop();
        }
        _ => {}
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        wipe(&mut self.name);
        wipe(&mut self.password);
        wipe(&mut self.wifi_password);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(ssid: &str, secured: bool, signal: u8) -> Network {
        Network {
            ssid: ssid.into(),
            secured,
            signal,
        }
    }

    fn type_str(s: &mut Setup, text: &str) {
        for c in text.chars() {
            s.key(Key::Char(c), 0);
        }
    }

    fn offline() -> Setup {
        let (mut s, fx) = Setup::new();
        assert_eq!(fx, vec![SetupEffect::Send(SetupRequest::Status)]);
        let fx = s.reply(SetupResponse::Status { online: false }, 1);
        assert_eq!(fx, vec![SetupEffect::Send(SetupRequest::WifiList)]);
        s
    }

    fn wifi() -> Setup {
        let mut s = offline();
        s.reply(
            SetupResponse::Networks {
                list: vec![
                    net("weak", true, 20),
                    net("open", false, 50),
                    net("home", true, 90),
                ],
            },
            2,
        );
        s
    }

    fn name_stage() -> Setup {
        let (mut s, _) = Setup::new();
        s.reply(SetupResponse::Status { online: true }, 1);
        s
    }

    #[test]
    fn online_goes_go_name() {
        let s = name_stage();
        assert_eq!(
            s.stage,
            Stage::Name {
                field: Field::Name,
                show: false
            }
        );
        assert_eq!(s.since(), 1);
    }

    #[test]
    fn new_waits() {
        let (s, _) = Setup::new();
        assert_eq!(s.stage, Stage::Waiting);
        assert_eq!(s.since(), 0);
    }

    #[test]
    fn offline_lists_networks_strongest_first() {
        let s = wifi();
        match &s.stage {
            Stage::Wifi { networks, chosen } => {
                let names: Vec<_> = networks.iter().map(|n| n.ssid.as_str()).collect();
                assert_eq!(names, ["home", "open", "weak"]);
                assert_eq!(*chosen, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_networks_goes_go_name() {
        let mut s = offline();
        s.reply(SetupResponse::Networks { list: vec![] }, 2);
        assert!(matches!(s.stage, Stage::Name { .. }));
    }

    #[test]
    fn refused_list_goes_go_name() {
        let mut s = offline();
        s.reply(SetupResponse::Refused { why: "x".into() }, 2);
        assert!(matches!(s.stage, Stage::Name { .. }));
    }

    #[test]
    fn secured_network_takes_password_then_joins() {
        let mut s = wifi();
        assert!(s.click(SetupTarget::Network(0), 3).is_empty());
        assert!(matches!(
            s.stage,
            Stage::Wifi {
                chosen: Some(0),
                ..
            }
        ));
        type_str(&mut s, "pw1");
        assert_eq!(s.wifi_password_len(), 3);
        let fx = s.key(Key::Enter, 4);
        assert_eq!(
            fx,
            vec![SetupEffect::Send(SetupRequest::WifiJoin {
                ssid: "home".into(),
                password: Some("pw1".into())
            })]
        );
    }

    #[test]
    fn open_network_joins_at_once() {
        let mut s = wifi();
        let fx = s.click(SetupTarget::Network(1), 3);
        assert_eq!(
            fx,
            vec![SetupEffect::Send(SetupRequest::WifiJoin {
                ssid: "open".into(),
                password: None
            })]
        );
    }

    #[test]
    fn joined_goes_go_name() {
        let mut s = wifi();
        s.click(SetupTarget::Network(1), 3);
        s.reply(SetupResponse::Joined, 4);
        assert!(matches!(s.stage, Stage::Name { .. }));
        assert_eq!(s.since(), 4);
        assert_eq!(s.wifi_password_len(), 0);
    }

    #[test]
    fn wifi_wrong_password_shakes_and_keeps_list() {
        let mut s = wifi();
        s.click(SetupTarget::Network(0), 3);
        type_str(&mut s, "bad");
        s.key(Key::Enter, 4);
        let fx = s.reply(SetupResponse::Refused { why: "x".into() }, 5);
        assert_eq!(fx, vec![SetupEffect::Shake(ShakeWhat::Network)]);
        assert_eq!(s.shake, Some((ShakeWhat::Network, 5)));
        assert_eq!(s.wifi_password_len(), 0);
        match &s.stage {
            Stage::Wifi { networks, chosen } => {
                assert_eq!(networks.len(), 3);
                assert_eq!(*chosen, None);
            }
            other => panic!("{other:?}"),
        }
        assert!(s.animating(5));
        assert!(!s.animating(5 + SHAKE_MS));
    }

    #[test]
    fn not_now_always_reaches_name() {
        let mut s = wifi();
        s.click(SetupTarget::NotNow, 3);
        assert!(matches!(s.stage, Stage::Name { .. }));
        let mut s = wifi();
        s.key(Key::Escape, 3);
        assert!(matches!(s.stage, Stage::Name { .. }));
        // Even with a secured network chosen and a password typed.
        let mut s = wifi();
        s.click(SetupTarget::Network(0), 3);
        type_str(&mut s, "pw");
        s.click(SetupTarget::NotNow, 4);
        assert!(matches!(s.stage, Stage::Name { .. }));
        assert_eq!(s.wifi_password_len(), 0);
    }

    #[test]
    fn escape_with_choice_unchooses_and_wipes() {
        let mut s = wifi();
        s.click(SetupTarget::Network(0), 3);
        type_str(&mut s, "pw");
        s.key(Key::Escape, 4);
        assert!(matches!(s.stage, Stage::Wifi { chosen: None, .. }));
        assert_eq!(s.wifi_password_len(), 0);
    }

    #[test]
    fn enter_and_tab_on_name_go_to_password() {
        for k in [Key::Enter, Key::Tab] {
            let mut s = name_stage();
            s.key(k, 2);
            assert_eq!(
                s.stage,
                Stage::Name {
                    field: Field::Password,
                    show: false
                }
            );
        }
    }

    #[test]
    fn bad_name_shakes_name() {
        let mut s = name_stage();
        type_str(&mut s, "123");
        s.key(Key::Enter, 2);
        type_str(&mut s, "pw");
        let fx = s.key(Key::Enter, 3);
        assert_eq!(fx, vec![SetupEffect::Shake(ShakeWhat::Field(Field::Name))]);
        assert!(matches!(s.stage, Stage::Name { .. }));
    }

    #[test]
    fn empty_password_shakes_password() {
        let mut s = name_stage();
        type_str(&mut s, "Ada");
        s.key(Key::Enter, 2);
        let fx = s.key(Key::Enter, 3);
        assert_eq!(
            fx,
            vec![SetupEffect::Shake(ShakeWhat::Field(Field::Password))]
        );
        assert_eq!(s.shake, Some((ShakeWhat::Field(Field::Password), 3)));
        let fx = s.click(SetupTarget::Finish, 4);
        assert_eq!(
            fx,
            vec![SetupEffect::Shake(ShakeWhat::Field(Field::Password))]
        );
    }

    fn creating() -> Setup {
        let mut s = name_stage();
        type_str(&mut s, "Ada Lovelace");
        s.key(Key::Enter, 2);
        type_str(&mut s, "hunter2");
        let fx = s.key(Key::Enter, 3);
        assert_eq!(
            fx,
            vec![SetupEffect::Send(SetupRequest::CreateAccount {
                display: "Ada Lovelace".into(),
                password: "hunter2".into()
            })]
        );
        assert_eq!(s.stage, Stage::Creating);
        s
    }

    #[test]
    fn finish_click_creates() {
        let mut s = name_stage();
        type_str(&mut s, "Ada");
        s.key(Key::Enter, 2);
        type_str(&mut s, "pw");
        let fx = s.click(SetupTarget::Finish, 3);
        assert!(matches!(
            fx.as_slice(),
            [SetupEffect::Send(SetupRequest::CreateAccount { .. })]
        ));
    }

    #[test]
    fn created_logs_in_and_wipes() {
        let mut s = creating();
        let fx = s.reply(
            SetupResponse::Created {
                account: "ada".into(),
            },
            4,
        );
        assert_eq!(
            fx,
            vec![SetupEffect::LogIn {
                account: "ada".into(),
                password: "hunter2".into()
            }]
        );
        assert_eq!(
            s.stage,
            Stage::Created {
                account: "ada".into()
            }
        );
        assert_eq!(s.name_len(), 0);
        assert_eq!(s.password_len(), 0);
    }

    #[test]
    fn creating_refused_returns_to_password_with_shake() {
        let mut s = creating();
        let fx = s.reply(SetupResponse::Refused { why: "x".into() }, 4);
        assert_eq!(fx, vec![SetupEffect::Shake(ShakeWhat::Field(Field::Name))]);
        assert_eq!(
            s.stage,
            Stage::Name {
                field: Field::Password,
                show: false
            }
        );
        assert_eq!(s.name_len(), 12);
    }

    #[test]
    fn creating_ignores_keys() {
        let mut s = creating();
        for k in [
            Key::Char('x'),
            Key::Backspace,
            Key::Enter,
            Key::Escape,
            Key::Tab,
        ] {
            assert!(s.key(k, 4).is_empty());
        }
        assert_eq!(s.stage, Stage::Creating);
        assert_eq!(s.password_len(), 7);
        assert!(s.click(SetupTarget::Eye, 4).is_empty());
    }

    #[test]
    fn helper_gone_cases() {
        let (mut s, _) = Setup::new();
        s.helper_gone(1);
        assert!(matches!(s.stage, Stage::Name { .. }));
        let mut s = wifi();
        s.helper_gone(3);
        assert!(matches!(s.stage, Stage::Name { .. }));
        let mut s = creating();
        s.helper_gone(4);
        assert!(matches!(s.stage, Stage::Name { .. }));
        assert!(s.shake.is_some());
        assert_eq!(s.since(), 4);
    }

    #[test]
    fn mismatched_replies_ignored() {
        let mut s = name_stage();
        assert!(s.reply(SetupResponse::Joined, 5).is_empty());
        assert!(
            s.reply(
                SetupResponse::Created {
                    account: "x".into()
                },
                5
            )
            .is_empty()
        );
        assert!(
            s.reply(SetupResponse::Refused { why: "x".into() }, 5)
                .is_empty()
        );
        assert_eq!(s.since(), 1);
        assert!(s.shake.is_none());
        let mut s = wifi();
        assert!(s.reply(SetupResponse::Joined, 5).is_empty());
        assert!(matches!(s.stage, Stage::Wifi { .. }));
    }

    #[test]
    fn escape_in_name_clears_nothing() {
        let mut s = name_stage();
        type_str(&mut s, "Ada");
        s.key(Key::Enter, 2);
        type_str(&mut s, "pw");
        s.key(Key::Escape, 3);
        assert_eq!(s.name_len(), 3);
        assert_eq!(s.password_len(), 2);
    }

    #[test]
    fn eye_shows_password_and_field_click_focuses() {
        let mut s = name_stage();
        s.click(SetupTarget::Field(Field::Password), 2);
        type_str(&mut s, "pw");
        assert_eq!(s.shown_password(), None);
        s.click(SetupTarget::Eye, 3);
        assert_eq!(s.shown_password(), Some("pw"));
        s.click(SetupTarget::Field(Field::Name), 4);
        type_str(&mut s, "Ada");
        assert_eq!(s.shown_name(), "Ada");
        s.key(Key::Backspace, 5);
        assert_eq!(s.shown_name(), "Ad");
    }

    #[test]
    fn control_chars_ignored_and_max_512() {
        let mut s = name_stage();
        s.key(Key::Char('\n'), 2);
        assert_eq!(s.name_len(), 0);
        for _ in 0..(MAX_TYPED + 10) {
            s.key(Key::Char('a'), 2);
        }
        assert_eq!(s.name_len(), MAX_TYPED);
        s.key(Key::Enter, 2);
        for _ in 0..(MAX_TYPED + 10) {
            s.key(Key::Char('b'), 2);
        }
        assert_eq!(s.password_len(), MAX_TYPED);
        let mut s = wifi();
        s.click(SetupTarget::Network(0), 3);
        for _ in 0..(MAX_TYPED + 10) {
            s.key(Key::Char('c'), 3);
        }
        assert_eq!(s.wifi_password_len(), MAX_TYPED);
    }

    #[test]
    fn debug_hides_passwords() {
        let mut s = wifi();
        s.click(SetupTarget::Network(0), 3);
        type_str(&mut s, "sekrit1");
        let d = format!("{s:?}");
        assert!(!d.contains("sekrit1"));
        let e = SetupEffect::LogIn {
            account: "ada".into(),
            password: "sekrit2".into(),
        };
        assert!(!format!("{e:?}").contains("sekrit2"));
        let mut s = creating();
        assert!(!format!("{s:?}").contains("hunter2"));
        let fx = s.reply(
            SetupResponse::Created {
                account: "ada".into(),
            },
            4,
        );
        assert!(!format!("{fx:?}").contains("hunter2"));
    }
}
