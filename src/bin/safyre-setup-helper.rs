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
    sync::mpsc,
    time::Duration,
};

use meniscus::{
    model::setup::protocol::{SetupResponse, encode_response},
    setup_helper::{System, activation_fd, serve, system::RealSystem, timezone_poll},
};
use rustix::net::{AddressFamily, SocketType, sockopt};

/// How often the time-zone thread checks for the internet, and for how long.
const TZ_EVERY: Duration = Duration::from_secs(2);
const TZ_GIVE_UP: Duration = Duration::from_secs(10 * 60);
/// How long to let a time-zone lookup finish after the account is made.
const TZ_GRACE: Duration = Duration::from_secs(10);

fn log(line: String) {
    eprintln!("{line}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.as_slice() {
        [] => run_service(),
        _ => {
            eprintln!("safyre-setup-helper: takes no arguments");
            2
        }
    };
    std::process::exit(code);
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
            eprintln!("safyre-setup-helper: {why}; it only runs from safyre-setup.socket");
            return 1;
        }
    };

    let sys = RealSystem::new();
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
    let spawned = std::thread::Builder::new()
        .name("time zone".into())
        .spawn(move || {
            timezone_poll(&RealSystem::new(), TZ_EVERY, TZ_GIVE_UP, &mut log);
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
        let ended = serve(&sys, &mut stream, peer, greetd, &mut log);
        drop(stream);
        log(format!("connection ended: {ended:?}"));
        if !sys.people().is_empty() {
            log("the first account exists: stopping".into());
            let _ = tz_wait.recv_timeout(TZ_GRACE);
            return 0;
        }
    }
}
