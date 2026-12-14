//! The real screen: meniscus as the login session, started from the login
//! screen.
//!
//! libseat (through logind) hands meniscus the screen and input devices and
//! takes them back on console switches and exit. The GPU with a screen
//! drives every connected monitor (DRM/KMS, GBM buffers, each monitor's
//! frames paced by its own vblank), following them as they are plugged in
//! and out; libinput gives keyboard, touchpad and mouse.
//!
//! Logs go to `$XDG_STATE_HOME/meniscus/meniscus.log`: a console showing
//! graphics can't show them.

use std::{
    cell::RefCell,
    os::fd::AsFd,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::{
            Fourcc,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmEvent,
            compositor::FrameFlags,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{EGLContext, EGLDisplay},
        input::{
            AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputEvent, KeyState,
            KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
        },
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{ImportDma, gles::GlesRenderer},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu},
    },
    input::pointer::AxisFrame,
    reexports::{
        calloop::EventLoop,
        drm::control::{Device as ControlDevice, ModeFlags, ModeTypeFlags, connector, crtc},
        input::{
            Device as InputDevice, DeviceCapability, Event as LibinputEvent, Libinput,
            event::{DeviceEvent, EventTrait},
        },
        rustix::fs::OFlags,
        wayland_server::Display,
    },
    utils::DeviceFd,
};

use crate::{
    cli::Args,
    model::{
        bindings::{Bindings, Modifier},
        outputs::{OutputReport, edid_names},
        settings::{self, Settings},
    },
    shell::{MeniscusState, drops::MeniscusElement, settings::HardwareOutput},
};

type Drm =
    DrmOutput<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;
type Manager = DrmOutputManager<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    (),
    DrmDeviceFd,
>;

/// Where the log goes.
pub fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("meniscus").join("meniscus.log"))
}

/// The scale for a monitor `width_px` wide and `width_mm` across: about one
/// logical px per 1/110 inch, to the nearest quarter, between 1 and 3.
/// `MENISCUS_SCALE` overrides it.
pub fn pick_scale(width_px: u32, width_mm: u32) -> f64 {
    if let Some(s) = std::env::var("MENISCUS_SCALE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|s| (0.5..=4.0).contains(s))
    {
        return s;
    }
    if width_mm == 0 {
        return 1.0;
    }
    let dpi = width_px as f64 / (width_mm as f64 / 25.4);
    ((dpi / 110.0) * 4.0).round().clamp(4.0, 12.0) / 4.0
}

/// The VT a "switch to console N" keysym (Ctrl+Alt+F1…F12) asks for.
pub fn vt_for_keysym(keysym: u32) -> Option<i32> {
    // XF86Switch_VT_1 … XF86Switch_VT_12
    (0x1008_FE01..=0x1008_FE0C)
        .contains(&keysym)
        .then(|| (keysym - 0x1008_FE00) as i32)
}

/// The GPU the monitor is plugged into. On Apple Silicon the GPU that draws
/// (asahi) has no screens at all, the laptop panel hangs off a separate
/// display device and the Touch Bar off a third, so udev's "primary GPU" is
/// the wrong pick: choose the device with a connected screen, preferring a
/// real one over a DSI strip like the Touch Bar.
fn screen_gpu(seat: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let connected = |gpu: &Path, real_only: bool| {
        let Some(card) = gpu.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
            return false;
        };
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix(card)
                .and_then(|rest| rest.strip_prefix('-'))
                .is_some_and(|connector| !(real_only && connector.starts_with("DSI")))
                && std::fs::read_to_string(entry.path().join("status"))
                    .is_ok_and(|status| status.trim() == "connected")
        })
    };
    let mut gpus = all_gpus(seat)?;
    // Keep udev's primary first so it wins ties on ordinary PCs.
    if let Some(primary) = primary_gpu(seat)? {
        gpus.retain(|gpu| *gpu != primary);
        gpus.insert(0, primary);
    }
    [true, false]
        .into_iter()
        .find_map(|real_only| gpus.iter().find(|gpu| connected(gpu, real_only)))
        .or(gpus.first())
        .cloned()
        .ok_or_else(|| "no GPU found".into())
}

pub fn run(args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    // Greeter mode: greetd's socket, before taking anything.
    let greetd_sock = if args.greeter {
        Some(crate::shell::greeter::greetd_sock()?)
    } else {
        None
    };
    let mut event_loop = EventLoop::<MeniscusState>::try_new()?;
    let mut display = Display::<MeniscusState>::new()?;

    // The session: the right to use the screen and input devices.
    let (mut session, session_notifier) = LibSeatSession::new().map_err(|err| {
        format!(
            "could not get the screen and input devices from the login session ({err}). \
             Start meniscus from the login screen (see the README), not from a \
             terminal inside another desktop or over ssh. libseat's own reasons are \
             in the log."
        )
    })?;
    let seat = session.seat();
    tracing::info!(seat, active = session.is_active(), "session");

    // Session events (console switched away / back) arrive on a small loop
    // of their own, because meniscus has to wait for the first one before
    // anything else exists: coming from the login screen, the session is
    // only handed the screen a moment after meniscus starts, and the GPU
    // can't be set up before then.
    let session_events = Rc::new(RefCell::new(Vec::new()));
    let mut session_loop = EventLoop::<()>::try_new()?;
    {
        let events = session_events.clone();
        session_loop
            .handle()
            .insert_source(session_notifier, move |event, _, _| {
                events.borrow_mut().push(event)
            })?;
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while !session.is_active() && Instant::now() < deadline {
        session_loop.dispatch(Some(Duration::from_millis(100)), &mut ())?;
    }
    // Activation is all those events said so far, and it's handled below.
    session_events.borrow_mut().clear();
    if !session.is_active() {
        return Err(
            "the login session never handed meniscus the screen (waited 30 s). \
                    Start meniscus from the login screen; see the README."
                .into(),
        );
    }
    tracing::info!("session active");

    // The GPU and the monitor on it.
    let gpu = screen_gpu(&seat)?;
    tracing::info!(?gpu, "using GPU");
    let fd = session.open(
        &gpu,
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
    )?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    // The session being active should have made meniscus the GPU's master.
    // Without that meniscus can't show anything, and carrying on half set up
    // leaves the screen in a mess. logind opened this fd and made it master,
    // so the kernel refuses meniscus asking for master itself even when it
    // already is; test it the way libdrm's drmIsMaster does instead:
    // authorising token 0 fails with EACCES only for a non-master. Give a
    // just-exited greeter a moment to let go.
    let is_master = || {
        drm_ffi::auth::auth_magic_token(fd.as_fd(), 0)
            .err()
            .is_none_or(|err| err.kind() != std::io::ErrorKind::PermissionDenied)
    };
    let mut master = is_master();
    for _ in 0..50 {
        if master {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        master = is_master();
    }
    if !master {
        return Err(format!(
            "could not take over the screen on {} (another program is showing \
             it, or this device has no screen). Start meniscus from the login \
             screen; see the README.",
            gpu.display()
        )
        .into());
    }
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd.clone())?;
    // SAFETY: the GBM device was just made from a DRM fd the session gave
    // us, and is moved into the display, which keeps it alive.
    #[allow(unsafe_code)]
    let egl = unsafe { EGLDisplay::new(gbm.clone())? };
    let context = EGLContext::new(&egl)?;
    // SAFETY: the context is brand new, owned by the renderer from here on,
    // and only ever used on this thread.
    #[allow(unsafe_code)]
    let renderer = unsafe { GlesRenderer::new(context)? };
    let renderer = Rc::new(RefCell::new(renderer));

    let monitors = connected_monitors(&drm)?;
    let first = monitors.first().ok_or("no connected monitor")?;
    let (w, h) = first.mode.size();
    tracing::info!(monitors = monitors.len(), "monitors found");

    let render_formats = renderer
        .borrow_mut()
        .egl_context()
        .dmabuf_render_formats()
        .clone();
    let manager = DrmOutputManager::new(
        drm,
        GbmAllocator::new(
            gbm.clone(),
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        ),
        GbmFramebufferExporter::new(gbm.clone(), None),
        Some(gbm.clone()),
        [
            Fourcc::Argb8888,
            Fourcc::Xrgb8888,
            Fourcc::Abgr8888,
            Fourcc::Xbgr8888,
        ],
        render_formats,
    );
    let manager = Rc::new(RefCell::new(manager));

    let mut state = MeniscusState::new(
        &mut event_loop,
        &mut display,
        Bindings::new(Modifier::Super),
        (w as i32, h as i32),
        greetd_sock.is_none(),
    )?;
    state.draw_cursor = true;
    if greetd_sock.is_none() {
        state.use_memory_file(crate::shell::memory::default_path());
        state.serve_motion_default();
    }
    state.advertise_dmabuf(&display, &renderer.borrow());
    {
        let renderer = renderer.clone();
        state.dmabuf_importer = Some(Box::new(move |dmabuf| {
            renderer.borrow_mut().import_dmabuf(dmabuf, None).is_ok()
        }));
    }
    {
        let mut session = session.clone();
        state.vt_switch = Some(Box::new(move |vt| {
            if let Err(err) = session.change_vt(vt) {
                tracing::warn!(?err, vt, "could not switch console");
            }
        }));
    }

    // The owner's settings first: they say which monitors to light, and how.
    // The login screen has its own (system) settings instead.
    match greetd_sock {
        Some(greetd_sock) => state.start_greeter(crate::shell::greeter::GreeterOptions {
            paths: crate::shell::greeter::GreeterPaths::system(),
            greetd_sock,
            ready: args.ready.as_ref().map(Into::into),
            hardware: true,
        })?,
        None => state.watch_settings(),
    }
    let mut settings_applied = state.settings_version;

    // Every connected monitor, the built-in one first (it is the first
    // page, where the launcher ring and notifications live).
    let screens: Rc<RefCell<Vec<Screen>>> = Rc::new(RefCell::new(Vec::new()));
    for monitor in &monitors {
        connect_screen(
            &mut state,
            &mut manager.borrow_mut(),
            &mut renderer.borrow_mut(),
            &mut screens.borrow_mut(),
            monitor,
        );
    }
    if screens.borrow().is_empty() {
        return Err("could not light up any monitor".into());
    }
    report_outputs(&mut state, &monitors, &screens.borrow());
    if !args.greeter
        && let Some(path) = crate::shell::settings::outputs_path()
    {
        state.publish_outputs_to(path);
    }
    let active = Rc::new(RefCell::new(true));
    // Time to draw each shown frame (CPU side, with the GL calls), logged
    // every 10 s while drawing: the spec's frame-time check on the hardware.
    let mut draw_ms: Vec<f64> = Vec::new();
    let mut stats_since = Instant::now();

    // Vblank: a monitor's last frame is on screen, so it may take another.
    {
        let screens = screens.clone();
        event_loop
            .handle()
            .insert_source(drm_notifier, move |event, _, state| match event {
                DrmEvent::VBlank(crtc) => {
                    {
                        let mut screens = screens.borrow_mut();
                        if let Some(screen) = screens.iter_mut().find(|s| s.crtc == crtc) {
                            if let Err(err) = screen.output.frame_submitted() {
                                tracing::warn!(?err, "frame not submitted");
                            }
                            screen.pending = false;
                        }
                    }
                    state.send_frames();
                }
                DrmEvent::Error(err) => tracing::warn!(?err, "DRM error"),
            })?;
    }

    // Monitors plugged in or out.
    {
        let device_id = manager.borrow().device().device_id();
        let (manager, renderer, screens) = (manager.clone(), renderer.clone(), screens.clone());
        let udev = UdevBackend::new(&seat)?;
        event_loop
            .handle()
            .insert_source(udev, move |event, _, state| {
                if let UdevEvent::Changed { device_id: changed } = event
                    && changed == device_id
                {
                    rescan(
                        state,
                        &mut manager.borrow_mut(),
                        &mut renderer.borrow_mut(),
                        &mut screens.borrow_mut(),
                    );
                }
            })?;
    }

    // Input.
    let mut libinput = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    libinput
        .udev_assign_seat(&seat)
        .map_err(|()| "libinput could not use the seat")?;
    let input = LibinputInputBackend::new(libinput.clone());
    // Every input device, to apply changed settings to.
    let devices: Rc<RefCell<Vec<InputDevice>>> = Rc::new(RefCell::new(Vec::new()));
    // The devices libinput found while taking the seat wait in its queue
    // until its fd wakes (a key press, a touch), so take them now: the login
    // screen must not wait for someone to touch a key to say it's ready.
    {
        let mut queued = libinput.clone();
        let _ = queued.dispatch();
        for event in &mut queued {
            if let LibinputEvent::Device(DeviceEvent::Added(added)) = event {
                device_added(&mut state, &devices, added.device());
            }
        }
    }
    {
        let devices = devices.clone();
        event_loop
            .handle()
            .insert_source(input, move |event, _, state| match event {
                InputEvent::DeviceAdded { device } => device_added(state, &devices, device),
                InputEvent::DeviceRemoved { device } => {
                    devices.borrow_mut().retain(|d| *d != device);
                }
                event => handle_input(state, event),
            })?;
    }

    if args.session && !args.greeter {
        state.start_session(false);
    }
    if !args.startup.is_empty() && !args.greeter {
        let _ = state.spawn(&args.startup);
    }

    while state.running {
        event_loop.dispatch(Some(Duration::from_millis(16)), &mut state)?;
        // Console switches: hand the devices back and take them again.
        session_loop.dispatch(Some(Duration::ZERO), &mut ())?;
        let events: Vec<_> = session_events.borrow_mut().drain(..).collect();
        for event in events {
            match event {
                SessionEvent::PauseSession => {
                    tracing::info!("console switched away");
                    *active.borrow_mut() = false;
                    libinput.suspend();
                    manager.borrow_mut().pause();
                    let time = state.now_ms();
                    state.release_all_input(time);
                }
                SessionEvent::ActivateSession => {
                    tracing::info!("back on our console");
                    if libinput.resume().is_err() {
                        tracing::warn!("libinput could not resume");
                    }
                    if let Err(err) = manager.borrow_mut().activate(false) {
                        tracing::warn!(?err, "could not take the screen back");
                    }
                    for screen in screens.borrow_mut().iter_mut() {
                        screen.output.reset_buffers();
                        screen.pending = false;
                    }
                    // Monitors may have come or gone while away.
                    rescan(
                        &mut state,
                        &mut manager.borrow_mut(),
                        &mut renderer.borrow_mut(),
                        &mut screens.borrow_mut(),
                    );
                    *active.borrow_mut() = true;
                    state.needs_redraw = true;
                }
            }
        }
        state.dispatch(&mut display);
        if !state.running {
            break;
        }
        if !*active.borrow() {
            continue;
        }
        // The monitor or input settings changed.
        if state.settings_version != settings_applied {
            settings_applied = state.settings_version;
            for device in devices.borrow_mut().iter_mut() {
                configure_device(device, &state.settings);
            }
            reconfigure(
                &mut state,
                &mut manager.borrow_mut(),
                &mut renderer.borrow_mut(),
                &mut screens.borrow_mut(),
            );
        }
        if state.needs_redraw {
            for screen in screens.borrow_mut().iter_mut() {
                screen.dirty = true;
            }
        }
        let mut retry = false;
        let mut unchanged = false;
        {
            // Borrowed only for drawing: apps' buffers are imported through
            // the renderer while the display is dispatched below, and the
            // vblank handler takes the screens.
            let mut screens = screens.borrow_mut();
            let mut guard = renderer.borrow_mut();
            let renderer: &mut GlesRenderer = &mut guard;
            for screen in screens
                .iter_mut()
                .filter(|s| s.dirty && !s.pending && s.connected)
            {
                let started = Instant::now();
                if std::env::var_os("MENISCUS_EXP_FULL").is_some() {
                    screen.output.with_compositor(|c| c.reset_buffer_ages());
                }
                let elements = state.render_monitor(renderer, &screen.name, screen.scale);
                let colour = state.page_colour();
                let result =
                    screen
                        .output
                        .render_frame(renderer, &elements, colour, FrameFlags::DEFAULT);
                match result {
                    Ok(frame) if !frame.is_empty => match screen.output.queue_frame(()) {
                        Ok(()) => {
                            state.greeter_frame_shown();
                            if screen.failed_flips > 0 {
                                tracing::info!(
                                    screen = screen.name,
                                    failed_flips = screen.failed_flips,
                                    "the screen took a frame again"
                                );
                                screen.failed_flips = 0;
                            }
                            screen.pending = true;
                            screen.dirty = false;
                            draw_ms.push(started.elapsed().as_secs_f64() * 1000.0);
                        }
                        Err(err) => {
                            // Usually "busy" just after the monitor is lit up
                            // (Apple's display controller takes a moment). The
                            // frame is lost: redraw all of it shortly.
                            if screen.failed_flips == 0 {
                                tracing::warn!(
                                    screen = screen.name,
                                    ?err,
                                    "could not show the frame; retrying"
                                );
                            }
                            screen.failed_flips += 1;
                            screen.output.reset_buffers();
                            retry = true;
                        }
                    },
                    Ok(_) => {
                        // Nothing changed on this screen.
                        screen.dirty = false;
                        unchanged = true;
                    }
                    Err(err) => {
                        tracing::warn!(screen = screen.name, ?err, "rendering failed");
                        screen.dirty = false;
                    }
                }
            }
            if state.has_copies() {
                state.serve_copies(Some(renderer));
            }
        }
        if unchanged {
            // Apps may still want frames.
            state.send_frames();
        }
        if stats_since.elapsed() >= Duration::from_secs(10) {
            if !draw_ms.is_empty() {
                draw_ms.sort_by(f64::total_cmp);
                let median = draw_ms[draw_ms.len() / 2];
                let max = draw_ms[draw_ms.len() - 1];
                let frames = draw_ms.len();
                tracing::info!(frames, median, max, "frame draw time (ms)");
                draw_ms.clear();
            }
            stats_since = Instant::now();
        }
        state.needs_redraw = retry
            || state.is_animating()
            || screens.borrow().iter().any(|s| s.dirty && s.connected);
        if retry {
            std::thread::sleep(Duration::from_millis(8));
        }
        state.dispatch(&mut display);
    }
    state.stop_session();
    tracing::info!("meniscus stopped");
    state.stop_greeter();
    state.greeter_result()?;
    Ok(())
}

/// A monitor being driven.
struct Screen {
    /// Its output's name (the first monitor's is the session's first output).
    name: String,
    connector: connector::Handle,
    /// The mode it shows.
    mode: smithay::reexports::drm::control::Mode,
    crtc: crtc::Handle,
    scale: f64,
    output: Drm,
    /// A frame is queued and its vblank hasn't come yet.
    pending: bool,
    /// Something may have changed on it since its last frame.
    dirty: bool,
    failed_flips: u32,
    /// False once unplugged (only the first monitor is kept then).
    connected: bool,
}

/// A connected monitor: its connector and name, its preferred mode and
/// all its modes, its physical size (mm), maker and model, and the CRTCs
/// that can drive it.
struct Monitor {
    connector: connector::Handle,
    name: String,
    mode: smithay::reexports::drm::control::Mode,
    modes: Vec<smithay::reexports::drm::control::Mode>,
    size_mm: (u32, u32),
    make: String,
    model: String,
    crtcs: Vec<crtc::Handle>,
}

/// A DRM mode as settings.toml and outputs.json spell it.
fn mode_name(m: &smithay::reexports::drm::control::Mode) -> settings::Mode {
    let (w, h) = m.size();
    let flags = m.flags();
    settings::Mode::from_timings(
        (w as u32, h as u32),
        m.clock(),
        m.hsync().2 as u32,
        m.vsync().2 as u32,
        flags.contains(ModeFlags::INTERLACE),
        flags.contains(ModeFlags::DBLSCAN),
    )
}

/// The mode the settings ask `monitor` to show, else its preferred one.
fn wanted_mode(
    monitor: &Monitor,
    display: &settings::Display,
) -> smithay::reexports::drm::control::Mode {
    let Some(want) = display.mode else {
        return monitor.mode;
    };
    match monitor.modes.iter().find(|m| mode_name(m) == want) {
        Some(m) => *m,
        None => {
            tracing::warn!(
                monitor = monitor.name,
                mode = %want,
                "the settings ask for a mode this monitor doesn't have; using its preferred one"
            );
            monitor.mode
        }
    }
}

/// The scale the settings give `monitor` showing `mode`, else one that
/// suits its pixel density.
fn wanted_scale(
    monitor: &Monitor,
    mode: &smithay::reexports::drm::control::Mode,
    display: &settings::Display,
) -> f64 {
    display
        .scale
        .unwrap_or_else(|| pick_scale(mode.size().0 as u32, monitor.size_mm.0))
}

/// A connector's EDID, if it has one.
fn read_edid(drm: &DrmDevice, handle: connector::Handle) -> Option<Vec<u8>> {
    let props = drm.get_properties(handle).ok()?;
    let (ids, values) = props.as_props_and_values();
    ids.iter().zip(values).find_map(|(id, value)| {
        let info = drm.get_property(*id).ok()?;
        if info.name().to_str().ok()? != "EDID" || *value == 0 {
            return None;
        }
        drm.get_property_blob(*value).ok()
    })
}

/// Apply the input settings to one device: touchpads get the touchpad
/// settings, anything else that points gets the mouse settings.
fn device_added(
    state: &mut MeniscusState,
    devices: &RefCell<Vec<InputDevice>>,
    mut device: InputDevice,
) {
    tracing::info!(name = device.name(), "input device");
    configure_device(&mut device, &state.settings);
    if device.has_capability(DeviceCapability::Keyboard) {
        state.greeter_keyboard_ready();
    }
    devices.borrow_mut().push(device);
}

fn configure_device(device: &mut InputDevice, settings: &Settings) {
    let touchpad = device.config_tap_finger_count() > 0;
    if touchpad {
        let _ = device.config_tap_set_enabled(settings.touchpad.tap_to_click);
        if device.config_dwt_is_available() {
            let _ = device.config_dwt_set_enabled(settings.touchpad.disable_while_typing);
        }
    }
    let (natural, speed) = if touchpad {
        (settings.touchpad.natural_scroll, settings.touchpad.speed)
    } else {
        (settings.mouse.natural_scroll, settings.mouse.speed)
    };
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(natural);
    }
    if device.config_accel_is_available() {
        let _ = device.config_accel_set_speed(speed);
    }
}

/// Every connected monitor, built-in ones (eDP, LVDS, DSI) first.
fn connected_monitors(drm: &DrmDevice) -> Result<Vec<Monitor>, Box<dyn std::error::Error>> {
    let resources = drm.resource_handles()?;
    let mut out = Vec::new();
    for &handle in resources.connectors() {
        let info = drm.get_connector(handle, false)?;
        if info.state() != connector::State::Connected {
            continue;
        }
        let Some(mode) = info
            .modes()
            .iter()
            .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| info.modes().first())
            .copied()
        else {
            continue;
        };
        let crtcs = info
            .encoders()
            .iter()
            .filter_map(|e| drm.get_encoder(*e).ok())
            .flat_map(|e| resources.filter_crtcs(e.possible_crtcs()))
            .collect();
        let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
        let (make, model) = read_edid(drm, handle)
            .map(|edid| edid_names(&edid))
            .unwrap_or((None, None));
        let built_in = is_built_in(&name);
        out.push(Monitor {
            connector: handle,
            make: make.unwrap_or_else(|| "Unknown".into()),
            model: model.unwrap_or_else(|| {
                if built_in {
                    "Built-in".into()
                } else {
                    name.clone()
                }
            }),
            name,
            mode,
            modes: info.modes().to_vec(),
            size_mm: info.size().unwrap_or((0, 0)),
            crtcs,
        });
    }
    out.sort_by_key(|m| !is_built_in(&m.name));
    Ok(out)
}

/// The laptop's own panel, not a plugged-in monitor.
fn is_built_in(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"]
        .iter()
        .any(|p| connector.starts_with(&format!("{p}-")))
}

/// Light up `monitor` and add it to the desk. The first screen is the
/// session's first output; later ones are new monitors to its right.
fn connect_screen(
    state: &mut MeniscusState,
    manager: &mut Manager,
    renderer: &mut GlesRenderer,
    screens: &mut Vec<Screen>,
    monitor: &Monitor,
) {
    // A monitor coming back replaces its old entry (and is the first page
    // again if it was).
    let first_name = state.output.name();
    let old = screens
        .iter()
        .position(|s| s.connector == monitor.connector);
    let first = screens.is_empty() || old.is_some_and(|i| screens[i].name == first_name);
    if let Some(i) = old {
        screens.remove(i);
    }
    let display = state.settings.display(&monitor.name);
    if !display.is_enabled() {
        if !first {
            tracing::info!(monitor = monitor.name, "turned off in the settings");
            return;
        }
        // The first page holds the ring, notifications and lock screen.
        tracing::warn!(
            monitor = monitor.name,
            "the settings turn off the first monitor; it stays on"
        );
    }
    let Some(crtc) = monitor
        .crtcs
        .iter()
        .copied()
        .find(|c| !screens.iter().any(|s| s.crtc == *c))
    else {
        tracing::warn!(monitor = monitor.name, "no free display controller for it");
        return;
    };
    // The settings' mode, and if the monitor won't show it, its own.
    let wanted = wanted_mode(monitor, &display);
    let mut tries = vec![wanted];
    if wanted != monitor.mode {
        tries.push(monitor.mode);
    }
    let mut lit = None;
    for mode in tries {
        let (w, h) = mode.size();
        let scale = wanted_scale(monitor, &mode, &display);
        let size = (w as i32, h as i32);
        let output = if first {
            state.set_output_mode(size, scale);
            state.output.clone()
        } else {
            state.add_monitor(&monitor.name, size, scale)
        };
        tracing::info!(
            monitor = monitor.name,
            output = output.name(),
            w,
            h,
            scale,
            "monitor"
        );
        let result = manager.initialize_output::<GlesRenderer, MeniscusElement>(
            crtc,
            mode,
            &[monitor.connector],
            &output,
            None,
            renderer,
            &DrmOutputRenderElements::default(),
        );
        let failed = result.is_err();
        lit = Some((result, mode, scale, output));
        if !failed {
            break;
        }
        if mode != monitor.mode {
            tracing::warn!(
                monitor = monitor.name,
                mode = %mode_name(&mode),
                "the monitor won't show the settings' mode; trying its own"
            );
        }
    }
    let Some((lit, mode, scale, output)) = lit else {
        return;
    };
    match lit {
        Ok(drm_output) => {
            screens.push(Screen {
                name: output.name(),
                connector: monitor.connector,
                mode,
                crtc,
                scale,
                output: drm_output,
                pending: false,
                dirty: true,
                failed_flips: 0,
                connected: true,
            });
            state.needs_redraw = true;
        }
        Err(err) => {
            tracing::warn!(
                monitor = monitor.name,
                ?err,
                "could not light up the monitor"
            );
            if !first {
                state.remove_monitor(&output.name());
            }
        }
    }
}

/// Monitors were plugged in or out: follow.
fn rescan(
    state: &mut MeniscusState,
    manager: &mut Manager,
    renderer: &mut GlesRenderer,
    screens: &mut Vec<Screen>,
) {
    let monitors = match connected_monitors(manager.device()) {
        Ok(m) => m,
        Err(err) => {
            tracing::warn!(?err, "could not list the monitors");
            return;
        }
    };
    let first = state.output.name();
    screens.retain_mut(|s| {
        let still = monitors.iter().any(|m| m.connector == s.connector);
        if still {
            s.connected = true;
            return true;
        }
        if s.name == first {
            // Its page stays (the ring and notifications live there); its
            // drops can be dragged off once it's back, or another monitor
            // shows them when plugged in.
            if s.connected {
                tracing::warn!(screen = s.name, "the first monitor went away");
            }
            s.connected = false;
            return true;
        }
        state.remove_monitor(&s.name);
        false
    });
    for monitor in &monitors {
        let known = screens
            .iter()
            .any(|s| s.connector == monitor.connector && s.connected);
        if !known {
            connect_screen(state, manager, renderer, screens, monitor);
        }
    }
    report_outputs(state, &monitors, screens);
}

/// The monitor settings changed: turn monitors off and on, and change
/// their modes and scales.
fn reconfigure(
    state: &mut MeniscusState,
    manager: &mut Manager,
    renderer: &mut GlesRenderer,
    screens: &mut Vec<Screen>,
) {
    let monitors = match connected_monitors(manager.device()) {
        Ok(m) => m,
        Err(err) => {
            tracing::warn!(?err, "could not list the monitors");
            return;
        }
    };
    let first = state.output.name();
    screens.retain_mut(|s| {
        let Some(monitor) = monitors.iter().find(|m| m.connector == s.connector) else {
            return true;
        };
        if s.name == first || !s.connected || state.settings.display(&monitor.name).is_enabled() {
            return true;
        }
        tracing::info!(monitor = monitor.name, "turned off in the settings");
        if let Err(err) = s.output.with_compositor(|c| c.clear()) {
            tracing::warn!(
                ?err,
                monitor = monitor.name,
                "could not turn the monitor off"
            );
        }
        state.remove_monitor(&s.name);
        false
    });
    for monitor in &monitors {
        let display = state.settings.display(&monitor.name);
        let Some(screen) = screens
            .iter_mut()
            .find(|s| s.connector == monitor.connector && s.connected)
        else {
            if display.is_enabled() {
                connect_screen(state, manager, renderer, screens, monitor);
            }
            continue;
        };
        let mode = wanted_mode(monitor, &display);
        let scale = wanted_scale(monitor, &mode, &display);
        if mode == screen.mode && scale == screen.scale {
            continue;
        }
        if mode != screen.mode {
            if let Err(err) = screen.output.use_mode(
                mode,
                renderer,
                &DrmOutputRenderElements::<GlesRenderer, MeniscusElement>::default(),
            ) {
                tracing::warn!(?err, monitor = monitor.name, "could not change the mode");
                continue;
            }
            tracing::info!(monitor = monitor.name, mode = %mode_name(&mode), "mode changed");
            screen.mode = mode;
        }
        screen.scale = scale;
        screen.dirty = true;
        let (w, h) = mode.size();
        if screen.name == first {
            state.set_output_mode((w as i32, h as i32), scale);
        } else {
            state.add_monitor(&screen.name, (w as i32, h as i32), scale);
        }
    }
    report_outputs(state, &monitors, screens);
}

/// Tell the shell (and so outputs.json) about every connected monitor.
fn report_outputs(state: &mut MeniscusState, monitors: &[Monitor], screens: &[Screen]) {
    let list = monitors
        .iter()
        .map(|m| {
            let screen = screens
                .iter()
                .find(|s| s.connector == m.connector && s.connected);
            let display = state.settings.display(&m.name);
            let mode = screen.map_or_else(|| wanted_mode(m, &display), |s| s.mode);
            let mut modes: Vec<String> = Vec::new();
            for name in m.modes.iter().map(|m| mode_name(m).to_string()) {
                if !modes.contains(&name) {
                    modes.push(name);
                }
            }
            HardwareOutput {
                report: OutputReport {
                    name: m.name.clone(),
                    make: m.make.clone(),
                    model: m.model.clone(),
                    physical_mm: m.size_mm,
                    enabled: screen.is_some(),
                    current: mode_name(&mode).to_string(),
                    scale: screen.map_or_else(|| wanted_scale(m, &mode, &display), |s| s.scale),
                    position: display.position.unwrap_or((0, 0)),
                    modes,
                },
                output: screen.map(|s| s.name.clone()),
            }
        })
        .collect();
    state.set_hardware_outputs(list);
}

fn handle_input(state: &mut MeniscusState, event: InputEvent<LibinputInputBackend>) {
    match event {
        // Devices are configured where they are kept (see `configure_device`).
        InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. } => {}
        InputEvent::Keyboard { event } => {
            let pressed = event.state() == KeyState::Pressed;
            state.key(event.key_code(), pressed, event.time_msec());
        }
        InputEvent::PointerMotion { event } => {
            let raw = state.raw_pointer_location();
            let to = (raw.x + event.delta_x(), raw.y + event.delta_y());
            state.pointer_motion(to.into(), event.time_msec());
        }
        InputEvent::PointerMotionAbsolute { event } => {
            let page = state.desk.primary_size();
            let p =
                event.position_transformed((page.w.round() as i32, page.h.round() as i32).into());
            state.pointer_motion(p, event.time_msec());
        }
        InputEvent::PointerButton { event } => {
            let pressed = event.state() == ButtonState::Pressed;
            state.pointer_button(event.button_code(), pressed, event.time_msec());
        }
        InputEvent::PointerAxis { event } => {
            let source = event.source();
            let mut frame = AxisFrame::new(event.time_msec()).source(source);
            for axis in [Axis::Horizontal, Axis::Vertical] {
                frame = frame.relative_direction(axis, event.relative_direction(axis));
                // A touchpad reports lifted fingers as a zero scroll: apps
                // need the stop (Firefox's touchpad scrolling hangs without it).
                if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                    frame = frame.stop(axis);
                } else if let Some(amount) = event.amount(axis) {
                    frame = frame.value(axis, amount);
                    if let Some(v120) = event.amount_v120(axis) {
                        frame = frame.v120(axis, v120 as i32);
                    }
                } else if let Some(v120) = event.amount_v120(axis) {
                    frame = frame
                        .value(axis, v120 / 120.0 * 15.0)
                        .v120(axis, v120 as i32);
                }
            }
            state.pointer_axis(frame);
        }
        _ => {}
    }
}

/// Whether `path` looks like it could be a DRM device (for messages).
#[allow(dead_code)]
fn is_drm(path: &Path) -> bool {
    path.to_string_lossy().contains("/dri/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_follows_pixel_density() {
        // SAFETY of the test: MENISCUS_SCALE isn't set in the test environment.
        if std::env::var_os("MENISCUS_SCALE").is_some() {
            return;
        }
        assert_eq!(pick_scale(2560, 290), 2.0, "MacBook Air 13 (224 dpi)");
        assert_eq!(pick_scale(1920, 527), 1.0, "24 inch 1080p (92 dpi)");
        assert_eq!(pick_scale(3840, 597), 1.5, "27 inch 4K (163 dpi)");
        assert_eq!(pick_scale(1920, 0), 1.0, "unknown size");
    }

    #[test]
    fn the_built_in_panel_comes_first() {
        assert!(is_built_in("eDP-1"));
        assert!(is_built_in("LVDS-1"));
        assert!(is_built_in("DSI-1"));
        assert!(!is_built_in("DP-1"));
        assert!(!is_built_in("HDMI-A-1"));
        assert!(!is_built_in("eDPX-1"));
    }

    #[test]
    fn console_switch_keys() {
        assert_eq!(vt_for_keysym(0x1008_FE01), Some(1));
        assert_eq!(vt_for_keysym(0x1008_FE0C), Some(12));
        assert_eq!(vt_for_keysym(0x1008_FE0D), None);
        assert_eq!(vt_for_keysym(0x0061), None);
    }
}
