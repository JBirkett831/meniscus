//! The login conversation with greetd, as a pure state machine. Every
//! greetd message sent is remembered in `awaiting`, so each reply can be
//! matched to what it answers (replies to a cancel are ignored).

use std::collections::VecDeque;

use super::protocol::{AuthMessageType, ErrorType, Request, Response};
use super::sessions::Session;
use super::{Effect, FADE_MS, SWELL_MS};

pub const MAX_TYPED: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Typing,
    Checking,
    Prompt { echo: bool, text: String },
    Starting,
    Started,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    Enter,
    Escape,
    Left,
    Right,
    Tab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    Create,
    Answer,
    Start,
    Cancel,
}

pub struct Flow {
    pub phase: Phase,
    pub note: Option<String>,
    typed: String,
    first_answer: Option<String>,
    /// How many characters the last Enter sent (never the characters), so
    /// the screen can show them while greetd checks.
    sent_len: usize,
    open: bool,
    awaiting: VecDeque<Sent>,
}

// Hand-written so a typed password can never reach a log.
impl std::fmt::Debug for Flow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Flow")
            .field("phase", &self.phase)
            .field("note", &self.note)
            .field(
                "typed",
                &format_args!("<hidden, {} chars>", self.typed_len()),
            )
            .field("first_answer", &self.first_answer.is_some())
            .field("sent_len", &self.sent_len)
            .field("open", &self.open)
            .field("awaiting", &self.awaiting)
            .finish()
    }
}

/// Overwrites a secret with zeros (safe code) and empties it.
pub(crate) fn wipe(s: &mut String) {
    let mut bytes = std::mem::take(s).into_bytes();
    bytes.fill(0);
    // Keeps the compiler from dropping the fill as a dead store.
    std::hint::black_box(&bytes);
}

pub(crate) fn wipe_opt(s: &mut Option<String>) {
    if let Some(mut s) = s.take() {
        wipe(&mut s);
    }
}

impl Default for Flow {
    fn default() -> Self {
        Self::new()
    }
}

impl Flow {
    pub fn new() -> Flow {
        Flow {
            phase: Phase::Typing,
            note: None,
            typed: String::new(),
            first_answer: None,
            sent_len: 0,
            open: false,
            awaiting: VecDeque::new(),
        }
    }

    pub fn typed_len(&self) -> usize {
        self.typed.chars().count()
    }

    /// The characters sent by the last Enter, while greetd checks them or
    /// the session starts; 0 otherwise.
    pub fn sent_len(&self) -> usize {
        match self.phase {
            Phase::Checking | Phase::Starting => self.sent_len,
            _ => 0,
        }
    }

    /// Only a visible prompt shows what is typed; passwords never do.
    pub fn shown_text(&self) -> Option<&str> {
        match self.phase {
            Phase::Prompt { echo: true, .. } => Some(&self.typed),
            _ => None,
        }
    }

    fn send(&mut self, r: Request, sent: Sent) -> Effect {
        self.awaiting.push_back(sent);
        Effect::Send(r)
    }

    fn editing(&self) -> bool {
        matches!(self.phase, Phase::Typing | Phase::Prompt { .. })
    }

    /// Clears the field and closes any open greetd session. Only acts while
    /// the user is editing (Typing or Prompt).
    pub fn cancel(&mut self) -> Vec<Effect> {
        if !self.editing() {
            return vec![];
        }
        wipe(&mut self.typed);
        wipe_opt(&mut self.first_answer);
        self.sent_len = 0;
        self.note = None;
        self.phase = Phase::Typing;
        if self.open {
            self.open = false;
            vec![self.send(Request::CancelSession, Sent::Cancel)]
        } else {
            vec![]
        }
    }

    pub fn key(&mut self, k: Key, user: &str) -> Vec<Effect> {
        if !self.editing() {
            return vec![];
        }
        match k {
            Key::Char(c) => {
                if self.typed_len() < MAX_TYPED {
                    self.typed.push(c);
                }
                vec![]
            }
            Key::Backspace => {
                self.typed.pop();
                vec![]
            }
            Key::Escape => self.cancel(),
            Key::Enter => self.enter(user),
            // User and session changes are the Greeter's business.
            Key::Left | Key::Right | Key::Tab => vec![],
        }
    }

    fn enter(&mut self, user: &str) -> Vec<Effect> {
        match self.phase {
            Phase::Typing => {
                if self.typed.is_empty() {
                    return vec![];
                }
                let mut fx = vec![];
                if self.open {
                    fx.push(self.send(Request::CancelSession, Sent::Cancel));
                }
                self.sent_len = self.typed_len();
                self.first_answer = Some(std::mem::take(&mut self.typed));
                self.note = None;
                self.open = true;
                self.phase = Phase::Checking;
                fx.push(self.send(
                    Request::CreateSession {
                        username: user.to_string(),
                    },
                    Sent::Create,
                ));
                fx
            }
            Phase::Prompt { .. } => {
                self.sent_len = self.typed_len();
                let answer = std::mem::take(&mut self.typed);
                self.phase = Phase::Checking;
                vec![self.send(
                    Request::PostAuthMessageResponse {
                        response: Some(answer),
                    },
                    Sent::Answer,
                )]
            }
            _ => vec![],
        }
    }

    pub fn reply(&mut self, r: Response, session: &Session) -> Vec<Effect> {
        match self.awaiting.pop_front() {
            None | Some(Sent::Cancel) => vec![],
            Some(sent) => self.handle(sent, r, session),
        }
    }

    fn handle(&mut self, sent: Sent, r: Response, session: &Session) -> Vec<Effect> {
        match r {
            Response::Success if sent == Sent::Start => {
                self.phase = Phase::Started;
                self.sent_len = 0;
                self.open = false;
                vec![
                    Effect::Started,
                    Effect::Exit {
                        after_ms: SWELL_MS + FADE_MS,
                        code: 0,
                    },
                ]
            }
            Response::Success => {
                self.phase = Phase::Starting;
                vec![self.send(session.start_request(), Sent::Start)]
            }
            Response::Error {
                error_type,
                description,
            } => {
                self.open = false;
                wipe(&mut self.typed);
                wipe_opt(&mut self.first_answer);
                self.sent_len = 0;
                self.note = Some(if sent == Sent::Start {
                    format!("Couldn't start {}", session.name)
                } else if error_type == ErrorType::AuthError {
                    "Try again".to_string()
                } else {
                    description
                });
                self.phase = Phase::Typing;
                vec![
                    self.send(Request::CancelSession, Sent::Cancel),
                    Effect::Wrong,
                ]
            }
            Response::AuthMessage {
                auth_message_type,
                auth_message,
            } => match auth_message_type {
                AuthMessageType::Info | AuthMessageType::Error => {
                    self.note = Some(auth_message);
                    vec![self.send(
                        Request::PostAuthMessageResponse { response: None },
                        Sent::Answer,
                    )]
                }
                AuthMessageType::Secret | AuthMessageType::Visible => {
                    if let Some(first) = self.first_answer.take() {
                        vec![self.send(
                            Request::PostAuthMessageResponse {
                                response: Some(first),
                            },
                            Sent::Answer,
                        )]
                    } else {
                        self.sent_len = 0;
                        self.phase = Phase::Prompt {
                            echo: auth_message_type == AuthMessageType::Visible,
                            text: auth_message,
                        };
                        vec![]
                    }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::greeter::Effect;
    use crate::model::greeter::protocol::{AuthMessageType, ErrorType, Request, Response};
    use crate::model::greeter::sessions::Session;

    fn session() -> Session {
        Session {
            id: "safyre".into(),
            name: "Safyre".into(),
            argv: vec!["/usr/bin/safyre-session".into()],
            desktop_names: "meniscus".into(),
        }
    }
    fn type_str(f: &mut Flow, s: &str) {
        for c in s.chars() {
            f.key(Key::Char(c), "safyre");
        }
    }
    fn secret(t: &str) -> Response {
        Response::AuthMessage {
            auth_message_type: AuthMessageType::Secret,
            auth_message: t.into(),
        }
    }
    fn auth_error() -> Response {
        Response::Error {
            error_type: ErrorType::AuthError,
            description: "Authentication failed".into(),
        }
    }
    fn answer(s: &str) -> Effect {
        Effect::Send(Request::PostAuthMessageResponse {
            response: Some(s.into()),
        })
    }
    fn create(u: &str) -> Effect {
        Effect::Send(Request::CreateSession { username: u.into() })
    }
    fn cancel() -> Effect {
        Effect::Send(Request::CancelSession)
    }

    #[test]
    fn password_is_sent_byte_exact_and_never_shown() {
        let mut f = Flow::new();
        type_str(&mut f, "pä ss");
        assert_eq!(f.typed_len(), 5);
        assert_eq!(f.shown_text(), None);
        assert_eq!(f.key(Key::Enter, "safyre"), vec![create("safyre")]);
        assert_eq!(f.phase, Phase::Checking);
        assert_eq!(
            f.reply(secret("Password:"), &session()),
            vec![answer("pä ss")]
        );
        assert_eq!(f.typed_len(), 0);
        assert_eq!(f.shown_text(), None);
    }

    #[test]
    fn flow_debug_hides_the_password() {
        let mut f = Flow::new();
        type_str(&mut f, "hunter2");
        assert!(!format!("{f:?}").contains("hunter2"));
        f.key(Key::Enter, "safyre");
        assert!(!format!("{f:?}").contains("hunter2"));
        let mut g = crate::model::greeter::Greeter::new(
            vec![crate::model::greeter::users::User {
                name: "safyre".into(),
                display: "Safyre".into(),
                uid: 1000,
            }],
            vec![session()],
            &Default::default(),
        )
        .unwrap();
        for c in "hunter2".chars() {
            g.key(Key::Char(c), 0);
        }
        assert!(!format!("{g:?}").contains("hunter2"));
        g.key(Key::Enter, 0);
        assert!(!format!("{g:?}").contains("hunter2"));
    }

    #[test]
    fn the_sent_length_lasts_while_checking_and_starting() {
        let mut f = Flow::new();
        type_str(&mut f, "hunter2");
        assert_eq!(f.sent_len(), 0);
        f.key(Key::Enter, "safyre");
        assert_eq!((f.typed_len(), f.sent_len()), (0, 7));
        f.reply(secret("Password:"), &session());
        assert_eq!(f.sent_len(), 7);
        f.reply(Response::Success, &session());
        assert_eq!((f.phase.clone(), f.sent_len()), (Phase::Starting, 7));
        f.reply(Response::Success, &session());
        assert_eq!(f.sent_len(), 0);
        // a wrong password and a new prompt both clear it
        let mut f = Flow::new();
        type_str(&mut f, "bad");
        f.key(Key::Enter, "safyre");
        f.reply(auth_error(), &session());
        assert_eq!(f.sent_len(), 0);
        type_str(&mut f, "pw");
        f.key(Key::Enter, "safyre");
        f.reply(Response::Success, &session()); // to the cancel
        f.reply(secret("Password:"), &session());
        f.reply(secret("New password:"), &session());
        assert_eq!(f.sent_len(), 0);
        type_str(&mut f, "abcd");
        f.key(Key::Enter, "safyre");
        assert_eq!(f.sent_len(), 4);
    }

    #[test]
    fn empty_enter_does_nothing() {
        let mut f = Flow::new();
        assert!(f.key(Key::Enter, "safyre").is_empty());
        assert_eq!(f.phase, Phase::Typing);
    }

    #[test]
    fn right_password_starts_the_chosen_session_then_exits() {
        let mut f = Flow::new();
        type_str(&mut f, "pw");
        f.key(Key::Enter, "safyre");
        f.reply(secret("Password:"), &session());
        assert_eq!(
            f.reply(Response::Success, &session()),
            vec![Effect::Send(session().start_request())]
        );
        assert_eq!(f.phase, Phase::Starting);
        assert_eq!(
            f.reply(Response::Success, &session()),
            vec![
                Effect::Started,
                Effect::Exit {
                    after_ms: 800,
                    code: 0
                }
            ]
        );
        assert_eq!(f.phase, Phase::Started);
    }

    #[test]
    fn wrong_password_cancels_and_says_try_again() {
        let mut f = Flow::new();
        type_str(&mut f, "bad");
        f.key(Key::Enter, "safyre");
        f.reply(secret("Password:"), &session());
        let fx = f.reply(auth_error(), &session());
        assert!(fx.contains(&cancel()) && fx.contains(&Effect::Wrong));
        assert_eq!(f.phase, Phase::Typing);
        assert_eq!(f.note.as_deref(), Some("Try again"));
        type_str(&mut f, "good");
        // no second cancel: the session is already closed
        assert_eq!(f.key(Key::Enter, "safyre"), vec![create("safyre")]);
        // the reply to the cancel is ignored whatever it says
        assert!(f.reply(Response::Success, &session()).is_empty());
        assert_eq!(f.phase, Phase::Checking);
        assert_eq!(
            f.reply(secret("Password:"), &session()),
            vec![answer("good")]
        );
    }

    #[test]
    fn a_failed_cancel_reply_is_ignored_too() {
        let mut f = Flow::new();
        type_str(&mut f, "bad");
        f.key(Key::Enter, "safyre");
        f.reply(auth_error(), &session());
        type_str(&mut f, "x");
        f.key(Key::Enter, "safyre");
        assert!(f.reply(auth_error(), &session()).is_empty());
        assert_eq!(f.phase, Phase::Checking);
    }

    #[test]
    fn auth_error_during_create_wipes_and_sends_cancel() {
        let mut f = Flow::new();
        type_str(&mut f, "bad");
        f.key(Key::Enter, "safyre");
        let fx = f.reply(
            Response::Error {
                error_type: ErrorType::Error,
                description: "no such user".into(),
            },
            &session(),
        );
        assert_eq!(fx, vec![cancel(), Effect::Wrong]);
        assert_eq!(f.note.as_deref(), Some("no such user"));
        assert_eq!(f.typed_len(), 0);
    }

    #[test]
    fn expired_password_takes_more_steps() {
        let mut f = Flow::new();
        type_str(&mut f, "old");
        f.key(Key::Enter, "safyre");
        f.reply(secret("Password:"), &session());
        let fx = f.reply(
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Info,
                auth_message: "Your password has expired.".into(),
            },
            &session(),
        );
        assert_eq!(
            fx,
            vec![Effect::Send(Request::PostAuthMessageResponse {
                response: None
            })]
        );
        assert_eq!(f.note.as_deref(), Some("Your password has expired."));
        assert!(f.reply(secret("New password:"), &session()).is_empty());
        assert_eq!(
            f.phase,
            Phase::Prompt {
                echo: false,
                text: "New password:".into()
            }
        );
        type_str(&mut f, "new");
        assert_eq!(f.typed_len(), 3);
        assert_eq!(f.shown_text(), None);
        assert_eq!(f.key(Key::Enter, "safyre"), vec![answer("new")]);
        assert_eq!(f.phase, Phase::Checking);
    }

    #[test]
    fn a_visible_prompt_shows_what_is_typed() {
        let mut f = Flow::new();
        type_str(&mut f, "pw");
        f.key(Key::Enter, "safyre");
        f.reply(secret("Password:"), &session());
        f.reply(
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Visible,
                auth_message: "Code:".into(),
            },
            &session(),
        );
        type_str(&mut f, "123");
        assert_eq!(f.shown_text(), Some("123"));
        f.key(Key::Backspace, "safyre");
        assert_eq!(f.shown_text(), Some("12"));
    }

    #[test]
    fn keys_during_checking_are_ignored() {
        let mut f = Flow::new();
        type_str(&mut f, "pw");
        f.key(Key::Enter, "safyre");
        assert!(f.key(Key::Char('x'), "safyre").is_empty());
        assert!(f.key(Key::Enter, "safyre").is_empty());
        assert!(f.key(Key::Escape, "safyre").is_empty());
        assert_eq!(f.typed_len(), 0);
        assert_eq!(f.phase, Phase::Checking);
        // and nothing typed then leaks into the next try
        f.reply(auth_error(), &session());
        assert_eq!(f.typed_len(), 0);
    }

    #[test]
    fn escape_at_a_prompt_cancels_and_clears() {
        let mut f = Flow::new();
        type_str(&mut f, "pw");
        f.key(Key::Enter, "safyre");
        f.reply(secret("Password:"), &session());
        f.reply(secret("New password:"), &session());
        type_str(&mut f, "abc");
        assert_eq!(f.key(Key::Escape, "safyre"), vec![cancel()]);
        assert_eq!(f.phase, Phase::Typing);
        assert_eq!(f.typed_len(), 0);
        // the closed session is not cancelled twice
        type_str(&mut f, "x");
        assert_eq!(f.key(Key::Enter, "safyre"), vec![create("safyre")]);
    }

    #[test]
    fn escape_in_typing_clears_the_field() {
        let mut f = Flow::new();
        type_str(&mut f, "abc");
        assert!(f.key(Key::Escape, "safyre").is_empty());
        assert_eq!(f.typed_len(), 0);
    }

    #[test]
    fn typed_text_is_capped() {
        let mut f = Flow::new();
        for _ in 0..(MAX_TYPED + 10) {
            f.key(Key::Char('a'), "safyre");
        }
        assert_eq!(f.typed_len(), MAX_TYPED);
    }

    #[test]
    fn start_failure_names_the_session() {
        let mut f = Flow::new();
        type_str(&mut f, "pw");
        f.key(Key::Enter, "safyre");
        f.reply(secret("Password:"), &session());
        f.reply(Response::Success, &session());
        let fx = f.reply(
            Response::Error {
                error_type: ErrorType::Error,
                description: "boom".into(),
            },
            &session(),
        );
        assert_eq!(fx, vec![cancel(), Effect::Wrong]);
        assert_eq!(f.note.as_deref(), Some("Couldn't start Safyre"));
        assert_eq!(f.phase, Phase::Typing);
    }
}
