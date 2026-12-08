//! Gadgets (app id `safyre-battery`) with real Wayland clients against a
//! headless meniscus: they open top-left, keep their size and are never wired.

mod common;

use common::{Client, eventually};
use meniscus::{
    backend::none::{Headless, Snapshot},
    model::{PLACE_GAP, Point, WindowId},
    shell::input::BTN_LEFT,
};
use wayland_client::Proxy;

const A: WindowId = WindowId(1);
const B: WindowId = WindowId(2);
const GADGET: &str = "safyre-battery";

const KEY_LEFTALT: u32 = 56 + 8;
const KEY_F: u32 = 33 + 8;
const KEY_M: u32 = 50 + 8;

fn alt_drag(meniscus: &Headless, id: WindowId, dx: f64, dy: f64) {
    let c = meniscus.snapshot().page.drop(id).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(c.x + dx / 2.0, c.y + dy / 2.0);
    meniscus.pointer_motion(c.x + dx, c.y + dy);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
}

/// A drop's outline bounds on the first page: origin and size.
fn bounds(snap: &Snapshot, id: WindowId) -> (Point, meniscus::model::Size) {
    snap.page.drop(id).unwrap().bounds(snap.page.size())
}

fn memory_file(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("meniscus-gadget-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("state").join("drops")
}

#[test]
fn a_gadget_opens_in_the_top_left() {
    let meniscus = Headless::start();
    let page = meniscus.snapshot().page.size();
    meniscus.pointer_motion(page.w / 2.0, page.h / 2.0);
    let mut client = Client::connect(&meniscus);
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let (origin, _) = bounds(&snap, A);
    assert!(origin.x <= PLACE_GAP + 1.0, "{origin:?}");
    assert!(origin.y <= PLACE_GAP + 1.0, "{origin:?}");
    assert!(snap.page.is_gadget(A));
}

#[test]
fn a_gadget_beside_a_drop_in_the_corner_takes_the_nearest_free_spot() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    alt_drag(&meniscus, A, -5000.0, -5000.0);
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    let (ao, asz) = bounds(&snap, A);
    let (go, gsz) = bounds(&snap, B);
    let apart = go.x + gsz.w <= ao.x
        || ao.x + asz.w <= go.x
        || go.y + gsz.h <= ao.y
        || ao.y + asz.h <= go.y;
    assert!(apart, "overlap: {ao:?} {asz:?} / {go:?} {gsz:?}");
    let page = snap.page.size();
    let c = snap.page.drop(B).unwrap().centre;
    let d = |x: f64, y: f64| (c.x - x).hypot(c.y - y);
    let corner = d(0.0, 0.0);
    for other in [d(page.w, 0.0), d(0.0, page.h), d(page.w, page.h)] {
        assert!(corner < other, "{c:?}");
    }
}

#[test]
fn a_gadget_keeps_its_size_but_not_its_place() {
    let path = memory_file("size");
    let meniscus = Headless::start();
    meniscus.use_memory_file(path);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let c = snap.page.drop(A).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.key(KEY_LEFTALT, true);
    for _ in 0..8 {
        meniscus.scroll(-15.0);
    }
    meniscus.key(KEY_LEFTALT, false);
    let grown = meniscus.snapshot().page.drop(A).unwrap().content.w;
    assert!(grown > 250.0, "{grown}");
    let page = meniscus.snapshot().page.size();
    let c = meniscus.snapshot().page.drop(A).unwrap().centre;
    alt_drag(&meniscus, A, page.w / 2.0 - c.x, page.h / 2.0 - c.y);
    let moved = meniscus.snapshot().page.drop(A).unwrap().centre;
    assert!(moved.x > page.w / 4.0, "{moved:?}");

    g.toplevel.destroy();
    g.xdg_surface.destroy();
    g.surface.destroy();
    client.roundtrip();
    eventually(&meniscus, |s| s.page.drop(A).is_none());

    let _again = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    let d = snap.page.drop(B).unwrap();
    assert!(
        (d.content.w - grown).abs() <= 1.0,
        "{} vs {grown}",
        d.content.w
    );
    let (origin, _) = bounds(&snap, B);
    assert!(
        origin.x <= PLACE_GAP + 1.0 && origin.y <= PLACE_GAP + 1.0,
        "{origin:?}"
    );
}

#[test]
fn a_gadget_gets_no_wire_from_its_opener() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let g = client.mapped_toplevel_with_app_id(GADGET);
    eventually(&meniscus, |s| s.page.drop(B).is_some());
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &g.surface);
    client.roundtrip();
    let snap = meniscus.snapshot();
    assert!(snap.page.signal().wires().is_empty());

    // Also when the activation comes before the window is shown.
    let late = client.unmapped_toplevel();
    late.toplevel.set_app_id(GADGET.into());
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &late.surface);
    client.attach_buffer(&late.surface, 200, 100);
    let snap = eventually(&meniscus, |s| s.page.drop(WindowId(3)).is_some());
    assert!(snap.page.signal().wires().is_empty());
}

#[test]
fn a_gadget_is_a_circle_even_as_a_puddle() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _g = client.mapped_toplevel_with_app_id_sized(GADGET, 200, 200);
    let snap = eventually(&meniscus, |s| s.page.focused() == Some(A));
    let before = snap.page.drop(A).unwrap().content.w;
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_F, true);
    meniscus.key(KEY_F, false);
    meniscus.key(KEY_LEFTALT, false);
    let snap = meniscus.snapshot();
    let d = snap.page.drop(A).unwrap();
    assert!(d.round);
    assert_eq!(d.exponent(snap.page.size()), 2.0);

    // A second Mod+F brings it back to its drop: a gadget never fills the page.
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_F, true);
    meniscus.key(KEY_F, false);
    meniscus.key(KEY_LEFTALT, false);
    let snap = meniscus.snapshot();
    assert!(!snap.page.is_full(A));
    let w = snap.page.drop(A).unwrap().content.w;
    assert!((w - before).abs() <= 1.0, "{w} vs {before}");
}

fn alt_m(meniscus: &Headless) {
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_M, true);
    meniscus.key(KEY_M, false);
    meniscus.key(KEY_LEFTALT, false);
}

fn gadget_drops(snap: &Snapshot) -> usize {
    snap.page
        .windows_bottom_to_top()
        .into_iter()
        .filter(|&id| snap.page.is_gadget(id))
        .count()
}

#[test]
fn a_second_gauge_closes_and_the_first_comes_forward() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _a = client.mapped_toplevel_with_app_id(GADGET);
    let _b = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.focused() == Some(B));
    let c = client.mapped_toplevel_with_app_id(GADGET);
    client.roundtrip();
    assert!(client.state.closed.contains(&c.toplevel.id()));
    let snap = eventually(&meniscus, |s| s.page.focused() == Some(A));
    assert_eq!(gadget_drops(&snap), 1);
    assert!(snap.page.drop(WindowId(3)).is_none());

    // The closed window going away later disturbs nothing.
    c.toplevel.destroy();
    c.xdg_surface.destroy();
    c.surface.destroy();
    client.roundtrip();
    let snap = meniscus.snapshot();
    assert!(snap.page.drop(A).is_some() && snap.page.drop(B).is_some());
    assert_eq!(snap.page.focused(), Some(A));
}

#[test]
fn a_second_gauge_brings_back_a_put_away_one() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _a = client.mapped_toplevel_with_app_id(GADGET);
    eventually(&meniscus, |s| s.page.focused() == Some(A));
    alt_m(&meniscus);
    eventually(&meniscus, |s| s.page.is_away(A));
    let c = client.mapped_toplevel_with_app_id(GADGET);
    client.roundtrip();
    assert!(client.state.closed.contains(&c.toplevel.id()));
    let snap = eventually(&meniscus, |s| !s.page.is_away(A));
    assert_eq!(snap.page.focused(), Some(A));
}

#[test]
fn a_plain_drag_moves_a_gadget() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let c = snap.page.drop(A).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(c.x + 100.0, c.y + 50.0);
    meniscus.pointer_motion(c.x + 200.0, c.y + 100.0);
    meniscus.pointer_button(BTN_LEFT, false);
    client.roundtrip();
    let snap = meniscus.snapshot();
    let m = snap.page.drop(A).unwrap().centre;
    assert!((m.x - c.x - 200.0).abs() <= 1.0 && (m.y - c.y - 100.0).abs() <= 1.0);
    assert!(snap.page.signal().wires().is_empty());
    assert!(
        client.state.buttons.is_empty(),
        "{:?}",
        client.state.buttons
    );

    // A second drag works too (the release left nothing behind).
    meniscus.pointer_motion(m.x, m.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(m.x - 50.0, m.y);
    meniscus.pointer_button(BTN_LEFT, false);
    let m2 = meniscus.snapshot().page.drop(A).unwrap().centre;
    assert!((m2.x - m.x + 50.0).abs() <= 1.0);
    client.roundtrip();
    assert!(client.state.buttons.is_empty());
}

#[test]
fn a_plain_press_on_a_normal_drop_still_goes_to_the_app() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let c = snap.page.drop(A).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    client.roundtrip();
    assert_eq!(client.state.buttons.len(), 2, "{:?}", client.state.buttons);
    let after = meniscus.snapshot().page.drop(A).unwrap().centre;
    assert!((after.x - c.x).abs() <= 1.0);
}

#[test]
fn a_gadget_only_takes_a_wheel_launch_that_is_its_own() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    // A launch for some other process, still waiting.
    meniscus.wheel_launch(4_000_000_000);
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    let _b = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(snap.page.signal().linked(WindowId::WHEEL, B));
    assert!(snap.page.signal().partners(A).next().is_none());
}

/// A fresh path for a motion socket.
fn motion_socket(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("meniscus-motion-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("sock")
}

/// Lines read from the motion socket until `want` matches one (or `wait` is up).
fn read_until(
    stream: &mut std::io::BufReader<std::os::unix::net::UnixStream>,
    wait: std::time::Duration,
    want: impl Fn(&[f64]) -> bool,
) -> Option<Vec<f64>> {
    use std::io::BufRead;
    let end = std::time::Instant::now() + wait;
    loop {
        let left = end.checked_duration_since(std::time::Instant::now())?;
        stream
            .get_ref()
            .set_read_timeout(Some(left.max(std::time::Duration::from_millis(1))))
            .unwrap();
        let mut line = String::new();
        match stream.read_line(&mut line) {
            Ok(0) | Err(_) => return None,
            Ok(_) => {
                let fields: Vec<f64> = line
                    .split_whitespace()
                    .map(|f| f.parse().unwrap())
                    .collect();
                assert_eq!(fields.len(), 5, "{line:?}");
                if want(&fields) {
                    return Some(fields);
                }
            }
        }
    }
}

fn plain_drag(meniscus: &Headless, from: Point, dx: f64, dy: f64) {
    meniscus.pointer_motion(from.x, from.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(from.x + dx / 2.0, from.y + dy / 2.0);
    meniscus.pointer_motion(from.x + dx, from.y + dy);
    meniscus.pointer_button(BTN_LEFT, false);
}

#[test]
fn a_gadget_hears_its_drop_move() {
    let path = motion_socket("hears");
    let meniscus = Headless::start();
    meniscus.serve_motion(path.clone());
    let stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    let mut stream = std::io::BufReader::new(stream);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let c = snap.page.drop(A).unwrap().centre;
    plain_drag(&meniscus, c, 100.0, 0.0);
    let line = read_until(&mut stream, std::time::Duration::from_secs(3), |f| {
        (f[2] - (c.x + 100.0)).abs() <= 1.0 && (f[3] - c.y).abs() <= 1.0
    });
    let line = line.expect("no line with the moved centre");
    assert_eq!(line[0], 0.0);
    assert!((line[3] - c.y).abs() <= 1.0, "{line:?}");
    assert!(line[4] > 0.0, "{line:?}");
}

#[test]
fn other_windows_are_never_reported() {
    let path = motion_socket("others");
    let meniscus = Headless::start();
    meniscus.serve_motion(path.clone());
    let stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    let mut stream = std::io::BufReader::new(stream);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    alt_drag(&meniscus, A, 150.0, 40.0);
    let line = read_until(&mut stream, std::time::Duration::from_millis(300), |_| true);
    assert_eq!(line, None);
}

#[test]
fn a_client_that_stops_reading_is_dropped() {
    let path = motion_socket("stops");
    let meniscus = Headless::start();
    meniscus.serve_motion(path.clone());
    let _stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let c = snap.page.drop(A).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.pointer_button(BTN_LEFT, true);
    for i in 0..2000 {
        let dx = if i % 2 == 0 { 60.0 } else { 0.0 };
        meniscus.pointer_motion(c.x + dx + (i % 7) as f64, c.y);
    }
    meniscus.pointer_button(BTN_LEFT, false);
    let started = std::time::Instant::now();
    let _ = meniscus.snapshot();
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn a_gadget_that_comes_back_gets_a_new_number() {
    let path = motion_socket("again");
    let meniscus = Headless::start();
    meniscus.serve_motion(path.clone());
    let stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    let mut stream = std::io::BufReader::new(stream);
    let mut client = Client::connect(&meniscus);
    let g = client.mapped_toplevel_with_app_id(GADGET);
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    let wait = std::time::Duration::from_secs(3);
    assert!(read_until(&mut stream, wait, |f| f[0] == 0.0).is_some());
    g.toplevel.destroy();
    g.xdg_surface.destroy();
    g.surface.destroy();
    client.roundtrip();
    eventually(&meniscus, |s| s.page.drop(A).is_none());
    let _again = client.mapped_toplevel_with_app_id(GADGET);
    eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(read_until(&mut stream, wait, |f| f[0] == 1.0).is_some());
}

#[test]
fn a_gadget_chooses_its_own_first_size() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _g = client.mapped_toplevel_with_app_id_sized(GADGET, 220, 220);
    assert_eq!(client.state.configure_sizes.first(), Some(&(0, 0)));
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let w = snap.page.drop(A).unwrap().content.w;
    assert!((w - 220.0).abs() <= 1.0, "content width {w}");

    // Control: any other app still gets a real size to start with.
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _o = client.mapped_toplevel_with_app_id_sized("other.app", 220, 220);
    let (w, h) = client.state.configure_sizes[0];
    assert!(w > 0 && h > 0, "first configure {w}x{h}");
}

#[test]
fn a_gadget_dragged_to_another_monitor_is_still_a_gadget() {
    const SECOND: &str = "DP-1";
    const X2: f64 = 1920.0;
    let path = motion_socket("monitors");
    let meniscus = Headless::start();
    meniscus.add_monitor(SECOND, 2560, 1440, 2.0);
    meniscus.serve_motion(path.clone());
    let stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    let mut stream = std::io::BufReader::new(stream);
    meniscus.pointer_motion(500.0, 500.0);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| s.desk.drop(A).is_some());
    let c = snap.desk.drop(A).unwrap().centre;
    // A plain drag over the edge onto the second monitor.
    plain_drag(&meniscus, c, X2 + 300.0 - c.x, 0.0);
    let snap = meniscus.snapshot();
    assert_eq!(snap.desk.monitor_of(A), Some(SECOND));
    assert!(snap.desk.is_gadget(A));

    // There a plain drag still moves it…
    let c = snap.desk.drop(A).unwrap().centre;
    plain_drag(&meniscus, c, 200.0, 50.0);
    let m = meniscus.snapshot().desk.drop(A).unwrap().centre;
    assert!(
        (m.x - c.x - 200.0).abs() <= 1.0 && (m.y - c.y - 50.0).abs() <= 1.0,
        "{c:?} -> {m:?}"
    );
    // …and its motion comes in that page's own coordinates.
    let line = read_until(&mut stream, std::time::Duration::from_secs(3), |f| {
        (f[2] - (m.x - X2)).abs() <= 1.0 && (f[3] - m.y).abs() <= 1.0
    });
    assert!(line.is_some(), "no line at the page-local centre");
}

#[test]
fn a_second_gauge_uses_up_its_wheel_launch() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _a = client.mapped_toplevel_with_app_id(GADGET);
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    // The wheel starts the gauge again; this process plays the new one.
    meniscus.wheel_launch(std::process::id());
    let c = client.mapped_toplevel_with_app_id(GADGET);
    client.roundtrip();
    assert!(client.state.closed.contains(&c.toplevel.id()));
    let _b = client.mapped_toplevel();
    // The closed gauge used up number 2.
    let b = WindowId(3);
    let snap = eventually(&meniscus, |s| s.page.drop(b).is_some());
    assert!(snap.page.drop(b).is_some());
    assert!(!snap.page.signal().linked(WindowId::WHEEL, b));
}

#[test]
fn the_motion_socket_goes_when_meniscus_does() {
    let path = motion_socket("gone");
    let meniscus = Headless::start();
    meniscus.serve_motion(path.clone());
    let _ = meniscus.snapshot();
    assert!(path.exists());
    drop(meniscus);
    assert!(!path.exists());
}

#[test]
fn a_motion_socket_someone_else_took_over_is_left_alone() {
    let path = motion_socket("taken");
    let meniscus = Headless::start();
    meniscus.serve_motion(path.clone());
    let _ = meniscus.snapshot();
    // Another meniscus replaced it.
    std::fs::remove_file(&path).unwrap();
    let _other = std::os::unix::net::UnixListener::bind(&path).unwrap();
    drop(meniscus);
    assert!(path.exists());
}

/// Raw lines read from the motion socket until `want` matches one (or
/// `wait` is up).
fn read_line_until(
    stream: &mut std::io::BufReader<std::os::unix::net::UnixStream>,
    wait: std::time::Duration,
    mut want: impl FnMut(&str) -> bool,
) -> Option<String> {
    use std::io::BufRead;
    let end = std::time::Instant::now() + wait;
    loop {
        let left = end.checked_duration_since(std::time::Instant::now())?;
        stream
            .get_ref()
            .set_read_timeout(Some(left.max(std::time::Duration::from_millis(1))))
            .unwrap();
        let mut line = String::new();
        match stream.read_line(&mut line) {
            Ok(0) | Err(_) => return None,
            Ok(_) if want(&line) => return Some(line),
            Ok(_) => {}
        }
    }
}

/// `shape <n> <a> <b> <exponent>` as numbers, if it is a shape line.
fn shape_fields(line: &str) -> Option<Vec<f64>> {
    let rest = line.strip_prefix("shape ")?;
    let fields: Vec<f64> = rest
        .split_whitespace()
        .map(|f| f.parse().unwrap())
        .collect();
    assert_eq!(fields.len(), 4, "{line:?}");
    Some(fields)
}

#[test]
fn shape_request_turns_on_shape_lines() {
    use std::io::Write;
    let path = motion_socket("shape");
    let meniscus = Headless::start();
    meniscus.serve_motion(path.clone());
    let mut asker = std::os::unix::net::UnixStream::connect(&path).unwrap();
    asker.write_all(b"hello\nshape\n").unwrap();
    let mut asker = std::io::BufReader::new(asker);
    let quiet = std::os::unix::net::UnixStream::connect(&path).unwrap();
    let mut quiet = std::io::BufReader::new(quiet);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    // A normal window first, then a gadget: in mapping order 0 and 1.
    let a_window = client.mapped_toplevel();
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    let snap = eventually(&meniscus, |s| {
        s.page.drop(A).is_some() && s.page.drop(B).is_some() && !s.animating
    });
    // Its outline in the app's own pixels: the drop's inner half-size scaled
    // from the drop's content to the WIN_W x WIN_H the app drew.
    let drop = snap.page.drop(A).unwrap();
    let (w, h) = meniscus::backend::none::SIZE;
    let page = meniscus::model::Size::new(w as f64, h as f64);
    let inner = drop.inner_half(page);
    let a = inner.w * common::WIN_W as f64 / drop.content.w;
    let b = inner.h * common::WIN_H as f64 / drop.content.h;
    let n = drop.exponent(page);
    let wait = std::time::Duration::from_secs(3);
    let line = read_line_until(&mut asker, wait, |l| {
        shape_fields(l)
            .is_some_and(|f| f[0] == 0.0 && (f[1] - a).abs() <= 0.1 && (f[2] - b).abs() <= 0.1)
    })
    .unwrap_or_else(|| panic!("no shape line for the normal window ({a}, {b}, {n})"));
    let f = shape_fields(&line).unwrap();
    assert!((f[3] - n).abs() <= 0.001, "{line:?}");
    // The gadget gets shape lines too, under the number of its motion lines.
    assert!(
        read_line_until(&mut asker, wait, |l| l.starts_with("shape 1 ")).is_some(),
        "no shape line for the gadget"
    );
    let c = snap.page.drop(B).unwrap().centre;
    plain_drag(&meniscus, c, 100.0, 0.0);
    assert!(
        read_line_until(&mut asker, wait, |l| l.starts_with("1 ")).is_some(),
        "no motion line for the gadget"
    );
    // A client that didn't ask hears only its gadget's motion, numbered as before.
    let mut lines = Vec::new();
    read_line_until(&mut quiet, std::time::Duration::from_millis(500), |l| {
        lines.push(l.to_string());
        false
    });
    assert!(!lines.is_empty());
    for line in &lines {
        let fields: Vec<f64> = line
            .split_whitespace()
            .map(|f| f.parse().expect("only motion lines"))
            .collect();
        assert_eq!(fields.len(), 5, "{line:?}");
        assert_eq!(fields[0], 0.0, "{line:?}");
    }
    // A dialog (a toplevel with a parent) gets no number and no shape
    // lines, so the next plain window is still number 2.
    let dialog = client.unmapped_toplevel();
    dialog.toplevel.set_parent(Some(&a_window.toplevel));
    client.attach_buffer(&dialog.surface, common::WIN_W, common::WIN_H);
    let _d = client.mapped_toplevel();
    eventually(&meniscus, |s| {
        s.page.drop(WindowId(4)).is_some() && !s.animating
    });
    let mut lines = Vec::new();
    read_line_until(&mut asker, std::time::Duration::from_millis(500), |l| {
        lines.push(l.to_string());
        false
    });
    assert!(
        lines.iter().any(|l| l.starts_with("shape 2 ")),
        "no shape line for the window after the dialog: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.starts_with("shape 3 ")),
        "the dialog was numbered: {lines:?}"
    );
}
