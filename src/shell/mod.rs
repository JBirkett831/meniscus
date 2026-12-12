//! The Wayland side of meniscus: protocol state, windows, and the bridge
//! between Smithay and the page model.

pub mod cursor;
pub mod drops;
pub mod greeter;
mod handlers;
pub mod input;
pub mod launcher;
pub mod layers;
pub mod lock;
pub mod memory;
pub mod motion;
pub(crate) mod motion_socket;
pub mod polkit_agent;
pub mod render;
mod reopen;
pub mod screencopy;
pub mod screenshot;
pub mod session;
pub mod settings;
mod signal;
pub mod spawn;
pub mod text;
pub mod wallpaper;

use std::{collections::HashMap, ffi::OsString, time::Instant};

use smithay::{
    backend::{
        egl::EGLDevice,
        renderer::{ImportDma, gles::GlesRenderer},
    },
    desktop::{PopupManager, Window, WindowSurfaceType, space::SpaceElement},
    input::{Seat, SeatState, keyboard::XkbConfig},
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction, generic::Generic,
        },
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{Display, DisplayHandle, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Point as SPoint, Transform},
    wayland::seat::WaylandFocus,
    wayland::{
        compositor::{CompositorState, send_surface_state, with_states},
        dmabuf::{DmabufFeedbackBuilder, DmabufState},
        fractional_scale::{FractionalScaleManagerState, with_fractional_scale},
        output::OutputManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        shell::xdg::{
            SurfaceCachedState, XdgShellState, XdgToplevelSurfaceData,
            decoration::XdgDecorationState,
        },
        shm::ShmState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
        xdg_activation::XdgActivationState,
    },
};

use crate::model::{
    Page, Point, Region, Size, WindowId,
    bindings::{Bindings, is_gadget, is_hidden_helper, is_prompt, is_settings_app},
    desk::Desk,
    view,
};

/// Checks that the renderer can use a GPU buffer an app offers.
pub type DmabufImporter = Box<dyn FnMut(&smithay::backend::allocator::dmabuf::Dmabuf) -> bool>;

/// Per-client data Smithay needs.
#[derive(Default)]
pub struct ClientState {
    pub compositor_state: smithay::wayland::compositor::CompositorClientState,
}

impl smithay::reexports::wayland_server::backend::ClientData for ClientState {}

/// Everything meniscus knows while it runs.
pub struct MeniscusState {
    pub dh: DisplayHandle,
    pub loop_signal: LoopSignal,
    /// For sources added after start (the motion socket).
    pub(crate) loop_handle: LoopHandle<'static, Self>,
    /// The socket apps connect to (`wayland-N`). `None` in tests.
    pub socket_name: Option<OsString>,
    pub running: bool,
    /// Something changed on screen since the last frame.
    pub needs_redraw: bool,
    pub start: Instant,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    /// Clipboard tools (wl-copy, clipboard managers) use these instead of
    /// opening a window to get focus.
    pub ext_data_control_state: smithay::wayland::selection::ext_data_control::DataControlState,
    pub wlr_data_control_state: smithay::wayland::selection::wlr_data_control::DataControlState,
    pub xdg_activation_state: XdgActivationState,
    pub viewporter_state: ViewporterState,
    pub fractional_scale_state: FractionalScaleManagerState,
    pub popups: PopupManager,
    /// GPU buffer sharing (linux-dmabuf). Only the winit backend creates the
    /// global; the headless backend has no GPU.
    pub dmabuf_state: DmabufState,
    /// Checks that the renderer can use a GPU buffer an app offers.
    pub dmabuf_importer: Option<DmabufImporter>,

    pub seat: Seat<Self>,
    /// The first monitor: at the desk's origin, and where the launcher ring,
    /// notifications and other layers live.
    pub output: Output,
    /// Every other monitor, left to right after the first, with its global.
    pub(crate) extra_outputs: Vec<(
        Output,
        smithay::reexports::wayland_server::backend::GlobalId,
    )>,
    /// One page per monitor (named like its output).
    pub desk: Desk,
    pub bindings: Bindings,

    /// Windows on the page, with the model's id for each.
    windows: Vec<(WindowId, Window)>,
    /// Toplevels that exist but have not shown anything yet.
    unmapped: Vec<Window>,
    next_id: u64,

    /// The size each app was last asked to be (logical px).
    requested: HashMap<WindowId, (i32, i32)>,
    /// Windows the app itself put in full screen (YouTube's button, F11):
    /// told "fullscreen" at their drop's size, so they fill the drop.
    app_fullscreen: std::collections::HashSet<WindowId>,
    /// How each app is sized, beyond its drop (see `Sizing`).
    sizing: HashMap<WindowId, Sizing>,
    /// Drop shader elements, kept between frames so unchanged drops cost no
    /// redraw.
    pub(crate) drop_cache: HashMap<(WindowId, String), render::CachedDrop>,
    /// Wire elements, reused while a wire doesn't move.
    pub(crate) wire_cache: HashMap<((WindowId, WindowId), String), render::CachedWire>,
    /// Apps started from the wheel whose window hasn't shown yet: process id
    /// and when.
    pub(crate) wheel_launches: Vec<(u32, std::time::Instant)>,
    /// When Settings was last started from the corner, until its window shows.
    pub(crate) settings_launch: Option<std::time::Instant>,
    /// Each monitor's backdrop for the frosted glass, and what it was drawn from.
    pub(crate) backdrops: HashMap<String, (render::BackdropKey, drops::Backdrop)>,

    pub(crate) input: input::InputState,
    /// Activations waiting for their target window to appear.
    pub(crate) pending_links: Vec<signal::PendingLink>,
    pub layer_shell_state: smithay::wayland::shell::wlr_layer::WlrLayerShellState,
    pub lock_state: smithay::wayland::session_lock::SessionLockManagerState,
    pub lock: lock::Lock,
    pub idle_notifier_state: smithay::wayland::idle_notify::IdleNotifierState<Self>,
    pub idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState,
    pub(crate) inhibitors: lock::Inhibitors,
    /// The black behind the lock screen (one id, so it isn't redrawn needlessly).
    pub(crate) lock_black: smithay::backend::renderer::element::Id,
    /// The screenshot flash's white (one id, so damage tracking follows it).
    pub(crate) flash_white: smithay::backend::renderer::element::Id,
    /// What the pointer should look like, and whether meniscus draws it
    /// (on the hardware; nested, the host draws its own).
    pub cursor: smithay::input::pointer::CursorImageStatus,
    pub draw_cursor: bool,
    pub(crate) cursors: cursor::Cursors,
    pub pointer_constraints_state: smithay::wayland::pointer_constraints::PointerConstraintsState,
    pub relative_pointer_state: smithay::wayland::relative_pointer::RelativePointerManagerState,
    pub cursor_shape_state: smithay::wayland::cursor_shape::CursorShapeManagerState,
    /// The session's X display (xwayland-satellite), its helpers, and what
    /// it set up, when meniscus is the login session.
    pub x_display: Option<u32>,
    /// Language and format variables from the user's locale.conf, given to
    /// every app meniscus starts (session only).
    pub locale: Vec<(String, String)>,
    pub(crate) helpers: Vec<std::process::Child>,
    /// The polkit agent the session keeps running (see `polkit_agent`).
    pub(crate) polkit_agent: Option<polkit_agent::RunningAgent>,
    pub session: Option<session::SessionPlan>,
    /// Switch to text console N (Ctrl+Alt+F1…F12), on the hardware.
    pub vt_switch: Option<Box<dyn FnMut(i32)>>,
    /// Screen copies waiting to be drawn.
    pub(crate) copies: Vec<screencopy::PendingCopy>,
    /// Screenshots waiting to be drawn.
    pub(crate) shots: Vec<screenshot::PendingShot>,
    /// Where screenshots go; `None`: ~/Pictures/Screenshots.
    pub(crate) shots_dir: Option<std::path::PathBuf>,
    /// The white flash after a screenshot, while it fades.
    pub(crate) flash: Option<screenshot::Flash>,
    /// A layer surface (say a notification) that took the keyboard when clicked.
    pub(crate) layer_focus: Option<WlSurface>,
    /// The half-ring launcher, while open.
    pub launcher: Option<launcher::OpenRing>,
    /// Where to look for installed apps.
    pub app_dirs: Vec<std::path::PathBuf>,
    pub(crate) text: text::Text,
    /// The put-away bead under the pointer, and its app's name (shown
    /// above it).
    pub(crate) bead_hover: Option<(WindowId, String)>,
    /// How to start each open window's app again, and the closed ones
    /// (newest last) for Mod+Shift+T.
    pub(crate) reopen: reopen::Reopen,
    /// Commands meniscus was asked to start, newest last (at most 64).
    pub spawned: Vec<Vec<String>>,
    /// Where each app's drop was (kept between sessions).
    pub(crate) memory: memory::MemoryState,
    /// Drops in motion, and closed drops still drying away.
    pub motions: HashMap<WindowId, crate::model::motion::Motion>,
    pub ghosts: Vec<motion::Ghost>,
    /// Beads waiting to appear (or popping in): when they start (ms).
    pub appearing: HashMap<WindowId, u64>,
    pub(crate) motion_enabled: bool,
    /// Set by tests to drive the motion clock by hand.
    pub(crate) fake_now: Option<u64>,
    /// The window being shown right now (while its wires are made).
    pub(crate) just_shown: Vec<WindowId>,
    /// Apps' `rise` lines waiting for their next window.
    pub pending_rises: Vec<motion::PendingRise>,
    /// Gadgets listening on the motion socket.
    pub(crate) motion_subscribers: Vec<motion_socket::Subscriber>,
    /// The motion socket's file, removed when meniscus goes.
    pub(crate) motion_socket_file: Option<motion_socket::SocketFile>,
    /// The owner's settings (settings.toml), and the file they come from.
    pub settings: crate::model::settings::Settings,
    /// The installer's keyboard layout, read once at start.
    pub(crate) system_keyboard: Option<crate::model::system_keyboard::SystemLayout>,
    pub(crate) settings_file: Option<settings::Watched>,
    /// Goes up when the monitor or input settings change, for the backend.
    pub settings_version: u64,
    /// swayidle, restarted when the power settings change.
    pub(crate) idle_helper: Option<std::process::Child>,
    pub(crate) wallpaper: wallpaper::Wallpaper,
    /// The hardware's monitors (empty when nested), outputs.json's path
    /// (only on the hardware) and what was last written there.
    pub(crate) hardware_outputs: Vec<settings::HardwareOutput>,
    pub(crate) outputs_file: Option<std::path::PathBuf>,
    pub(crate) outputs_written: String,
    /// The login screen, when meniscus is run as greetd's greeter.
    pub greeter: Option<greeter::GreeterMode>,
}

impl MeniscusState {
    /// Set up all Wayland globals and hook the display into the event loop.
    /// `listen` opens a public socket for apps; tests pass `false` and insert
    /// clients directly.
    pub fn new(
        event_loop: &mut EventLoop<'static, Self>,
        display: &mut Display<Self>,
        bindings: Bindings,
        output_size: (i32, i32),
        listen: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let dh = display.handle();

        let socket_name = if listen {
            let source = ListeningSocketSource::new_auto()?;
            let name = source.socket_name().to_os_string();
            event_loop
                .handle()
                .insert_source(source, |stream, _, state| {
                    if let Err(err) = state
                        .dh
                        .insert_client(stream, std::sync::Arc::new(ClientState::default()))
                    {
                        tracing::warn!(?err, "could not add a client");
                    }
                })?;
            Some(name)
        } else {
            None
        };

        // Wake the loop whenever a client sends something. The actual reading
        // happens in `dispatch` below, so the callback has nothing to do.
        let fd = display.backend().poll_fd().try_clone_to_owned()?;
        event_loop
            .handle()
            .insert_source(Generic::new(fd, Interest::READ, Mode::Level), |_, _, _| {
                Ok(PostAction::Continue)
            })?;
        screencopy::create_global(&dh);

        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "seat0");
        // No layout of the owner's yet: the system's (setup, login and lock
        // type passwords the same way).
        let system_keyboard = crate::model::system_keyboard::system_layout();
        let (layout, variant, options) = crate::model::settings::Settings::default()
            .keyboard
            .xkb_with(system_keyboard.as_ref());
        let xkb = XkbConfig {
            layout: &layout,
            variant: &variant,
            options,
            ..XkbConfig::default()
        };
        let initial = seat.add_keyboard(xkb, 400, 30);
        if let Err(err) = initial {
            tracing::warn!(
                ?err,
                layout,
                variant,
                "xkb can't make the system keyboard layout; using the default"
            );
            seat.add_keyboard(XkbConfig::default(), 400, 30)?;
        }
        seat.add_pointer();

        let output = Output::new(
            "meniscus-1".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Safyre".into(),
                model: "meniscus".into(),
            },
        );
        let _global = output.create_global::<Self>(&dh);

        let mut state = Self {
            loop_signal: event_loop.get_signal(),
            loop_handle: event_loop.handle(),
            socket_name,
            running: true,
            needs_redraw: true,
            start: Instant::now(),
            compositor_state: CompositorState::new::<Self>(&dh),
            xdg_shell_state: XdgShellState::new::<Self>(&dh),
            xdg_decoration_state: XdgDecorationState::new::<Self>(&dh),
            shm_state: ShmState::new::<Self>(&dh, vec![]),
            output_manager_state: OutputManagerState::new_with_xdg_output::<Self>(&dh),
            seat_state,
            data_device_state: DataDeviceState::new::<Self>(&dh),
            ext_data_control_state:
                smithay::wayland::selection::ext_data_control::DataControlState::new::<Self, _>(
                    &dh,
                    Some(&primary_selection_state),
                    |_| true,
                ),
            wlr_data_control_state:
                smithay::wayland::selection::wlr_data_control::DataControlState::new::<Self, _>(
                    &dh,
                    Some(&primary_selection_state),
                    |_| true,
                ),
            primary_selection_state,
            xdg_activation_state: XdgActivationState::new::<Self>(&dh),
            viewporter_state: ViewporterState::new::<Self>(&dh),
            fractional_scale_state: FractionalScaleManagerState::new::<Self>(&dh),
            popups: PopupManager::default(),
            dmabuf_state: DmabufState::new(),
            dmabuf_importer: None,
            seat,
            desk: Desk::single(
                &output.name(),
                Size::new(output_size.0 as f64, output_size.1 as f64),
            ),
            output,
            extra_outputs: Vec::new(),
            bindings,
            windows: Vec::new(),
            unmapped: Vec::new(),
            next_id: 1,
            requested: HashMap::new(),
            app_fullscreen: std::collections::HashSet::new(),
            sizing: HashMap::new(),
            drop_cache: HashMap::new(),
            wire_cache: HashMap::new(),
            backdrops: HashMap::new(),
            wheel_launches: Vec::new(),
            settings_launch: None,
            input: input::InputState::default(),
            pending_links: Vec::new(),
            launcher: None,
            layer_shell_state: smithay::wayland::shell::wlr_layer::WlrLayerShellState::new::<Self>(
                &dh,
            ),
            layer_focus: None,
            lock_state: smithay::wayland::session_lock::SessionLockManagerState::new::<Self, _>(
                &dh,
                |_| true,
            ),
            lock: lock::Lock::default(),
            idle_notifier_state: smithay::wayland::idle_notify::IdleNotifierState::new(
                &dh,
                event_loop.handle(),
            ),
            idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState::new::<Self>(
                &dh,
            ),
            inhibitors: lock::Inhibitors::new(),
            lock_black: smithay::backend::renderer::element::Id::new(),
            flash_white: smithay::backend::renderer::element::Id::new(),
            cursor: smithay::input::pointer::CursorImageStatus::default_named(),
            draw_cursor: false,
            cursors: cursor::Cursors::default(),
            pointer_constraints_state:
                smithay::wayland::pointer_constraints::PointerConstraintsState::new::<Self>(&dh),
            relative_pointer_state:
                smithay::wayland::relative_pointer::RelativePointerManagerState::new::<Self>(&dh),
            copies: Vec::new(),
            shots: Vec::new(),
            shots_dir: None,
            flash: None,
            x_display: None,
            locale: Vec::new(),
            helpers: Vec::new(),
            polkit_agent: None,
            session: None,
            vt_switch: None,
            cursor_shape_state: smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Self>(
                &dh,
            ),
            app_dirs: launcher::application_dirs(),
            text: text::Text::load(),
            bead_hover: None,
            reopen: reopen::Reopen::default(),
            spawned: Vec::new(),
            memory: memory::MemoryState::default(),
            motions: HashMap::new(),
            ghosts: Vec::new(),
            appearing: HashMap::new(),
            motion_enabled: motion::enabled_from_env(),
            fake_now: None,
            just_shown: Vec::new(),
            pending_rises: Vec::new(),
            motion_subscribers: Vec::new(),
            motion_socket_file: None,
            settings: crate::model::settings::Settings::default(),
            system_keyboard,
            settings_file: None,
            settings_version: 0,
            idle_helper: None,
            wallpaper: wallpaper::Wallpaper::default(),
            hardware_outputs: Vec::new(),
            outputs_file: None,
            outputs_written: String::new(),
            greeter: None,
            dh,
        };
        state.set_output_mode(output_size, 1.0);
        Ok(state)
    }

    /// Read and answer everything clients have sent. Call once per loop turn.
    pub fn dispatch(&mut self, display: &mut Display<Self>) {
        self.popups.cleanup();
        if let Err(err) = display.dispatch_clients(self) {
            tracing::warn!(?err, "dispatching clients failed");
        }
        if let Err(err) = display.flush_clients() {
            tracing::debug!(?err, "flushing clients failed");
        }
        self.memory_tick();
        self.motion_tick();
    }

    pub fn quit(&mut self) {
        self.save_memory();
        self.stop_session();
        self.running = false;
        self.loop_signal.stop();
    }

    /// The backend's drawing area changed: `physical` pixels at `scale`
    /// (2.0 on a HiDPI screen). The page is measured in logical pixels.
    pub fn set_output_mode(&mut self, size: (i32, i32), scale: f64) {
        let output = self.output.clone();
        set_mode(&output, size, scale);
        self.layout_monitors();
    }

    /// Another monitor: `physical` pixels at `scale`, placed right of the
    /// others. A known name just changes its mode. Returns its output.
    pub fn add_monitor(&mut self, name: &str, size: (i32, i32), scale: f64) -> Output {
        let known = self.outputs().into_iter().find(|o| o.name() == name);
        let output = known.unwrap_or_else(|| {
            let output = Output::new(
                name.to_string(),
                PhysicalProperties {
                    size: (0, 0).into(),
                    subpixel: Subpixel::Unknown,
                    make: "Safyre".into(),
                    model: "meniscus".into(),
                },
            );
            let global = output.create_global::<Self>(&self.dh);
            self.extra_outputs.push((output.clone(), global));
            tracing::info!(name, "monitor added");
            output
        });
        set_mode(&output, size, scale);
        self.layout_monitors();
        output
    }

    /// A monitor went away: its drops move to the first monitor. The first
    /// monitor itself is kept (its layers and the ring live there).
    pub fn remove_monitor(&mut self, name: &str) {
        let Some(i) = self
            .extra_outputs
            .iter()
            .position(|(o, _)| o.name() == name)
        else {
            return;
        };
        let (output, global) = self.extra_outputs.remove(i);
        tracing::info!(name, "monitor removed");
        self.desk.remove_monitor(name);
        for (_, window) in &self.windows {
            window.output_leave(&output);
        }
        self.dh.remove_global::<Self>(global);
        self.drop_cache.retain(|k, _| k.1 != name);
        self.wire_cache.retain(|k, _| k.1 != name);
        self.backdrops.remove(name);
        self.lock_surfaces_retain();
        self.layout_monitors();
        self.sync_focus();
    }

    /// Every monitor, first one first.
    pub fn outputs(&self) -> Vec<Output> {
        std::iter::once(self.output.clone())
            .chain(self.extra_outputs.iter().map(|(o, _)| o.clone()))
            .collect()
    }

    /// The output a window's page is on (the first monitor if unknown).
    pub fn output_of(&self, id: WindowId) -> Output {
        let name = self.desk.monitor_of(id);
        self.extra_outputs
            .iter()
            .map(|(o, _)| o)
            .find(|o| Some(o.name().as_str()) == name)
            .unwrap_or(&self.output)
            .clone()
    }

    /// Lay the monitors out where the settings put them, the rest left to
    /// right, tops aligned, and tell the desk.
    pub(crate) fn layout_monitors(&mut self) {
        let outputs = self.outputs();
        let sizes: Vec<(String, (f64, f64))> = outputs
            .iter()
            .map(|output| {
                let scale = output.current_scale().fractional_scale();
                let size = output
                    .current_mode()
                    .map(|m| m.size.to_f64().to_logical(scale))
                    .unwrap_or_default();
                (self.connector_of(&output.name()), (size.w, size.h))
            })
            .collect();
        let places = crate::model::settings::arrange(&sizes, &self.settings);
        for ((output, (_, (w, h))), (x, y)) in outputs.iter().zip(&sizes).zip(places) {
            self.desk
                .add_monitor(&output.name(), Point::new(x, y), Size::new(*w, *h));
            output.change_current_state(
                None,
                None,
                None,
                Some((x.round() as i32, y.round() as i32).into()),
            );
        }
        self.publish_outputs();
        self.needs_redraw = true;
        self.update_surface_outputs();
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }

    /// Milliseconds since start, for input and frame timestamps.
    pub fn now_ms(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|(i, _)| *i == id).map(|(_, w)| w)
    }

    pub fn window_id_for_surface(&self, surface: &WlSurface) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|(_, w)| w.wl_surface().as_deref() == Some(surface))
            .map(|(id, _)| *id)
    }

    /// Where a window's own surface is, in the app's own space: the drop's
    /// content rectangle, minus any shadow the app draws around itself. It
    /// is drawn scaled down around the content's corner (see `view`).
    pub fn render_location(&self, id: WindowId) -> Option<SPoint<i32, Logical>> {
        let window = self.window(id)?;
        let origin = self.desk.drop(id)?.content_origin();
        Some(
            SPoint::from((origin.x.round() as i32, origin.y.round() as i32))
                - window.geometry().loc,
        )
    }

    /// The size the app is actually drawing at.
    pub fn app_size(&self, id: WindowId) -> Option<Size> {
        let geo = self.window(id)?.geometry();
        Some(Size::new(geo.size.w as f64, geo.size.h as f64))
    }

    /// The smallest size the app accepts (its own minimum, or a default).
    pub fn min_size(&self, id: WindowId) -> Size {
        let min = self
            .window(id)
            .and_then(|w| w.toplevel().cloned())
            .map(|t| {
                with_states(t.wl_surface(), |states| {
                    states
                        .cached_state
                        .get::<SurfaceCachedState>()
                        .current()
                        .min_size
                })
            })
            .unwrap_or_default();
        Size::new(
            if min.w > 0 {
                min.w as f64
            } else {
                DEFAULT_MIN_SIZE.w
            },
            if min.h > 0 {
                min.h as f64
            } else {
                DEFAULT_MIN_SIZE.h
            },
        )
    }

    /// The largest size the app accepts (0 = no limit).
    pub fn max_size(&self, id: WindowId) -> Size {
        let max = self
            .window(id)
            .and_then(|w| w.toplevel().cloned())
            .map(|t| {
                with_states(t.wl_surface(), |states| {
                    states
                        .cached_state
                        .get::<SurfaceCachedState>()
                        .current()
                        .max_size
                })
            })
            .unwrap_or_default();
        Size::new(max.w.max(0) as f64, max.h.max(0) as f64)
    }

    /// The size the app is asked to lay itself out at, whatever size its
    /// drop is: its page size (see `model::view`), or the whole page when
    /// the drop fills it (never past the app's maximum). The page size
    /// keeps the shape the drop had when the app appeared: an app that
    /// answers with another shape (snapping to character cells, say) gets
    /// a drop of its shape but isn't asked again for it, which would never
    /// settle.
    pub fn layout_size(&self, id: WindowId) -> Option<Size> {
        let drop = self.desk.drop(id)?;
        let max = self.max_size(id);
        if self.desk.is_full(id) {
            let side = |v: f64, max: f64| if max > 0.0 { v.min(max) } else { v };
            return Some(Size::new(
                side(drop.content.w, max.w).round(),
                side(drop.content.h, max.h).round(),
            ));
        }
        let page = self.desk.size_of(id)?;
        let aspect = self
            .sizing
            .get(&id)
            .and_then(|s| s.aspect)
            .unwrap_or_else(|| drop.aspect());
        Some(view::layout_size(aspect, page, self.min_size(id), max))
    }

    /// How the app is shown in its drop: the content rectangle's corner
    /// (whole logical px, where the app's own corner is drawn) and how much
    /// the app is scaled down to fit.
    pub fn view(&self, id: WindowId) -> Option<(Point, f64)> {
        let drop = self.desk.drop(id)?;
        let o = drop.content_origin();
        // A drop filling the page shows its app as it is.
        let scale = match self.app_size(id) {
            Some(app) if !self.desk.is_full(id) => view::view_scale(drop.content, app),
            _ => 1.0,
        };
        Some((Point::new(o.x.round(), o.y.round()), scale))
    }

    /// How the window that `surface` (its own surface, a subsurface or a
    /// menu) belongs to is shown.
    pub fn view_of_surface(&self, surface: &WlSurface) -> Option<(Point, f64)> {
        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        if let Some(popup) = self.popups.find_popup(&root) {
            root = smithay::desktop::find_popup_root_surface(&popup).ok()?;
        }
        self.view(self.window_id_for_surface(&root)?)
    }

    /// What is under a point: the topmost drop, which part of it, and (when
    /// the app should get the input) the app surface and its position.
    pub fn hit(&self, pos: SPoint<f64, Logical>) -> Option<Hit> {
        if self.is_locked() {
            return None;
        }
        let p = from_spoint(pos);
        // Notifications and other layers above the drops come first.
        if self.layer_surface_under(pos, &layers::ABOVE).is_some() {
            return None;
        }
        // The open ring sits above everything.
        if let Some(open) = &self.launcher
            && open
                .ring
                .hit(p, open.matches().len(), self.desk.primary_size())
                != crate::model::ring::RingHit::Outside
        {
            return None;
        }
        // A bead not hidden by a drop above the one it hangs from (and no
        // full screen drop) takes the pointer.
        if !self.desk.covered_at(p) && self.desk.bead_at(p).is_some() {
            return None;
        }
        for id in self.desk.windows_bottom_to_top().into_iter().rev() {
            let (Some(window), Some(loc), Some((origin, scale))) =
                (self.window(id), self.render_location(id), self.view(id))
            else {
                continue;
            };
            // Where the pointer is in the app's own (unscaled) space.
            let seen = to_spoint(view::to_app(p, origin, scale)) - loc.to_f64();
            // Menus can stick out of the drop, so they come first.
            if let Some((surface, surface_loc)) =
                window.surface_under(seen, WindowSurfaceType::POPUP)
            {
                return Some(Hit {
                    id,
                    region: Region::Content,
                    surface: Some((surface, (surface_loc + loc).to_f64())),
                });
            }
            // (A full screen drop is all app, corners too.)
            let Some(region) = self.desk.region_of(id, p) else {
                continue;
            };
            match region {
                Region::Outside => continue,
                Region::Water => {
                    return Some(Hit {
                        id,
                        region,
                        surface: None,
                    });
                }
                Region::Content => {
                    let surface = window
                        .surface_under(
                            seen,
                            WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE,
                        )
                        .map(|(s, sl)| (s, (sl + loc).to_f64()));
                    return Some(Hit {
                        id,
                        region,
                        surface,
                    });
                }
            }
        }
        None
    }

    /// The app surface under a point that should get pointer input, if any.
    pub fn surface_under(
        &self,
        pos: SPoint<f64, Logical>,
    ) -> Option<(WlSurface, SPoint<f64, Logical>)> {
        // Locked: only the lock screen (filling the page) is there.
        if self.is_locked() {
            return self
                .lock_surface()
                .map(|l| (l.wl_surface().clone(), (0.0, 0.0).into()));
        }
        if self.launcher.is_none()
            && let Some((s, loc, _)) = self.layer_surface_under(pos, &layers::ABOVE)
        {
            return Some((s, loc));
        }
        if let Some(hit) = self.hit(pos) {
            return hit.surface;
        }
        // Layers under the drops, where there's no drop (or bead, or ring).
        let p = from_spoint(pos);
        if self.launcher.is_none()
            && self.desk.bead_at(p).is_none()
            && self.desk.window_at(p).is_none()
        {
            return self
                .layer_surface_under(pos, &layers::BELOW)
                .map(|(s, loc, _)| (s, loc));
        }
        None
    }

    /// Ask each app to lay itself out at its layout size (see
    /// `layout_size`): resizing a drop doesn't change it, so apps are only
    /// asked again when the drop's shape, page or limits change. Called
    /// once per frame.
    pub fn configure_sizes(&mut self) {
        for (id, window) in &self.windows {
            let Some(layout) = self.layout_size(*id) else {
                continue;
            };
            let Some(toplevel) = window.toplevel() else {
                continue;
            };
            if !toplevel.is_initial_configure_sent() {
                continue;
            }
            let want = (layout.w as i32, layout.h as i32);
            // An app that asked for full screen is told "fullscreen" at its
            // layout size, so it fills its drop (droplet, puddle or full
            // page) with nothing but its content. A full page otherwise is
            // told "maximized", so it drops its own corners and shadow.
            let full = self.desk.is_full(*id);
            let fullscreen = self.app_fullscreen.contains(id);
            let maximized = full && !fullscreen;
            let states_match = toplevel.with_pending_state(|s| {
                s.states.contains(xdg_toplevel::State::Fullscreen) == fullscreen
                    && s.states.contains(xdg_toplevel::State::Maximized) == maximized
            });
            if self.requested.get(id) == Some(&want) && states_match {
                continue;
            }
            toplevel.with_pending_state(|s| {
                s.size = Some(want.into());
                for (state, on) in [
                    (xdg_toplevel::State::Fullscreen, fullscreen),
                    (xdg_toplevel::State::Maximized, maximized),
                ] {
                    if on {
                        s.states.set(state);
                    } else {
                        s.states.unset(state);
                    }
                }
            });
            toplevel.send_pending_configure();
            self.requested.insert(*id, want);
        }
    }

    /// The app committed a new size. If it is answering our last request (or
    /// we never asked), fine; if it has caught up with our request but chose
    /// a different size anyway, the drop takes the app's shape (see
    /// `view::follow_app`).
    fn app_committed_size(&mut self, id: WindowId) {
        let (Some(app), Some(window)) = (self.app_size(id), self.window(id)) else {
            return;
        };
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        let acked = toplevel.current_state().size.map(|s| (s.w, s.h));
        let requested = self.requested.get(&id).copied();
        let app_i = (app.w.round() as i32, app.h.round() as i32);
        // Follow the app only once it has answered a size we asked for. Right
        // after it appears we haven't asked yet; its first size is ignored and
        // the next frame asks for the drop's size.
        let caught_up = requested.is_some() && acked == requested;
        tracing::debug!(
            ?id,
            ?app_i,
            ?acked,
            ?requested,
            geometry = ?window.geometry(),
            bbox = ?window.bbox(),
            content = ?self.desk.drop(id).map(|d| d.content),
            "app committed"
        );
        let sizing = self.sizing.entry(id).or_default();
        let drawn_before = sizing.drawn.replace(app_i);
        // Follow each answer once: a fixed-size app redrawing at its own
        // size again doesn't undo the user growing or shrinking its drop.
        if caught_up
            && let Some(asked) = requested
            && asked != app_i
            && sizing.followed != Some((asked, app_i))
            && let Some(content) = self.desk.drop(id).map(|d| d.content)
        {
            sizing.followed = Some((asked, app_i));
            let follow = view::follow_app(content, app);
            if (follow.w - content.w).abs() >= 0.5 || (follow.h - content.h).abs() >= 0.5 {
                self.desk.set_content(id, follow);
                self.needs_redraw = true;
            }
        }
        // The app is now shown at another scale: tell it where a still
        // pointer is now.
        if drawn_before.is_some_and(|d| d != app_i) {
            let time = self.now_ms();
            self.refresh_pointer_focus(time);
        }
    }

    /// Windows in drawing order, bottom first.
    pub fn windows_bottom_to_top(&self) -> Vec<(WindowId, &Window)> {
        self.desk
            .windows_bottom_to_top()
            .into_iter()
            .filter_map(|id| self.window(id).map(|w| (id, w)))
            .collect()
    }

    /// Make keyboard focus and each app's "active" look match the model.
    pub fn sync_focus(&mut self) {
        let focused = self.desk.focused();
        for (id, window) in &self.windows {
            let active = Some(*id) == focused;
            if window.set_activated(active)
                && let Some(toplevel) = window.toplevel()
                && toplevel.is_initial_configure_sent()
            {
                toplevel.send_pending_configure();
            }
        }
        // Locked: only the lock screen gets keys. Otherwise a layer surface
        // that took the keyboard keeps it until a drop is chosen again.
        let locked = self.is_locked();
        let lock_surface = self.lock_surface().map(|l| l.wl_surface().clone());
        let surface = if locked {
            lock_surface
        } else {
            self.layer_focus
                .clone()
                .filter(smithay::reexports::wayland_server::Resource::is_alive)
                .or_else(|| {
                    focused
                        .and_then(|id| self.window(id))
                        .and_then(|w| w.wl_surface().map(|s| s.into_owned()))
                })
        };
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.current_focus() != surface
        {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            keyboard.set_focus(self, surface, serial);
        }
        self.needs_redraw = true;
    }

    /// Put a drop away as a bead. Its app is told it is suspended and gets
    /// no more frame callbacks, so it stops drawing.
    pub fn put_away(&mut self, id: WindowId) {
        let Some(drop) = self.desk.drop(id) else {
            return;
        };
        if self.desk.put_away(id) {
            self.start_put_away(id, drop);
            tracing::info!(?id, "put away");
            self.set_suspended(id, true);
            self.needs_redraw = true;
            self.sync_focus();
            let time = self.now_ms();
            self.refresh_pointer_focus(time);
        }
    }

    /// The corner bead (or Mod+,): bring Settings back or forward, or start
    /// it (once: not again while it is still starting).
    pub fn open_settings(&mut self) {
        /// How long a start from the corner is waited for.
        const WAIT: std::time::Duration = std::time::Duration::from_secs(5);
        if let Some(id) = self.desk.settings_window() {
            if self.desk.is_away(id) {
                self.restore(id);
            } else {
                self.desk.focus(id);
                self.sync_focus();
                self.needs_redraw = true;
                let time = self.now_ms();
                self.refresh_pointer_focus(time);
            }
            return;
        }
        if self.settings_launch.is_some_and(|at| at.elapsed() < WAIT) {
            return;
        }
        tracing::info!("starting Settings from the corner");
        self.spawn(&["safyre-settings".to_string()]);
        self.settings_launch = Some(std::time::Instant::now());
    }

    /// Bring a bead back as its drop, where it was, on top and focused.
    pub fn restore(&mut self, id: WindowId) {
        let from = self.desk.bead_position(id);
        if self.desk.restore(id) {
            self.start_restore(id, from);
            tracing::info!(?id, "brought back");
            self.set_suspended(id, false);
            self.needs_redraw = true;
            self.sync_focus();
            let time = self.now_ms();
            self.refresh_pointer_focus(time);
        }
    }

    fn set_suspended(&self, id: WindowId, suspended: bool) {
        let Some(toplevel) = self.window(id).and_then(|w| w.toplevel().cloned()) else {
            return;
        };
        toplevel.with_pending_state(|s| {
            if suspended {
                s.states.set(xdg_toplevel::State::Suspended);
            } else {
                s.states.unset(xdg_toplevel::State::Suspended);
            }
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    /// Ask the focused window to close (like clicking its close button).
    pub fn close_focused(&mut self) {
        if let Some(toplevel) = self
            .desk
            .focused()
            .and_then(|id| self.window(id))
            .and_then(|w| w.toplevel())
        {
            toplevel.send_close();
        }
    }

    fn map_window(&mut self, window: Window) {
        let id = WindowId(self.next_id);
        self.next_id += 1;
        let geo = window.geometry();
        // It asked for full screen before it appeared.
        let wants_full = window.toplevel().is_some_and(|t| {
            t.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Fullscreen))
        });
        let app_id = window.toplevel().and_then(|t| {
            with_states(t.wl_surface(), |states| {
                states
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .and_then(|d| d.lock().ok().and_then(|d| d.app_id.clone()))
            })
        });
        // An invisible helper (Plasma hides it): no drop, never drawn.
        if app_id.as_deref().is_some_and(is_hidden_helper) {
            tracing::info!(?app_id, "invisible helper window: not shown");
            return;
        }
        // One gadget of a kind: the newcomer is asked to close and gets no
        // drop; the one already here comes forward.
        if let Some(app) = app_id.as_deref().filter(|a| is_gadget(a))
            && let Some(first) = self
                .memory
                .app_ids
                .iter()
                .find_map(|(k, a)| (a == app).then_some(*k))
        {
            tracing::info!(?app_id, ?first, "a second gadget: closing it");
            if let Some(t) = window.toplevel() {
                t.send_close();
                // Its wheel launch is used up, so no other window takes it.
                if let Some(i) = self
                    .surface_pid(t.wl_surface())
                    .and_then(|pid| self.wheel_launch_of(pid))
                {
                    self.wheel_launches.remove(i);
                }
            }
            self.restore(first);
            self.desk.focus(first);
            self.sync_focus();
            self.needs_redraw = true;
            return;
        }
        tracing::info!(?id, ?app_id, w = geo.size.w, h = geo.size.h, "window shown");
        let pointer = from_spoint(self.input.pointer);
        // A window of a fixed small size gets a drop of that size.
        let size = window
            .toplevel()
            .and_then(|t| fixed_size_of(t.wl_surface()))
            .unwrap_or(Size::new(geo.size.w as f64, geo.size.h as f64));
        self.desk.add(id, size, pointer);
        self.windows.push((id, window));
        let prompt = app_id.as_deref().is_some_and(is_prompt);
        if !prompt {
            // A prompt is never reopened nor remembered.
            self.note_for_reopen(id, app_id.clone());
        }
        let gadget = app_id.as_deref().is_some_and(is_gadget);
        if gadget {
            self.desk.set_gadget(id);
        }
        // The first Settings window is the one in the corner bead.
        if app_id.as_deref().is_some_and(is_settings_app) && self.desk.settings_window().is_none() {
            self.desk.set_settings(id);
            self.settings_launch = None;
            self.start_settings_open(id);
        }
        if prompt {
            self.desk.place_centre(id);
        }
        self.recall_drop(id, app_id);
        if gadget {
            // Its size is remembered, its place never: the top-left corner.
            self.desk.place_top_left(id);
        }
        // Its page size keeps this shape from now on, whatever the app
        // answers (see `layout_size`).
        let aspect = self.desk.drop(id).map(|d| d.aspect());
        self.sizing.insert(
            id,
            Sizing {
                aspect,
                drawn: Some((geo.size.w, geo.size.h)),
                ..Sizing::default()
            },
        );
        if wants_full {
            self.app_full_screen(id, true);
        }
        self.just_shown.push(id);
        self.sync_focus();
        self.link_new_window(id);
        self.just_shown.retain(|&j| j != id);
        self.start_fall(id);
        self.update_surface_outputs();
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }

    /// An app asked to go full screen (`on`) or to leave it. The drop keeps
    /// its size: the app fills whatever drop it is in (Mod+F grows the drop).
    pub(crate) fn app_full_screen(&mut self, id: WindowId, on: bool) {
        if on {
            self.app_fullscreen.insert(id);
            self.desk.focus(id);
        } else {
            self.app_fullscreen.remove(&id);
        }
        self.needs_redraw = true;
    }

    fn remove_window(&mut self, id: WindowId) {
        self.take_window(id);
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }

    /// Take a window off the page and hand it back.
    fn take_window(&mut self, id: WindowId) -> Option<Window> {
        let index = self.windows.iter().position(|(i, _)| *i == id)?;
        let (_, window) = self.windows.remove(index);
        self.requested.remove(&id);
        self.app_fullscreen.remove(&id);
        self.sizing.remove(&id);
        self.drop_cache.retain(|k, _| k.0 != id);
        self.forget_window_memory(id);
        self.start_close(id);
        self.desk.remove(id);
        self.sync_focus();
        Some(window)
    }

    /// Tell every app which output its surfaces are on and at what scale, so
    /// they draw sharp at scale 2 instead of being stretched. Cheap: Smithay
    /// only sends what changed.
    pub fn update_surface_outputs(&self) {
        let outputs = self.outputs();
        for (id, window) in &self.windows {
            // A window is on its page's monitor (only).
            let output = self.output_of(*id);
            for other in outputs.iter().filter(|o| **o != output) {
                window.output_leave(other);
            }
            window.output_enter(&output, window.bbox());
            let scale = output.current_scale().integer_scale();
            let fractional_scale = output.current_scale().fractional_scale();
            let transform = output.current_transform();
            window.with_surfaces(|surface, data| {
                send_surface_state(surface, data, scale, transform);
                with_fractional_scale(data, |fractional| {
                    fractional.set_preferred_scale(fractional_scale);
                });
            });
        }
        let scale = self.output.current_scale().integer_scale();
        let fractional_scale = self.output.current_scale().fractional_scale();
        let transform = self.output.current_transform();
        for layer in self.layer_surfaces() {
            self.output.enter(layer.wl_surface());
            layer.with_surfaces(|surface, data| {
                send_surface_state(surface, data, scale, transform);
                with_fractional_scale(data, |fractional| {
                    fractional.set_preferred_scale(fractional_scale);
                });
            });
        }
    }

    /// Offer apps GPU buffer sharing (linux-dmabuf) for buffers `renderer`
    /// can use. Without it, apps that draw with the GPU (kitty, Firefox,
    /// VS Code) can't start their graphics. The feedback tells them which
    /// GPU meniscus renders on. The backend sets `dmabuf_importer`.
    pub fn advertise_dmabuf(&mut self, display: &Display<Self>, renderer: &GlesRenderer) {
        let formats = renderer.dmabuf_formats();
        let node = EGLDevice::device_for_display(renderer.egl_context().display())
            .ok()
            .and_then(|device| device.try_get_render_node().ok().flatten());
        let feedback = node.and_then(|node| {
            DmabufFeedbackBuilder::new(node.dev_id(), formats.clone())
                .build()
                .ok()
        });
        let dh = display.handle();
        match feedback {
            Some(feedback) => {
                self.dmabuf_state
                    .create_global_with_default_feedback::<Self>(&dh, &feedback);
            }
            None => {
                tracing::warn!("no GPU render node found; offering dmabuf without feedback");
                self.dmabuf_state.create_global::<Self>(&dh, formats);
            }
        }
    }

    /// For tests: the first monitor's page as the model sees it.
    pub fn page_snapshot(&self) -> Page {
        self.desk.monitors()[0].page.clone()
    }

    /// Ask a new toplevel to draw without its own title bar.
    fn configure_new_toplevel(&self, window: &Window) {
        let size = self.desk.new_app_size(from_spoint(self.input.pointer));
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|s| {
                s.size = Some((size.w as i32, size.h as i32).into());
                s.decoration_mode = Some(
                    smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode::ServerSide,
                );
                s.states.unset(xdg_toplevel::State::Activated);
            });
        }
    }
}

/// Set an output's mode and scale (its position is set by the layout).
fn set_mode(output: &Output, (w, h): (i32, i32), scale: f64) {
    tracing::debug!(name = output.name(), w, h, scale, "output mode");
    let mode = OutputMode {
        size: (w, h).into(),
        refresh: 60_000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        Some(Scale::Fractional(scale)),
        None,
    );
    output.set_preferred(mode);
}

/// The fixed small size the toplevel on `surface` asks for, if it does (see
/// `view::fixed_size`), from its last committed min and max size.
pub(crate) fn fixed_size_of(surface: &WlSurface) -> Option<Size> {
    let (app_id, min, max) = with_states(surface, |states| {
        let app_id = states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|d| d.lock().ok().and_then(|d| d.app_id.clone()));
        let mut cached = states.cached_state.get::<SurfaceCachedState>();
        let current = cached.current();
        (app_id, current.min_size, current.max_size)
    });
    let size = |s: smithay::utils::Size<i32, Logical>| Size::new(s.w as f64, s.h as f64);
    view::fixed_size(app_id.as_deref(), size(min), size(max))
}

/// Used when an app doesn't say how small it can go.
pub const DEFAULT_MIN_SIZE: Size = Size::new(160.0, 100.0);

/// How an app is sized, beyond its drop.
#[derive(Debug, Clone, Copy, Default)]
struct Sizing {
    /// The shape its page size is worked out from: its drop's when it
    /// appeared.
    aspect: Option<f64>,
    /// The last answer (size asked, size drawn) its drop followed.
    followed: Option<((i32, i32), (i32, i32))>,
    /// The size it last drew at.
    drawn: Option<(i32, i32)>,
}

/// What the pointer is over.
#[derive(Debug, Clone)]
pub struct Hit {
    pub id: WindowId,
    pub region: Region,
    /// The app surface that should get input, and where it is in its
    /// window's own space (apps are drawn scaled: see `view` and
    /// `app_location`).
    pub surface: Option<(WlSurface, SPoint<f64, Logical>)>,
}

/// Convert a model point to Smithay's type.
pub fn to_spoint(p: Point) -> SPoint<f64, Logical> {
    (p.x, p.y).into()
}

/// Convert a Smithay point to the model's type.
pub fn from_spoint(p: SPoint<f64, Logical>) -> Point {
    Point::new(p.x, p.y)
}
