//! Greeter mode: meniscus as the login screen, against a fake greetd.

mod common;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use common::fake_greetd::{self, FakeGreetd, FakeOptions};
use meniscus::{
    backend::none::{GreeterSnapshot, Headless, SIZE},
    model::{
        Size,
        greeter::{
            Greeter, PowerAction, Target, look::target_point, memory::Remembered,
            sessions::Session, users::User,
        },
    },
    shell::greeter::{GreeterOptions, GreeterPaths},
};

// The Mac's /usr/share/wayland-sessions files, as installed.
const SAFYRE: &str = "[Desktop Entry]\nName=Safyre\nComment=The Safyre drop desktop\nExec=/usr/bin/safyre-session\nType=Application\nDesktopNames=meniscus\n";
const SAFYRE_NIRI: &str = "[Desktop Entry]\nName=Safyre (Niri)\nComment=The Safyre look on the niri compositor (fallback)\nExec=/usr/bin/safyre-session --niri\nType=Application\nDesktopNames=niri\n";

const PASSWD_ONE: &str = "root:x:0:0:root:/root:/bin/bash\n\
    greetd:x:974:974:greetd daemon:/var/lib/greetd:/usr/sbin/nologin\n\
    safyre:x:1000:1000:Safyre:/home/safyre:/bin/bash\n";

const LOGIN_DEFS: &str = "UID_MIN 1000\nUID_MAX 60000\n";

struct Setup {
    dir: PathBuf,
    fake: FakeGreetd,
}

impl Setup {
    fn new(name: &str, passwd: &str, opts: FakeOptions) -> Setup {
        let dir =
            std::env::temp_dir().join(format!("meniscus-greeter-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(dir.join("passwd"), passwd).unwrap();
        std::fs::write(dir.join("login.defs"), LOGIN_DEFS).unwrap();
        std::fs::write(dir.join("sessions/safyre.desktop"), SAFYRE).unwrap();
        std::fs::write(dir.join("sessions/safyre-niri.desktop"), SAFYRE_NIRI).unwrap();
        std::fs::write(dir.join("ready"), "").unwrap();
        let fake = fake_greetd::start(&dir, opts);
        Setup { dir, fake }
    }

    fn paths(&self) -> GreeterPaths {
        GreeterPaths {
            passwd: self.dir.join("passwd"),
            login_defs: self.dir.join("login.defs"),
            session_dirs: vec![self.dir.join("sessions"), self.dir.join("missing")],
            state: self.dir.join("state.toml"),
            regreet_state: self.dir.join("regreet.toml"),
            config: self.dir.join("greeter.toml"),
            wallpaper: self.dir.join("wallpaper.png"),
            setup_socket: self.dir.join("setup.sock"),
        }
    }

    fn options(&self) -> GreeterOptions {
        GreeterOptions {
            paths: self.paths(),
            greetd_sock: self.fake.path.clone(),
            ready: Some(self.dir.join("ready")),
            hardware: false,
        }
    }

    fn start(&self) -> Headless {
        Headless::start_greeter(self.options()).expect("greeter starts")
    }

    fn log(&self) -> Vec<String> {
        self.fake.log.lock().unwrap().clone()
    }

    fn ready(&self) -> String {
        std::fs::read_to_string(self.dir.join("ready")).unwrap()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

/// The xkb keycode (evdev + 8) for a key on a US keyboard.
fn keycode(c: char) -> u32 {
    let evdev = match c {
        '\n' => 28,
        ' ' => 57,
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

const ESC: u32 = 1 + 8;
const CTRL: u32 = 29 + 8;
const LOGO: u32 = 125 + 8;
const RIGHT: u32 = 106 + 8;

fn tap(m: &Headless, code: u32) {
    m.key(code, true);
    m.key(code, false);
}

fn type_text(m: &Headless, text: &str) {
    for c in text.chars() {
        tap(m, keycode(c));
    }
}

fn greeter(m: &Headless) -> GreeterSnapshot {
    m.snapshot().greeter.expect("greeter mode")
}

/// Wait (up to 3 s) until `check` holds for the greeter.
fn until(m: &Headless, check: impl Fn(&GreeterSnapshot) -> bool) -> GreeterSnapshot {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let g = greeter(m);
        if check(&g) || Instant::now() > deadline {
            return g;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Wait (up to `secs`) for `check` on anything.
fn wait_for(secs: f64, check: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    check()
}

fn started(s: &Setup, m: &Headless) {
    assert!(
        wait_for(3.0, || s.ready() == "ready\nstarted\n"),
        "ready file: {:?}",
        s.ready()
    );
    assert!(wait_for(2.0, || m.stopped()), "meniscus did not end");
    assert_eq!(m.result(), Some(Ok(())));
}

#[test]
fn right_password_starts_the_remembered_session() {
    let s = Setup::new("right", PASSWD_ONE, FakeOptions::default());
    std::fs::write(
        s.file("state.toml"),
        "last_user = \"safyre\"\n\n[last_session]\nsafyre = \"safyre-niri\"\n",
    )
    .unwrap();
    let m = s.start();
    let g = greeter(&m);
    assert_eq!(
        (g.user.as_str(), g.session.as_str()),
        ("safyre", "safyre-niri")
    );
    assert_eq!(g.sessions, ["safyre", "safyre-niri"]);
    assert_eq!(s.ready(), "ready\n");
    type_text(&m, "hunter2\n");
    started(&s, &m);
    assert_eq!(
        s.log(),
        [
            "create_session safyre",
            "response hunter2",
            "start_session /usr/bin/safyre-session --niri | XDG_SESSION_TYPE=wayland XDG_SESSION_DESKTOP=safyre-niri XDG_CURRENT_DESKTOP=niri",
        ]
    );
    let state = std::fs::read_to_string(s.file("state.toml")).unwrap();
    assert!(state.contains("last_user = \"safyre\""), "{state}");
    assert!(state.contains("safyre = \"safyre-niri\""), "{state}");
}

#[test]
fn wrong_then_right_password_logs_in() {
    let s = Setup::new("wrong", PASSWD_ONE, FakeOptions::default());
    let m = s.start();
    type_text(&m, "nope\n");
    let g = until(&m, |g| g.note.is_some());
    assert_eq!(g.note.as_deref(), Some("Try again"));
    assert_eq!((g.typed, g.phase.as_str()), (0, "typing"));
    type_text(&m, "hunter2\n");
    started(&s, &m);
    let log = s.log();
    let creates: Vec<usize> = (0..log.len())
        .filter(|&i| log[i].starts_with("create_session"))
        .collect();
    assert_eq!(creates.len(), 2, "{log:?}");
    assert!(
        log[creates[0]..creates[1]].contains(&"cancel_session".to_string()),
        "{log:?}"
    );
    assert!(
        log.last()
            .unwrap()
            .starts_with("start_session /usr/bin/safyre-session |")
    );
}

#[test]
fn slow_pam_does_not_block_and_ignores_keys() {
    let s = Setup::new(
        "slow",
        PASSWD_ONE,
        FakeOptions {
            password_delay_ms: 1500,
        },
    );
    let m = s.start();
    type_text(&m, "nope\n");
    let asked = Instant::now();
    let g = greeter(&m);
    assert!(asked.elapsed() < Duration::from_millis(200));
    assert_eq!(g.phase, "checking");
    m.pointer_motion(100.0, 100.0);
    assert_eq!(m.snapshot().pointer, (100.0, 100.0));
    type_text(&m, "abc");
    assert_eq!(greeter(&m).typed, 0);
    let g = until(&m, |g| g.note.is_some());
    assert_eq!(g.note.as_deref(), Some("Try again"));
    assert_eq!((g.typed, g.phase.as_str()), (0, "typing"));
    assert!(!s.log().contains(&"response nopeabc".to_string()));
}

#[test]
fn ctrl_and_logo_letters_type_nothing() {
    let s = Setup::new("ctrl", PASSWD_ONE, FakeOptions::default());
    let m = s.start();
    type_text(&m, "ab");
    for held in [CTRL, LOGO] {
        m.key(held, true);
        type_text(&m, "u");
        m.key(held, false);
    }
    assert_eq!(greeter(&m).typed, 2);
    type_text(&m, "c");
    assert_eq!(greeter(&m).typed, 3);
}

#[test]
fn expired_password_is_asked_for_again() {
    let passwd = "expired:x:1000:1000:Old:/home/expired:/bin/bash\n";
    let s = Setup::new("expired", passwd, FakeOptions::default());
    let m = s.start();
    type_text(&m, "hunter2\n");
    let g = until(&m, |g| g.phase == "prompt");
    assert_eq!(g.phase, "prompt");
    assert_eq!(g.note.as_deref(), Some("Your password has expired."));
    assert_eq!(g.typed, 0);
    type_text(&m, "fresh1\n");
    started(&s, &m);
    assert!(s.log().contains(&"response fresh1".to_string()));
}

#[test]
fn escape_and_user_switch_cancel_the_open_session() {
    let passwd = format!(
        "{}safyre:x:1001:1001:Safyre:/home/safyre:/bin/bash\n",
        "expired:x:1000:1000:Old:/home/expired:/bin/bash\n"
    );
    let s = Setup::new("cancel", &passwd, FakeOptions::default());
    let m = s.start();
    assert_eq!(greeter(&m).users, ["expired", "safyre"]);
    assert_eq!(greeter(&m).user, "expired");
    type_text(&m, "hunter2\n");
    assert_eq!(until(&m, |g| g.phase == "prompt").phase, "prompt");
    type_text(&m, "abc");
    assert_eq!(greeter(&m).typed, 3);
    tap(&m, RIGHT);
    let g = greeter(&m);
    assert_eq!(
        (g.user.as_str(), g.typed, g.phase.as_str()),
        ("safyre", 0, "typing")
    );
    assert!(wait_for(2.0, || s.log().last().map(String::as_str)
        == Some("cancel_session")));
    // Esc at the prompt does the same.
    tap(&m, RIGHT); // back to "expired"
    type_text(&m, "hunter2\n");
    assert_eq!(until(&m, |g| g.phase == "prompt").phase, "prompt");
    type_text(&m, "xy");
    let before = s.log().len();
    tap(&m, ESC);
    let g = greeter(&m);
    assert_eq!(
        (g.user.as_str(), g.typed, g.phase.as_str()),
        ("expired", 0, "typing")
    );
    assert!(wait_for(2.0, || s.log().len() > before
        && s.log().last().map(String::as_str) == Some("cancel_session")));
    // and the next try is not refused as "already being configured"
    type_text(&m, "hunter2\n");
    assert_eq!(until(&m, |g| g.phase == "prompt").phase, "prompt");
}

#[test]
fn first_run_imports_regreet_and_saves_its_own() {
    let s = Setup::new("import", PASSWD_ONE, FakeOptions::default());
    std::fs::write(
        s.file("regreet.toml"),
        "last_user = \"safyre\"\n\n[user_to_last_sess]\nsafyre = \"Safyre (Niri)\"\n",
    )
    .unwrap();
    assert!(!s.file("state.toml").exists());
    let m = s.start();
    assert_eq!(greeter(&m).session, "safyre-niri");
    type_text(&m, "hunter2\n");
    started(&s, &m);
    let state = std::fs::read_to_string(s.file("state.toml")).unwrap();
    assert!(state.contains("safyre = \"safyre-niri\""), "{state}");
    // ReGreet's own file is left alone
    assert!(s.file("regreet.toml").exists());
}

#[test]
fn no_people_and_no_sessions_is_an_error_and_never_ready() {
    // (No people but a session is first-start setup: see shell::greeter::setup.)
    let passwd = "root:x:0:0:root:/root:/bin/bash\n\
        greetd:x:974:974:greetd daemon:/var/lib/greetd:/usr/sbin/nologin\n";
    let s = Setup::new("nobody", passwd, FakeOptions::default());
    std::fs::remove_dir_all(s.file("sessions")).unwrap();
    let err = Headless::start_greeter(s.options()).err();
    assert_eq!(err.as_deref(), Some("no users or sessions to log in to"));
    assert_eq!(s.ready(), "");
    assert!(s.log().is_empty());
}

#[test]
fn greeter_mode_serves_no_apps_and_reads_only_system_files() {
    let s = Setup::new("quiet", PASSWD_ONE, FakeOptions::default());
    let m = s.start();
    let g = greeter(&m);
    assert!(!g.listening);
    assert!(!g.motion_socket);
    assert_eq!(g.settings_file, Some(s.file("greeter.toml")));
    assert_eq!(g.helpers, 0);
    assert!(m.snapshot().spawned.is_empty());
}

#[test]
fn the_session_never_has_a_greeter() {
    let m = Headless::start();
    assert!(m.snapshot().greeter.is_none());
    let args = meniscus::cli::parse(["--session".to_string()]).unwrap();
    assert!(!args.greeter);
}

fn dummy_greeter() -> Greeter {
    Greeter::new(
        vec![User {
            name: "safyre".into(),
            display: "Safyre".into(),
            uid: 1000,
        }],
        vec![Session {
            id: "safyre".into(),
            name: "Safyre".into(),
            argv: vec!["/usr/bin/safyre-session".into()],
            desktop_names: "meniscus".into(),
        }],
        &Remembered::default(),
    )
    .unwrap()
}

#[test]
fn power_beads_need_two_clicks_and_are_only_logged_here() {
    let s = Setup::new("power", PASSWD_ONE, FakeOptions::default());
    let m = s.start();
    let page = Size::new(SIZE.0 as f64, SIZE.1 as f64);
    let p = target_point(&dummy_greeter(), Target::Power(PowerAction::Restart), page);
    m.pointer_motion(p.x, p.y);
    for _ in 0..2 {
        m.pointer_button(meniscus::shell::input::BTN_LEFT, true);
        m.pointer_button(meniscus::shell::input::BTN_LEFT, false);
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(!m.stopped());
    let g = greeter(&m);
    assert_eq!(g.phase, "typing");
    assert_eq!(g.helpers, 0);
    assert!(m.snapshot().spawned.is_empty());
    assert!(s.log().is_empty());
    assert_eq!(m.result(), None);
}

/// A login screen that can't be drawn (no drop shaders) ends greeter mode
/// with an error and never says `ready`, so the wrapper starts ReGreet.
#[test]
fn a_login_screen_that_cannot_draw_never_says_ready() {
    use meniscus::{
        model::bindings::{Bindings, Modifier},
        shell::MeniscusState,
    };
    use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
    let s = Setup::new("cannot-draw", PASSWD_ONE, FakeOptions::default());
    let mut event_loop = EventLoop::<MeniscusState>::try_new().unwrap();
    let mut display = Display::<MeniscusState>::new().unwrap();
    let mut state = MeniscusState::new(
        &mut event_loop,
        &mut display,
        Bindings::new(Modifier::Alt),
        SIZE,
        false,
    )
    .unwrap();
    state.start_greeter(s.options()).unwrap();
    state.greeter_keyboard_ready();
    // What the render branch does when the shaders are missing.
    state.greeter_fail("drop shaders failed to compile");
    // The backend still shows (cursor and wallpaper) a frame afterwards.
    state.greeter_frame_shown();
    assert_eq!(s.ready(), "");
    assert!(!state.running);
    state.stop_greeter();
    assert_eq!(
        state.greeter_result(),
        Err("drop shaders failed to compile".to_string())
    );
}
