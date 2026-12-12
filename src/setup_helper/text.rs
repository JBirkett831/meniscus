//! The plain text side of `safyre-setup-helper`: `--people` (how many people
//! accounts there are) and `--text` (ask for the first account on the
//! terminal, when the login screen cannot). `--text` runs unprivileged, as
//! greetd, and talks to the same socket as the login screen.
//!
//! The only words it ever prints are the two prompts, `your name` and
//! `password`; a refusal is a bell (`\a`) and the questions again.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
};

use rustix::{
    stdio::stdin,
    termios::{LocalModes, OptionalActions, Termios, isatty, tcgetattr, tcsetattr},
};

use crate::model::{
    greeter::{
        flow::wipe,
        users::{login_range, parse_passwd},
    },
    setup::{
        protocol::{SetupRequest, SetupResponse, decode_response, encode},
        valid_display, valid_password,
    },
};

/// How many people accounts `passwd` has, in the UID range `login_defs` says.
pub fn count_people(passwd: &str, login_defs: &str) -> usize {
    parse_passwd(passwd, login_range(login_defs)).len()
}

/// `--people`: the count on stdout. Err if the passwd file can't be read.
pub fn people(passwd_path: &str, login_defs_path: &str, out: &mut dyn Write) -> io::Result<()> {
    let passwd = std::fs::read_to_string(passwd_path)?;
    // A missing login.defs just means the default range.
    let defs = std::fs::read_to_string(login_defs_path).unwrap_or_default();
    writeln!(out, "{}", count_people(&passwd, &defs))
}

/// Reads answers from the keyboard.
pub trait Ask {
    /// One line without its newline; `None` at end of input. A `secret` is
    /// not echoed.
    fn line(&mut self, secret: bool) -> Option<String>;
}

/// Turns terminal echo off, and back on when dropped (every exit path).
struct NoEcho(Termios);

impl NoEcho {
    fn new() -> Option<NoEcho> {
        let fd = stdin();
        if !isatty(fd) {
            return None;
        }
        let saved = tcgetattr(fd).ok()?;
        let mut quiet = saved.clone();
        quiet.local_modes.remove(LocalModes::ECHO);
        tcsetattr(fd, OptionalActions::Flush, &quiet).ok()?;
        Some(NoEcho(saved))
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        let _ = tcsetattr(stdin(), OptionalActions::Flush, &self.0);
    }
}

/// The real keyboard (standard input).
pub struct Keyboard;

impl Ask for Keyboard {
    fn line(&mut self, secret: bool) -> Option<String> {
        let guard = if secret { NoEcho::new() } else { None };
        let mut s = String::new();
        let got = io::stdin().lock().read_line(&mut s);
        if guard.is_some() {
            // The Enter key wasn't echoed.
            let _ = io::stdout().write_all(b"\n");
        }
        drop(guard);
        match got {
            Ok(n) if n > 0 => {
                s.truncate(s.trim_end_matches(['\n', '\r']).len());
                Some(s)
            }
            _ => {
                wipe(&mut s);
                None
            }
        }
    }
}

fn prompt(out: &mut dyn Write, word: &str) {
    let _ = write!(out, "{word}: ");
    let _ = out.flush();
}

fn shake(out: &mut dyn Write) {
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}

/// Send one request and read the answer. Err: the helper is not there or
/// hung up.
fn ask_helper<S: Read + Write>(mut conn: S, request: &SetupRequest) -> io::Result<SetupResponse> {
    let mut line = encode(request);
    let sent = conn.write_all(line.as_bytes()).and_then(|()| conn.flush());
    wipe(&mut line);
    sent?;
    let mut answer = String::new();
    BufReader::new(conn).read_line(&mut answer)?;
    decode_response(&answer).map_err(|_| io::ErrorKind::UnexpectedEof.into())
}

/// `--text`: ask, send, repeat until the account is made. Returns the exit
/// status: 0 once `Created` (or, after a refusal, once `someone_has_an_account`
/// says an account was made elsewhere), 1 if input ends or the helper is
/// unreachable.
pub fn run_text<S: Read + Write>(
    keys: &mut dyn Ask,
    out: &mut dyn Write,
    connect: &mut dyn FnMut() -> io::Result<S>,
    someone_has_an_account: &mut dyn FnMut() -> bool,
) -> i32 {
    loop {
        prompt(out, "your name");
        let Some(display) = keys.line(false) else {
            return 1;
        };
        prompt(out, "password");
        let Some(mut password) = keys.line(true) else {
            return 1;
        };
        if !valid_display(&display) || !valid_password(&password) {
            wipe(&mut password);
            shake(out);
            continue;
        }
        let Ok(conn) = connect() else {
            wipe(&mut password);
            return 1;
        };
        // The request owns the password from here and is wiped by the codec's
        // caller below.
        let request = SetupRequest::CreateAccount { display, password };
        let answer = ask_helper(conn, &request);
        if let SetupRequest::CreateAccount { mut password, .. } = request {
            wipe(&mut password);
        }
        match answer {
            Ok(SetupResponse::Created { .. }) => return 0,
            Ok(_) if someone_has_an_account() => return 0,
            Ok(_) => shake(out),
            Err(_) => return 1,
        }
    }
}

/// The real socket.
pub fn connect(path: &str) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::setup::protocol::{decode_request, encode_response};
    use std::{collections::VecDeque, os::unix::net::UnixListener};

    struct Script(VecDeque<&'static str>);
    impl Ask for Script {
        fn line(&mut self, _secret: bool) -> Option<String> {
            self.0.pop_front().map(String::from)
        }
    }
    fn script(lines: &[&'static str]) -> Script {
        Script(lines.iter().copied().collect())
    }

    /// A fresh folder, removed when dropped.
    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let tag = format!(
                "{tag}{}",
                N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let p =
                std::env::temp_dir().join(format!("meniscus-text-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
        fn join(&self, f: &str) -> std::path::PathBuf {
            self.0.join(f)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn go<S: Read + Write>(
        keys: &mut dyn Ask,
        out: &mut dyn Write,
        connect: &mut dyn FnMut() -> io::Result<S>,
    ) -> i32 {
        run_text(keys, out, connect, &mut || false)
    }

    const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash\n\
        greetd:x:965:965::/var/lib/greetd:/sbin/nologin\n\
        ada:x:1000:1000:Ada:/home/ada:/bin/bash\n";

    #[test]
    fn counts_people_only() {
        assert_eq!(count_people(PASSWD, ""), 1);
        assert_eq!(count_people("root:x:0:0:r:/root:/bin/bash\n", ""), 0);
        // The range comes from login.defs.
        assert_eq!(count_people(PASSWD, "UID_MIN 2000\n"), 0);
    }

    #[test]
    fn people_prints_the_count_from_a_temp_passwd() {
        let dir = TempDir::new("people");
        let p = dir.join("passwd");
        std::fs::write(&p, "root:x:0:0:r:/root:/bin/bash\n").unwrap();
        let mut out = Vec::new();
        people(p.to_str().unwrap(), "/no/such/login.defs", &mut out).unwrap();
        assert_eq!(out, b"0\n");
        std::fs::write(&p, PASSWD).unwrap();
        out.clear();
        people(p.to_str().unwrap(), "/no/such/login.defs", &mut out).unwrap();
        assert_eq!(out, b"1\n");
        assert!(people("/no/such/passwd", "/x", &mut out).is_err());
    }

    /// A fake helper that answers each connection from `answers`, and
    /// records the request lines it got.
    fn helper(
        answers: Vec<SetupResponse>,
    ) -> (TempDir, String, std::thread::JoinHandle<Vec<SetupRequest>>) {
        let dir = TempDir::new("helper");
        let path = dir.join("s.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let t = std::thread::spawn(move || {
            let mut got = Vec::new();
            for a in answers {
                let (mut s, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                got.push(decode_request(&line).unwrap());
                s.write_all(encode_response(&a).as_bytes()).unwrap();
            }
            got
        });
        (dir, path.to_str().unwrap().into(), t)
    }

    fn created() -> SetupResponse {
        SetupResponse::Created {
            account: "ada".into(),
        }
    }

    #[test]
    fn valid_input_is_created_and_nothing_else_is_printed() {
        let (_d, sock, t) = helper(vec![created()]);
        let mut out = Vec::new();
        let code = go(&mut script(&["Ada", "pw"]), &mut out, &mut || {
            connect(&sock)
        });
        assert_eq!(code, 0);
        assert_eq!(String::from_utf8(out).unwrap(), "your name: password: ");
        let got = t.join().unwrap();
        assert_eq!(
            got,
            vec![SetupRequest::CreateAccount {
                display: "Ada".into(),
                password: "pw".into()
            }]
        );
    }

    #[test]
    fn refused_rings_and_asks_again_from_the_name() {
        let (_d, sock, t) = helper(vec![SetupResponse::Refused { why: "no".into() }, created()]);
        let mut out = Vec::new();
        let code = go(
            &mut script(&["Ada", "secret1", "Ada", "secret2"]),
            &mut out,
            &mut || connect(&sock),
        );
        assert_eq!(code, 0);
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out, "your name: password: \x07your name: password: ");
        assert!(!out.contains("secret"));
        assert_eq!(t.join().unwrap().len(), 2);
    }

    #[test]
    fn a_refusal_with_someone_already_there_exits_0_at_once() {
        let (_d, sock, t) = helper(vec![SetupResponse::Refused { why: "no".into() }]);
        let dir = TempDir::new("pw");
        let pw = dir.join("passwd");
        std::fs::write(&pw, PASSWD).unwrap();
        let mut out = Vec::new();
        let code = run_text(
            &mut script(&["Ada", "pw", "Ada", "pw"]),
            &mut out,
            &mut || connect(&sock),
            &mut || count_people(&std::fs::read_to_string(&pw).unwrap(), "") > 0,
        );
        assert_eq!(code, 0);
        // No bell, no second round.
        assert_eq!(String::from_utf8(out).unwrap(), "your name: password: ");
        assert_eq!(t.join().unwrap().len(), 1);
    }

    #[test]
    fn bad_input_rings_without_asking_the_helper() {
        let mut out = Vec::new();
        let mut never = || -> io::Result<UnixStream> { panic!("must not connect") };
        // 123 has no letter; then an empty password; then end of input.
        let code = go(&mut script(&["123", "pw", "Ada", ""]), &mut out, &mut never);
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "your name: password: \x07your name: password: \x07your name: "
        );
    }

    #[test]
    fn no_helper_exits_1_at_once() {
        let mut out = Vec::new();
        let code = go(
            &mut script(&["Ada", "pw", "Ada", "pw"]),
            &mut out,
            &mut || connect("/no/such/socket"),
        );
        assert_eq!(code, 1);
        // Asked once, not in a loop.
        assert_eq!(String::from_utf8(out).unwrap(), "your name: password: ");
    }

    #[test]
    fn a_dropped_connection_exits_1() {
        let dir = TempDir::new("drop");
        let path = dir.join("s.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let t = std::thread::spawn(move || drop(listener.accept()));
        let mut out = Vec::new();
        let code = go(&mut script(&["Ada", "pw"]), &mut out, &mut || {
            connect(path.to_str().unwrap())
        });
        t.join().unwrap();
        assert_eq!(code, 1);
    }

    #[test]
    fn end_of_input_exits_1() {
        let mut out = Vec::new();
        let mut never = || -> io::Result<UnixStream> { panic!("must not connect") };
        assert_eq!(go(&mut script(&[]), &mut out, &mut never), 1);
        assert_eq!(go(&mut script(&["Ada"]), &mut out, &mut never), 1);
    }
}
