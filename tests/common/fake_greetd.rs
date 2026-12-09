//! A scripted stand-in for greetd, for tests and nested runs. See Task 2 of
//! the standalone-greeter plan for the script it follows.

use std::{
    io::{self, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};

#[derive(Default, Clone)]
pub struct FakeOptions {
    /// Pause before answering a password, like PAM's fail delay.
    pub password_delay_ms: u64,
}

pub struct FakeGreetd {
    pub path: PathBuf,
    pub log: Arc<Mutex<Vec<String>>>,
}

#[derive(PartialEq)]
enum Stage {
    Password,
    ExpiredNotice,
    NewPassword,
    Authenticated,
}

struct Session {
    user: String,
    stage: Stage,
}

pub fn start(dir: &Path, opts: FakeOptions) -> FakeGreetd {
    let path = dir.join("greetd.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind fake greetd");
    let log = Arc::new(Mutex::new(Vec::new()));
    let thread_log = log.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = thread_log.clone();
            let opts = opts.clone();
            std::thread::spawn(move || {
                let _ = serve(stream, &log, &opts);
            });
        }
    });
    FakeGreetd { path, log }
}

fn serve(mut s: UnixStream, log: &Mutex<Vec<String>>, opts: &FakeOptions) -> io::Result<()> {
    let mut session: Option<Session> = None;
    loop {
        let mut len = [0u8; 4];
        s.read_exact(&mut len)?;
        let mut body = vec![0u8; u32::from_ne_bytes(len) as usize];
        s.read_exact(&mut body)?;
        let req: Value = serde_json::from_slice(&body)?;
        let text = |k: &str| req[k].as_str().unwrap_or("").to_string();
        let say = |line: String| log.lock().unwrap().push(line);
        let reply = match req["type"].as_str().unwrap_or("") {
            "create_session" => {
                let user = text("username");
                say(format!("create_session {user}"));
                if session.is_some() {
                    error("error", "a session is already being configured")
                } else {
                    session = Some(Session {
                        user,
                        stage: Stage::Password,
                    });
                    auth("secret", "Password:")
                }
            }
            "post_auth_message_response" => {
                let pw = req["response"].as_str();
                say(format!("response {}", pw.unwrap_or("none")));
                match session.as_mut() {
                    None => error("error", "no session is being configured"),
                    Some(sess) => match sess.stage {
                        Stage::Password => {
                            std::thread::sleep(Duration::from_millis(opts.password_delay_ms));
                            if pw == Some("hunter2") && sess.user == "expired" {
                                sess.stage = Stage::ExpiredNotice;
                                auth("info", "Your password has expired.")
                            } else if pw == Some("hunter2") {
                                sess.stage = Stage::Authenticated;
                                json!({"type": "success"})
                            } else {
                                session = None;
                                error("auth_error", "Authentication failed")
                            }
                        }
                        Stage::ExpiredNotice => {
                            sess.stage = Stage::NewPassword;
                            auth("secret", "New password:")
                        }
                        Stage::NewPassword if pw.is_some_and(|p| !p.is_empty()) => {
                            sess.stage = Stage::Authenticated;
                            json!({"type": "success"})
                        }
                        Stage::NewPassword | Stage::Authenticated => {
                            session = None;
                            error("auth_error", "Authentication failed")
                        }
                    },
                }
            }
            "start_session" => {
                let join = |k: &str| {
                    req[k]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default()
                };
                say(format!("start_session {} | {}", join("cmd"), join("env")));
                session = None;
                json!({"type": "success"})
            }
            "cancel_session" => {
                say("cancel_session".to_string());
                session = None;
                json!({"type": "success"})
            }
            other => error("error", &format!("unknown request {other}")),
        };
        let out = serde_json::to_vec(&reply)?;
        s.write_all(&(out.len() as u32).to_ne_bytes())?;
        s.write_all(&out)?;
    }
}

fn auth(kind: &str, msg: &str) -> Value {
    json!({"type": "auth_message", "auth_message_type": kind, "auth_message": msg})
}

fn error(kind: &str, msg: &str) -> Value {
    json!({"type": "error", "error_type": kind, "description": msg})
}
