//! Smithay protocol handlers. Each `impl` answers one Wayland protocol.

use std::os::fd::OwnedFd;

use smithay::{
    backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state},
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_fractional_scale,
    delegate_output, delegate_primary_selection, delegate_seat, delegate_shm, delegate_viewporter,
    delegate_xdg_activation, delegate_xdg_decoration, delegate_xdg_shell,
    desktop::{
        PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window,
        find_popup_root_surface, get_popup_toplevel_coords,
    },
    input::{
        Seat, SeatHandler, SeatState,
        pointer::{CursorImageStatus, Focus},
    },
    reexports::{
        calloop::Interest,
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
        wayland_server::{
            Client, Resource,
            protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{Rectangle, Serial},
    wayland::seat::WaylandFocus,
    wayland::{
        buffer::BufferHandler,
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState,
            SurfaceAttributes, add_blocker, add_pre_commit_hook, get_parent, is_sync_subsurface,
            with_states,
        },
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier, get_dmabuf},
        fractional_scale::FractionalScaleHandler,
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
            primary_selection::{
                PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
            },
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            decoration::XdgDecorationHandler,
        },
        shm::{ShmHandler, ShmState},
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
    },
};

use super::{ClientState, MeniscusState};

impl CompositorHandler for MeniscusState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ClientState>()
            .expect("every client is created with ClientState")
            .compositor_state
    }

    /// A new surface: hold each commit that brings a GPU (dmabuf) buffer
    /// until the app's GPU has finished drawing into it. Shown earlier, the
    /// buffer can still be blank or garbage (WebKit's pages flashed white
    /// between an animated GIF's frames, magenta in new tabs).
    fn new_surface(&mut self, surface: &WlSurface) {
        add_pre_commit_hook::<Self, _>(surface, |state, _dh, surface| {
            let dmabuf = with_states(surface, |data| {
                match data
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .pending()
                    .buffer
                    .as_ref()
                {
                    Some(BufferAssignment::NewBuffer(buffer)) => get_dmabuf(buffer).cloned().ok(),
                    _ => None,
                }
            });
            let Some(dmabuf) = dmabuf else { return };
            // Err: already drawn, nothing to wait for.
            let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ) else {
                return;
            };
            let Some(client) = surface.client() else {
                return;
            };
            let inserted = state.loop_handle.insert_source(source, move |_, _, state| {
                let dh = state.dh.clone();
                state
                    .client_compositor_state(&client)
                    .blocker_cleared(state, &dh);
                Ok(())
            });
            if inserted.is_ok() {
                add_blocker(surface, blocker);
            }
        });
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.needs_redraw = true;

        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if !self.commit_layer(&root) {
                self.commit_toplevel(&root);
            }
        }

        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface)
            && !popup.is_initial_configure_sent()
            && let Err(err) = popup.send_configure()
        {
            tracing::warn!(?err, "popup configure failed");
        }
    }
}

impl MeniscusState {
    /// A toplevel's surface tree committed: configure it the first time, map it
    /// once it has something to show, and track size changes after that.
    fn commit_toplevel(&mut self, root: &WlSurface) {
        if let Some(id) = self.window_id_for_surface(root) {
            let has_buffer =
                with_renderer_surface_state(root, |s| s.buffer().is_some()).unwrap_or(false);
            if !has_buffer {
                // The app unmapped its window (committed no buffer). Take it
                // off the page; it goes back to waiting for a first configure,
                // exactly like a new window.
                if let Some(window) = self.take_window(id) {
                    window.on_commit();
                    self.unmapped.push(window);
                    let time = self.now_ms();
                    self.refresh_pointer_focus(time);
                }
                return;
            }
            let Some(window) = self.window(id) else {
                return;
            };
            window.on_commit();
            self.app_committed_size(id);
            return;
        }

        let Some(index) = self
            .unmapped
            .iter()
            .position(|w| w.wl_surface().as_deref() == Some(root))
        else {
            return;
        };
        let window = &self.unmapped[index];
        window.on_commit();
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        if !toplevel.is_initial_configure_sent() {
            // A gadget or a prompt knows its own size: let it choose.
            let own_size =
                smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
                    states
                        .data_map
                        .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                        .and_then(|d| d.lock().ok().and_then(|d| d.app_id.clone()))
                })
                .as_deref()
                .is_some_and(|a| {
                    crate::model::bindings::is_gadget(a) || crate::model::bindings::is_prompt(a)
                });
            if own_size {
                toplevel.with_pending_state(|s| s.size = None);
            } else if let Some(fixed) = crate::shell::fixed_size_of(toplevel.wl_surface()) {
                // A window of a fixed small size is asked for that size
                // (its drop is made to fit it).
                toplevel.with_pending_state(|s| {
                    s.size = Some((fixed.w as i32, fixed.h as i32).into());
                });
            }
            toplevel.send_configure();
            return;
        }
        let has_buffer =
            with_renderer_surface_state(root, |s| s.buffer().is_some()).unwrap_or(false);
        if has_buffer {
            let window = self.unmapped.remove(index);
            self.map_window(window);
        }
    }

    /// Keep a popup on screen: move it inside the page if it would stick out.
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let Some(id) = self.window_id_for_surface(&root) else {
            return;
        };
        let Some((corner, scale)) = self.view(id) else {
            return;
        };
        // Menus stay on the window's own monitor, as seen from the app's
        // own space (it is drawn scaled into its drop, menus too).
        let Some((origin, page)) = self.desk.area_of(id) else {
            return;
        };
        let at = crate::model::view::to_app(origin, corner, scale);
        let mut target = Rectangle::new(
            (
                (at.x - corner.x).round() as i32,
                (at.y - corner.y).round() as i32,
            )
                .into(),
            (
                (page.w / scale).round() as i32,
                (page.h / scale).round() as i32,
            )
                .into(),
        );
        target.loc -= get_popup_toplevel_coords(&kind);
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

impl BufferHandler for MeniscusState {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl DmabufHandler for MeniscusState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    /// An app offers a GPU buffer: accept it only if the renderer can use it.
    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: ImportNotifier,
    ) {
        let ok = self
            .dmabuf_importer
            .as_mut()
            .is_some_and(|import| import(&dmabuf));
        if ok {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}

impl ShmHandler for MeniscusState {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl XdgShellHandler for MeniscusState {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let window = Window::new_wayland_window(surface);
        self.configure_new_toplevel(&window);
        self.unmapped.push(window);
    }

    fn parent_changed(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.window_id_for_surface(surface.wl_surface()) {
            self.link_parent(id);
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl = surface.wl_surface();
        self.unmapped
            .retain(|w| w.wl_surface().as_deref() != Some(wl));
        if let Some(id) = self.window_id_for_surface(wl) {
            // Dialogs aren't reopened, only an app's own windows.
            self.closed_for_reopen(id, surface.parent().is_none());
            self.remove_window(id);
        }
        self.needs_redraw = true;
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(err) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            tracing::warn!(?err, "could not track popup");
        }
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.needs_redraw = true;
        // A menu's keyboard grab hands focus back to its own window when it
        // ends; make sure it goes to the window the model says is focused.
        self.sync_focus();
    }

    /// A menu wants all input until it closes (clicking outside closes it).
    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Self>::from_resource(&seat) else {
            return;
        };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        if self.window_id_for_surface(&root).is_none() {
            return;
        }
        let Ok(mut grab) = self.popups.grab_popup(root, kind, &seat, serial) else {
            return;
        };

        if let Some(keyboard) = seat.get_keyboard() {
            if keyboard.is_grabbed()
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }

    // Apps may ask to move themselves (e.g. dragging a custom title bar).
    // Meniscus moves windows with Mod+drag instead, so these are ignored.
    fn move_request(&mut self, _surface: ToplevelSurface, _seat: WlSeat, _serial: Serial) {}

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        match self.window_id_for_surface(surface.wl_surface()) {
            Some(id) => self.app_full_screen(id, true),
            // Not shown yet: remember it; it goes full screen as it appears.
            None => {
                surface.with_pending_state(|s| s.states.set(smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State::Fullscreen));
                if surface.is_initial_configure_sent() {
                    surface.send_configure();
                }
            }
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.window_id_for_surface(surface.wl_surface()) {
            self.app_full_screen(id, false);
        }
    }
}

impl XdgDecorationHandler for MeniscusState {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|s| s.decoration_mode = Some(DecorationMode::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        // Always server-side: the drop is the frame, apps draw no title bar.
        toplevel.with_pending_state(|s| s.decoration_mode = Some(DecorationMode::ServerSide));
        // A forced configure: the mode may not have changed, but this client
        // has not been told it yet.
        if toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.request_mode(toplevel, DecorationMode::ServerSide);
    }
}

impl SeatHandler for MeniscusState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// Copy and paste follow the keyboard: only the focused app sees the clipboard.
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, client.clone());
        set_primary_focus(&self.dh, seat, client);
    }

    /// Kept to draw on the hardware (nested, the host draws the pointer).
    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor = image;
        if self.draw_cursor {
            self.needs_redraw = true;
        }
    }
}

impl SelectionHandler for MeniscusState {
    /// A selection meniscus set itself: a screenshot's PNG. Apps' own
    /// selections carry `None`.
    type SelectionUserData = Option<std::sync::Arc<[u8]>>;

    /// An app pastes the screenshot: written on a short-lived thread, so a
    /// slow reader never holds up the screen. Anything else: nothing (the
    /// fd closes).
    fn send_selection(
        &mut self,
        _ty: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        user_data: &Self::SelectionUserData,
    ) {
        let Some(png) = user_data.clone().filter(|_| mime_type == "image/png") else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                use std::io::Write;
                if let Err(err) = std::fs::File::from(fd).write_all(&png) {
                    tracing::debug!(%err, "could not paste the screenshot");
                }
            });
        if let Err(err) = spawned {
            tracing::warn!(%err, "could not start pasting the screenshot");
        }
    }
}

impl DataDeviceHandler for MeniscusState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for MeniscusState {}

impl ServerDndGrabHandler for MeniscusState {
    fn send(&mut self, _mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {}
}

impl PrimarySelectionHandler for MeniscusState {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl OutputHandler for MeniscusState {}

impl FractionalScaleHandler for MeniscusState {
    /// Apps that can draw at fractional scales are told the output's scale.
    fn new_fractional_scale(&mut self, _surface: WlSurface) {
        self.update_surface_outputs();
    }
}

impl XdgActivationHandler for MeniscusState {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    /// Wires and focus: see `shell::signal`.
    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        token_data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.activation_requested(token, token_data, surface);
    }
}

delegate_compositor!(MeniscusState);
delegate_shm!(MeniscusState);
delegate_dmabuf!(MeniscusState);
delegate_xdg_shell!(MeniscusState);
delegate_xdg_decoration!(MeniscusState);
delegate_seat!(MeniscusState);
delegate_data_device!(MeniscusState);
delegate_primary_selection!(MeniscusState);
smithay::delegate_ext_data_control!(MeniscusState);
smithay::delegate_data_control!(MeniscusState);

impl smithay::wayland::selection::ext_data_control::DataControlHandler for MeniscusState {
    fn data_control_state(
        &self,
    ) -> &smithay::wayland::selection::ext_data_control::DataControlState {
        &self.ext_data_control_state
    }
}

impl smithay::wayland::selection::wlr_data_control::DataControlHandler for MeniscusState {
    fn data_control_state(
        &self,
    ) -> &smithay::wayland::selection::wlr_data_control::DataControlState {
        &self.wlr_data_control_state
    }
}
delegate_output!(MeniscusState);
delegate_xdg_activation!(MeniscusState);
delegate_viewporter!(MeniscusState);
delegate_fractional_scale!(MeniscusState);
