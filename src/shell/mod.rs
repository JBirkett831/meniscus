//! The Wayland side of meniscus: protocol state, windows, and the bridge
//! between Smithay and the page model.

pub mod drops;
mod handlers;
pub mod input;
pub mod render;
pub mod spawn;

use std::{ffi::OsString, time::Instant};

use smithay::{
    desktop::{PopupManager, Window, WindowSurfaceType, space::SpaceElement},
    input::{Seat, SeatState, keyboard::XkbConfig},
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{EventLoop, Interest, LoopSignal, Mode, PostAction, generic::Generic},
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{Display, DisplayHandle, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Point as SPoint, Transform},
    wayland::seat::WaylandFocus,
    wayland::{
        compositor::{CompositorState, send_surface_state, with_states},
        dmabuf::DmabufState,
        output::OutputManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        shell::xdg::{XdgShellState, XdgToplevelSurfaceData, decoration::XdgDecorationState},
        shm::ShmState,
        socket::ListeningSocketSource,
        xdg_activation::XdgActivationState,
    },
};

use crate::model::{Page, Point, Size, WindowId, bindings::Bindings};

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
    pub xdg_activation_state: XdgActivationState,
    pub popups: PopupManager,
    /// GPU buffer sharing (linux-dmabuf). Only the winit backend creates the
    /// global; the headless backend has no GPU.
    pub dmabuf_state: DmabufState,
    /// Checks that the renderer can use a GPU buffer an app offers.
    pub dmabuf_importer: Option<DmabufImporter>,

    pub seat: Seat<Self>,
    pub output: Output,
    pub page: Page,
    pub bindings: Bindings,

    /// Windows on the page, with the model's id for each.
    windows: Vec<(WindowId, Window)>,
    /// Toplevels that exist but have not shown anything yet.
    unmapped: Vec<Window>,
    next_id: u64,

    pub(crate) input: input::InputState,
    /// Activation tokens handed out, recorded for wires (milestone 3).
    pub activations: Vec<Activation>,
}

/// One xdg-activation request: an app asked to bring `target` forward, using
/// a token created for `app_id`. Milestone 3 turns these into wires.
#[derive(Debug, Clone)]
pub struct Activation {
    pub app_id: Option<String>,
    pub target: Option<WindowId>,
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

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "seat0");
        seat.add_keyboard(XkbConfig::default(), 400, 30)?;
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
            primary_selection_state: PrimarySelectionState::new::<Self>(&dh),
            xdg_activation_state: XdgActivationState::new::<Self>(&dh),
            popups: PopupManager::default(),
            dmabuf_state: DmabufState::new(),
            dmabuf_importer: None,
            seat,
            output,
            page: Page::new(Size::new(output_size.0 as f64, output_size.1 as f64)),
            bindings,
            windows: Vec::new(),
            unmapped: Vec::new(),
            next_id: 1,
            input: input::InputState::default(),
            activations: Vec::new(),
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
    }

    pub fn quit(&mut self) {
        self.running = false;
        self.loop_signal.stop();
    }

    /// The backend's drawing area changed: `physical` pixels at `scale`
    /// (2.0 on a HiDPI screen). The page is measured in logical pixels.
    pub fn set_output_mode(&mut self, (w, h): (i32, i32), scale: f64) {
        let mode = OutputMode {
            size: (w, h).into(),
            refresh: 60_000,
        };
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(Scale::Fractional(scale)),
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
        self.page
            .set_size(Size::new(w as f64 / scale, h as f64 / scale));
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

    /// Where a window's own surface is drawn: its place on the page, minus any
    /// shadow the app draws around itself.
    pub fn render_location(&self, id: WindowId) -> Option<SPoint<i32, Logical>> {
        let window = self.window(id)?;
        let (origin, _) = self.page.shape(id)?.bounds();
        Some(
            SPoint::from((origin.x.round() as i32, origin.y.round() as i32))
                - window.geometry().loc,
        )
    }

    /// The surface under a point, topmost first, including popups.
    /// Returns the surface, its position on the page, and its window.
    pub fn surface_under(
        &self,
        pos: SPoint<f64, Logical>,
    ) -> Option<(WlSurface, SPoint<f64, Logical>, WindowId)> {
        for id in self.page.windows_bottom_to_top().into_iter().rev() {
            let (Some(window), Some(loc)) = (self.window(id), self.render_location(id)) else {
                continue;
            };
            if let Some((surface, surface_loc)) =
                window.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
            {
                return Some((surface, (surface_loc + loc).to_f64(), id));
            }
        }
        None
    }

    /// Windows in drawing order, bottom first.
    pub fn windows_bottom_to_top(&self) -> Vec<(WindowId, &Window)> {
        self.page
            .windows_bottom_to_top()
            .into_iter()
            .filter_map(|id| self.window(id).map(|w| (id, w)))
            .collect()
    }

    /// Make keyboard focus and each app's "active" look match the model.
    pub fn sync_focus(&mut self) {
        let focused = self.page.focused();
        for (id, window) in &self.windows {
            let active = Some(*id) == focused;
            if window.set_activated(active)
                && let Some(toplevel) = window.toplevel()
                && toplevel.is_initial_configure_sent()
            {
                toplevel.send_pending_configure();
            }
        }
        let surface = focused
            .and_then(|id| self.window(id))
            .and_then(|w| w.wl_surface().map(|s| s.into_owned()));
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.current_focus() != surface
        {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            keyboard.set_focus(self, surface, serial);
        }
        self.needs_redraw = true;
    }

    /// Ask the focused window to close (like clicking its close button).
    pub fn close_focused(&mut self) {
        if let Some(toplevel) = self
            .page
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
        let app_id = window.toplevel().and_then(|t| {
            with_states(t.wl_surface(), |states| {
                states
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .and_then(|d| d.lock().ok().and_then(|d| d.app_id.clone()))
            })
        });
        tracing::info!(?id, ?app_id, w = geo.size.w, h = geo.size.h, "window shown");
        self.page
            .add(id, Size::new(geo.size.w as f64, geo.size.h as f64));
        self.windows.push((id, window));
        self.sync_focus();
        self.update_surface_outputs();
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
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
        self.page.remove(id);
        self.sync_focus();
        Some(window)
    }

    /// Tell every app which output its surfaces are on and at what scale, so
    /// they draw sharp at scale 2 instead of being stretched. Cheap: Smithay
    /// only sends what changed.
    pub fn update_surface_outputs(&self) {
        let scale = self.output.current_scale().integer_scale();
        let transform = self.output.current_transform();
        for (_, window) in &self.windows {
            window.output_enter(&self.output, window.bbox());
            window.with_surfaces(|surface, data| {
                send_surface_state(surface, data, scale, transform);
            });
        }
    }

    /// For tests: the page as the model sees it.
    pub fn page_snapshot(&self) -> Page {
        self.page.clone()
    }

    /// Ask a new toplevel to draw without its own title bar.
    fn configure_new_toplevel(window: &Window) {
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|s| {
                s.decoration_mode = Some(
                    smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode::ServerSide,
                );
                s.states.unset(xdg_toplevel::State::Activated);
            });
        }
    }
}

/// Convert a model point to Smithay's type.
pub fn to_spoint(p: Point) -> SPoint<f64, Logical> {
    (p.x, p.y).into()
}

/// Convert a Smithay point to the model's type.
pub fn from_spoint(p: SPoint<f64, Logical>) -> Point {
    Point::new(p.x, p.y)
}
