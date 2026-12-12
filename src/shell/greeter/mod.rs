//! Greeter mode: meniscus as the login screen, run by greetd. It reads only
//! system files, serves no apps, talks to greetd on a worker thread (see
//! `ipc`) and tells the wrapper script how it is doing through the `--ready`
//! file: `ready` once the first frame is on screen and a keyboard works,
//! `started` once greetd has started the chosen session.

mod draw;
pub mod ipc;
pub mod lock;
pub mod pam;
pub mod setup;

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use smithay::reexports::calloop::{
    channel::{self, Event},
    timer::{TimeoutAction, Timer},
};

use super::MeniscusState;
use crate::model::greeter::{
    Effect, Greeter, PowerAction, clock_at,
    flow::{Key, Phase},
    look,
    memory::{self, Remembered},
    power_command,
    protocol::Request,
    sessions::{self, Session},
    users,
};

/// Where greeter mode reads (and saves) its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GreeterPaths {
    pub passwd: PathBuf,
    pub login_defs: PathBuf,
    pub session_dirs: Vec<PathBuf>,
    /// The user and sessions remembered between logins (read and saved).
    pub state: PathBuf,
    /// ReGreet's remembered state, imported when `state` doesn't exist yet.
    pub regreet_state: PathBuf,
    /// Layout, scale and wallpaper, in the format of meniscus's settings.toml.
    pub config: PathBuf,
    /// The wallpaper when `config` names none.
    pub wallpaper: PathBuf,
    /// `safyre-setup-helper`'s socket, for first-start setup.
    pub setup_socket: PathBuf,
}

impl GreeterPaths {
    pub fn system() -> GreeterPaths {
        GreeterPaths {
            passwd: "/etc/passwd".into(),
            login_defs: "/etc/login.defs".into(),
            session_dirs: vec!["/usr/share/wayland-sessions".into()],
            state: "/var/lib/safyre-greeter/state.toml".into(),
            regreet_state: "/var/lib/regreet/state.toml".into(),
            config: "/etc/safyre/greeter.toml".into(),
            wallpaper: "/usr/share/safyre/wallpaper.png".into(),
            setup_socket: crate::model::setup::protocol::SOCKET.into(),
        }
    }
}

/// greetd's socket, from `$GREETD_SOCK` (read once, by the backend).
pub fn greetd_sock() -> Result<PathBuf, String> {
    std::env::var_os("GREETD_SOCK")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "GREETD_SOCK is not set: --greeter runs under greetd".to_string())
}

#[derive(Debug, Clone)]
pub struct GreeterOptions {
    pub paths: GreeterPaths,
    /// greetd's socket (`$GREETD_SOCK`, read by the backend).
    pub greetd_sock: PathBuf,
    /// The `--ready` file.
    pub ready: Option<PathBuf>,
    /// On the real hardware: hold logind's power-key lock and really run the
    /// power beads' commands. Otherwise they are only logged.
    pub hardware: bool,
}

/// The login screen while meniscus is one.
pub struct GreeterMode {
    /// The login screen. While `setup` is on, a stand-in with nobody to
    /// log in (see `Greeter::for_setup`), holding the sessions for the first
    /// login.
    pub greeter: Greeter,
    /// First-start setup, shown instead of the login screen while the
    /// computer has no people yet.
    pub setup: Option<setup::SetupMode>,
    /// Where users are read from (again, once setup has made one).
    paths: GreeterPaths,
    /// What was remembered at start (saved over with the choice made here).
    remembered: Remembered,
    state_path: PathBuf,
    pub(crate) default_wallpaper: PathBuf,
    /// To the greetd worker; `None` once stopped.
    requests: Option<mpsc::Sender<Request>>,
    ready: Option<File>,
    frame_shown: bool,
    keyboard_ready: bool,
    ready_sent: bool,
    hardware: bool,
    /// `systemd-inhibit` holding logind's power-key lock (hardware only).
    /// Its `cat` reads the pipe kept open in `Child::stdin`: if meniscus dies
    /// in any way the pipe closes, `cat` ends and the lock goes with it.
    pub(crate) inhibit: Option<Child>,
    result: Option<Result<(), String>>,
    /// Event sources to remove when the lock screen goes (none for the
    /// login screen, which lasts as long as meniscus).
    pub(crate) sources: Vec<smithay::reexports::calloop::RegistrationToken>,
    /// Lock requests answered once the lock screen is on screen.
    pub(crate) lock_waiting: Vec<std::os::unix::net::UnixStream>,
}

impl Drop for GreeterMode {
    /// Never leave the power-key lock held behind (meniscus failing after
    /// starting greeter mode, before `stop_greeter`).
    fn drop(&mut self) {
        if let Some(mut child) = self.inhibit.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl GreeterMode {
    fn tell(&mut self, line: &str) {
        if let Some(file) = self.ready.as_mut() {
            // The reader may be gone: nothing to do about it.
            let _ = file.write_all(format!("{line}\n").as_bytes());
            let _ = file.flush();
        }
    }

    pub fn phase_name(&self) -> &'static str {
        match self.greeter.flow.phase {
            Phase::Typing => "typing",
            Phase::Checking => "checking",
            Phase::Prompt { .. } => "prompt",
            Phase::Starting => "starting",
            Phase::Started => "started",
        }
    }
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// The people who can log in.
fn read_users(p: &GreeterPaths) -> Vec<users::User> {
    let range = users::login_range(&read(&p.login_defs).unwrap_or_default());
    users::parse_passwd(&read(&p.passwd).unwrap_or_default(), range)
}

/// The program a desktop file's `TryExec` names, if any.
fn try_exec(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("TryExec="))
        .map(str::trim)
        .filter(|p| !p.is_empty())
}

fn load_sessions(dirs: &[PathBuf]) -> Vec<Session> {
    let mut found = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
            .collect();
        files.sort();
        for file in files {
            let (Some(id), Some(text)) = (
                file.file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_string),
                read(&file),
            ) else {
                continue;
            };
            if let Some(program) = try_exec(&text)
                && !super::launcher::program_exists(program)
            {
                tracing::info!(id, program, "session skipped: not installed");
                continue;
            }
            found.extend(sessions::parse_session(&id, &text));
        }
    }
    sessions::order_sessions(found)
}

/// Write `text` to `path` through a temporary file in the same folder, so a
/// reader never sees half of it.
fn save_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = File::create(&tmp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Zero a typed password in a request that could not be sent.
fn wipe(req: Request) {
    if let Request::PostAuthMessageResponse { response: Some(s) } = req {
        let mut bytes = s.into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

fn exit_result(code: i32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!("the login screen ended with code {code}"))
    }
}

/// Holds the power-key lock for as long as `cat` reads meniscus's pipe.
const INHIBIT_ARGV: [&str; 6] = [
    "systemd-inhibit",
    "--what=handle-power-key",
    "--who=safyre-greeter",
    "--why=the login screen puts the computer to sleep instead",
    "--mode=block",
    "cat",
];

fn start_inhibit() -> Option<Child> {
    let [program, args @ ..] = INHIBIT_ARGV;
    let spawned = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(child) => Some(child),
        Err(err) => {
            tracing::warn!(%err, "could not hold the power key");
            None
        }
    }
}

fn run_power(a: PowerAction) {
    let [program, arg] = power_command(a);
    std::thread::spawn(move || {
        if let Err(err) = Command::new(program).arg(arg).stdin(Stdio::null()).status() {
            tracing::warn!(%err, program, arg, "power bead: could not run");
        }
    });
}

impl MeniscusState {
    /// Become the login screen, or first-start setup when there are no
    /// people yet. Fails when there is no session to log in to; the wrapper
    /// then falls back to ReGreet.
    pub fn start_greeter(&mut self, o: GreeterOptions) -> Result<(), String> {
        let p = &o.paths;
        let users = read_users(p);
        let sessions = load_sessions(&p.session_dirs);
        let remembered = match read(&p.state) {
            Some(text) => memory::parse_state(&text),
            None => read(&p.regreet_state)
                .map(|text| memory::import_regreet(&text, &sessions))
                .unwrap_or_default(),
        };
        tracing::info!(
            users = users.len(),
            sessions = sessions.len(),
            "greeter mode"
        );
        let setup = setup::enters_setup(&users, &sessions, false);
        let mut greeter = if setup {
            tracing::info!("nobody to log in yet: first-start setup");
            Greeter::for_setup(sessions)
        } else {
            Greeter::new(users, sessions, &remembered).ok_or("no users or sessions to log in to")?
        };
        greeter.clock = clock_at(&jiff::Zoned::now());

        let (replies, from_worker) = channel::channel();
        self.loop_handle
            .insert_source(from_worker, |event, _, state| {
                if let Event::Msg(reply) = event {
                    state.greeter_reply(reply);
                }
            })
            .map_err(|e| format!("could not listen to greetd: {e}"))?;
        let requests = ipc::spawn_worker(o.greetd_sock.clone(), replies);

        let clock = Timer::from_duration(Duration::from_secs(10));
        self.loop_handle
            .insert_source(clock, |_, _, state| {
                if let Some(g) = state.greeter.as_mut() {
                    g.greeter.clock = clock_at(&jiff::Zoned::now());
                    state.needs_redraw = true;
                }
                TimeoutAction::ToDuration(Duration::from_secs(10))
            })
            .map_err(|e| format!("could not start the clock: {e}"))?;

        let ready = o.ready.as_ref().and_then(|path| {
            std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
                .inspect_err(|err| tracing::warn!(%err, path = %path.display(), "no ready file"))
                .ok()
        });
        let (setup, first_effects) = if setup {
            let (mode, fx) = self.start_setup(p)?;
            (Some(mode), fx)
        } else {
            (None, Vec::new())
        };
        self.greeter = Some(GreeterMode {
            greeter,
            setup,
            paths: o.paths.clone(),
            remembered,
            state_path: p.state.clone(),
            default_wallpaper: p.wallpaper.clone(),
            requests: Some(requests),
            ready,
            frame_shown: false,
            keyboard_ready: false,
            ready_sent: false,
            hardware: o.hardware,
            inhibit: o.hardware.then(start_inhibit).flatten(),
            result: None,
            sources: Vec::new(),
            lock_waiting: Vec::new(),
        });
        self.watch_settings_at(o.paths.config.clone());
        let wallpaper = self.greeter_wallpaper(self.settings.look.wallpaper.as_deref());
        self.set_wallpaper(wallpaper.as_deref());
        self.needs_redraw = true;
        self.setup_effects(first_effects);
        Ok(())
    }

    /// The wallpaper the login screen shows: the configured one, else the
    /// default. `None` when not the login screen.
    pub(crate) fn greeter_wallpaper(&self, configured: Option<&str>) -> Option<String> {
        let g = self.greeter.as_ref()?;
        Some(configured.map_or_else(
            || g.default_wallpaper.to_string_lossy().into_owned(),
            str::to_string,
        ))
    }

    /// The first frame is on screen.
    pub fn greeter_frame_shown(&mut self) {
        if let Some(g) = self.greeter.as_mut() {
            g.frame_shown = true;
        }
        self.lock_shown();
        self.greeter_maybe_ready();
    }

    /// A keyboard is there to type with.
    pub fn greeter_keyboard_ready(&mut self) {
        if let Some(g) = self.greeter.as_mut() {
            g.keyboard_ready = true;
        }
        self.greeter_maybe_ready();
    }

    /// The login screen can't work: end greeter mode with `why` (the
    /// wrapper then falls back to ReGreet). `ready` is never written after.
    pub fn greeter_fail(&mut self, why: &str) {
        let Some(g) = self.greeter.as_mut() else {
            return;
        };
        if g.greeter.locking {
            self.lock_fail(why);
            return;
        }
        if g.result.is_none() {
            tracing::error!(why, "the login screen can't be shown");
            g.result = Some(Err(why.to_string()));
        }
        self.quit();
    }

    fn greeter_maybe_ready(&mut self) {
        if let Some(g) = self.greeter.as_mut()
            && g.result.is_none()
            && g.frame_shown
            && g.keyboard_ready
            && !g.ready_sent
        {
            g.ready_sent = true;
            tracing::info!("the login screen is ready");
            g.tell("ready");
        }
    }

    /// How greeter mode ended: `Ok` once a session was started. Not a
    /// greeter: `Ok`.
    pub fn greeter_result(&self) -> Result<(), String> {
        match &self.greeter {
            None => Ok(()),
            Some(g) => g
                .result
                .clone()
                .unwrap_or_else(|| Err("the login screen stopped before logging in".into())),
        }
    }

    /// Let go of greetd and the power-key lock.
    pub fn stop_greeter(&mut self) {
        let Some(g) = self.greeter.as_mut() else {
            return;
        };
        g.requests = None;
        if let Some(mut child) = g.inhibit.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Whether greeter mode holds logind's power-key lock.
    pub(crate) fn greeter_holds_power_key(&self) -> bool {
        self.greeter.as_ref().is_some_and(|g| g.inhibit.is_some())
    }

    /// A key on the login screen.
    pub(crate) fn greeter_key(&mut self, k: Key) {
        let now = self.motion_now();
        let Some(g) = self.greeter.as_mut() else {
            return;
        };
        if g.setup.is_some() {
            return self.setup_key(k, now);
        }
        let fx = g.greeter.key(k, now);
        self.greeter_effects(fx);
    }

    fn greeter_page(&self) -> (crate::model::Point, crate::model::Size) {
        let origin = self
            .desk
            .monitors()
            .first()
            .map_or(crate::model::Point::new(0.0, 0.0), |m| m.origin);
        (origin, self.desk.primary_size())
    }

    /// The pointer moved on the login screen.
    pub(crate) fn greeter_motion(&mut self, pos: crate::model::Point) {
        let (origin, page) = self.greeter_page();
        let local = crate::model::Point::new(pos.x - origin.x, pos.y - origin.y);
        if let Some(g) = self.greeter.as_mut() {
            match g.setup.as_mut() {
                Some(s) => s.setup.power_hover = crate::model::setup::look::power_hit(local, page),
                None => g.greeter.hover = look::hit(&g.greeter, local, page),
            }
        }
        self.needs_redraw = true;
    }

    /// A click on the login screen.
    pub(crate) fn greeter_click(&mut self, pos: crate::model::Point) {
        let (origin, page) = self.greeter_page();
        let local = crate::model::Point::new(pos.x - origin.x, pos.y - origin.y);
        let now = self.motion_now();
        let Some(g) = self.greeter.as_mut() else {
            return;
        };
        if g.setup.is_some() {
            return self.setup_click(local, page, now);
        }
        let Some(target) = look::hit(&g.greeter, local, page) else {
            return;
        };
        let fx = g.greeter.choose(target, now);
        self.greeter_effects(fx);
    }

    fn greeter_reply(&mut self, reply: ipc::Reply) {
        let now = self.motion_now();
        let Some(g) = self.greeter.as_mut() else {
            return;
        };
        match reply {
            ipc::Reply::Response(r) => {
                let fx = g.greeter.reply(r, now);
                self.greeter_effects(fx);
            }
            ipc::Reply::Failed(err) if g.greeter.locking => {
                self.lock_fail(&format!("the password check stopped: {err}"));
            }
            ipc::Reply::Failed(err) => {
                tracing::error!(%err, "greetd went away");
                g.result = Some(Err("The login service isn't answering".into()));
                self.quit();
            }
        }
    }

    pub(crate) fn greeter_effects(&mut self, fx: Vec<Effect>) {
        self.needs_redraw = true;
        for e in fx {
            let Some(g) = self.greeter.as_mut() else {
                return;
            };
            match e {
                Effect::Send(req) => match &g.requests {
                    Some(tx) => {
                        if let Err(mpsc::SendError(req)) = tx.send(req) {
                            // The worker has ended; it has said why.
                            wipe(req);
                        }
                    }
                    None => wipe(req),
                },
                Effect::Wrong => {}
                Effect::Started if g.greeter.locking => {
                    tracing::info!("right password: unlocking");
                }
                Effect::Started => {
                    let saved = g.greeter.remembered(&g.remembered);
                    if let Err(err) = save_atomically(&g.state_path, &memory::state_text(&saved)) {
                        tracing::warn!(%err, path = %g.state_path.display(), "could not save who logged in");
                    }
                    tracing::info!("session started");
                    g.tell("started");
                }
                Effect::Power(a) => {
                    if g.hardware {
                        tracing::info!(?a, "power bead");
                        run_power(a);
                    } else {
                        tracing::info!(?a, command = ?power_command(a), "power bead (not run here)");
                    }
                }
                Effect::Exit { after_ms, .. } if g.greeter.locking => {
                    // Let the drop swell and fade, then show the session.
                    let timer = Timer::from_duration(Duration::from_millis(after_ms));
                    let inserted = self.loop_handle.insert_source(timer, |_, _, state| {
                        state.end_lock();
                        TimeoutAction::Drop
                    });
                    if inserted.is_err() {
                        self.end_lock();
                    }
                }
                Effect::Exit { after_ms, code } => {
                    let timer = Timer::from_duration(Duration::from_millis(after_ms));
                    let inserted = self.loop_handle.insert_source(timer, move |_, _, state| {
                        if let Some(g) = state.greeter.as_mut() {
                            g.result = Some(exit_result(code));
                        }
                        state.quit();
                        TimeoutAction::Drop
                    });
                    if let Err(err) = inserted {
                        tracing::warn!(%err, "could not wait to exit; exiting now");
                        if let Some(g) = self.greeter.as_mut() {
                            g.result = Some(exit_result(code));
                        }
                        self.quit();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_power_key_lock_lasts_only_while_meniscus_holds_the_pipe() {
        assert_eq!(
            super::INHIBIT_ARGV,
            [
                "systemd-inhibit",
                "--what=handle-power-key",
                "--who=safyre-greeter",
                "--why=the login screen puts the computer to sleep instead",
                "--mode=block",
                "cat",
            ]
        );
    }
}
