//! A tiny Wayland test client that talks to a headless meniscus.

#![allow(dead_code)]

pub mod fake_greetd;

use std::{
    collections::{HashMap, HashSet},
    io::Write,
    os::fd::AsFd,
    time::{Duration, Instant},
};

use meniscus::backend::none::{Headless, Snapshot};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::ObjectId,
    delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_output::{self, WlOutput},
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::{self, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::ext::{
    idle_notify::v1::client::{
        ext_idle_notification_v1::{self, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    },
    session_lock::v1::client::{
        ext_session_lock_manager_v1::ExtSessionLockManagerV1,
        ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
        ext_session_lock_v1::{self, ExtSessionLockV1},
    },
};
use wayland_protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};
use wayland_protocols::wp::pointer_constraints::zv1::client::{
    zwp_locked_pointer_v1::{self, ZwpLockedPointerV1},
    zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
};
use wayland_protocols::wp::relative_pointer::zv1::client::{
    zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
    zwp_relative_pointer_v1::{self, ZwpRelativePointerV1},
};
use wayland_protocols::xdg::{
    activation::v1::client::{
        xdg_activation_token_v1::{self, XdgActivationTokenV1},
        xdg_activation_v1::XdgActivationV1,
    },
    decoration::zv1::client::{
        zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
        zxdg_toplevel_decoration_v1::{self, ZxdgToplevelDecorationV1},
    },
    shell::client::{
        xdg_popup::{self, XdgPopup},
        xdg_positioner::XdgPositioner,
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

pub const WIN_W: i32 = 200;
pub const WIN_H: i32 = 100;

/// The size an app in `drop` (on the headless page, with no size limits of
/// its own) is asked to lay itself out at: its page size.
#[allow(dead_code)]
pub fn layout_size(drop: &meniscus::model::Drop) -> (i32, i32) {
    let (w, h) = meniscus::backend::none::SIZE;
    let l = meniscus::model::view::layout_size(
        drop.aspect(),
        meniscus::model::Size::new(w as f64, h as f64),
        meniscus::shell::DEFAULT_MIN_SIZE,
        meniscus::model::Size::new(0.0, 0.0),
    );
    (l.w as i32, l.h as i32)
}

#[derive(Default)]
pub struct State {
    pub configured: HashSet<ObjectId>,
    pub closed: HashSet<ObjectId>,
    pub popup_configured: HashSet<ObjectId>,
    pub keyboard_focus: Option<ObjectId>,
    pub pointer_focus: Option<ObjectId>,
    /// Every button event the client got: (surface under the pointer, button, pressed).
    pub buttons: Vec<(Option<ObjectId>, u32, bool)>,
    /// Scroll events the client got.
    pub axis_events: usize,
    /// Sizes from every xdg_toplevel.configure (0 x 0 = "your choice").
    pub configure_sizes: Vec<(i32, i32)>,
    pub output_size: Option<(i32, i32)>,
    pub decoration_mode: HashMap<ObjectId, zxdg_toplevel_decoration_v1::Mode>,
    /// The states (raw xdg_toplevel state numbers) in each toplevel's latest configure.
    pub last_states: HashMap<ObjectId, Vec<u32>>,
    /// The size in each layer surface's latest configure.
    pub layer_sizes: HashMap<ObjectId, (u32, u32)>,
    /// Whether a session lock was confirmed, or refused.
    pub locked: bool,
    pub lock_finished: bool,
    /// Lock surface sizes from their configures.
    pub lock_sizes: Vec<(u32, u32)>,
    /// Idle notifications: (idled, resumed) counts.
    pub idled: usize,
    pub resumed: usize,
    /// The client's pointer, once the seat offers one.
    pub pointer: Option<WlPointer>,
    /// Pointer motion events (surface-local positions) and relative motions.
    pub motions: Vec<(f64, f64)>,
    pub relative: Vec<(f64, f64)>,
    /// Whether a pointer lock is on.
    pub pointer_locked: bool,
    /// The latest screen copy: the buffer asked for (w, h, stride), and
    /// whether it came back ready or failed.
    pub copy_buffer: Option<(u32, u32, u32)>,
    pub copy_ready: bool,
    pub copy_failed: bool,
    /// Key events the client got.
    pub keys: usize,
    /// Frame callbacks that have fired.
    pub frames_done: HashSet<ObjectId>,
    /// Activation tokens meniscus handed out, by token object.
    pub tokens: HashMap<ObjectId, String>,
}

/// A lock surface and the size it was configured to.
pub type LockedOutput = (WlSurface, (u32, u32));

pub struct Client {
    pub conn: Connection,
    pub queue: EventQueue<State>,
    pub qh: QueueHandle<State>,
    pub state: State,
    pub globals: GlobalList,
    pub compositor: WlCompositor,
    pub shm: WlShm,
    pub wm_base: XdgWmBase,
}

pub struct Toplevel {
    pub surface: WlSurface,
    pub xdg_surface: XdgSurface,
    pub toplevel: XdgToplevel,
}

impl Client {
    pub fn connect(meniscus: &Headless) -> Self {
        let conn = Connection::from_socket(meniscus.connect()).expect("connect");
        let (globals, queue) = registry_queue_init::<State>(&conn).expect("registry");
        let qh = queue.handle();
        let compositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
        let shm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
        let wm_base = globals.bind(&qh, 1..=6, ()).expect("xdg_wm_base");
        let mut client = Self {
            conn,
            queue,
            qh,
            state: State::default(),
            globals,
            compositor,
            shm,
            wm_base,
        };
        client.roundtrip();
        client
    }

    pub fn roundtrip(&mut self) {
        self.queue.roundtrip(&mut self.state).expect("roundtrip");
    }

    /// Ask meniscus for an activation token, made by `surface` (or by no
    /// surface), as an app does before launching another.
    pub fn activation_token(&mut self, surface: Option<&WlSurface>) -> String {
        let activation: XdgActivationV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("xdg_activation_v1");
        let token = activation.get_activation_token(&self.qh, ());
        if let Some(surface) = surface {
            token.set_surface(surface);
        }
        token.set_app_id("test.opener".into());
        token.commit();
        self.roundtrip();
        self.state
            .tokens
            .get(&token.id())
            .cloned()
            .expect("no token from meniscus")
    }

    /// Ask meniscus to bring `surface` forward using a token, as a launched
    /// app does with the token it was given.
    pub fn activate(&mut self, token: &str, surface: &WlSurface) {
        let activation: XdgActivationV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("xdg_activation_v1");
        activation.activate(token.into(), surface);
        self.roundtrip();
    }

    /// Ask for a frame callback, commit, and let meniscus draw a frame or two.
    /// True if the callback fired (the app is allowed to draw).
    pub fn frame_fires(&mut self, meniscus: &Headless, surface: &WlSurface) -> bool {
        let callback = surface.frame(&self.qh, ());
        surface.commit();
        self.roundtrip();
        for _ in 0..5 {
            meniscus.snapshot();
            self.roundtrip();
            if self.state.frames_done.contains(&callback.id()) {
                return true;
            }
        }
        false
    }

    /// A layer surface (like a notification) of `w` x `h`, anchored to the
    /// top-right corner, shown with a buffer. Returns its wl_surface.
    pub fn layer_surface(&mut self, w: u32, h: u32, layer: Layer, exclusive: i32) -> WlSurface {
        let shell: ZwlrLayerShellV1 = self
            .globals
            .bind(&self.qh, 1..=4, ())
            .expect("zwlr_layer_shell_v1");
        let surface = self.compositor.create_surface(&self.qh, ());
        let layer_surface =
            shell.get_layer_surface(&surface, None, layer, "test".into(), &self.qh, ());
        layer_surface.set_size(w, h);
        layer_surface.set_anchor(Anchor::Top | Anchor::Right);
        layer_surface.set_exclusive_zone(exclusive);
        layer_surface.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        surface.commit();
        self.roundtrip();
        assert!(
            self.state.layer_sizes.contains_key(&layer_surface.id()),
            "no layer configure"
        );
        self.attach_buffer(&surface, w as i32, h as i32);
        surface
    }

    /// Lock the session, as swaylock does: returns the lock and its surface
    /// (shown, filling the output).
    pub fn lock_session(&mut self) -> (ExtSessionLockV1, WlSurface) {
        let manager: ExtSessionLockManagerV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("ext_session_lock_manager_v1");
        let output: WlOutput = self.globals.bind(&self.qh, 1..=4, ()).expect("wl_output");
        let lock = manager.lock(&self.qh, ());
        self.roundtrip();
        let surface = self.compositor.create_surface(&self.qh, ());
        let _lock_surface = lock.get_lock_surface(&surface, &output, &self.qh, ());
        self.roundtrip();
        let (w, h) = *self
            .state
            .lock_sizes
            .last()
            .expect("no lock surface configure");
        self.attach_buffer(&surface, w as i32, h as i32);
        (lock, surface)
    }

    /// Every monitor meniscus offers, in the order it offers them.
    pub fn outputs(&mut self) -> Vec<WlOutput> {
        let names: Vec<(u32, u32)> = self.globals.contents().with_list(|list| {
            list.iter()
                .filter(|g| g.interface == "wl_output")
                .map(|g| (g.name, g.version.min(4)))
                .collect()
        });
        let outputs = names
            .into_iter()
            .map(|(name, version)| self.globals.registry().bind(name, version, &self.qh, ()))
            .collect();
        self.roundtrip();
        outputs
    }

    /// Lock the session with a lock surface on every monitor, as swaylock
    /// does. Returns the lock and each surface with its configured size.
    pub fn lock_every_output(&mut self) -> (ExtSessionLockV1, Vec<LockedOutput>) {
        let manager: ExtSessionLockManagerV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("ext_session_lock_manager_v1");
        let outputs = self.outputs();
        let lock = manager.lock(&self.qh, ());
        self.roundtrip();
        let mut surfaces = Vec::new();
        for output in &outputs {
            let surface = self.compositor.create_surface(&self.qh, ());
            let _lock_surface = lock.get_lock_surface(&surface, output, &self.qh, ());
            self.roundtrip();
            let size = *self
                .state
                .lock_sizes
                .last()
                .expect("no lock surface configure");
            self.attach_buffer(&surface, size.0 as i32, size.1 as i32);
            surfaces.push((surface, size));
        }
        (lock, surfaces)
    }

    /// Ask to hear when the seat has been idle for `ms`.
    pub fn idle_notification(&mut self, seat: &WlSeat, ms: u32) -> ExtIdleNotificationV1 {
        let notifier: ExtIdleNotifierV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("ext_idle_notifier_v1");
        let n = notifier.get_idle_notification(ms, seat, &self.qh, ());
        self.roundtrip();
        n
    }

    /// Keep the screen awake while `surface` shows (a video playing).
    pub fn inhibit_idle(&mut self, surface: &WlSurface) -> ZwpIdleInhibitorV1 {
        let manager: ZwpIdleInhibitManagerV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("zwp_idle_inhibit_manager_v1");
        let i = manager.create_inhibitor(surface, &self.qh, ());
        self.roundtrip();
        i
    }

    /// Listen for raw (relative) pointer motion.
    pub fn listen_for_raw_motion(&mut self) {
        let pointer = self
            .state
            .pointer
            .clone()
            .expect("no pointer: bind the seat first");
        let relative: ZwpRelativePointerManagerV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("zwp_relative_pointer_manager_v1");
        relative.get_relative_pointer(&pointer, &self.qh, ());
        self.roundtrip();
    }

    /// Lock the pointer over `surface` (as Blender does when dragging a
    /// value) and listen for raw motion.
    pub fn lock_pointer(&mut self, surface: &WlSurface) {
        let pointer = self
            .state
            .pointer
            .clone()
            .expect("no pointer: bind the seat first");
        let constraints: ZwpPointerConstraintsV1 = self
            .globals
            .bind(&self.qh, 1..=1, ())
            .expect("zwp_pointer_constraints_v1");
        self.listen_for_raw_motion();
        constraints.lock_pointer(surface, &pointer, None, Lifetime::Persistent, &self.qh, ());
        self.roundtrip();
    }

    /// Ask for a copy of the screen (or `region` of it, logical px), as
    /// grim or the screen-sharing portal does. Returns its pixels as ARGB8888
    /// bytes with their width and height, or `None` if it failed.
    pub fn copy_screen(
        &mut self,
        meniscus: &Headless,
        region: Option<(i32, i32, i32, i32)>,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let output: WlOutput = self.globals.bind(&self.qh, 1..=4, ()).expect("wl_output");
        self.copy_output(meniscus, &output, region)
    }

    /// Like `copy_screen`, of one monitor.
    pub fn copy_output(
        &mut self,
        meniscus: &Headless,
        output: &WlOutput,
        region: Option<(i32, i32, i32, i32)>,
    ) -> Option<(u32, u32, Vec<u8>)> {
        use std::os::unix::fs::FileExt;
        let manager: ZwlrScreencopyManagerV1 = self
            .globals
            .bind(&self.qh, 1..=3, ())
            .expect("zwlr_screencopy_manager_v1");
        self.state.copy_buffer = None;
        self.state.copy_ready = false;
        self.state.copy_failed = false;
        let frame = match region {
            None => manager.capture_output(0, output, &self.qh, ()),
            Some((x, y, w, h)) => {
                manager.capture_output_region(0, output, x, y, w, h, &self.qh, ())
            }
        };
        self.roundtrip();
        let (w, h, stride) = self.state.copy_buffer?;
        let size = (stride * h) as usize;
        let path = std::env::temp_dir().join(format!(
            "meniscus-copy-{}-{}",
            std::process::id(),
            rand_suffix()
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("shm file");
        std::fs::remove_file(&path).ok();
        file.set_len(size as u64).expect("size shm");
        let pool = self
            .shm
            .create_pool(file.as_fd(), size as i32, &self.qh, ());
        let buffer = pool.create_buffer(
            0,
            w as i32,
            h as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            &self.qh,
            (),
        );
        frame.copy(&buffer);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.state.copy_ready && !self.state.copy_failed && Instant::now() < deadline {
            meniscus.snapshot();
            self.roundtrip();
        }
        if !self.state.copy_ready {
            return None;
        }
        let mut pixels = vec![0u8; size];
        file.read_exact_at(&mut pixels, 0).expect("read shm");
        Some((w, h, pixels))
    }

    pub fn bind_seat(&mut self) -> WlSeat {
        let seat: WlSeat = self.globals.bind(&self.qh, 1..=7, ()).expect("wl_seat");
        self.roundtrip();
        self.roundtrip();
        seat
    }

    /// A toplevel that has been configured but shows nothing yet.
    pub fn unmapped_toplevel(&mut self) -> Toplevel {
        let surface = self.compositor.create_surface(&self.qh, ());
        let xdg_surface = self.wm_base.get_xdg_surface(&surface, &self.qh, ());
        let toplevel = xdg_surface.get_toplevel(&self.qh, ());
        surface.commit();
        self.roundtrip();
        assert!(
            self.state.configured.contains(&xdg_surface.id()),
            "no initial configure"
        );
        Toplevel {
            surface,
            xdg_surface,
            toplevel,
        }
    }

    /// A toplevel showing a WIN_W x WIN_H buffer.
    pub fn mapped_toplevel(&mut self) -> Toplevel {
        let t = self.unmapped_toplevel();
        self.attach_buffer(&t.surface, WIN_W, WIN_H);
        t
    }

    /// A shown toplevel that says which app it is.
    pub fn mapped_toplevel_with_app_id(&mut self, app_id: &str) -> Toplevel {
        self.mapped_toplevel_with_app_id_sized(app_id, WIN_W, WIN_H)
    }

    /// The same, showing a `w` x `h` buffer.
    pub fn mapped_toplevel_with_app_id_sized(&mut self, app_id: &str, w: i32, h: i32) -> Toplevel {
        let surface = self.compositor.create_surface(&self.qh, ());
        let xdg_surface = self.wm_base.get_xdg_surface(&surface, &self.qh, ());
        let toplevel = xdg_surface.get_toplevel(&self.qh, ());
        toplevel.set_app_id(app_id.into());
        surface.commit();
        self.roundtrip();
        self.attach_buffer(&surface, w, h);
        Toplevel {
            surface,
            xdg_surface,
            toplevel,
        }
    }

    pub fn attach_buffer(&mut self, surface: &WlSurface, w: i32, h: i32) {
        self.commit_buffer(surface, w, h);
        self.roundtrip();
        self.roundtrip();
    }

    /// Attach a buffer and commit, without reading anything from meniscus
    /// (so no configure is seen or acked in between).
    pub fn commit_buffer(&mut self, surface: &WlSurface, w: i32, h: i32) {
        let size = (w * h * 4) as usize;
        let path = std::env::temp_dir().join(format!(
            "meniscus-test-{}-{}",
            std::process::id(),
            rand_suffix()
        ));
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("shm file");
        std::fs::remove_file(&path).ok();
        file.write_all(&vec![0x80; size]).expect("fill shm");
        let pool = self
            .shm
            .create_pool(file.as_fd(), size as i32, &self.qh, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, &self.qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w, h);
        surface.commit();
        self.conn.flush().expect("flush");
    }

    pub fn popup(&mut self, parent: &Toplevel) -> (WlSurface, XdgSurface, XdgPopup) {
        let positioner = self.wm_base.create_positioner(&self.qh, ());
        positioner.set_size(50, 30);
        positioner.set_anchor_rect(0, 0, 10, 10);
        let surface = self.compositor.create_surface(&self.qh, ());
        let xdg_surface = self.wm_base.get_xdg_surface(&surface, &self.qh, ());
        let popup = xdg_surface.get_popup(Some(&parent.xdg_surface), &positioner, &self.qh, ());
        surface.commit();
        self.roundtrip();
        (surface, xdg_surface, popup)
    }
}

/// Unique per buffer, even across test threads in one process.
fn rand_suffix() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Wait until `check` holds for meniscus's snapshot (up to 2 seconds).
pub fn eventually(meniscus: &Headless, check: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let snap = meniscus.snapshot();
        if check(&snap) || Instant::now() > deadline {
            return snap;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        wm: &XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for State {
    fn event(
        state: &mut Self,
        s: &XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            s.ack_configure(serial);
            state.configured.insert(s.id());
        }
    }
}

impl Dispatch<XdgToplevel, ()> for State {
    fn event(
        state: &mut Self,
        t: &XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Close => {
                state.closed.insert(t.id());
            }
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                state.configure_sizes.push((width, height));
                state.last_states.insert(
                    t.id(),
                    states
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| u32::from_ne_bytes(*c))
                        .collect(),
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgPopup, ()> for State {
    fn event(
        state: &mut Self,
        p: &XdgPopup,
        event: xdg_popup::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_popup::Event::Configure { .. } = event {
            state.popup_configured.insert(p.id());
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(qh, ());
            }
            if caps.contains(wl_seat::Capability::Pointer) {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => state.keyboard_focus = Some(surface.id()),
            wl_keyboard::Event::Leave { .. } => state.keyboard_focus = None,
            wl_keyboard::Event::Key { .. } => state.keys += 1,
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => state.motions.push((surface_x, surface_y)),
            wl_pointer::Event::Enter { surface, .. } => state.pointer_focus = Some(surface.id()),
            wl_pointer::Event::Leave { .. } => state.pointer_focus = None,
            wl_pointer::Event::Axis { .. } => state.axis_events += 1,
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(s),
                ..
            } => {
                let pressed = s == wl_pointer::ButtonState::Pressed;
                state
                    .buttons
                    .push((state.pointer_focus.clone(), button, pressed));
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Mode { width, height, .. } = event {
            state.output_size = Some((width, height));
        }
    }
}

impl Dispatch<ZxdgToplevelDecorationV1, ()> for State {
    fn event(
        state: &mut Self,
        d: &ZxdgToplevelDecorationV1,
        event: zxdg_toplevel_decoration_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_toplevel_decoration_v1::Event::Configure {
            mode: WEnum::Value(mode),
        } = event
        {
            state.decoration_mode.insert(d.id(), mode);
        }
    }
}

delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore XdgPositioner);
delegate_noop!(State: ignore ZxdgDecorationManagerV1);

delegate_noop!(State: ignore XdgActivationV1);

impl Dispatch<XdgActivationTokenV1, ()> for State {
    fn event(
        state: &mut Self,
        token: &XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_activation_token_v1::Event::Done { token: value } = event {
            state.tokens.insert(token.id(), value);
        }
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        callback: &WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.frames_done.insert(callback.id());
        }
    }
}

delegate_noop!(State: ignore ZwlrLayerShellV1);

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            layer.ack_configure(serial);
            state.layer_sizes.insert(layer.id(), (width, height));
        }
    }
}

delegate_noop!(State: ignore ExtSessionLockManagerV1);
delegate_noop!(State: ignore ExtIdleNotifierV1);
delegate_noop!(State: ignore ZwpIdleInhibitManagerV1);
delegate_noop!(State: ignore ZwpIdleInhibitorV1);

impl Dispatch<ExtSessionLockV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => state.locked = true,
            ext_session_lock_v1::Event::Finished => state.lock_finished = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        surface: &ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            surface.ack_configure(serial);
            state.lock_sizes.push((width, height));
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => state.idled += 1,
            ext_idle_notification_v1::Event::Resumed => state.resumed += 1,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore ZwpPointerConstraintsV1);
delegate_noop!(State: ignore ZwpRelativePointerManagerV1);

impl Dispatch<ZwpLockedPointerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => state.pointer_locked = true,
            zwp_locked_pointer_v1::Event::Unlocked => state.pointer_locked = false,
            _ => {}
        }
    }
}

impl Dispatch<ZwpRelativePointerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion { dx, dy, .. } = event {
            state.relative.push((dx, dy));
        }
    }
}

delegate_noop!(State: ignore ZwlrScreencopyManagerV1);

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                width,
                height,
                stride,
                ..
            } => state.copy_buffer = Some((width, height, stride)),
            zwlr_screencopy_frame_v1::Event::Ready { .. } => state.copy_ready = true,
            zwlr_screencopy_frame_v1::Event::Failed => state.copy_failed = true,
            _ => {}
        }
    }
}
