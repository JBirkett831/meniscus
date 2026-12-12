//! First-start setup on the login screen: when the computer has no people
//! yet, `meniscus --greeter` shows the setup drop instead (see
//! `model::setup`) and talks to `safyre-setup-helper` over its Unix socket on
//! a worker thread, one JSON line each way.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

use smithay::reexports::calloop::channel::{self, Event, Sender as LoopSender};

use super::{GreeterPaths, read_users};
use crate::{
    model::{
        Point, Size,
        greeter::{
            Effect, Greeter, flow::Key, flow::wipe, press_power, sessions::Session, users::User,
        },
        setup::{
            flow::{Setup, SetupEffect, Stage},
            look,
            protocol::{SetupRequest, SetupResponse, decode_response},
        },
    },
    shell::MeniscusState,
};

/// Longest answer line taken from the helper; anything longer is a broken
/// helper.
const MAX_LINE: usize = 64 * 1024;

/// How long one answer may take. Joining Wi-Fi is the slowest (the helper
/// gives `nmcli` 20 s); a helper silent for longer is treated as gone, so
/// setup never hangs on it.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

/// First-start setup while it shows (instead of the login screen).
pub struct SetupMode {
    pub setup: Setup,
    /// To the helper's thread; `None` once the helper is gone.
    pub to_helper: Option<mpsc::Sender<SetupRequest>>,
}

/// What the helper's thread tells the login screen.
#[derive(Debug)]
pub enum SetupReply {
    Response(SetupResponse),
    /// The helper can't be reached (or stopped making sense), and why.
    Gone(String),
}

/// Setup only ever replaces the login screen: there are no people, there is
/// a session to start for the first one, and this is not the lock screen.
pub(crate) fn enters_setup(users: &[User], sessions: &[Session], locking: bool) -> bool {
    !locking && users.is_empty() && !sessions.is_empty()
}

/// Zero the password inside a request (sent, or never sent).
pub(crate) fn wipe_request(req: SetupRequest) {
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

/// `req` as its wire line, built in one buffer big enough that it never
/// reallocates (a reallocation would leave an unwiped copy of a password
/// behind). The caller wipes it.
fn encode_line(req: &SetupRequest) -> io::Result<Vec<u8>> {
    let mut line = Vec::with_capacity(MAX_LINE);
    let result = serde_json::to_writer(&mut line, req).map_err(io::Error::other);
    line.push(b'\n');
    match result {
        Ok(()) if line.len() <= MAX_LINE => Ok(line),
        Ok(()) => {
            line.fill(0);
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "request too long",
            ))
        }
        Err(e) => {
            line.fill(0);
            Err(e)
        }
    }
}

/// One answer line, at most `MAX_LINE` bytes with its newline.
fn read_line<R: BufRead>(r: &mut R) -> io::Result<SetupResponse> {
    let mut buf = Vec::new();
    let n = r.take(MAX_LINE as u64).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the helper closed the socket",
        ));
    }
    if buf.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "answer too long or cut short",
        ));
    }
    let text =
        std::str::from_utf8(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    decode_response(text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Send `req` and read its answer. The request's line and password are
/// wiped whatever happens.
fn ask(
    stream: &mut UnixStream,
    reader: &mut BufReader<UnixStream>,
    req: SetupRequest,
) -> io::Result<SetupResponse> {
    let line = encode_line(&req);
    wipe_request(req);
    let mut line = line?;
    let sent = stream.write_all(&line).and_then(|()| stream.flush());
    line.fill(0);
    std::hint::black_box(&line);
    sent?;
    read_line(reader)
}

/// Start the "setup helper" thread: connect to `path`, then send each
/// request and pass its one-line answer on. Connecting or any later I/O
/// failing sends `Gone` and ends it. After `Created` the thread ends quietly:
/// the helper's work is done and it exits.
pub fn spawn_client(path: PathBuf, replies: LoopSender<SetupReply>) -> mpsc::Sender<SetupRequest> {
    let (tx, rx) = mpsc::channel::<SetupRequest>();
    let spawned = std::thread::Builder::new()
        .name("setup helper".into())
        .spawn({
            let replies = replies.clone();
            move || {
                let gone = |why: String| {
                    let _ = replies.send(SetupReply::Gone(why));
                };
                let connected = UnixStream::connect(&path).and_then(|s| {
                    s.set_read_timeout(Some(ANSWER_WITHIN))?;
                    let reader = BufReader::new(s.try_clone()?);
                    Ok((s, reader))
                });
                let (mut stream, mut reader) = match connected {
                    Ok(c) => c,
                    Err(e) => {
                        rx.try_iter().for_each(wipe_request);
                        return gone(format!("connect to {}: {e}", path.display()));
                    }
                };
                while let Ok(req) = rx.recv() {
                    match ask(&mut stream, &mut reader, req) {
                        Ok(resp) => {
                            let done = matches!(resp, SetupResponse::Created { .. });
                            if replies.send(SetupReply::Response(resp)).is_err() || done {
                                return;
                            }
                        }
                        Err(e) => return gone(e.to_string()),
                    }
                }
            }
        });
    if let Err(e) = spawned {
        let _ = replies.send(SetupReply::Gone(format!("no thread: {e}")));
    }
    tx
}

impl MeniscusState {
    /// Listen for the helper on the loop and start its thread. Returns
    /// setup and its first effects (asking the helper how things are).
    pub(super) fn start_setup(
        &mut self,
        p: &GreeterPaths,
    ) -> Result<(SetupMode, Vec<SetupEffect>), String> {
        let (replies, from_helper) = channel::channel();
        self.loop_handle
            .insert_source(from_helper, |event, _, state| {
                if let Event::Msg(reply) = event {
                    state.setup_reply(reply);
                }
            })
            .map_err(|e| format!("could not listen to the setup helper: {e}"))?;
        let to_helper = spawn_client(p.setup_socket.clone(), replies);
        let (setup, fx) = Setup::new();
        Ok((
            SetupMode {
                setup,
                to_helper: Some(to_helper),
            },
            fx,
        ))
    }

    fn setup_mode(&mut self) -> Option<&mut SetupMode> {
        self.greeter.as_mut().and_then(|g| g.setup.as_mut())
    }

    fn setup_reply(&mut self, reply: SetupReply) {
        let now = self.motion_now();
        let Some(s) = self.setup_mode() else {
            return;
        };
        match reply {
            SetupReply::Response(r) => {
                // A refused account may mean someone made one meanwhile
                // (elsewhere): then setup is over, show the login screen.
                if matches!(s.setup.stage, Stage::Creating)
                    && matches!(r, SetupResponse::Refused { .. })
                    && let Some(g) = self.greeter.as_ref()
                {
                    let users = read_users(&g.paths);
                    if !users.is_empty() {
                        tracing::info!(
                            people = users.len(),
                            "someone has an account now: showing the login screen"
                        );
                        self.setup_to_login_screen(users, "no one to log in");
                        self.needs_redraw = true;
                        return;
                    }
                }
                let Some(s) = self.setup_mode() else {
                    return;
                };
                let fx = s.setup.reply(r, now);
                self.setup_effects(fx);
            }
            SetupReply::Gone(why) => self.setup_helper_gone(&why),
        }
        self.needs_redraw = true;
    }

    /// The helper can't be asked anything: setup carries on without it
    /// (the name drop shows; finishing shakes), and the journal says why.
    fn setup_helper_gone(&mut self, why: &str) {
        let now = self.motion_now();
        let Some(s) = self.setup_mode() else {
            return;
        };
        tracing::warn!("setup helper unavailable: {why}");
        s.to_helper = None;
        s.setup.helper_gone(now);
        self.needs_redraw = true;
    }

    /// A key while setup shows. Any key disarms a power bead, as on the
    /// login screen.
    pub(super) fn setup_key(&mut self, k: Key, now: u64) {
        let Some(s) = self.setup_mode() else {
            return;
        };
        s.setup.power_armed = None;
        let fx = s.setup.key(k, now);
        self.setup_effects(fx);
    }

    /// A click at `p` (on a `page`-sized first monitor) while setup shows:
    /// a power bead arms or fires as on the login screen, anything else goes
    /// to setup.
    pub(super) fn setup_click(&mut self, p: Point, page: Size, now: u64) {
        self.needs_redraw = true;
        let Some(s) = self.setup_mode() else {
            return;
        };
        if let Some(a) = look::power_hit(p, page) {
            let fx: Vec<Effect> = press_power(&mut s.setup.power_armed, a, now)
                .into_iter()
                .collect();
            return self.greeter_effects(fx);
        }
        if let Some(t) = look::hit(&s.setup, p, page) {
            let fx = s.setup.click(t, now);
            self.setup_effects(fx);
        }
    }

    pub(super) fn setup_effects(&mut self, fx: Vec<SetupEffect>) {
        self.needs_redraw = true;
        for e in fx {
            let Some(s) = self.setup_mode() else {
                // Setup has ended: drop the rest, wiping any password.
                match e {
                    SetupEffect::Send(req) => wipe_request(req),
                    SetupEffect::LogIn { mut password, .. } => wipe(&mut password),
                    SetupEffect::Shake(_) => {}
                }
                continue;
            };
            match e {
                SetupEffect::Send(req) => {
                    let unsent = match &s.to_helper {
                        Some(tx) => tx
                            .send(req)
                            .err()
                            .map(|mpsc::SendError(req)| (req, "it has stopped")),
                        None => Some((req, "it is not connected")),
                    };
                    if let Some((req, why)) = unsent {
                        wipe_request(req);
                        self.setup_helper_gone(why);
                    }
                }
                // Setup has stamped it; `look` draws it.
                SetupEffect::Shake(_) => {}
                SetupEffect::LogIn { account, password } => self.setup_log_in(account, password),
            }
        }
    }

    /// The account is made: read the users again, and log the new one
    /// straight in through greetd like any login. Setup ends here.
    fn setup_log_in(&mut self, account: String, mut password: String) {
        let Some(g) = self.greeter.as_mut() else {
            return wipe(&mut password);
        };
        let users = read_users(&g.paths);
        let sessions = g.greeter.sessions.clone();
        let clock = g.greeter.clock.clone();
        let Some(user) = users.iter().find(|u| u.name == account).cloned() else {
            wipe(&mut password);
            tracing::warn!(
                account,
                people = users.len(),
                "the new account isn't in the user list: showing the login screen"
            );
            return self.setup_to_login_screen(users, "the new account can't be found");
        };
        // `login_now` wipes the password once the flow has its copy.
        match Greeter::login_now(user, sessions, password) {
            Some((mut greeter, fx)) => {
                tracing::info!(account, "account made: logging in");
                greeter.clock = clock;
                g.greeter = greeter;
                g.setup = None;
                self.greeter_effects(fx);
            }
            None => self.greeter_fail("no session to log in to"),
        }
    }

    /// Setup ends (its secrets are wiped as it drops): the normal login
    /// screen shows `users`. If there is no login screen to show, the
    /// greeter fails with `why`.
    fn setup_to_login_screen(&mut self, users: Vec<User>, why: &str) {
        let Some(g) = self.greeter.as_mut() else {
            return;
        };
        let sessions = g.greeter.sessions.clone();
        let clock = g.greeter.clock.clone();
        match Greeter::new(users, sessions, &g.remembered) {
            Some(mut greeter) => {
                greeter.clock = clock;
                g.greeter = greeter;
                g.setup = None;
                self.needs_redraw = true;
            }
            None => self.greeter_fail(why),
        }
    }
}

/// The stand-in greetd the integration tests use, for the setup tests below.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../tests/common/fake_greetd.rs"]
mod fake_greetd;

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use smithay::reexports::calloop::channel::{self, Channel};

    use super::*;

    /// The next reply, waiting up to `ms`.
    fn next(rx: &Channel<SetupReply>, ms: u64) -> Option<SetupReply> {
        let deadline = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < deadline {
            if let Ok(r) = rx.try_recv() {
                return Some(r);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "meniscus-setup-client-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn setup_client_reports_gone_when_no_socket() {
        let dir = temp_dir("no-socket");
        let (replies, rx) = channel::channel();
        let started = Instant::now();
        let tx = spawn_client(dir.join("setup.sock"), replies);
        let _ = tx.send(SetupRequest::Status);
        match next(&rx, 1000) {
            Some(SetupReply::Gone(why)) => assert!(why.contains("connect"), "{why}"),
            other => panic!("expected Gone within 1 s, got {other:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// A one-connection stand-in helper: reads one line per answer in
    /// `answers` and writes that answer back, then closes. Returns the lines
    /// it read.
    fn fake_helper(path: PathBuf, answers: Vec<String>) -> std::thread::JoinHandle<Vec<String>> {
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(s.try_clone().unwrap());
            let mut w = s;
            let mut got = Vec::new();
            for a in answers {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                got.push(line);
                if w.write_all(a.as_bytes()).is_err() {
                    break;
                }
            }
            got
        })
    }

    #[test]
    fn setup_client_asks_and_passes_answers_on() {
        use crate::model::setup::protocol::{encode, encode_response};
        let dir = temp_dir("answers");
        let path = dir.join("setup.sock");
        let created = SetupResponse::Created {
            account: "ada".into(),
        };
        let helper = fake_helper(
            path.clone(),
            vec![
                encode_response(&SetupResponse::Status { online: true }),
                encode_response(&created),
            ],
        );
        let (replies, rx) = channel::channel();
        let tx = spawn_client(path, replies);
        let account = SetupRequest::CreateAccount {
            display: "Ada".into(),
            password: "hunter2".into(),
        };
        tx.send(SetupRequest::Status).unwrap();
        tx.send(account.clone()).unwrap();
        assert!(matches!(
            next(&rx, 2000),
            Some(SetupReply::Response(SetupResponse::Status { online: true }))
        ));
        match next(&rx, 2000) {
            Some(SetupReply::Response(r)) => assert_eq!(r, created),
            other => panic!("{other:?}"),
        }
        // The helper closes after Created: that is the end, not "gone".
        assert!(next(&rx, 300).is_none());
        let got = helper.join().unwrap();
        assert_eq!(got, vec![encode(&SetupRequest::Status), encode(&account)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn setup_client_reports_gone_on_a_broken_answer() {
        for (name, answer) in [
            ("garbage", "not json\n".to_string()),
            ("too-long", "x".repeat(MAX_LINE + 10)),
            ("closed", String::new()),
        ] {
            let dir = temp_dir(name);
            let path = dir.join("setup.sock");
            let helper = fake_helper(path.clone(), vec![answer]);
            let (replies, rx) = channel::channel();
            let tx = spawn_client(path, replies);
            tx.send(SetupRequest::Status).unwrap();
            assert!(
                matches!(next(&rx, 2000), Some(SetupReply::Gone(_))),
                "{name}"
            );
            let _ = helper.join();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn the_line_sent_is_the_protocol_line() {
        use crate::model::setup::protocol::encode;
        let r = SetupRequest::WifiJoin {
            ssid: "home".into(),
            password: Some("hunter2".into()),
        };
        assert_eq!(encode_line(&r).unwrap(), encode(&r).into_bytes());
    }

    #[test]
    fn lock_mode_never_enters_setup() {
        let s = Session {
            id: "safyre".into(),
            name: "Safyre".into(),
            argv: vec!["safyre-session".into()],
            desktop_names: String::new(),
        };
        let u = User {
            name: "ada".into(),
            display: "Ada".into(),
            uid: 1000,
        };
        assert!(enters_setup(&[], std::slice::from_ref(&s), false));
        assert!(!enters_setup(&[], std::slice::from_ref(&s), true));
        assert!(!enters_setup(&[u], std::slice::from_ref(&s), false));
        assert!(!enters_setup(&[], &[], false));
    }
    // Setup inside the running login screen (headless meniscus), against a
    // stand-in greetd and helper.

    use super::fake_greetd;

    use crate::{
        backend::none::{Headless, SetupSnapshot},
        model::{greeter::PowerAction, setup::protocol::decode_request},
        shell::greeter::GreeterOptions,
    };

    const NOBODY: &str = "root:x:0:0:root:/root:/bin/bash\n\
        greetd:x:974:974:greetd daemon:/var/lib/greetd:/usr/sbin/nologin\n";
    const SAFYRE: &str = "[Desktop Entry]\nName=Safyre\nExec=/usr/bin/safyre-session\nType=Application\nDesktopNames=meniscus\n";

    struct Screen {
        dir: PathBuf,
        greetd: fake_greetd::FakeGreetd,
    }

    impl Screen {
        fn new(name: &str) -> Screen {
            let dir = temp_dir(name);
            std::fs::create_dir_all(dir.join("sessions")).unwrap();
            std::fs::write(dir.join("passwd"), NOBODY).unwrap();
            std::fs::write(dir.join("login.defs"), "UID_MIN 1000\nUID_MAX 60000\n").unwrap();
            std::fs::write(dir.join("sessions/safyre.desktop"), SAFYRE).unwrap();
            std::fs::write(dir.join("ready"), "").unwrap();
            let greetd = fake_greetd::start(&dir, fake_greetd::FakeOptions::default());
            Screen { dir, greetd }
        }

        fn start(&self) -> Headless {
            Headless::start_greeter(GreeterOptions {
                paths: GreeterPaths {
                    passwd: self.dir.join("passwd"),
                    login_defs: self.dir.join("login.defs"),
                    session_dirs: vec![self.dir.join("sessions")],
                    state: self.dir.join("state.toml"),
                    regreet_state: self.dir.join("regreet.toml"),
                    config: self.dir.join("greeter.toml"),
                    wallpaper: self.dir.join("wallpaper.png"),
                    setup_socket: self.dir.join("setup.sock"),
                },
                greetd_sock: self.greetd.path.clone(),
                ready: Some(self.dir.join("ready")),
                hardware: false,
            })
            .expect("setup starts instead of failing")
        }

        /// A helper that is online, and makes accounts by adding `adds`
        /// to passwd and answering `account`.
        fn helper(&self, adds: &'static str, account: &'static str) -> std::thread::JoinHandle<()> {
            self.helper_answering(
                adds,
                SetupResponse::Created {
                    account: account.into(),
                },
            )
        }

        /// A helper that is online, and on an account request adds `adds`
        /// to passwd and gives `created` (it stops after a `Created`).
        fn helper_answering(
            &self,
            adds: &'static str,
            created: SetupResponse,
        ) -> std::thread::JoinHandle<()> {
            let listener =
                std::os::unix::net::UnixListener::bind(self.dir.join("setup.sock")).unwrap();
            let passwd = self.dir.join("passwd");
            std::thread::spawn(move || {
                let (s, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(s.try_clone().unwrap());
                let mut w = s;
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let answer = match decode_request(&line).unwrap() {
                        SetupRequest::Status => SetupResponse::Status { online: true },
                        SetupRequest::CreateAccount { .. } => {
                            let text = std::fs::read_to_string(&passwd).unwrap();
                            std::fs::write(&passwd, format!("{text}{adds}")).unwrap();
                            created.clone()
                        }
                        _ => SetupResponse::Refused { why: "no".into() },
                    };
                    let done = matches!(answer, SetupResponse::Created { .. });
                    let out = crate::model::setup::protocol::encode_response(&answer);
                    w.write_all(out.as_bytes()).unwrap();
                    line.clear();
                    if done {
                        return;
                    }
                }
            })
        }

        fn ready(&self) -> String {
            std::fs::read_to_string(self.dir.join("ready")).unwrap()
        }

        fn greetd_log(&self) -> Vec<String> {
            self.greetd.log.lock().unwrap().clone()
        }
    }

    impl Drop for Screen {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The xkb keycode (evdev + 8) for a key on a US keyboard.
    fn keycode(c: char) -> u32 {
        let evdev = match c {
            '\n' => 28,
            '1'..='9' => 2 + (c as u32 - '1' as u32),
            '0' => 11,
            _ => {
                let row = |s: &str, first: u32| s.find(c).map(|i| first + i as u32);
                row("qwertyuiop", 16)
                    .or_else(|| row("asdfghjkl", 30))
                    .or_else(|| row("zxcvbnm", 44))
                    .unwrap_or_else(|| panic!("no key for {c:?}"))
            }
        };
        evdev + 8
    }

    fn type_text(m: &Headless, text: &str) {
        for c in text.chars() {
            m.key(keycode(c), true);
            m.key(keycode(c), false);
        }
    }

    fn setup_of(m: &Headless) -> Option<SetupSnapshot> {
        m.snapshot().greeter.expect("greeter mode").setup
    }

    /// Wait (up to `ms`) for `check`.
    fn wait_for(ms: u64, check: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        check()
    }

    #[test]
    fn no_people_shows_setup_then_logs_the_new_person_in() {
        let s = Screen::new("logs-in");
        let helper = s.helper("ada:x:1000:1000:ada:/home/ada:/bin/bash\n", "ada");
        let m = s.start();
        assert!(wait_for(2000, || setup_of(&m).is_some_and(|x| x.stage == "name")));
        assert_eq!(s.ready(), "ready\n");
        type_text(&m, "ada\nhunter2\n");
        assert!(
            wait_for(3000, || s.ready() == "ready\nstarted\n"),
            "ready file: {:?}",
            s.ready()
        );
        assert!(wait_for(2000, || m.stopped()), "meniscus did not end");
        assert_eq!(m.result(), Some(Ok(())));
        assert_eq!(
            s.greetd_log(),
            [
                "create_session ada",
                "response hunter2",
                "start_session /usr/bin/safyre-session | XDG_SESSION_TYPE=wayland XDG_SESSION_DESKTOP=safyre XDG_CURRENT_DESKTOP=meniscus",
            ]
        );
        helper.join().unwrap();
    }

    #[test]
    fn setup_without_a_helper_still_shows_and_finishing_shakes() {
        let s = Screen::new("no-helper");
        let m = s.start();
        assert!(wait_for(1000, || setup_of(&m).is_some_and(|x| x.stage == "name")));
        // Hold the clock still so the shake is still on when looked at.
        m.set_clock(1_000_000);
        type_text(&m, "ada\nhunter2\n");
        let x = setup_of(&m).expect("still setup");
        assert_eq!(x.stage, "name");
        assert!(x.shaking, "{x:?}");
        assert!(!m.stopped());
        assert!(s.greetd_log().is_empty());
        assert_eq!(s.ready(), "ready\n");
    }

    #[test]
    fn a_missing_new_account_falls_back_to_the_login_screen() {
        let s = Screen::new("fallback");
        let helper = s.helper("bob:x:1001:1001:Bob:/home/bob:/bin/bash\n", "ada");
        let m = s.start();
        assert!(wait_for(2000, || setup_of(&m).is_some_and(|x| x.stage == "name")));
        type_text(&m, "ada\nhunter2\n");
        assert!(wait_for(2000, || setup_of(&m).is_none()));
        let g = m.snapshot().greeter.unwrap();
        assert_eq!(g.users, ["bob"]);
        assert_eq!((g.phase.as_str(), g.typed), ("typing", 0));
        assert!(!m.stopped());
        assert!(s.greetd_log().is_empty());
        helper.join().unwrap();
    }

    #[test]
    fn an_account_made_elsewhere_during_setup_shows_the_login_screen() {
        let s = Screen::new("made-elsewhere");
        // The helper refuses (someone exists now): bob was made meanwhile.
        let helper = s.helper_answering(
            "bob:x:1001:1001:Bob:/home/bob:/bin/bash\n",
            SetupResponse::Refused {
                why: "setup is done".into(),
            },
        );
        let m = s.start();
        assert!(wait_for(2000, || setup_of(&m).is_some_and(|x| x.stage == "name")));
        type_text(&m, "ada\nhunter2\n");
        assert!(
            wait_for(2000, || setup_of(&m).is_none()),
            "still in setup: {:?}",
            setup_of(&m)
        );
        let g = m.snapshot().greeter.unwrap();
        assert_eq!(g.users, ["bob"]);
        assert_eq!((g.phase.as_str(), g.typed), ("typing", 0));
        assert!(!m.stopped());
        assert!(s.greetd_log().is_empty());
        drop(m);
        helper.join().unwrap();
    }

    #[test]
    fn a_refused_account_with_still_no_one_shakes_and_stays_in_setup() {
        let s = Screen::new("refused-nobody");
        // A refusal for some other reason: passwd is unchanged.
        let _helper = s.helper_answering(
            "",
            SetupResponse::Refused {
                why: "useradd failed".into(),
            },
        );
        let m = s.start();
        assert!(wait_for(2000, || setup_of(&m).is_some_and(|x| x.stage == "name")));
        m.set_clock(1_000_000);
        type_text(&m, "ada\nhunter2\n");
        assert!(wait_for(2000, || setup_of(&m)
            .is_some_and(|x| x.stage == "name" && x.shaking)));
        assert!(s.greetd_log().is_empty());
    }

    #[test]
    fn setup_power_beads_arm_then_fire_like_the_login_screen() {
        let s = Screen::new("power");
        let m = s.start();
        assert!(wait_for(1000, || setup_of(&m).is_some()));
        m.set_clock(1_000_000);
        let page = Size::new(1920.0, 1080.0);
        let p = crate::model::greeter::look::power_point(PowerAction::Restart, page);
        m.pointer_motion(p.x, p.y);
        let click = || {
            m.pointer_button(0x110, true);
            m.pointer_button(0x110, false);
        };
        click();
        assert_eq!(
            setup_of(&m).unwrap().power_armed,
            Some(PowerAction::Restart)
        );
        // A key disarms, as on the login screen.
        type_text(&m, "a");
        assert_eq!(setup_of(&m).unwrap().power_armed, None);
        click();
        click();
        // Fired (only logged here: not the hardware): disarmed, still setup.
        assert_eq!(setup_of(&m).unwrap().power_armed, None);
        assert!(!m.stopped());
    }
}
