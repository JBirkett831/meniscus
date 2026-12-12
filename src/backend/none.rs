//! No screen at all: meniscus runs on a thread and tests drive it.
//!
//! Tests connect real Wayland clients over a socket pair, inject pointer and
//! keyboard input, and read back the page as the model sees it.

use std::{
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
    time::Duration,
};

use smithay::{
    input::keyboard::Keycode,
    reexports::{
        calloop::{
            EventLoop,
            channel::{self, Event, Sender},
        },
        wayland_server::Display,
    },
};

use crate::{
    model::{
        Page, WindowId,
        bindings::{Bindings, Modifier},
    },
    shell::{ClientState, MeniscusState, greeter::GreeterOptions},
};

/// Size of the pretend screen.
pub const SIZE: (i32, i32) = (1920, 1080);

/// What a test can see.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The first monitor's page.
    pub page: Page,
    /// Every monitor's page.
    pub desk: crate::model::desk::Desk,
    pub keyboard_focus: Option<WindowId>,
    /// The half-ring, if open: its state and the names it shows, in order.
    pub ring: Option<(crate::model::ring::Ring, Vec<String>)>,
    /// Commands meniscus was asked to start (headless never starts them).
    pub spawned: Vec<Vec<String>>,
    /// Drops in motion, and how many closed drops are still drying away.
    pub motions: Vec<(WindowId, crate::model::motion::MotionKind)>,
    pub ghosts: usize,
    /// How each of those ghosts moves.
    pub ghost_kinds: Vec<crate::model::motion::MotionKind>,
    /// Beads waiting to appear or popping in, with when they start (ms).
    pub appearing: Vec<(WindowId, u64)>,
    /// Apps' `rise` lines waiting for their next window.
    pub pending_rises: usize,
    pub animating: bool,
    pub locked: bool,
    /// The size (bytes) of the PNG meniscus itself put on the clipboard;
    /// `None` when the clipboard is an app's or empty.
    pub clipboard_png: Option<usize>,
    /// Where the pointer is on the page.
    pub pointer: (f64, f64),
    /// The settings in use.
    pub settings: crate::model::settings::Settings,
    /// The login screen, in greeter mode.
    pub greeter: Option<GreeterSnapshot>,
}

/// What a test can see of the login screen (never the typed text itself).
#[derive(Debug, Clone, PartialEq)]
pub struct GreeterSnapshot {
    /// The chosen user's login name (empty while setup shows) and session's id.
    pub user: String,
    pub session: String,
    pub users: Vec<String>,
    pub sessions: Vec<String>,
    /// How many characters are typed.
    pub typed: usize,
    /// `typing`, `checking`, `prompt`, `starting` or `started`.
    pub phase: String,
    pub note: Option<String>,
    /// Whether apps could connect (a Wayland socket is open).
    pub listening: bool,
    pub motion_socket: bool,
    /// The settings file read.
    pub settings_file: Option<std::path::PathBuf>,
    /// Helper processes running (the power-key lock included).
    pub helpers: usize,
    /// First-start setup, while it shows instead of the login screen.
    pub setup: Option<SetupSnapshot>,
}

/// What a test can see of first-start setup (never what is typed).
#[derive(Debug, Clone, PartialEq)]
pub struct SetupSnapshot {
    /// `waiting`, `wifi`, `name`, `creating` or `created`.
    pub stage: String,
    /// The drop (or a field of it) is shaking.
    pub shaking: bool,
    /// The power bead clicked once.
    pub power_armed: Option<crate::model::greeter::PowerAction>,
}

fn setup_stage(s: &crate::model::setup::flow::Stage) -> &'static str {
    use crate::model::setup::flow::Stage;
    match s {
        Stage::Waiting => "waiting",
        Stage::Wifi { .. } => "wifi",
        Stage::Name { .. } => "name",
        Stage::Creating => "creating",
        Stage::Created { .. } => "created",
    }
}

enum Command {
    AddClient(UnixStream),
    Snapshot(mpsc::Sender<Snapshot>),
    Motion(f64, f64),
    Button(u32, bool),
    Key(u32, bool),
    /// Vertical scroll, in logical px (positive = down).
    Scroll(f64),
    FocusLost,
    /// A monitor plugged in: name, physical size, scale.
    AddMonitor(String, (i32, i32), f64),
    RemoveMonitor(String),
    AppDirs(Vec<std::path::PathBuf>),
    MemoryFile(std::path::PathBuf),
    /// A launch from the wheel, as if started with this process id.
    WheelLaunch(u32),
    Clock(u64),
    SetMotion(bool),
    /// Serve the motion socket at this path.
    ServeMotion(std::path::PathBuf),
    /// Read settings from this file, and again when it changes.
    WatchSettings(std::path::PathBuf),
    /// Save screenshots in this folder instead of ~/Pictures/Screenshots.
    ShotsDir(std::path::PathBuf),
    /// Answered once everything sent before it has been handled.
    Barrier(mpsc::Sender<()>),
    Stop,
}

/// A running meniscus without a screen. Stops when dropped.
pub struct Headless {
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
    /// How greeter mode ended, once it has.
    result: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Headless {
    pub fn start() -> Self {
        Self::run(None).expect("headless meniscus failed to start")
    }

    /// meniscus as the login screen. Its first frame and a keyboard count
    /// as there at once.
    pub fn start_greeter(o: GreeterOptions) -> Result<Headless, String> {
        Self::run(Some(o))
    }

    /// Whether meniscus has stopped (by itself, in greeter mode).
    pub fn stopped(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// How greeter mode ended (`None` while it runs, or not a greeter).
    pub fn result(&self) -> Option<Result<(), String>> {
        self.result.lock().ok().and_then(|r| r.clone())
    }

    fn run(greeter: Option<GreeterOptions>) -> Result<Self, String> {
        let (commands, receiver) = channel::channel::<Command>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let result = Arc::new(Mutex::new(None));
        let result_out = result.clone();
        let thread = std::thread::spawn(move || {
            let mut event_loop = EventLoop::<MeniscusState>::try_new().expect("event loop");
            let mut display = Display::<MeniscusState>::new().expect("display");
            let mut state = MeniscusState::new(
                &mut event_loop,
                &mut display,
                Bindings::new(Modifier::Alt),
                SIZE,
                false,
            )
            .expect("meniscus state");
            state.motion_enabled = true;
            event_loop
                .handle()
                .insert_source(receiver, |event, _, state| {
                    let Event::Msg(command) = event else {
                        state.quit();
                        return;
                    };
                    run_command(state, command);
                })
                .expect("command channel");
            let in_greeter = greeter.is_some();
            if let Some(o) = greeter {
                if let Err(err) = state.start_greeter(o) {
                    ready_tx.send(Err(err)).ok();
                    return;
                }
                state.greeter_frame_shown();
                state.greeter_keyboard_ready();
            }
            ready_tx.send(Ok(())).ok();
            // A GPU renderer, made the first time a screen copy is asked for
            // (if there is a GPU; without one, copies fail).
            let mut copier: Option<Option<smithay::backend::renderer::gles::GlesRenderer>> = None;
            while state.running {
                if state.has_copies() {
                    let renderer = copier
                        .get_or_insert_with(|| crate::backend::offscreen::gpu_renderer().ok());
                    state.serve_copies(renderer.as_mut());
                }
                if event_loop
                    .dispatch(Some(Duration::from_millis(5)), &mut state)
                    .is_err()
                {
                    break;
                }
                // Frame work (which sends size configures) comes before
                // answering clients, so a test's roundtrip always sees the
                // results of the commands it sent before it.
                if state.needs_redraw {
                    state.send_frames();
                }
                state.dispatch(&mut display);
                if state.needs_redraw {
                    state.send_frames();
                    state.dispatch(&mut display);
                }
            }
            if in_greeter {
                state.stop_greeter();
                if let Ok(mut r) = result_out.lock() {
                    *r = Some(state.greeter_result());
                }
            }
        });
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                thread: Some(thread),
                result,
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => Err("headless meniscus failed to start".into()),
        }
    }

    /// A new client connection. Hand it to `wayland_client::Connection::from_socket`.
    pub fn connect(&self) -> UnixStream {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        self.send(Command::AddClient(ours));
        theirs
    }

    pub fn snapshot(&self) -> Snapshot {
        let (tx, rx) = mpsc::channel();
        self.send(Command::Snapshot(tx));
        rx.recv_timeout(Duration::from_secs(5)).expect("snapshot")
    }

    pub fn pointer_motion(&self, x: f64, y: f64) {
        self.send_and_wait(Command::Motion(x, y));
    }

    pub fn pointer_button(&self, button: u32, pressed: bool) {
        self.send_and_wait(Command::Button(button, pressed));
    }

    /// `keycode` is an xkb keycode (Linux evdev code + 8).
    pub fn key(&self, keycode: u32, pressed: bool) {
        self.send_and_wait(Command::Key(keycode, pressed));
    }

    /// Scroll vertically by `amount` logical px (positive = down), as a trackpad would.
    pub fn scroll(&self, amount: f64) {
        // Not waited for: scrolls are meant to arrive in bursts (several per frame).
        self.send(Command::Scroll(amount));
    }

    /// Look for installed apps in these directories instead of the system's.
    pub fn set_app_dirs(&self, dirs: Vec<std::path::PathBuf>) {
        self.send_and_wait(Command::AppDirs(dirs));
    }

    /// Keep drop memory in this file (read now, saved when quiet and on stop).
    pub fn use_memory_file(&self, path: std::path::PathBuf) {
        self.send_and_wait(Command::MemoryFile(path));
    }

    /// Pretend the wheel just started a process with this id.
    pub fn wheel_launch(&self, pid: u32) {
        self.send_and_wait(Command::WheelLaunch(pid));
    }

    /// Set the motion clock (ms). From then on time only moves when a test
    /// moves it.
    pub fn set_clock(&self, ms: u64) {
        self.send_and_wait(Command::Clock(ms));
    }

    /// Turn motion on or off (it starts on, whatever MENISCUS_MOTION says,
    /// so tests don't depend on the environment).
    pub fn set_motion(&self, on: bool) {
        self.send_and_wait(Command::SetMotion(on));
    }

    /// Tell gadgets how their drops move, on a Unix socket at `path`.
    pub fn serve_motion(&self, path: std::path::PathBuf) {
        self.send_and_wait(Command::ServeMotion(path));
    }

    /// Read settings.toml from `path` (now, and whenever it changes).
    pub fn watch_settings(&self, path: std::path::PathBuf) {
        self.send_and_wait(Command::WatchSettings(path));
    }

    /// Save screenshots in `dir` instead of ~/Pictures/Screenshots.
    pub fn set_shots_dir(&self, dir: std::path::PathBuf) {
        self.send_and_wait(Command::ShotsDir(dir));
    }

    /// Plug in another monitor (`w` x `h` physical px at `scale`), to the
    /// right of the others.
    pub fn add_monitor(&self, name: &str, w: i32, h: i32, scale: f64) {
        self.send_and_wait(Command::AddMonitor(name.to_string(), (w, h), scale));
    }

    pub fn remove_monitor(&self, name: &str) {
        self.send_and_wait(Command::RemoveMonitor(name.to_string()));
    }

    /// The host took keyboard and pointer away (e.g. Alt+Tab in Plasma).
    pub fn focus_lost(&self) {
        self.send_and_wait(Command::FocusLost);
    }

    fn send(&self, command: Command) {
        self.commands
            .send(command)
            .expect("headless meniscus stopped");
    }

    /// Send a command and wait until meniscus has handled it, so whatever it
    /// sends apps because of it is queued before anything a test does next
    /// (input and app requests come in on different channels and could
    /// otherwise be handled in either order).
    fn send_and_wait(&self, command: Command) {
        self.send(command);
        let (tx, rx) = mpsc::channel();
        self.send(Command::Barrier(tx));
        rx.recv_timeout(Duration::from_secs(5))
            .expect("headless meniscus did not answer");
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_command(state: &mut MeniscusState, command: Command) {
    let time = state.now_ms();
    match command {
        Command::AddClient(stream) => {
            if let Err(err) = state
                .dh
                .insert_client(stream, Arc::new(ClientState::default()))
            {
                tracing::warn!(?err, "test client rejected");
            }
        }
        Command::Snapshot(reply) => {
            let keyboard_focus = state
                .seat
                .get_keyboard()
                .and_then(|k| k.current_focus())
                .and_then(|s| state.window_id_for_surface(&s));
            let ring = state.launcher.as_ref().map(|open| {
                let names = open
                    .matches()
                    .into_iter()
                    .map(|i| open.apps[i].name.clone())
                    .collect();
                (open.ring.clone(), names)
            });
            let _ = reply.send(Snapshot {
                page: state.page_snapshot(),
                desk: state.desk.clone(),
                keyboard_focus,
                ring,
                spawned: state.spawned.clone(),
                motions: {
                    let mut m: Vec<_> = state.motions.iter().map(|(id, m)| (*id, m.kind)).collect();
                    m.sort_by_key(|(id, _)| *id);
                    m
                },
                ghosts: state.ghosts.len(),
                ghost_kinds: state.ghosts.iter().map(|g| g.motion.kind).collect(),
                appearing: {
                    let mut a: Vec<_> = state.appearing.iter().map(|(k, v)| (*k, *v)).collect();
                    a.sort();
                    a
                },
                pending_rises: state.pending_rises.len(),
                animating: state.is_animating(),
                locked: state.is_locked(),
                clipboard_png: smithay::wayland::selection::data_device::current_data_device_selection_userdata(&state.seat)
                    .and_then(|data| data.as_ref().map(|png| png.len())),
                pointer: {
                    let p = state.pointer_location();
                    (p.x, p.y)
                },
                settings: state.settings.clone(),
                greeter: state.greeter.as_ref().map(|g| GreeterSnapshot {
                    user: g
                        .greeter
                        .users
                        .get(g.greeter.user)
                        .map(|u| u.name.clone())
                        .unwrap_or_default(),
                    session: g.greeter.sessions[g.greeter.session].id.clone(),
                    setup: g.setup.as_ref().map(|s| SetupSnapshot {
                        stage: setup_stage(&s.setup.stage).to_string(),
                        shaking: s.setup.shake.is_some_and(|(_, at)| {
                            state.motion_now().saturating_sub(at)
                                < crate::model::setup::flow::SHAKE_MS
                        }),
                        power_armed: s.setup.power_armed.map(|(a, _)| a),
                    }),
                    users: g.greeter.users.iter().map(|u| u.name.clone()).collect(),
                    sessions: g.greeter.sessions.iter().map(|s| s.id.clone()).collect(),
                    typed: g.greeter.flow.typed_len(),
                    phase: g.phase_name().to_string(),
                    note: g.greeter.flow.note.clone(),
                    listening: state.socket_name.is_some(),
                    motion_socket: state.motion_socket_file.is_some(),
                    settings_file: state.settings_file.as_ref().map(|w| w.path.clone()),
                    helpers: state.helpers.len() + usize::from(g.inhibit.is_some()),
                }),
            });
        }
        Command::Motion(x, y) => state.pointer_motion((x, y).into(), time),
        Command::Button(button, pressed) => state.pointer_button(button, pressed, time),
        Command::Key(code, pressed) => state.key(Keycode::new(code), pressed, time),
        Command::Scroll(amount) => {
            let frame = smithay::input::pointer::AxisFrame::new(time)
                .source(smithay::backend::input::AxisSource::Finger)
                .value(smithay::backend::input::Axis::Vertical, amount);
            state.pointer_axis(frame);
        }
        Command::FocusLost => state.release_all_input(time),
        Command::AddMonitor(name, size, scale) => {
            state.add_monitor(&name, size, scale);
        }
        Command::RemoveMonitor(name) => state.remove_monitor(&name),
        Command::AppDirs(dirs) => state.app_dirs = dirs,
        Command::MemoryFile(path) => state.use_memory_file(Some(path)),
        Command::WheelLaunch(pid) => state.wheel_launches.push((pid, std::time::Instant::now())),
        Command::SetMotion(on) => state.motion_enabled = on,
        Command::WatchSettings(path) => state.watch_settings_at(path),
        Command::ServeMotion(path) => {
            if let Err(err) = state.serve_motion(&path) {
                tracing::warn!(?err, "could not serve the motion socket");
            }
        }
        Command::ShotsDir(dir) => state.shots_dir = Some(dir),
        Command::Barrier(reply) => {
            let _ = reply.send(());
        }
        Command::Clock(ms) => {
            state.set_fake_now(ms);
            state.motion_tick();
        }
        Command::Stop => state.quit(),
    }
}
