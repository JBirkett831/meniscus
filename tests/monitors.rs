//! Many monitors (M5 Task 6) with real Wayland clients against a headless
//! meniscus: a 1920x1080 first monitor at scale 1, and a 2560x1440 one at
//! scale 2 (1280x720 logical) to its right.

mod common;

use common::{Client, eventually};
use meniscus::{backend::none::Headless, model::WindowId, shell::input::BTN_LEFT};

const A: WindowId = WindowId(1);
const FIRST: &str = "meniscus-1";
const SECOND: &str = "DP-1";
/// Where the second monitor starts on the desk.
const X2: f64 = 1920.0;

const KEY_LEFTALT: u32 = 56 + 8;

fn two_monitors() -> Headless {
    let meniscus = Headless::start();
    meniscus.add_monitor(SECOND, 2560, 1440, 2.0);
    meniscus
}

fn alt_drag(meniscus: &Headless, id: WindowId, dx: f64, dy: f64) {
    let c = meniscus.snapshot().desk.drop(id).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(c.x + dx / 2.0, c.y + dy / 2.0);
    meniscus.pointer_motion(c.x + dx, c.y + dy);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
}

#[test]
fn the_second_monitor_is_right_of_the_first() {
    let meniscus = two_monitors();
    let snap = meniscus.snapshot();
    let monitors = snap.desk.monitors();
    assert_eq!(monitors.len(), 2);
    assert_eq!(monitors[0].name, FIRST);
    assert_eq!(monitors[1].name, SECOND);
    assert_eq!((monitors[1].origin.x, monitors[1].origin.y), (X2, 0.0));
    assert_eq!(
        monitors[1].page.size(),
        meniscus::model::Size::new(1280.0, 720.0)
    );
}

#[test]
fn the_pointer_reaches_the_second_monitor_and_stays_on_the_desk() {
    let meniscus = two_monitors();
    meniscus.pointer_motion(2500.0, 300.0);
    assert_eq!(meniscus.snapshot().pointer, (2500.0, 300.0));
    // Below the shorter second monitor: kept on it.
    meniscus.pointer_motion(2500.0, 900.0);
    let (x, y) = meniscus.snapshot().pointer;
    assert_eq!(x, 2500.0);
    assert!((719.0..720.0).contains(&y), "{y}");
}

#[test]
fn a_new_window_opens_on_the_monitor_under_the_pointer() {
    let meniscus = two_monitors();
    meniscus.pointer_motion(2500.0, 300.0);
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.desk.drop(A).is_some());
    assert_eq!(snap.desk.monitor_of(A), Some(SECOND));
    let c = snap.desk.drop(A).unwrap().centre;
    assert!(c.x > X2 && c.x < X2 + 1280.0, "{c:?}");
    // It was offered its page size on that monitor (a 16:10 puddle).
    let want = meniscus::model::Page::new(meniscus::model::Size::new(1280.0, 720.0)).new_app_size();
    assert_eq!(
        client.state.configure_sizes.first(),
        Some(&(want.w as i32, want.h as i32))
    );
}

#[test]
fn a_drop_dragged_onto_the_other_monitor_moves_there() {
    let meniscus = two_monitors();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.desk.drop(A).is_some());
    assert_eq!(snap.desk.monitor_of(A), Some(FIRST));
    let c = snap.desk.drop(A).unwrap().centre;
    alt_drag(&meniscus, A, 2400.0 - c.x, 0.0);
    let snap = meniscus.snapshot();
    assert_eq!(snap.desk.monitor_of(A), Some(SECOND));
    assert!((snap.desk.drop(A).unwrap().centre.x - 2400.0).abs() < 1.0);
    assert_eq!(snap.page.windows_bottom_to_top(), vec![]);
    assert_eq!(snap.page.focused(), None);
    assert_eq!(snap.desk.focused(), Some(A));
    // And back.
    alt_drag(&meniscus, A, 900.0 - 2400.0, 0.0);
    assert_eq!(meniscus.snapshot().desk.monitor_of(A), Some(FIRST));
}

#[test]
fn unplugging_a_monitor_brings_its_drops_to_the_first() {
    let meniscus = two_monitors();
    meniscus.pointer_motion(2500.0, 300.0);
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel();
    eventually(&meniscus, |s| s.desk.monitor_of(A) == Some(SECOND));
    meniscus.remove_monitor(SECOND);
    let snap = meniscus.snapshot();
    assert_eq!(snap.desk.monitors().len(), 1);
    assert_eq!(snap.desk.monitor_of(A), Some(FIRST));
    let c = snap.page.drop(A).unwrap().centre;
    assert!(c.x > 0.0 && c.x < 1920.0, "{c:?}");
    // The output is gone for apps too.
    let mut late = Client::connect(&meniscus);
    assert_eq!(late.outputs().len(), 1);
    // The first monitor can't be unplugged away (its layers live there).
    meniscus.remove_monitor(FIRST);
    assert_eq!(meniscus.snapshot().desk.monitors().len(), 1);
}

#[test]
fn the_lock_screen_covers_every_monitor() {
    let meniscus = two_monitors();
    let mut locker = Client::connect(&meniscus);
    let _seat = locker.bind_seat();
    let (_lock, surfaces) = locker.lock_every_output();
    assert!(locker.state.locked);
    let sizes: Vec<(u32, u32)> = surfaces.iter().map(|(_, s)| *s).collect();
    assert_eq!(sizes, vec![(1920, 1080), (1280, 720)]);
    // The first monitor's lock surface takes the keyboard.
    locker.roundtrip();
    use wayland_client::Proxy;
    assert_eq!(locker.state.keyboard_focus, Some(surfaces[0].0.id()));
}

#[test]
fn each_monitor_can_be_copied() {
    let meniscus = two_monitors();
    let mut client = Client::connect(&meniscus);
    let outputs = client.outputs();
    assert_eq!(outputs.len(), 2);
    // The buffer asked for is the second monitor's own pixels.
    let _ = client.copy_output(&meniscus, &outputs[1], None);
    assert_eq!(client.state.copy_buffer, Some((2560, 1440, 2560 * 4)));
    let _ = client.copy_output(&meniscus, &outputs[0], None);
    assert_eq!(client.state.copy_buffer, Some((1920, 1080, 1920 * 4)));
}

#[test]
fn an_app_comes_back_on_the_monitor_it_was_on() {
    let dir = std::env::temp_dir().join(format!("meniscus-mem-{}-monitor", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("state").join("drops");
    {
        let meniscus = two_monitors();
        meniscus.use_memory_file(path.clone());
        meniscus.pointer_motion(2500.0, 300.0);
        let mut client = Client::connect(&meniscus);
        let _t = client.mapped_toplevel_with_app_id("test.m");
        eventually(&meniscus, |s| s.desk.monitor_of(A) == Some(SECOND));
    }
    let text = std::fs::read_to_string(&path).expect("memory saved on quit");
    assert!(text.trim_end().ends_with("\tDP-1"), "{text}");

    // Back, with the pointer on the first monitor: it still opens on DP-1.
    let meniscus = two_monitors();
    meniscus.use_memory_file(path.clone());
    meniscus.pointer_motion(100.0, 100.0);
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel_with_app_id("test.m");
    let snap = eventually(&meniscus, |s| s.desk.drop(A).is_some());
    assert_eq!(snap.desk.monitor_of(A), Some(SECOND));

    // Without that monitor it opens where the pointer is.
    drop(client);
    let meniscus = Headless::start();
    meniscus.use_memory_file(path);
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel_with_app_id("test.m");
    let snap = eventually(&meniscus, |s| s.desk.drop(A).is_some());
    assert_eq!(snap.desk.monitor_of(A), Some(FIRST));
}

#[test]
fn each_monitor_draws_its_own_part_of_the_desk() {
    let meniscus = two_monitors();
    meniscus.set_motion(false);
    meniscus.pointer_motion(2560.0, 360.0);
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.desk.drop(A).is_some());
    let c = snap.desk.drop(A).unwrap().centre;
    let outputs = client.outputs();
    let page = [0xfa, 0xfb, 0xfb, 0xff];
    // The drop's middle, in each monitor's own pixels.
    let at = |w: u32, x: f64, y: f64| ((y as usize) * w as usize + x as usize) * 4;
    let (w, _, second) = client
        .copy_output(&meniscus, &outputs[1], None)
        .expect("copy failed");
    let i = at(w, (c.x - X2) * 2.0, c.y * 2.0);
    assert_ne!(
        &second[i..i + 4],
        &page,
        "the drop shows on the second monitor"
    );
    let (w, _, first) = client
        .copy_output(&meniscus, &outputs[0], None)
        .expect("copy failed");
    let i = at(w, c.x - X2, c.y);
    assert_eq!(
        &first[i..i + 4],
        &page,
        "not on the first, at the same spot"
    );
}
