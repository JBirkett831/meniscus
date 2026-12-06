//! The real screen: meniscus as the login session, started from the login
//! screen.
//!
//! libseat (through logind) hands meniscus the screen and input devices and
//! takes them back on console switches and exit. The first GPU found by udev
//! drives the first connected monitor (DRM/KMS, GBM buffers, frames paced by
//! the monitor's vblank); libinput gives keyboard, touchpad and mouse.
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
        udev::{all_gpus, primary_gpu},
    },
    input::pointer::AxisFrame,
    reexports::{
        calloop::EventLoop,
        drm::control::{Device as ControlDevice, ModeTypeFlags, connector, crtc},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::Display,
    },
    utils::DeviceFd,
};

use crate::{
    cli::Args,
    model::bindings::{Bindings, Modifier},
    shell::{MeniscusState, drops::MeniscusElement, render::PAGE},
};

type Output =
    DrmOutput<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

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

    let Monitor {
        connector,
        crtc,
        mode,
        size_mm,
    } = pick_monitor(&drm)?;
    let (w, h) = mode.size();
    let scale = pick_scale(w as u32, size_mm.0);
    tracing::info!(?connector, w, h, scale, "monitor");

    let render_formats = renderer
        .borrow_mut()
        .egl_context()
        .dmabuf_render_formats()
        .clone();
    let mut manager = DrmOutputManager::new(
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

    let mut state = MeniscusState::new(
        &mut event_loop,
        &mut display,
        Bindings::new(Modifier::Super),
        (w as i32, h as i32),
        true,
    )?;
    state.set_output_mode((w as i32, h as i32), scale);
    state.draw_cursor = true;
    state.use_memory_file(crate::shell::memory::default_path());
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

    let output: Rc<RefCell<Output>> = Rc::new(RefCell::new(
        manager
            .initialize_output::<GlesRenderer, MeniscusElement>(
                crtc,
                mode,
                &[connector],
                &state.output,
                None,
                &mut renderer.borrow_mut(),
                &DrmOutputRenderElements::default(),
            )
            .map_err(|e| format!("could not light up the monitor: {e:?}"))?,
    ));
    let manager = Rc::new(RefCell::new(manager));
    let frame_pending = Rc::new(RefCell::new(false));
    let active = Rc::new(RefCell::new(true));
    let mut failed_flips: u32 = 0;
    // Time to draw each shown frame (CPU side, with the GL calls), logged
    // every 10 s while drawing: the spec's frame-time check on the hardware.
    let mut draw_ms: Vec<f64> = Vec::new();
    let mut stats_since = Instant::now();

    // Vblank: the last frame is on screen, so another may be drawn.
    {
        let output = output.clone();
        let pending = frame_pending.clone();
        event_loop
            .handle()
            .insert_source(drm_notifier, move |event, _, state| match event {
                DrmEvent::VBlank(_) => {
                    if let Err(err) = output.borrow_mut().frame_submitted() {
                        tracing::warn!(?err, "frame not submitted");
                    }
                    *pending.borrow_mut() = false;
                    state.send_frames();
                }
                DrmEvent::Error(err) => tracing::warn!(?err, "DRM error"),
            })?;
    }

    // Input.
    let mut libinput = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    libinput
        .udev_assign_seat(&seat)
        .map_err(|()| "libinput could not use the seat")?;
    let input = LibinputInputBackend::new(libinput.clone());
    event_loop
        .handle()
        .insert_source(input, |event, _, state| handle_input(state, event))?;

    if args.session {
        state.start_session(false);
    }
    if !args.startup.is_empty() {
        state.spawn(&args.startup);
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
                    output.borrow().reset_buffers();
                    *active.borrow_mut() = true;
                    state.needs_redraw = true;
                }
            }
        }
        state.dispatch(&mut display);
        if !state.running {
            break;
        }
        let ready = *active.borrow() && !*frame_pending.borrow();
        if !ready || !state.needs_redraw {
            continue;
        }
        let mut shown = true;
        let started = Instant::now();
        {
            // The renderer is borrowed only for drawing: apps' buffers are
            // imported through it while the display is dispatched below.
            let mut guard = renderer.borrow_mut();
            let renderer: &mut GlesRenderer = &mut guard;
            let elements = state.render_elements(renderer, scale);
            let result =
                output
                    .borrow_mut()
                    .render_frame(renderer, &elements, PAGE, FrameFlags::DEFAULT);
            match result {
                Ok(frame) if !frame.is_empty => {
                    // Bind first: a borrow in the match scrutinee would live
                    // through the arms, and the error arm borrows again.
                    let queued = output.borrow_mut().queue_frame(());
                    match queued {
                        Ok(()) => {
                            if failed_flips > 0 {
                                tracing::info!(failed_flips, "the screen took a frame again");
                                failed_flips = 0;
                            }
                            *frame_pending.borrow_mut() = true;
                            draw_ms.push(started.elapsed().as_secs_f64() * 1000.0);
                        }
                        Err(err) => {
                            // Usually "busy" just after the monitor is lit up
                            // (Apple's display controller takes a moment). The
                            // frame is lost: redraw all of it shortly.
                            if failed_flips == 0 {
                                tracing::warn!(?err, "could not show the frame; retrying");
                            }
                            failed_flips += 1;
                            output.borrow_mut().reset_buffers();
                            shown = false;
                        }
                    }
                }
                Ok(_) => {
                    // Nothing changed on screen; apps may still want frames.
                    state.send_frames();
                }
                Err(err) => tracing::warn!(?err, "rendering failed"),
            }
            if state.has_copies() {
                state.serve_copies(Some(renderer));
            }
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
        state.needs_redraw = !shown || state.is_animating();
        if !shown {
            std::thread::sleep(Duration::from_millis(8));
        }
        state.dispatch(&mut display);
    }
    state.stop_session();
    tracing::info!("meniscus stopped");
    Ok(())
}

/// A connected monitor: its connector, a CRTC to drive it, its preferred
/// mode and its physical size (mm).
struct Monitor {
    connector: connector::Handle,
    crtc: crtc::Handle,
    mode: smithay::reexports::drm::control::Mode,
    size_mm: (u32, u32),
}

/// The first connected monitor.
fn pick_monitor(drm: &DrmDevice) -> Result<Monitor, Box<dyn std::error::Error>> {
    let resources = drm.resource_handles()?;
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
        let crtc = info
            .encoders()
            .iter()
            .filter_map(|e| drm.get_encoder(*e).ok())
            .flat_map(|e| resources.filter_crtcs(e.possible_crtcs()))
            .next();
        if let Some(crtc) = crtc {
            return Ok(Monitor {
                connector: handle,
                crtc,
                mode,
                size_mm: info.size().unwrap_or((0, 0)),
            });
        }
    }
    Err("no connected monitor".into())
}

fn handle_input(state: &mut MeniscusState, event: InputEvent<LibinputInputBackend>) {
    match event {
        InputEvent::DeviceAdded { mut device } => {
            // Touchpads: tap to click, and scroll like a Mac.
            if device.config_tap_finger_count() > 0 {
                let _ = device.config_tap_set_enabled(true);
            }
            if device.config_scroll_has_natural_scroll() {
                let _ = device.config_scroll_set_natural_scroll_enabled(true);
            }
        }
        InputEvent::DeviceRemoved { .. } => {}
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
            let page = state.page.size();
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
                if let Some(amount) = event.amount(axis) {
                    frame = frame.value(axis, amount);
                    if let Some(v120) = event.amount_v120(axis) {
                        frame = frame.v120(axis, v120 as i32);
                    }
                } else if let Some(v120) = event.amount_v120(axis) {
                    frame = frame
                        .value(axis, v120 / 120.0 * 15.0)
                        .v120(axis, v120 as i32);
                } else if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                    frame = frame.stop(axis);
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
    fn console_switch_keys() {
        assert_eq!(vt_for_keysym(0x1008_FE01), Some(1));
        assert_eq!(vt_for_keysym(0x1008_FE0C), Some(12));
        assert_eq!(vt_for_keysym(0x1008_FE0D), None);
        assert_eq!(vt_for_keysym(0x0061), None);
    }
}
