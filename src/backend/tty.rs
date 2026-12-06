//! The real screen: meniscus as the login session, started from a text
//! console or a login manager.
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
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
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
        udev::primary_gpu,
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

pub fn run(args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop = EventLoop::<MeniscusState>::try_new()?;
    let mut display = Display::<MeniscusState>::new()?;

    // The session: the right to use the screen and input devices.
    let (mut session, session_notifier) = LibSeatSession::new().map_err(|err| {
        format!(
            "could not get the screen and input devices from the login session ({err}). \
             Run meniscus from a text console you logged in on (Ctrl+Alt+F3), not from \
             a terminal inside another desktop or over ssh. libseat's own reasons are \
             in the log."
        )
    })?;
    let seat = session.seat();
    tracing::info!(seat, "session");

    // The GPU and the monitor on it.
    let gpu = primary_gpu(&seat)?
        .or_else(|| {
            smithay::backend::udev::all_gpus(&seat)
                .ok()?
                .into_iter()
                .next()
        })
        .ok_or("no GPU found")?;
    tracing::info!(?gpu, "using GPU");
    let fd = session.open(
        &gpu,
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
    )?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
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

    // Console switches: hand the devices back and take them again.
    {
        let manager = manager.clone();
        let output = output.clone();
        let active = active.clone();
        let mut libinput = libinput.clone();
        event_loop.handle().insert_source(
            session_notifier,
            move |event, _, state| match event {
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
            },
        )?;
    }

    if args.session {
        state.start_session(false);
    }
    if !args.startup.is_empty() {
        state.spawn(&args.startup);
    }

    while state.running {
        event_loop.dispatch(Some(Duration::from_millis(16)), &mut state)?;
        state.dispatch(&mut display);
        if !state.running {
            break;
        }
        let ready = *active.borrow() && !*frame_pending.borrow();
        if !ready || !state.needs_redraw {
            continue;
        }
        let mut guard = renderer.borrow_mut();
        let renderer: &mut GlesRenderer = &mut guard;
        let elements = state.render_elements(renderer, scale);
        let result =
            output
                .borrow_mut()
                .render_frame(renderer, &elements, PAGE, FrameFlags::DEFAULT);
        match result {
            Ok(frame) if !frame.is_empty => match output.borrow_mut().queue_frame(()) {
                Ok(()) => *frame_pending.borrow_mut() = true,
                Err(err) => tracing::warn!(?err, "could not show the frame"),
            },
            Ok(_) => {
                // Nothing changed on screen; apps may still want frames.
                state.send_frames();
            }
            Err(err) => tracing::warn!(?err, "rendering failed"),
        }
        if state.has_copies() {
            state.serve_copies(Some(renderer));
        }
        state.needs_redraw = state.is_animating();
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
