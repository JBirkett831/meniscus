//! Drawing without a screen: renders a named scene on the GPU and saves it as
//! a PNG, or times many frames of it. Used to check how drops look and how
//! fast they draw, even when no display is available.

use std::{
    cell::RefCell,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            Bind, ExportMem, ImportDma, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    reexports::{calloop::EventLoop, wayland_server::Display},
    utils::{Rectangle, Transform},
};

use crate::{
    cli::Args,
    model::{
        Page, Point, Size, WindowId, WireKind,
        bindings::{Bindings, Modifier},
        drop::Drop,
        motion::{Look, Motion, MotionKind},
    },
    shell::{
        MeniscusState,
        drops::{BACKDROP_DENSITY, Backdrop, DropShaders, MeniscusElement},
        greeter::{self, GreeterOptions, GreeterPaths},
        render::PAGE,
    },
};

/// A GLES renderer on the first GPU found, with no window.
#[allow(unsafe_code)]
pub fn gpu_renderer() -> Result<GlesRenderer, Box<dyn std::error::Error>> {
    let device = EGLDevice::enumerate()?
        .find(|d| d.try_get_render_node().ok().flatten().is_some())
        .ok_or("no GPU render device found")?;
    // SAFETY: the device was just handed to us by EGL's own enumeration and
    // is moved into the display, which keeps it alive.
    let display = unsafe { EGLDisplay::new(device)? };
    let context = EGLContext::new(&display)?;
    // SAFETY: the context is brand new, owned by the renderer from here on,
    // and only ever used on this thread.
    Ok(unsafe { GlesRenderer::new(context)? })
}

/// A stand-in app: a drop and the grey of its "window".
pub struct FakeWindow {
    pub drop: Drop,
    pub grey: f32,
}

pub const SCENES: &[&str] = &[
    "one",
    "sizes",
    "spread",
    "puddle",
    "stack",
    "wires",
    "beads",
    "ring",
    "fall",
    "travel",
    "close",
    "away",
    "back",
    "wheel",
    "launch",
    "rise",
    "rise-small",
    // The login screen and the first-start setup (see `render_setup`).
    "login",
    "setup-name",
    "setup-typed",
    "setup-shake",
    "setup-wifi",
    "setup-join",
    "setup-live",
];

/// What links a scene's windows: wires between them (by index into the
/// window list) and which are put away as beads.
#[derive(Debug, Clone, Default)]
pub struct Links {
    pub wires: Vec<(usize, usize)>,
    /// Windows wired to the wheel.
    pub wheel: Vec<usize>,
    pub beads: Vec<usize>,
    /// The half-ring, open, with these app names and this filter typed.
    pub ring: Option<(Vec<&'static str>, &'static str)>,
    /// One window in motion (by index), drawn `at` ms into it. A closing
    /// window is drawn as its ghost.
    pub motion: Option<(usize, MotionKind)>,
    pub at: u64,
}

/// The wires and beads in a named scene.
pub fn scene_links(name: &str) -> Links {
    match name {
        // 0 and 3 are joined by a wire that passes under drop 1.
        "wires" => Links {
            wires: vec![(0, 1), (1, 2), (0, 3)],
            ..Links::default()
        },
        "fall" => Links {
            motion: Some((1, MotionKind::Fall)),
            ..Links::default()
        },
        "travel" => Links {
            wires: vec![(0, 1)],
            motion: Some((
                1,
                MotionKind::Travel {
                    from: Point::new(560.0, 520.0),
                },
            )),
            ..Links::default()
        },
        // Drop 1 grows out of a point inside drop 0, its wire growing to it
        // ("rise-small": into a small drop of a fixed-size window).
        "rise" | "rise-small" => Links {
            wires: vec![(0, 1)],
            motion: Some((
                1,
                MotionKind::Rise {
                    from: Point::new(700.0, 560.0),
                },
            )),
            ..Links::default()
        },
        "away" => Links {
            motion: Some((
                1,
                MotionKind::PutAway {
                    to: Point::new(1896.0, 1056.0),
                },
            )),
            ..Links::default()
        },
        "back" => Links {
            motion: Some((
                1,
                MotionKind::Restore {
                    from: Point::new(1896.0, 1056.0),
                },
            )),
            ..Links::default()
        },
        // 0 and 2 hang from the wheel; 1 is put away there too.
        "wheel" => Links {
            wires: vec![(0, 3)],
            wheel: vec![0, 1, 2],
            beads: vec![1],
            ..Links::default()
        },
        // Drop 1 just opened from the wheel: its bead is on the way.
        "launch" => Links {
            wheel: vec![0, 1],
            motion: Some((
                1,
                MotionKind::Launch {
                    from: Point::new(0.0, 1080.0),
                },
            )),
            ..Links::default()
        },
        "close" => Links {
            motion: Some((1, MotionKind::Close)),
            ..Links::default()
        },
        "ring" => Links {
            wires: vec![(0, 1)],
            ring: Some((
                vec![
                    "Blender",
                    "Discover",
                    "Dolphin",
                    "Element",
                    "Firefox",
                    "Gwenview",
                    "kitty",
                    "KCalc",
                    "Kate",
                    "Konsole",
                    "LibreOffice Calc",
                    "LibreOffice Writer",
                    "Okular",
                    "Spectacle",
                    "System Settings",
                ],
                "",
            )),
            ..Links::default()
        },
        // Drop 1 is put away on its wire to 0; 3 and 4 have no wire, so
        // their beads go to the corner.
        "beads" => Links {
            wires: vec![(0, 1), (0, 2)],
            beads: vec![1, 3, 4],
            ..Links::default()
        },
        // Ten wires among the ten drops (the frame-time budget includes them).
        "stack" => Links {
            wires: vec![
                (0, 1),
                (1, 7),
                (7, 2),
                (2, 6),
                (7, 3),
                (3, 8),
                (1, 4),
                (4, 5),
                (0, 9),
                (5, 7),
            ],
            ..Links::default()
        },
        _ => Links::default(),
    }
}

/// Named test scenes on a 1920 x 1080 page, bottom window first.
pub fn scene(name: &str, page: Size) -> Option<Vec<FakeWindow>> {
    let at = |x: f64, y: f64, w: f64, h: f64, grey: f32| FakeWindow {
        drop: Drop::new(Point::new(x, y), Size::new(w, h)),
        grey,
    };
    Some(match name {
        "one" => vec![at(960.0, 540.0, 560.0, 360.0, 0.82)],
        "sizes" => {
            let aspect = 1.6;
            let low = Drop::droplet_content(aspect).w;
            let mut x = 40.0;
            let mut out = Vec::new();
            for w in [low, 60.0, 140.0, 260.0, 420.0] {
                let d = Drop::new(Point::new(0.0, 540.0), Size::new(w, w / aspect));
                let half = d.outline_half(page).w;
                out.push(at(x + half, 540.0, w, w / aspect, 0.82));
                x += 2.0 * half + 40.0;
            }
            out
        }
        "spread" => {
            // 80% of the way from droplet to puddle: already spreading.
            let low = Drop::droplet_content(1.6).w;
            let high = Drop::puddle_content(1.6, page).w;
            let w = low + (high - low) * 0.8;
            vec![at(960.0, 540.0, w, w / 1.6, 0.82)]
        }
        "puddle" => vec![FakeWindow {
            drop: Drop::new(Point::new(960.0, 540.0), Drop::puddle_content(1.6, page)),
            grey: 0.82,
        }],
        "wires" | "wheel" => vec![
            at(380.0, 420.0, 420.0, 280.0, 0.80),
            at(980.0, 380.0, 460.0, 300.0, 0.86),
            at(1560.0, 700.0, 380.0, 240.0, 0.78),
            at(1500.0, 300.0, 240.0, 160.0, 0.82),
        ],
        "fall" | "travel" | "close" | "away" | "back" | "launch" | "rise" => vec![
            at(560.0, 520.0, 520.0, 330.0, 0.80),
            at(1300.0, 560.0, 560.0, 350.0, 0.72),
        ],
        "rise-small" => vec![
            at(560.0, 520.0, 520.0, 330.0, 0.80),
            at(1200.0, 560.0, 360.0, 360.0, 0.72),
        ],
        "ring" => vec![
            at(1100.0, 420.0, 640.0, 400.0, 0.84),
            at(1640.0, 820.0, 340.0, 220.0, 0.80),
        ],
        "beads" => vec![
            at(620.0, 460.0, 520.0, 330.0, 0.82),
            at(1300.0, 380.0, 400.0, 260.0, 0.86),
            at(860.0, 860.0, 300.0, 190.0, 0.78),
            at(1500.0, 800.0, 300.0, 200.0, 0.80),
            at(300.0, 300.0, 200.0, 140.0, 0.80),
        ],
        "stack" => vec![
            at(420.0, 330.0, 420.0, 280.0, 0.80),
            at(700.0, 520.0, 520.0, 330.0, 0.75),
            at(1250.0, 300.0, 300.0, 300.0, 0.85),
            at(1500.0, 650.0, 380.0, 240.0, 0.78),
            at(980.0, 760.0, 260.0, 180.0, 0.82),
            at(300.0, 820.0, 200.0, 140.0, 0.70),
            at(1700.0, 220.0, 90.0, 60.0, 0.80),
            at(1100.0, 470.0, 640.0, 400.0, 0.88),
            at(1600.0, 940.0, 40.0, 26.0, 0.80),
            at(160.0, 140.0, 150.0, 220.0, 0.76),
        ],
        _ => return None,
    })
}

/// The scene as a page: each window `i` is `WindowId(i + 1)`, in list order
/// (last on top), with its wires and beads.
pub fn scene_page(windows: &[FakeWindow], links: &Links, page: Size) -> Page {
    let mut model = Page::new(page);
    for (i, w) in windows.iter().enumerate() {
        model.place(WindowId(i as u64 + 1), w.drop);
    }
    for &(a, b) in &links.wires {
        model.link(
            WindowId(a as u64 + 1),
            WindowId(b as u64 + 1),
            WireKind::Manual,
        );
    }
    for &i in &links.wheel {
        model.link(WindowId::WHEEL, WindowId(i as u64 + 1), WireKind::Opened);
    }
    for &i in &links.beads {
        model.put_away(WindowId(i as u64 + 1));
    }
    model
}

/// What to draw for a scene, topmost first.
/// What lies on the scene's page under every drop: ripples and wires.
pub fn scene_page_elements(
    shaders: &DropShaders,
    windows: &[FakeWindow],
    links: &Links,
    page: Size,
    scale: f64,
) -> Vec<MeniscusElement> {
    let model = scene_page(windows, links, page);
    let mut out = Vec::new();
    if let Some((i, kind)) = links.motion
        && let Some(drop) = model.drop(WindowId(i as u64 + 1))
    {
        for ring in Motion::new(kind, 0).rings(drop, page, links.at) {
            out.push(MeniscusElement::Shader(shaders.ripple(&ring, scale)));
        }
    }
    let moving = links
        .motion
        .map(|(i, kind)| (WindowId(i as u64 + 1), Motion::new(kind, 0)));
    for mut path in model.wire_paths() {
        if let Some((id, m)) = moving
            && let Some(t) = m.wire_reach(links.at)
        {
            if path.b == id {
                path.curve = path.curve.piece(0.0, t);
            } else if path.a == id {
                path.curve = path.curve.piece(1.0 - t, 1.0);
            }
        }
        out.extend(
            shaders
                .wire(&path.curve, scale)
                .into_iter()
                .map(MeniscusElement::Shader),
        );
    }
    out
}

/// The scene's backdrop for the frosted glass.
pub fn scene_backdrop(
    renderer: &mut GlesRenderer,
    shaders: &DropShaders,
    windows: &[FakeWindow],
    links: &Links,
    page: Size,
) -> Result<Backdrop, Box<dyn std::error::Error>> {
    let small = scene_page_elements(shaders, windows, links, page, BACKDROP_DENSITY);
    Backdrop::draw(renderer, None, &small, page, BACKDROP_DENSITY, PAGE)
}

pub fn scene_elements(
    shaders: &DropShaders,
    windows: &[FakeWindow],
    links: &Links,
    page: Size,
    scale: f64,
    backdrop: &Backdrop,
) -> Vec<MeniscusElement> {
    let model = scene_page(windows, links, page);
    let mut out = Vec::new();
    for id in model.beads() {
        if let Some(at) = model.bead_position(id) {
            out.push(MeniscusElement::Shader(shaders.bead(at, 1.0, scale)));
            out.push(MeniscusElement::Frost(
                shaders.bead_frost(backdrop, at, 1.0, scale),
            ));
        }
    }
    let moving = links
        .motion
        .map(|(i, kind)| (WindowId(i as u64 + 1), Motion::new(kind, 0)));
    for id in model.windows_bottom_to_top().into_iter().rev() {
        let (Some(drop), Some(w)) = (model.drop(id), windows.get(id.0 as usize - 1)) else {
            continue;
        };
        let look = match moving {
            Some((m, motion)) if m == id => motion.look(drop, page, links.at),
            _ => Look::at_rest(drop),
        };
        let (shown, water) = (look.drop, look.water as f32);
        out.push(MeniscusElement::Shader(
            shaders.over(&shown, page, scale, water),
        ));
        if look.app > 0.0 {
            out.push(MeniscusElement::Shader(shaders.fake_app(
                &shown,
                page,
                scale,
                w.grey,
                look.app as f32,
            )));
        }
        out.push(MeniscusElement::Shader(
            shaders.under(&shown, page, scale, water),
        ));
        out.push(MeniscusElement::Frost(
            shaders.drop_frost(backdrop, &shown, page, scale, water),
        ));
    }
    out.extend(scene_page_elements(shaders, windows, links, page, scale));
    out
}

pub fn screenshot(
    scene_name: &str,
    scale: f64,
    at: u64,
    out: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(r) = login_scene(scene_name, scale, at, out) {
        return r;
    }
    let (w, h, pixels) = render_scene(scene_name, scale, at)?;
    write_png(out, w, h, &pixels)
}

/// The login screen and setup scenes; `None` for any other name.
fn login_scene(
    name: &str,
    scale: f64,
    at: u64,
    out: &Path,
) -> Option<Result<(), Box<dyn std::error::Error>>> {
    use crate::model::setup::protocol::Network;
    let net = |ssid: &str, secured: bool, signal: u8| Network {
        ssid: ssid.into(),
        secured,
        signal,
    };
    let networks = || {
        vec![
            net("Neighbour", true, 48),
            net("Home-5G", true, 92),
            net("Cafe Lumen", false, 70),
            net("Library", false, 31),
            net("BT-Hub-7F21", true, 22),
        ]
    };
    let setup = |keys: &str, online: bool, networks: Vec<Network>| {
        render_setup(keys, online, networks, out, scale, at).map_err(Into::into)
    };
    Some(match name {
        "login" => render_login(out, scale, ONE_PERSON),
        // The real login screen on a machine with nobody yet and no setup
        // helper running: it shows setup (the name drop) instead.
        "setup-live" => render_login(out, scale, NOBODY),
        "setup-name" => setup("", true, vec![]),
        "setup-typed" => setup("Ada Lovelace\nhunter2", true, vec![]),
        // An empty password: the password field shakes (`--at` ms in).
        "setup-shake" => setup("Ada Lovelace\n\n", true, vec![]),
        "setup-wifi" => setup("", false, networks()),
        "setup-join" => setup("{net0}sunflower", false, networks()),
        _ => return None,
    })
}

const ONE_PERSON: &str = "safyre:x:1000:1000:Safyre:/home/safyre:/bin/bash\n";
const NOBODY: &str = "root:x:0:0:root:/root:/bin/bash\n";

/// The login screen as the owner sees it on a fresh machine: `passwd`'s
/// people, the Safyre session, nothing typed. No greetd here: the drawing
/// doesn't need one.
fn render_login(out: &Path, scale: f64, passwd: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("meniscus-login-scene-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sessions"))?;
    std::fs::write(dir.join("passwd"), passwd)?;
    std::fs::write(dir.join("login.defs"), "UID_MIN 1000\nUID_MAX 60000\n")?;
    std::fs::write(
        dir.join("sessions/safyre.desktop"),
        "[Desktop Entry]\nName=Safyre\nExec=safyre-session\nType=Application\n",
    )?;
    let o = GreeterOptions {
        paths: GreeterPaths {
            passwd: dir.join("passwd"),
            login_defs: dir.join("login.defs"),
            session_dirs: vec![dir.join("sessions")],
            state: dir.join("state.toml"),
            regreet_state: dir.join("regreet.toml"),
            config: dir.join("greeter.toml"),
            wallpaper: GreeterPaths::system().wallpaper,
            setup_socket: dir.join("no-setup-helper"),
        },
        greetd_sock: dir.join("no-greetd"),
        ready: None,
        hardware: false,
    };
    let result = render_greeter(o, "", scale);
    let _ = std::fs::remove_dir_all(&dir);
    let (w, h, pixels) = result?;
    write_png(out, w, h, &pixels)
}

/// Render `scene` at `scale`; returns width, height and RGBA bytes (rows top
/// to bottom).
pub fn render_scene(
    scene_name: &str,
    scale: f64,
    at: u64,
) -> Result<(u32, u32, Vec<u8>), Box<dyn std::error::Error>> {
    let page = Size::new(1920.0, 1080.0);
    let windows = scene(scene_name, page)
        .ok_or_else(|| format!("unknown scene {scene_name}; try {SCENES:?}"))?;
    let links = Links {
        at,
        ..scene_links(scene_name)
    };
    render_windows(&windows, &links, scale)
}

/// Render fake windows on a 1920 x 1080 page at `scale`; returns width,
/// height and RGBA bytes (rows top to bottom).
pub fn render_windows(
    windows: &[FakeWindow],
    links: &Links,
    scale: f64,
) -> Result<(u32, u32, Vec<u8>), Box<dyn std::error::Error>> {
    let page = Size::new(1920.0, 1080.0);
    let mut renderer = gpu_renderer()?;
    let shaders = DropShaders::get(&mut renderer)?;
    let (w, h) = ((page.w * scale) as i32, (page.h * scale) as i32);
    let mut texture: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, (w, h).into())?;
    let mut elements = Vec::new();
    if let Some((names, filter)) = &links.ring {
        let open = crate::shell::launcher::OpenRing {
            ring: crate::model::ring::Ring {
                filter: filter.to_string(),
                ..Default::default()
            },
            apps: names
                .iter()
                .map(|n| crate::model::desktop::DesktopEntry {
                    id: format!("{n}.desktop"),
                    name: n.to_string(),
                    argv: vec![n.to_lowercase()],
                    try_exec: None,
                })
                .collect(),
        };
        let mut text = crate::shell::text::Text::load();
        elements.extend(crate::shell::launcher::ring_elements(
            &open,
            &shaders,
            &mut text,
            &mut renderer,
            page,
            scale,
        ));
    }
    if links.ring.is_none() {
        elements.push(MeniscusElement::Shader(shaders.resting_ring(page.h, scale)));
    }
    let backdrop = scene_backdrop(&mut renderer, &shaders, windows, links, page)?;
    elements.extend(scene_elements(
        &shaders, windows, links, page, scale, &backdrop,
    ));
    let mut damage = OutputDamageTracker::new((w, h), scale, Transform::Normal);
    let mut fb = renderer.bind(&mut texture)?;
    let result = damage.render_output(&mut renderer, &mut fb, 0, &elements, PAGE)?;
    result.sync.wait()?;
    let mapping =
        renderer.copy_framebuffer(&fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888)?;
    let pixels = renderer.map_texture(&mapping)?.to_vec();
    Ok((w as u32, h as u32, pixels))
}

/// Render `scene` `frames` times with full redraws; returns (median, p95) ms.
pub fn bench(
    scene_name: &str,
    frames: usize,
    at: u64,
    scale: f64,
) -> Result<(f64, f64), Box<dyn std::error::Error>> {
    let page = Size::new(1920.0, 1080.0);
    let px = (
        (1920.0 * scale).round() as i32,
        (1080.0 * scale).round() as i32,
    );
    let windows = scene(scene_name, page).ok_or("unknown scene")?;
    let links = Links {
        at,
        ..scene_links(scene_name)
    };
    let mut renderer = gpu_renderer()?;
    let shaders = DropShaders::get(&mut renderer)?;
    let mut texture: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, px.into())?;
    let mut times = Vec::with_capacity(frames);
    for _ in 0..frames.max(1) {
        // New elements each frame, so every frame is drawn in full.
        let backdrop = scene_backdrop(&mut renderer, &shaders, &windows, &links, page)?;
        let elements = scene_elements(&shaders, &windows, &links, page, scale, &backdrop);
        let mut damage = OutputDamageTracker::new(px, scale, Transform::Normal);
        let start = Instant::now();
        let mut fb = renderer.bind(&mut texture)?;
        let result = damage.render_output(&mut renderer, &mut fb, 0, &elements, PAGE)?;
        result.sync.wait()?;
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    let pick = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
    Ok((pick(0.5), pick(0.95)))
}

pub fn write_png(
    path: &Path,
    w: u32,
    h: u32,
    rgba: &[u8],
) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(rgba)?;
    Ok(())
}

/// Type `keys` on the login screen: `\n` (a newline, or a backslash and
/// `n` as a shell's "\n" gives it) is Enter.
fn greeter_keys(state: &mut MeniscusState, keys: &str) {
    use crate::model::greeter::flow::Key;
    let mut chars = keys.chars().peekable();
    while let Some(c) = chars.next() {
        let key = match c {
            '\n' => Key::Enter,
            '\\' if chars.peek() == Some(&'n') => {
                chars.next();
                Key::Enter
            }
            c => Key::Char(c),
        };
        state.greeter_key(key);
    }
}

/// Draw the login screen once, offscreen: greeter mode started with `o`,
/// `keys` typed (see `greeter_keys`), on a 1920 x 1080 page at `scale`.
/// Returns width, height and RGBA bytes (rows top to bottom).
pub fn render_greeter(
    o: GreeterOptions,
    keys: &str,
    scale: f64,
) -> Result<(u32, u32, Vec<u8>), Box<dyn std::error::Error>> {
    let (w, h) = ((1920.0 * scale) as i32, (1080.0 * scale) as i32);
    let mut renderer = gpu_renderer()?;
    let mut event_loop = EventLoop::<MeniscusState>::try_new()?;
    let mut display = Display::<MeniscusState>::new()?;
    let mut state = MeniscusState::new(
        &mut event_loop,
        &mut display,
        Bindings::new(Modifier::Alt),
        (w, h),
        false,
    )?;
    state.set_output_mode((w, h), scale);
    state.start_greeter(o)?;
    greeter_keys(&mut state, keys);
    // The wallpaper is read on its own thread, and setup (if it shows)
    // waits for its helper, then rises in.
    let deadline = Instant::now() + Duration::from_secs(3);
    let settled = |state: &MeniscusState| {
        let setup_waiting = state
            .greeter
            .as_ref()
            .and_then(|g| g.setup.as_ref())
            .is_some_and(|s| s.setup.stage == crate::model::setup::flow::Stage::Waiting);
        state.wallpaper.decoded() && !setup_waiting && !state.is_animating()
    };
    while !settled(&state) && Instant::now() < deadline {
        event_loop.dispatch(Some(Duration::from_millis(5)), &mut state)?;
    }
    let mut texture: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, (w, h).into())?;
    let elements = state.render_elements(&mut renderer, scale);
    let mut damage = OutputDamageTracker::new((w, h), scale, Transform::Normal);
    let mut fb = renderer.bind(&mut texture)?;
    let colour = state.page_colour();
    let result = damage.render_output(&mut renderer, &mut fb, 0, &elements, colour)?;
    result.sync.wait()?;
    let mapping =
        renderer.copy_framebuffer(&fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888)?;
    let pixels = renderer.map_texture(&mapping)?.to_vec();
    state.stop_greeter();
    Ok((w as u32, h as u32, pixels))
}

/// One step of a setup scene's script: see `render_setup`.
enum SetupStep {
    Key(crate::model::greeter::flow::Key),
    Click(crate::model::setup::flow::SetupTarget),
}

/// `keys` as steps: characters are typed, `\n` (or a backslash and `n`) is
/// Enter, `\t` Tab, and `{eye}`, `{finish}`, `{notnow}`, `{name}`,
/// `{password}` and `{netN}` click those things.
fn setup_steps(keys: &str) -> Result<Vec<SetupStep>, String> {
    use crate::model::greeter::flow::Key;
    use crate::model::setup::flow::{Field, SetupTarget};
    let mut steps = Vec::new();
    let mut chars = keys.chars().peekable();
    while let Some(c) = chars.next() {
        steps.push(match c {
            '\n' => SetupStep::Key(Key::Enter),
            '\t' => SetupStep::Key(Key::Tab),
            '\\' if chars.peek() == Some(&'n') => {
                chars.next();
                SetupStep::Key(Key::Enter)
            }
            '{' => {
                let word: String = chars.by_ref().take_while(|c| *c != '}').collect();
                SetupStep::Click(match word.as_str() {
                    "eye" => SetupTarget::Eye,
                    "finish" => SetupTarget::Finish,
                    "notnow" => SetupTarget::NotNow,
                    "name" => SetupTarget::Field(Field::Name),
                    "password" => SetupTarget::Field(Field::Password),
                    w => match w.strip_prefix("net").and_then(|n| n.parse().ok()) {
                        Some(i) => SetupTarget::Network(i),
                        None => return Err(format!("unknown setup click {{{w}}}")),
                    },
                })
            }
            c => SetupStep::Key(Key::Char(c)),
        });
    }
    Ok(steps)
}

/// Draw the first-start setup once, offscreen, to `out`. A stand-in helper
/// answers in-process (no socket): the machine is `online` or sees
/// `networks`, every Wi-Fi password is refused, and accounts are made. The
/// helper answers at 0 ms, `keys` (see `setup_steps`) are typed at 5 s, and
/// the picture is taken `at` ms after that, on a 1920 x 1080 page at
/// `scale`.
pub fn render_setup(
    keys: &str,
    online: bool,
    networks: Vec<crate::model::setup::protocol::Network>,
    out: &Path,
    scale: f64,
    at: u64,
) -> Result<(), String> {
    use crate::model::setup::{
        account_name,
        flow::{Setup, SetupEffect},
        protocol::{SetupRequest, SetupResponse},
    };
    const KEYS_AT: u64 = 5000;
    let steps = setup_steps(keys)?;
    let answer = |req: SetupRequest| match req {
        SetupRequest::Status => SetupResponse::Status { online },
        SetupRequest::WifiList => SetupResponse::Networks {
            list: networks.clone(),
        },
        SetupRequest::WifiJoin { .. } => SetupResponse::Refused {
            why: "wrong password".into(),
        },
        SetupRequest::CreateAccount { display, .. } => SetupResponse::Created {
            account: account_name(&display, |_| false),
        },
    };
    let run = |s: &mut Setup, mut fx: Vec<SetupEffect>, now: u64| {
        while let Some(e) = fx.pop() {
            if let SetupEffect::Send(req) = e {
                fx.extend(s.reply(answer(req), now));
            }
        }
    };
    let (mut s, fx) = Setup::new();
    run(&mut s, fx, 0);
    for step in steps {
        let fx = match step {
            SetupStep::Key(k) => s.key(k, KEYS_AT),
            SetupStep::Click(t) => s.click(t, KEYS_AT),
        };
        run(&mut s, fx, KEYS_AT);
    }

    let err = |e: Box<dyn std::error::Error>| e.to_string();
    let (w, h) = ((1920.0 * scale) as i32, (1080.0 * scale) as i32);
    let mut renderer = gpu_renderer().map_err(err)?;
    let mut event_loop = EventLoop::<MeniscusState>::try_new().map_err(|e| e.to_string())?;
    let mut display = Display::<MeniscusState>::new().map_err(|e| e.to_string())?;
    let mut state = MeniscusState::new(
        &mut event_loop,
        &mut display,
        Bindings::new(Modifier::Alt),
        (w, h),
        false,
    )
    .map_err(err)?;
    state.set_output_mode((w, h), scale);
    // The login screen's wallpaper, read on its own thread.
    state.set_wallpaper(GreeterPaths::system().wallpaper.to_str());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !state.wallpaper.decoded() && Instant::now() < deadline {
        event_loop
            .dispatch(Some(Duration::from_millis(5)), &mut state)
            .map_err(|e| e.to_string())?;
    }
    let page = Size::new(1920.0, 1080.0);
    let elements = state.setup_elements(&mut renderer, &s, page, scale, KEYS_AT + at)?;
    let gpu = |e: smithay::backend::renderer::gles::GlesError| format!("{e:?}");
    let mut texture: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (w, h).into())
        .map_err(gpu)?;
    let mut damage = OutputDamageTracker::new((w, h), scale, Transform::Normal);
    let mut fb = renderer.bind(&mut texture).map_err(gpu)?;
    let colour = state.page_colour();
    let result = damage
        .render_output(&mut renderer, &mut fb, 0, &elements, colour)
        .map_err(|e| format!("{e:?}"))?;
    result.sync.wait().map_err(|e| format!("{e:?}"))?;
    let mapping = renderer
        .copy_framebuffer(&fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888)
        .map_err(gpu)?;
    let pixels = renderer.map_texture(&mapping).map_err(gpu)?.to_vec();
    write_png(out, w as u32, h as u32, &pixels).map_err(err)
}

/// Run meniscus for real but without a window: apps can connect (and
/// `args.startup` is started), everything is drawn offscreen, and after
/// `args.shot_after` seconds the page is saved to `args.out` and meniscus
/// stops. This is how to look at real apps in drops without a screen.
///
/// With `--greeter` it is the login screen instead (no apps, no settings of
/// the user's), talking to the greetd at `$GREETD_SOCK`; for screenshots,
/// `MENISCUS_GREETER_KEYS` is typed on it at the start (see `greeter_keys`).
pub fn live(args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    let greetd_sock = if args.greeter {
        Some(greeter::greetd_sock()?)
    } else {
        None
    };
    let scale = args.scale;
    let (w, h) = ((1920.0 * scale) as i32, (1080.0 * scale) as i32);
    let renderer = Rc::new(RefCell::new(gpu_renderer()?));
    let mut event_loop = EventLoop::<MeniscusState>::try_new()?;
    let mut display = Display::<MeniscusState>::new()?;
    let mut state = MeniscusState::new(
        &mut event_loop,
        &mut display,
        Bindings::new(Modifier::Alt),
        (w, h),
        greetd_sock.is_none(),
    )?;
    state.set_output_mode((w, h), scale);
    if let Some(greetd_sock) = greetd_sock {
        state.start_greeter(GreeterOptions {
            paths: GreeterPaths::system(),
            greetd_sock,
            ready: args.ready.as_ref().map(Into::into),
            hardware: false,
        })?;
        // No keyboard to wait for here.
        state.greeter_keyboard_ready();
        if let Ok(keys) = std::env::var("MENISCUS_GREETER_KEYS") {
            greeter_keys(&mut state, &keys);
        }
    } else {
        state.watch_settings();
        // Apps started here can follow their drops as in a real session, unless
        // a real session is serving the socket (it is never taken over).
        let live_socket = crate::shell::motion_socket::default_path()
            .is_some_and(|p| std::os::unix::net::UnixStream::connect(p).is_ok());
        if live_socket {
            tracing::warn!("a session already serves the motion socket: not serving it");
        } else {
            state.serve_motion_default();
        }
    }
    // For checking how the hardware backend draws the pointer.
    state.draw_cursor = std::env::var_os("MENISCUS_DRAW_CURSOR").is_some();
    state.advertise_dmabuf(&display, &renderer.borrow());
    let importer = renderer.clone();
    state.dmabuf_importer = Some(Box::new(move |dmabuf| {
        importer.borrow_mut().import_dmabuf(dmabuf, None).is_ok()
    }));
    if let Some(name) = &state.socket_name {
        tracing::info!(socket = ?name, "apps can connect with WAYLAND_DISPLAY set to this");
    }
    if !args.startup.is_empty() && !args.greeter {
        let _ = state.spawn(&args.startup);
    }

    let mut texture: GlesTexture = renderer
        .borrow_mut()
        .create_buffer(Fourcc::Abgr8888, (w, h).into())?;
    let mut damage = OutputDamageTracker::new((w, h), scale, Transform::Normal);
    let deadline = Instant::now() + Duration::from_secs_f64(args.shot_after.unwrap_or(0.0));
    let mut last_frame = Instant::now();
    // For looking at a resized drop: MENISCUS_SHOT_NOTCHES=N resizes the
    // first drop by N scroll notches (negative shrinks) once it appears.
    let mut notches: Option<f64> = std::env::var("MENISCUS_SHOT_NOTCHES")
        .ok()
        .and_then(|v| v.parse().ok());
    loop {
        event_loop.dispatch(Some(Duration::from_millis(5)), &mut state)?;
        state.dispatch(&mut display);
        if let Some(n) = notches
            && let Some(id) = state.desk.focused()
        {
            state.desk.resize_by_notches(id, n);
            state.needs_redraw = true;
            notches = None;
        }
        let done = Instant::now() >= deadline || !state.running;
        // Pretend to be a 60 Hz screen.
        if (state.needs_redraw && last_frame.elapsed() >= Duration::from_millis(16)) || done {
            last_frame = Instant::now();
            let mut guard = renderer.borrow_mut();
            let r: &mut GlesRenderer = &mut guard;
            let mut fb = r.bind(&mut texture)?;
            let elements = state.render_elements(r, scale);
            let colour = state.page_colour();
            let result = damage.render_output(r, &mut fb, 0, &elements, colour)?;
            result.sync.wait()?;
            state.greeter_frame_shown();
            if done {
                let mapping =
                    r.copy_framebuffer(&fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888)?;
                let pixels = r.map_texture(&mapping)?.to_vec();
                write_png(Path::new(&args.out), w as u32, h as u32, &pixels)?;
                tracing::info!(out = %args.out, "saved");
                break;
            }
            drop(fb);
            if state.has_copies() {
                state.serve_copies(Some(r));
            }
            drop(guard);
            state.send_frames();
            state.dispatch(&mut display);
        }
    }
    // The login screen says how it ended when it ended by itself; the
    // picture being taken is a fine end too.
    let ended_itself = !state.running;
    state.stop_greeter();
    if ended_itself {
        state.greeter_result()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The `setup-live` scene without building the binary:
    /// `MENISCUS_SHOT=out.png cargo test --lib setup_live_picture -- --ignored`
    #[test]
    #[ignore = "needs a GPU; writes a picture"]
    fn setup_live_picture() {
        let out = std::env::var_os("MENISCUS_SHOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("meniscus-setup-live.png"));
        super::screenshot("setup-live", 1.0, 0, &out).unwrap();
    }
}
