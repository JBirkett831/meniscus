//! Running as a window inside another desktop (Plasma). Safe for testing:
//! closing the window ends meniscus and nothing else changes.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use smithay::{
    backend::{
        egl::EGLDevice,
        input::{
            AbsolutePositionEvent, Axis, AxisSource, Event, InputEvent, KeyState, KeyboardKeyEvent,
            PointerAxisEvent, PointerButtonEvent,
        },
        renderer::{ImportDma, damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent, WinitInput},
    },
    input::pointer::AxisFrame,
    reexports::{
        calloop::EventLoop,
        wayland_server::Display,
        winit::{dpi::LogicalSize, window::Window as WinitWindow},
    },
    utils::Transform,
    wayland::dmabuf::DmabufFeedbackBuilder,
};

use crate::{
    cli::Args,
    model::bindings::{Bindings, Modifier},
    shell::{MeniscusState, render::PAGE},
};

pub fn run(args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop = EventLoop::<MeniscusState>::try_new()?;
    let mut display = Display::<MeniscusState>::new()?;

    let attributes = WinitWindow::default_attributes()
        .with_title("meniscus")
        .with_inner_size(LogicalSize::new(1600.0, 1000.0));
    let (backend, winit_loop) = winit::init_from_attributes::<GlesRenderer>(attributes)?;
    // Shared so the dmabuf importer (below) can reach the renderer too.
    let backend = Rc::new(RefCell::new(backend));

    let scale = backend.borrow().window().scale_factor();
    let physical = backend.borrow().window_size();
    // Inside Plasma, meniscus uses Alt: Plasma keeps Super for itself.
    let bindings = Bindings::new(Modifier::Alt);
    let mut state = MeniscusState::new(
        &mut event_loop,
        &mut display,
        bindings,
        (physical.w, physical.h),
        true,
    )?;
    state.set_output_mode((physical.w, physical.h), scale);
    enable_dmabuf(&mut state, &display, &backend);
    // Rebuilt whenever the window changes size or scale. GL draws bottom-up,
    // hence the flip; apps are never told about it.
    let mut damage: Option<((i32, i32), f64, OutputDamageTracker)> = None;

    if let Some(name) = &state.socket_name {
        tracing::info!(socket = ?name, "apps can connect with WAYLAND_DISPLAY set to this");
    }

    // Draw only when the host desktop is ready for a new frame (winit's
    // Redraw follows its frame callbacks). Drawing earlier would block in the
    // buffer swap, and while the host hides our window (e.g. the screen is
    // locked) it would block forever and freeze every app inside meniscus.
    let host_ready = Rc::new(Cell::new(true));
    let mut redraw_requested = false;
    let mut first_frame = true;
    let ready = host_ready.clone();

    event_loop
        .handle()
        .insert_source(winit_loop, move |event, _, state| match event {
            WinitEvent::Resized { size, scale_factor } => {
                state.set_output_mode((size.w, size.h), scale_factor)
            }
            WinitEvent::Input(event) => handle_input(state, event),
            WinitEvent::Redraw => ready.set(true),
            WinitEvent::CloseRequested => state.quit(),
            WinitEvent::Focus(false) => {
                let time = state.now_ms();
                state.release_all_input(time);
            }
            WinitEvent::Focus(true) => {}
        })?;

    if !args.startup.is_empty() {
        state.spawn(&args.startup);
    }

    while state.running {
        event_loop.dispatch(Some(Duration::from_millis(16)), &mut state)?;
        state.dispatch(&mut display);
        if !state.running || !state.needs_redraw {
            continue;
        }
        if !host_ready.get() {
            if !redraw_requested {
                backend.borrow().window().request_redraw();
                redraw_requested = true;
            }
            continue;
        }
        host_ready.set(false);
        redraw_requested = false;

        // The backend is borrowed only inside this block: serving apps below
        // may import a GPU buffer, which needs the backend too.
        {
            let scale = state.output.current_scale().fractional_scale();
            let mut backend = backend.borrow_mut();
            let size = backend.window_size();
            let key = (size.w, size.h);
            if damage
                .as_ref()
                .is_none_or(|(k, s, _)| *k != key || *s != scale)
            {
                damage = Some((
                    key,
                    scale,
                    OutputDamageTracker::new(size, scale, Transform::Flipped180),
                ));
            }
            let Some((_, _, damage)) = damage.as_mut() else {
                unreachable!("set just above")
            };
            // Before the first frame there is no buffer to ask about (EGL logs an
            // error if we try); age 0 means "redraw everything".
            let age = if first_frame {
                0
            } else {
                backend.buffer_age().unwrap_or(0)
            };
            first_frame = false;
            let rendered = {
                let (renderer, mut framebuffer) = backend.bind()?;
                let elements = state.render_elements(renderer, scale);
                damage
                    .render_output(renderer, &mut framebuffer, age, &elements, PAGE)
                    .map(|r| r.damage.cloned())
            };
            match rendered {
                Ok(Some(rects)) => backend.submit(Some(&rects))?,
                Ok(None) => {}
                Err(err) => tracing::warn!(?err, "rendering failed"),
            }
        }
        state.send_frames();
        state.dispatch(&mut display);
    }
    tracing::info!("meniscus stopped");
    Ok(())
}

/// Let apps hand meniscus GPU buffers directly (linux-dmabuf). Without this,
/// apps that draw with the GPU (kitty, Firefox, VS Code) fail to start their
/// graphics. The feedback tells them which GPU meniscus renders on.
fn enable_dmabuf(
    state: &mut MeniscusState,
    display: &Display<MeniscusState>,
    backend: &Rc<RefCell<winit::WinitGraphicsBackend<GlesRenderer>>>,
) {
    let mut b = backend.borrow_mut();
    let formats = b.renderer().dmabuf_formats();
    let node = EGLDevice::device_for_display(b.renderer().egl_context().display())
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
            state
                .dmabuf_state
                .create_global_with_default_feedback::<MeniscusState>(&dh, &feedback);
        }
        None => {
            tracing::warn!("no GPU render node found; offering dmabuf without feedback");
            state
                .dmabuf_state
                .create_global::<MeniscusState>(&dh, formats);
        }
    }
    drop(b);
    let backend = backend.clone();
    state.dmabuf_importer = Some(Box::new(move |dmabuf| {
        backend
            .borrow_mut()
            .renderer()
            .import_dmabuf(dmabuf, None)
            .is_ok()
    }));
}

fn handle_input(state: &mut MeniscusState, event: InputEvent<WinitInput>) {
    match event {
        InputEvent::Keyboard { event } => {
            let pressed = event.state() == KeyState::Pressed;
            state.key(event.key_code(), pressed, event.time_msec());
        }
        InputEvent::PointerMotionAbsolute { event } => {
            let page = state.page.size();
            let pos =
                event.position_transformed((page.w.round() as i32, page.h.round() as i32).into());
            state.pointer_motion(pos, event.time_msec());
        }
        InputEvent::PointerButton { event } => {
            let pressed = event.state() == smithay::backend::input::ButtonState::Pressed;
            state.pointer_button(event.button_code(), pressed, event.time_msec());
        }
        InputEvent::PointerAxis { event } => {
            let source = event.source();
            let mut frame = AxisFrame::new(event.time_msec()).source(source);
            for axis in [Axis::Horizontal, Axis::Vertical] {
                let v120 = event.amount_v120(axis);
                let amount = event
                    .amount(axis)
                    .unwrap_or_else(|| v120.unwrap_or(0.0) * 15.0 / 120.0);
                if amount != 0.0 {
                    frame = frame.value(axis, amount);
                    if let Some(v120) = v120 {
                        frame = frame.v120(axis, v120 as i32);
                    }
                } else if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                    frame = frame.stop(axis);
                }
            }
            state.pointer_axis(frame);
        }
        _ => {}
    }
}
