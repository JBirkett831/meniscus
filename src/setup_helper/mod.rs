//! `safyre-setup-helper`: the small root side of first-start setup.
//!
//! systemd starts it as root on the first connection to
//! [`SOCKET`](crate::model::setup::protocol::SOCKET). It serves only the login
//! screen (peer uid = `greetd`), and only while the computer has no people
//! accounts, checked again on every request (there is no "setup done" flag).
//! It can do four things: say whether the computer is online, list and join
//! Wi-Fi, and create the first account. In the background it sets the time
//! zone once (see [`timezone_poll`]).
//!
//! Everything here is plain logic over the [`System`] trait so it can be
//! tested without root; the real commands are in [`system`].

pub mod system;
pub mod text;

use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};

use crate::model::{
    greeter::{flow::wipe, users::User},
    setup::{
        RESERVED, account_name,
        protocol::{Network, SetupRequest, SetupResponse, decode_request, encode_response},
        valid_display, valid_password,
    },
};

/// Longest request line taken, newline included (the login screen's own
/// cap). A longer one is refused and its connection closed.
pub const MAX_LINE: usize = 64 * 1024;
/// Longest display name, in characters.
const MAX_DISPLAY: usize = 256;
/// Longest Wi-Fi network name, in bytes (the 802.11 limit).
const MAX_SSID: usize = 32;
/// Longest Wi-Fi password, in characters (a WPA passphrase is 8–63, a raw
/// key 64 hex digits).
const MAX_WIFI_PASSWORD: usize = 64;
/// Longest time zone name taken from the location service.
const MAX_TZ: usize = 64;
/// At most this many networks go back (keeps the answer well under the
/// login screen's 64 KiB line cap).
const MAX_NETWORKS: usize = 64;
/// Longest refusal reason sent back or logged.
const MAX_WHY: usize = 300;

/// What the helper needs from the computer. [`system::RealSystem`] runs the
/// real commands; tests use a fake.
pub trait System {
    /// People accounts (`/etc/passwd` in the `login.defs` UID range), read
    /// fresh on every call.
    fn people(&self) -> Vec<User>;
    /// Every name an account may not take because something already has it.
    fn passwd_names(&self) -> Vec<String>;
    /// NetworkManager says the computer reaches the internet.
    fn online(&self) -> bool;
    fn wifi_list(&self) -> Result<Vec<Network>, String>;
    fn wifi_join(&self, ssid: &str, password: Option<&str>) -> Result<(), String>;
    /// Create `account` (home folder, `wheel`, `display` as its full name)
    /// with `password`. Either it ends with a usable account or with none.
    fn add_account(&self, account: &str, display: &str, password: &str) -> Result<(), String>;
    /// The location service's time zone, if it answered.
    fn timezone_lookup(&self) -> Option<String>;
    fn set_timezone(&self, tz: &str) -> Result<(), String>;
    /// `/usr/share/zoneinfo/<tz>` is a file. Only called with a
    /// [`valid_tz`] name.
    fn zone_exists(&self, tz: &str) -> bool;
}

fn refused(why: impl Into<String>) -> SetupResponse {
    let mut why: String = why.into();
    if why.len() > MAX_WHY {
        let mut cut = MAX_WHY;
        while !why.is_char_boundary(cut) {
            cut -= 1;
        }
        why.truncate(cut);
    }
    SetupResponse::Refused { why }
}

/// Zero the password(s) inside a request.
pub fn wipe_request(req: SetupRequest) {
    match req {
        SetupRequest::WifiJoin {
            password: Some(mut p),
            ..
        }
        | SetupRequest::CreateAccount {
            password: mut p, ..
        } => wipe(&mut p),
        _ => {}
    }
}

/// A display name that is safe for the GECOS field and makes a name: not
/// too long, no control characters, no `:` (the passwd field separator), at
/// least one letter. Expects it trimmed.
pub fn check_display(display: &str) -> Result<(), &'static str> {
    if display.chars().count() > MAX_DISPLAY {
        return Err("name too long");
    }
    if display.chars().any(|c| c.is_control() || c == ':') {
        return Err("name has a character the account file can't hold");
    }
    if !valid_display(display) {
        return Err("name has no letter");
    }
    Ok(())
}

/// Not empty, and nothing that would break `chpasswd`'s one-line input.
pub fn check_password(password: &str) -> Result<(), &'static str> {
    if !valid_password(password) {
        return Err("empty password");
    }
    if password.contains(['\n', '\r', '\0']) {
        return Err("password has a line break");
    }
    Ok(())
}

/// A Wi-Fi network name of 1–32 bytes with no NUL or line breaks.
pub fn check_ssid(ssid: &str) -> Result<(), &'static str> {
    if ssid.is_empty() || ssid.len() > MAX_SSID {
        return Err("network name length");
    }
    if ssid.contains(['\n', '\r', '\0']) {
        return Err("network name has a line break");
    }
    Ok(())
}

/// A Wi-Fi password of at most 64 characters with no control characters.
pub fn check_wifi_password(password: &str) -> Result<(), &'static str> {
    if password.chars().count() > MAX_WIFI_PASSWORD {
        return Err("Wi-Fi password too long");
    }
    if password.chars().any(char::is_control) {
        return Err("Wi-Fi password has a control character");
    }
    Ok(())
}

/// A time zone name that can only name a file under `/usr/share/zoneinfo`:
/// `[A-Za-z0-9_+-/]`, at most 64 characters, relative, and no empty, `.` or
/// `..` parts.
pub fn valid_tz(tz: &str) -> bool {
    !tz.is_empty()
        && tz.len() <= MAX_TZ
        && tz
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '/'))
        && tz
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Answer one request from a peer with uid `peer_uid`. The request's
/// passwords are wiped before this returns.
pub fn handle(
    sys: &dyn System,
    peer_uid: u32,
    greetd_uid: u32,
    req: SetupRequest,
) -> SetupResponse {
    let answer = answer(sys, peer_uid, greetd_uid, &req);
    wipe_request(req);
    answer
}

fn answer(sys: &dyn System, peer_uid: u32, greetd_uid: u32, req: &SetupRequest) -> SetupResponse {
    if peer_uid != greetd_uid {
        return refused("not the login screen");
    }
    if !sys.people().is_empty() {
        return refused("setup is done");
    }
    match req {
        SetupRequest::Status => SetupResponse::Status {
            online: sys.online(),
        },
        SetupRequest::WifiList => match sys.wifi_list() {
            Ok(mut list) => {
                list.truncate(MAX_NETWORKS);
                SetupResponse::Networks { list }
            }
            Err(e) => refused(e),
        },
        SetupRequest::WifiJoin { ssid, password } => {
            if let Err(why) = check_ssid(ssid) {
                return refused(why);
            }
            if let Some(Err(why)) = password.as_deref().map(check_wifi_password) {
                return refused(why);
            }
            match sys.wifi_join(ssid, password.as_deref()) {
                Ok(()) => SetupResponse::Joined,
                Err(e) => refused(e),
            }
        }
        SetupRequest::CreateAccount { display, password } => {
            let display = display.trim();
            if let Err(why) = check_display(display).and(check_password(password)) {
                return refused(why);
            }
            let names = sys.passwd_names();
            let account = account_name(display, |n| {
                RESERVED.contains(&n) || names.iter().any(|t| t == n)
            });
            match sys.add_account(&account, display, password) {
                Ok(()) => SetupResponse::Created { account },
                Err(e) => refused(format!("{account}: {e}")),
            }
        }
    }
}

/// The time-zone lookup, at most once: does nothing once `asked` is set or
/// while offline. Otherwise it sets `asked`, makes the one lookup, and sets
/// the answer only if it names a time zone this computer has.
pub fn timezone_once(sys: &dyn System, asked: &mut bool, log: &mut dyn FnMut(String)) {
    if *asked || !sys.online() {
        return;
    }
    *asked = true;
    let Some(tz) = sys.timezone_lookup() else {
        return log("time zone: no answer from the location service".into());
    };
    if !valid_tz(&tz) || !sys.zone_exists(&tz) {
        return log(format!("time zone: unknown zone {tz:?}, left as is"));
    }
    match sys.set_timezone(&tz) {
        Ok(()) => log(format!("time zone: set to {tz}")),
        Err(e) => log(format!("time zone: setting {tz} failed: {e}")),
    }
}

/// Check every `every` until online, for at most `give_up`, then make the
/// one lookup (see [`timezone_once`]).
pub fn timezone_poll(
    sys: &dyn System,
    every: Duration,
    give_up: Duration,
    log: &mut dyn FnMut(String),
) {
    let until = Instant::now() + give_up;
    let mut asked = false;
    loop {
        timezone_once(sys, &mut asked, log);
        if asked {
            return;
        }
        if Instant::now() >= until {
            return log("time zone: never online, left as is".into());
        }
        std::thread::sleep(every);
    }
}

/// What ended a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The peer closed it (or it broke).
    Closed,
    /// The first account was made; nothing more to serve.
    Created,
    /// The peer is not the login screen, or a line was too long.
    Refused,
}

/// Reads newline-ended lines into one fixed buffer that never grows (so no
/// stray copy of a password is left behind) and is zeroed when dropped.
struct Lines {
    buf: Vec<u8>,
    filled: usize,
}

enum Line {
    Text(Vec<u8>),
    Eof,
    TooLong,
}

impl Lines {
    fn new() -> Lines {
        Lines {
            buf: vec![0; MAX_LINE],
            filled: 0,
        }
    }

    /// The next line without its newline, the caller wipes it.
    fn next(&mut self, r: &mut dyn Read) -> io::Result<Line> {
        loop {
            if let Some(at) = self.buf[..self.filled].iter().position(|&b| b == b'\n') {
                let line = self.buf[..at].to_vec();
                self.buf.copy_within(at + 1..self.filled, 0);
                self.filled -= at + 1;
                self.buf[self.filled..].fill(0);
                return Ok(Line::Text(line));
            }
            if self.filled == self.buf.len() {
                return Ok(Line::TooLong);
            }
            match r.read(&mut self.buf[self.filled..]) {
                Ok(0) => return Ok(Line::Eof),
                Ok(n) => self.filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        self.buf.fill(0);
        std::hint::black_box(&self.buf);
    }
}

/// Zero a byte buffer that held a secret, then drop it.
pub(crate) fn wipe_bytes(mut b: Vec<u8>) {
    b.fill(0);
    std::hint::black_box(&b);
}

/// One line describing an answer for the journal (never a password: answers
/// carry none).
fn describe(r: &SetupResponse) -> String {
    match r {
        SetupResponse::Networks { list } => format!("{} networks", list.len()),
        r => format!("{r:?}"),
    }
}

fn send(w: &mut dyn Write, r: &SetupResponse) -> io::Result<()> {
    w.write_all(encode_response(r).as_bytes())?;
    w.flush()
}

/// Serve one connection: one JSON request per line, one answer line each,
/// for as long as the peer keeps it open (the login screen keeps one open
/// for the whole of setup, so there is no idle timeout). A peer that isn't
/// the login screen gets one refusal and is closed without being read.
/// `greetd_uid` is `None` when there is no `greetd` user: everyone is
/// refused.
pub fn serve<S: Read + Write>(
    sys: &dyn System,
    stream: &mut S,
    peer_uid: u32,
    greetd_uid: Option<u32>,
    log: &mut dyn FnMut(String),
) -> Ended {
    let Some(greetd_uid) = greetd_uid.filter(|&g| g == peer_uid) else {
        log(format!("refused uid {peer_uid}: not the login screen"));
        let _ = send(stream, &refused("not the login screen"));
        return Ended::Refused;
    };
    let mut lines = Lines::new();
    loop {
        let line = match lines.next(stream) {
            Ok(Line::Text(line)) => line,
            Ok(Line::Eof) => return Ended::Closed,
            Ok(Line::TooLong) => {
                log("refused: request too long".into());
                let _ = send(stream, &refused("request too long"));
                return Ended::Refused;
            }
            Err(e) => {
                log(format!("connection: {e}"));
                return Ended::Closed;
            }
        };
        let req = std::str::from_utf8(&line)
            .map_err(drop)
            .and_then(|t| decode_request(t).map_err(drop));
        wipe_bytes(line);
        let answer = match req {
            Ok(req) => {
                log(format!("request {req:?}"));
                handle(sys, peer_uid, greetd_uid, req)
            }
            // The decoder's message may quote the line: not logged.
            Err(()) => refused("bad request"),
        };
        log(format!("answer {}", describe(&answer)));
        let created = matches!(answer, SetupResponse::Created { .. });
        if let Err(e) = send(stream, &answer) {
            log(format!("connection: {e}"));
            return if created {
                Ended::Created
            } else {
                Ended::Closed
            };
        }
        if created {
            return Ended::Created;
        }
    }
}

/// Socket activation: the listening socket is fd 3 when `LISTEN_PID` is
/// our pid and `LISTEN_FDS` is at least 1.
pub fn activation_fd(
    our_pid: u32,
    listen_pid: Option<&str>,
    listen_fds: Option<&str>,
) -> Result<i32, String> {
    let (Some(pid), Some(fds)) = (listen_pid, listen_fds) else {
        return Err("not started by its systemd socket (no LISTEN_PID/LISTEN_FDS)".into());
    };
    if pid.trim().parse::<u32>() != Ok(our_pid) {
        return Err(format!(
            "LISTEN_PID {pid:?} is not this process ({our_pid})"
        ));
    }
    match fds.trim().parse::<u32>() {
        Ok(n) if n >= 1 => Ok(3),
        _ => Err(format!("LISTEN_FDS {fds:?} passes no socket")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        os::unix::net::UnixStream,
    };

    const GREETD: u32 = 965;

    #[derive(Default)]
    struct Fake {
        people: RefCell<Vec<User>>,
        names: Vec<String>,
        online: Cell<bool>,
        /// `online()` turns true after this many calls.
        online_after: Cell<Option<u32>>,
        online_calls: Cell<u32>,
        networks: Vec<Network>,
        join_error: Option<String>,
        add_error: Option<String>,
        lookup: Option<String>,
        lookups: Cell<u32>,
        zones: Vec<String>,
        set: RefCell<Vec<String>>,
        calls: RefCell<Vec<String>>,
    }

    impl System for Fake {
        fn people(&self) -> Vec<User> {
            self.people.borrow().clone()
        }
        fn passwd_names(&self) -> Vec<String> {
            self.names.clone()
        }
        fn online(&self) -> bool {
            let n = self.online_calls.get() + 1;
            self.online_calls.set(n);
            if let Some(after) = self.online_after.get() {
                return n > after;
            }
            self.online.get()
        }
        fn wifi_list(&self) -> Result<Vec<Network>, String> {
            Ok(self.networks.clone())
        }
        fn wifi_join(&self, ssid: &str, password: Option<&str>) -> Result<(), String> {
            self.calls.borrow_mut().push(format!(
                "join {ssid} {}",
                if password.is_some() {
                    "secured"
                } else {
                    "open"
                }
            ));
            match &self.join_error {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
        fn add_account(&self, account: &str, display: &str, _password: &str) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("add {account} {display}"));
            if let Some(e) = &self.add_error {
                return Err(e.clone());
            }
            self.people.borrow_mut().push(User {
                name: account.into(),
                display: display.into(),
                uid: 1000,
            });
            Ok(())
        }
        fn timezone_lookup(&self) -> Option<String> {
            self.lookups.set(self.lookups.get() + 1);
            self.lookup.clone()
        }
        fn set_timezone(&self, tz: &str) -> Result<(), String> {
            self.set.borrow_mut().push(tz.into());
            Ok(())
        }
        fn zone_exists(&self, tz: &str) -> bool {
            self.zones.iter().any(|z| z == tz)
        }
    }

    fn create(display: &str, password: &str) -> SetupRequest {
        SetupRequest::CreateAccount {
            display: display.into(),
            password: password.into(),
        }
    }

    fn is_refused(r: &SetupResponse) -> bool {
        matches!(r, SetupResponse::Refused { .. })
    }

    fn quiet() -> impl FnMut(String) {
        |_| {}
    }

    #[test]
    fn refuses_other_peers() {
        let sys = Fake::default();
        for req in [
            SetupRequest::Status,
            SetupRequest::WifiList,
            create("Ada", "pw"),
        ] {
            assert_eq!(
                handle(&sys, 1000, GREETD, req),
                SetupResponse::Refused {
                    why: "not the login screen".into()
                }
            );
        }
        assert!(sys.calls.borrow().is_empty());
    }

    #[test]
    fn refuses_everything_once_someone_exists() {
        let sys = Fake::default();
        assert!(matches!(
            handle(&sys, GREETD, GREETD, create("Ada", "pw")),
            SetupResponse::Created { .. }
        ));
        let done = SetupResponse::Refused {
            why: "setup is done".into(),
        };
        for req in [
            SetupRequest::Status,
            SetupRequest::WifiList,
            SetupRequest::WifiJoin {
                ssid: "home".into(),
                password: None,
            },
            create("Bob", "pw"),
        ] {
            assert_eq!(handle(&sys, GREETD, GREETD, req), done);
        }
        // Only the first account was ever made.
        assert_eq!(*sys.calls.borrow(), vec!["add ada Ada".to_string()]);
    }

    #[test]
    fn creates_with_derived_name_and_reserved_suffix() {
        let sys = Fake::default();
        assert_eq!(
            handle(&sys, GREETD, GREETD, create("  Joëlle Smith ", "pw")),
            SetupResponse::Created {
                account: "joelle".into()
            }
        );
        // The trimmed display name goes in GECOS.
        assert_eq!(
            *sys.calls.borrow(),
            vec!["add joelle Joëlle Smith".to_string()]
        );

        // Reserved: `admin` → `admin2`; taken in passwd: `ada`, `ada2` → `ada3`.
        let sys = Fake::default();
        assert_eq!(
            handle(&sys, GREETD, GREETD, create("Admin", "pw")),
            SetupResponse::Created {
                account: "admin2".into()
            }
        );
        let sys = Fake {
            names: vec!["ada".into(), "ada2".into()],
            ..Fake::default()
        };
        assert_eq!(
            handle(&sys, GREETD, GREETD, create("Ada", "pw")),
            SetupResponse::Created {
                account: "ada3".into()
            }
        );
    }

    #[test]
    fn refuses_empty_password() {
        let sys = Fake::default();
        assert!(is_refused(&handle(&sys, GREETD, GREETD, create("Ada", ""))));
        assert!(is_refused(&handle(
            &sys,
            GREETD,
            GREETD,
            create("123", "pw")
        )));
        assert!(is_refused(&handle(
            &sys,
            GREETD,
            GREETD,
            create("   ", "pw")
        )));
        assert!(sys.calls.borrow().is_empty());
    }

    #[test]
    fn refuses_names_and_passwords_that_break_the_account_files() {
        let sys = Fake::default();
        for (display, password) in [
            ("Ada:0:0", "pw"),     // GECOS field separator
            ("Ada\nroot", "pw"),   // control character
            ("Ada\u{7}", "pw"),    // control character
            ("Ada", "pw\nroot:x"), // a second chpasswd line
            ("Ada", "pw\rx"),
            ("Ada", "pw\0x"),
        ] {
            assert!(
                is_refused(&handle(&sys, GREETD, GREETD, create(display, password))),
                "{display:?}"
            );
        }
        let long = "a".repeat(MAX_DISPLAY + 1);
        assert!(is_refused(&handle(
            &sys,
            GREETD,
            GREETD,
            create(&long, "pw")
        )));
        assert!(sys.calls.borrow().is_empty());
        // A `:` in the password is fine (chpasswd splits at the first one).
        assert!(matches!(
            handle(&sys, GREETD, GREETD, create("Ada", "a:b")),
            SetupResponse::Created { .. }
        ));
    }

    #[test]
    fn failed_account_is_refused() {
        let sys = Fake {
            add_error: Some("useradd: no".into()),
            ..Fake::default()
        };
        let r = handle(&sys, GREETD, GREETD, create("Ada", "pw"));
        assert!(is_refused(&r), "{r:?}");
    }

    #[test]
    fn wifi_join_error_is_refused() {
        let sys = Fake {
            join_error: Some("Secrets were required".into()),
            ..Fake::default()
        };
        let join = SetupRequest::WifiJoin {
            ssid: "home".into(),
            password: Some("hunter22".into()),
        };
        assert!(is_refused(&handle(&sys, GREETD, GREETD, join)));
        let sys = Fake::default();
        let open = SetupRequest::WifiJoin {
            ssid: "cafe".into(),
            password: None,
        };
        assert_eq!(handle(&sys, GREETD, GREETD, open), SetupResponse::Joined);
        assert_eq!(*sys.calls.borrow(), vec!["join cafe open".to_string()]);
    }

    #[test]
    fn refuses_bad_wifi_input() {
        let sys = Fake::default();
        let bad = [
            ("", None),
            (&*"x".repeat(33), None),
            ("a\nb", None),
            ("a\0b", None),
            ("home", Some("x".repeat(65))),
            ("home", Some("pw\nx".to_string())),
        ];
        for (ssid, password) in bad {
            let req = SetupRequest::WifiJoin {
                ssid: ssid.into(),
                password,
            };
            assert!(is_refused(&handle(&sys, GREETD, GREETD, req)));
        }
        assert!(sys.calls.borrow().is_empty());
        let ok = SetupRequest::WifiJoin {
            ssid: "x".repeat(32),
            password: Some("k".repeat(64)),
        };
        assert_eq!(handle(&sys, GREETD, GREETD, ok), SetupResponse::Joined);
    }

    #[test]
    fn status_and_list() {
        let sys = Fake {
            networks: vec![Network {
                ssid: "home".into(),
                secured: true,
                signal: 70,
            }],
            ..Fake::default()
        };
        sys.online.set(true);
        assert_eq!(
            handle(&sys, GREETD, GREETD, SetupRequest::Status),
            SetupResponse::Status { online: true }
        );
        assert_eq!(
            handle(&sys, GREETD, GREETD, SetupRequest::WifiList),
            SetupResponse::Networks {
                list: sys.networks.clone()
            }
        );
    }

    #[test]
    fn tz_names() {
        for good in [
            "America/Los_Angeles",
            "UTC",
            "Etc/GMT+5",
            "America/Port-au-Prince",
        ] {
            assert!(valid_tz(good), "{good}");
        }
        for bad in [
            "",
            "../../etc/passwd",
            "/etc",
            "Foo/../Bar",
            "Foo/./Bar",
            "Foo//Bar",
            "Foo/",
            "..",
            "Europe/Lon don",
            "Europe\\London",
            &"A".repeat(65),
        ] {
            assert!(!valid_tz(bad), "{bad}");
        }
    }

    #[test]
    fn timezone_sets_only_known_zone() {
        let sys = Fake {
            lookup: Some("America/Los_Angeles".into()),
            zones: vec!["America/Los_Angeles".into()],
            ..Fake::default()
        };
        sys.online.set(true);
        timezone_once(&sys, &mut false, &mut quiet());
        assert_eq!(*sys.set.borrow(), vec!["America/Los_Angeles".to_string()]);

        // Not a zone this computer has.
        let sys = Fake {
            lookup: Some("Mars/Olympus".into()),
            ..Fake::default()
        };
        sys.online.set(true);
        timezone_once(&sys, &mut false, &mut quiet());
        assert!(sys.set.borrow().is_empty());

        // A bad name is never even looked for, let alone set.
        for lookup in ["../../etc/passwd", "/etc", "Foo/../Bar"] {
            let sys = Fake {
                lookup: Some(lookup.into()),
                zones: vec![lookup.into()],
                ..Fake::default()
            };
            sys.online.set(true);
            timezone_once(&sys, &mut false, &mut quiet());
            assert!(sys.set.borrow().is_empty(), "{lookup}");
        }
    }

    #[test]
    fn timezone_lookup_happens_once() {
        let sys = Fake {
            lookup: Some("Europe/London".into()),
            zones: vec!["Europe/London".into()],
            ..Fake::default()
        };
        sys.online.set(true);
        let mut asked = false;
        timezone_once(&sys, &mut asked, &mut quiet());
        timezone_once(&sys, &mut asked, &mut quiet());
        assert_eq!(sys.lookups.get(), 1);
        assert_eq!(sys.set.borrow().len(), 1);

        // A failed lookup is not retried either.
        let sys = Fake::default();
        sys.online.set(true);
        let mut asked = false;
        timezone_once(&sys, &mut asked, &mut quiet());
        timezone_once(&sys, &mut asked, &mut quiet());
        assert_eq!(sys.lookups.get(), 1);
    }

    #[test]
    fn offline_timezone_never_called() {
        let sys = Fake {
            lookup: Some("Europe/London".into()),
            zones: vec!["Europe/London".into()],
            ..Fake::default()
        };
        let mut asked = false;
        timezone_once(&sys, &mut asked, &mut quiet());
        assert!(!asked);
        timezone_poll(&sys, Duration::ZERO, Duration::from_millis(5), &mut quiet());
        assert_eq!(sys.lookups.get(), 0);
        assert!(sys.set.borrow().is_empty());
    }

    #[test]
    fn poll_looks_up_once_when_online() {
        let sys = Fake {
            lookup: Some("Europe/London".into()),
            zones: vec!["Europe/London".into()],
            online_after: Cell::new(Some(3)),
            ..Fake::default()
        };
        timezone_poll(&sys, Duration::ZERO, Duration::from_secs(5), &mut quiet());
        assert_eq!(sys.online_calls.get(), 4);
        assert_eq!(sys.lookups.get(), 1);
        assert_eq!(*sys.set.borrow(), vec!["Europe/London".to_string()]);
    }

    /// Send `input` on a socket pair, shut our side for writing, serve the
    /// other side until it ends; returns how it ended, the answers and the
    /// log lines.
    fn serve_lines(
        sys: &Fake,
        peer: u32,
        input: &[u8],
    ) -> (Ended, Vec<SetupResponse>, Vec<String>) {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        ours.write_all(input).unwrap();
        ours.shutdown(std::net::Shutdown::Write).unwrap();
        let mut logs = Vec::new();
        let ended = serve(sys, &mut theirs, peer, Some(GREETD), &mut |l| logs.push(l));
        drop(theirs);
        // Closing with unread input resets the connection after the
        // answers already sent: keep what was read before that.
        let mut out = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match ours.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => break,
                Err(e) => panic!("{e}"),
            }
        }
        let answers = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| crate::model::setup::protocol::decode_response(l).unwrap())
            .collect();
        (ended, answers, logs)
    }

    fn line(r: &SetupRequest) -> String {
        crate::model::setup::protocol::encode(r)
    }

    #[test]
    fn serves_many_requests_on_one_connection() {
        let sys = Fake::default();
        let input = [
            line(&SetupRequest::Status),
            "garbage\n".into(),
            line(&SetupRequest::WifiList),
        ]
        .concat();
        let (ended, answers, _) = serve_lines(&sys, GREETD, input.as_bytes());
        assert_eq!(ended, Ended::Closed);
        assert_eq!(
            answers,
            vec![
                SetupResponse::Status { online: false },
                SetupResponse::Refused {
                    why: "bad request".into()
                },
                SetupResponse::Networks { list: vec![] },
            ]
        );
    }

    #[test]
    fn created_ends_the_connection() {
        let sys = Fake::default();
        let input = [line(&create("Ada", "pw")), line(&SetupRequest::Status)].concat();
        let (ended, answers, _) = serve_lines(&sys, GREETD, input.as_bytes());
        assert_eq!(ended, Ended::Created);
        assert_eq!(
            answers,
            vec![SetupResponse::Created {
                account: "ada".into()
            }]
        );
    }

    #[test]
    fn over_long_line_is_refused_and_closed() {
        let sys = Fake::default();
        let mut input = vec![b'x'; MAX_LINE];
        input.extend_from_slice(line(&SetupRequest::Status).as_bytes());
        let (ended, answers, _) = serve_lines(&sys, GREETD, &input);
        assert_eq!(ended, Ended::Refused);
        assert_eq!(
            answers,
            vec![SetupResponse::Refused {
                why: "request too long".into()
            }]
        );
        // Exactly MAX_LINE bytes with the newline is still taken.
        let status = line(&SetupRequest::Status);
        let pad = " ".repeat(MAX_LINE - status.len());
        let input = format!("{pad}{status}");
        assert_eq!(input.len(), MAX_LINE);
        let (ended, answers, _) = serve_lines(&sys, GREETD, input.as_bytes());
        assert_eq!(ended, Ended::Closed);
        assert_eq!(answers, vec![SetupResponse::Status { online: false }]);
    }

    #[test]
    fn other_peer_gets_one_refusal_and_nothing_runs() {
        let sys = Fake::default();
        let input = [line(&create("Ada", "pw")), line(&create("Bob", "pw"))].concat();
        let (ended, answers, _) = serve_lines(&sys, 0, input.as_bytes());
        assert_eq!(ended, Ended::Refused);
        assert_eq!(
            answers,
            vec![SetupResponse::Refused {
                why: "not the login screen".into()
            }]
        );
        assert!(sys.calls.borrow().is_empty());

        // No `greetd` user at all: everyone is refused.
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        ours.write_all(line(&create("Ada", "pw")).as_bytes())
            .unwrap();
        let ended = serve(&sys, &mut theirs, GREETD, None, &mut quiet());
        assert_eq!(ended, Ended::Refused);
        assert!(sys.calls.borrow().is_empty());
    }

    #[test]
    fn passwords_never_reach_the_log() {
        let sys = Fake {
            join_error: Some("Secrets were required".into()),
            ..Fake::default()
        };
        let input = [
            line(&SetupRequest::WifiJoin {
                ssid: "home".into(),
                password: Some("wifi-hunter2".into()),
            }),
            // Refused (newline in the password is escaped in JSON).
            line(&create("Ada", "acct-hunter2\n")),
            line(&create("Ada", "acct-hunter2")),
        ]
        .concat();
        let (ended, answers, logs) = serve_lines(&sys, GREETD, input.as_bytes());
        assert_eq!(ended, Ended::Created);
        assert_eq!(answers.len(), 3);
        let all = logs.join("\n");
        assert!(
            all.contains("CreateAccount") && all.contains("ada"),
            "{all}"
        );
        assert!(!all.contains("hunter2"), "{all}");
        for a in &answers {
            assert!(!format!("{a:?}").contains("hunter2"));
        }
    }

    #[test]
    fn socket_activation() {
        assert_eq!(activation_fd(42, Some("42"), Some("1")), Ok(3));
        assert!(activation_fd(42, None, None).is_err());
        assert!(activation_fd(42, Some("41"), Some("1")).is_err());
        assert!(activation_fd(42, Some("42"), Some("0")).is_err());
        assert!(activation_fd(42, Some("42"), Some("x")).is_err());
    }
}
