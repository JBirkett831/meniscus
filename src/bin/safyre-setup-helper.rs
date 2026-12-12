//! `safyre-setup-helper`: the root helper for first-start setup. Started by
//! `safyre-setup.socket`; it never opens a socket itself. The logic lives in
//! `meniscus::setup_helper`; this is only the plumbing around it.
//!
//! Logs go to stderr, which the unit tags `safyre-setup`
//! (`journalctl -t safyre-setup`). No password is ever logged.

#![deny(unsafe_code)]

use std::{
    io::{ErrorKind, Write},
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::net::UnixListener,
    },
    sync::{Arc, mpsc},
    time::Duration,
};

use meniscus::{
    model::setup::protocol::{SOCKET, SetupResponse, encode_response},
    setup_helper::{System, activation_fd, serve, system::RealSystem, text, timezone_poll},
};
use rustix::net::{AddressFamily, SocketType, sockopt};

/// How often the time-zone thread checks for the internet, and for how long.
const TZ_EVERY: Duration = Duration::from_secs(2);
const TZ_GIVE_UP: Duration = Duration::from_secs(10 * 60);
/// How long to let a time-zone lookup finish after the account is made.
const TZ_GRACE: Duration = Duration::from_secs(10);

/// One line to stderr (the journal). Never panics: a closed or full stderr
/// must not take the root service down.
fn log(line: String) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.as_slice() {
        [] => run_service(),
        [mode, rest @ ..] if mode == "--people" => match option(rest, "--passwd") {
            Some(passwd) => people(passwd.unwrap_or("/etc/passwd")),
            None => usage(),
        },
        [mode, rest @ ..] if mode == "--text" => match text_options(rest) {
            Some((socket, passwd)) => text(socket, passwd),
            None => usage(),
        },
        _ => usage(),
    };
    std::process::exit(code);
}

fn usage() -> i32 {
    log("safyre-setup-helper: takes no arguments, or --people, or --text".into());
    2
}

/// `[]` is `Some(None)`, `[flag, value]` is `Some(Some(value))`, anything else `None`.
fn option<'a>(rest: &'a [String], flag: &str) -> Option<Option<&'a str>> {
    match rest {
        [] => Some(None),
        [f, v] if f == flag => Some(Some(v.as_str())),
        _ => None,
    }
}

/// `--text` takes `--socket PATH` and `--passwd PATH` (both for tests), in any order.
fn text_options(mut rest: &[String]) -> Option<(&str, &str)> {
    let (mut socket, mut passwd) = (SOCKET, "/etc/passwd");
    while let [flag, value, tail @ ..] = rest {
        match flag.as_str() {
            "--socket" => socket = value,
            "--passwd" => passwd = value,
            _ => return None,
        }
        rest = tail;
    }
    rest.is_empty().then_some((socket, passwd))
}

/// `--people`: print how many people accounts there are. Anything that goes
/// wrong is a non-zero exit, so the login wrapper never mistakes it for zero.
fn people(passwd: &str) -> i32 {
    match text::people(passwd, "/etc/login.defs", &mut std::io::stdout()) {
        Ok(()) => 0,
        Err(e) => {
            log(format!("safyre-setup-helper: {passwd}: {e}"));
            1
        }
    }
}

/// `--text`: ask for the first account on the terminal (runs as greetd).
fn text(socket: &str, passwd: &str) -> i32 {
    text::run_text(
        &mut text::Keyboard,
        &mut std::io::stdout(),
        &mut || text::connect(socket),
        // After a refusal: has someone made an account elsewhere meanwhile?
        &mut || {
            let mut count = Vec::new();
            text::people(passwd, "/etc/login.defs", &mut count).is_ok() && count != b"0\n"
        },
    )
}

/// Take the listening socket systemd passed as fd 3.
#[allow(unsafe_code)]
fn adopt(fd: i32) -> Result<UnixListener, String> {
    // SAFETY: `activation_fd` checked that systemd started this process with
    // LISTEN_PID = our pid and at least one socket, which systemd always
    // passes as fd 3 onwards. Nothing else in this process opened or took
    // fd 3, and it is taken exactly once, here, before any other file is
    // opened.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    rustix::io::fcntl_setfd(&owned, rustix::io::FdFlags::CLOEXEC)
        .map_err(|e| format!("fd {fd}: {e}"))?;
    let unix =
        rustix::net::getsockname(&owned).is_ok_and(|a| a.address_family() == AddressFamily::UNIX);
    let stream = sockopt::socket_type(&owned).is_ok_and(|t| t == SocketType::STREAM);
    let listening = sockopt::socket_acceptconn(&owned).unwrap_or(false);
    if !(unix && stream && listening) {
        return Err(format!("fd {fd} is not a listening Unix stream socket"));
    }
    Ok(UnixListener::from(owned))
}

/// Setup is over before it began: answer whoever is already waiting with a
/// refusal (so systemd doesn't start us again for them), then stop.
fn refuse_waiting(listener: &UnixListener) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let done = encode_response(&SetupResponse::Refused {
        why: "setup is done".into(),
    });
    while let Ok((mut s, _)) = listener.accept() {
        let _ = s.set_nonblocking(false);
        let _ = s.write_all(done.as_bytes());
    }
}

fn run_service() -> i32 {
    let listen_pid = std::env::var("LISTEN_PID").ok();
    let listen_fds = std::env::var("LISTEN_FDS").ok();
    let listener = match activation_fd(
        std::process::id(),
        listen_pid.as_deref(),
        listen_fds.as_deref(),
    )
    .and_then(adopt)
    {
        Ok(l) => l,
        Err(why) => {
            log(format!(
                "safyre-setup-helper: {why}; it only runs from safyre-setup.socket"
            ));
            return 1;
        }
    };

    // One for the whole process, shared with the time-zone thread, so the
    // wait for NetworkManager's startup happens once.
    let sys = Arc::new(RealSystem::new());
    if !sys.people().is_empty() {
        log("someone has an account: setup is done, stopping".into());
        refuse_waiting(&listener);
        return 0;
    }
    let greetd = sys.greetd_uid();
    if greetd.is_none() {
        log("there is no greetd user: every request will be refused".into());
    }

    let (tz_done, tz_wait) = mpsc::channel::<()>();
    let tz_sys = Arc::clone(&sys);
    let spawned = std::thread::Builder::new()
        .name("time zone".into())
        .spawn(move || {
            timezone_poll(&*tz_sys, TZ_EVERY, TZ_GIVE_UP, &mut log);
            let _ = tz_done.send(());
        });
    if let Err(e) = spawned {
        log(format!("time zone: no thread: {e}"));
    }

    loop {
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                log(format!("accept: {e}"));
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let peer = match sockopt::socket_peercred(&stream) {
            Ok(cred) => cred.uid.as_raw(),
            Err(e) => {
                log(format!("peer credentials: {e}"));
                continue;
            }
        };
        log(format!("connection from uid {peer}"));
        let ended = serve(&*sys, &mut stream, peer, greetd, &mut log);
        drop(stream);
        log(format!("connection ended: {ended:?}"));
        if !sys.people().is_empty() {
            log("the first account exists: stopping".into());
            let _ = tz_wait.recv_timeout(TZ_GRACE);
            return 0;
        }
    }
}
