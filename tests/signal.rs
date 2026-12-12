//! Milestone 3 (Signal) with real Wayland clients against a headless meniscus:
//! wires, beads, the half-ring and remembered drops.

mod common;

use common::{Client, WIN_H, WIN_W, eventually};
use meniscus::{
    backend::none::{Headless, Snapshot},
    model::{WindowId, WireKind},
};

/// The wires on the page, as sorted (smaller id, larger id, kind).
fn wires(snap: &Snapshot) -> Vec<(WindowId, WindowId, WireKind)> {
    let mut out: Vec<_> = snap
        .page
        .signal()
        .wires()
        .iter()
        .map(|w| (w.a.min(w.b), w.a.max(w.b), w.kind))
        .collect();
    out.sort_by_key(|w| (w.0, w.1));
    out
}

const A: WindowId = WindowId(1);
const B: WindowId = WindowId(2);
const C: WindowId = WindowId(3);

// ---- Automatic wires ----

#[test]
fn a_token_from_one_window_wires_the_window_it_activates() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.focused() == Some(B));

    // B hands A a token (as kitty would hand one to the app it starts)...
    let token = client.activation_token(Some(&b.surface));
    client.activate(&token, &a.surface);
    let snap = eventually(&meniscus, |s| !s.page.signal().wires().is_empty());
    assert_eq!(wires(&snap), vec![(A, B, WireKind::Opened)]);
    // ...and the activated window comes forward.
    assert_eq!(snap.page.focused(), Some(A));
    assert_eq!(snap.page.windows_bottom_to_top().last(), Some(&A));
}

#[test]
fn a_token_works_once() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    let c = client.mapped_toplevel();
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &b.surface);
    eventually(&meniscus, |s| s.page.focused() == Some(B));
    client.activate(&token, &c.surface);
    let snap = meniscus.snapshot();
    assert_eq!(wires(&snap), vec![(A, B, WireKind::Opened)]);
    assert_eq!(
        snap.page.focused(),
        Some(B),
        "a spent token can't take focus"
    );
}

#[test]
fn a_token_from_no_window_links_nothing_and_steals_no_focus() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let _b = client.mapped_toplevel();
    let token = client.activation_token(None);
    client.activate(&token, &a.surface);
    let snap = meniscus.snapshot();
    assert!(wires(&snap).is_empty());
    assert_eq!(snap.page.focused(), Some(B));

    // A token made by a surface that isn't a window on the page is the same.
    let stray = client.unmapped_toplevel();
    let token = client.activation_token(Some(&stray.surface));
    client.activate(&token, &a.surface);
    let snap = meniscus.snapshot();
    assert!(wires(&snap).is_empty());
    assert_eq!(snap.page.focused(), Some(B));
}

#[test]
fn a_window_that_activates_before_it_shows_is_wired_when_it_shows() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let token = client.activation_token(Some(&a.surface));
    // A freshly launched app often activates before its first frame.
    let b = client.unmapped_toplevel();
    client.activate(&token, &b.surface);
    assert!(wires(&meniscus.snapshot()).is_empty());
    client.attach_buffer(&b.surface, WIN_W, WIN_H);
    let snap = eventually(&meniscus, |s| !s.page.signal().wires().is_empty());
    assert_eq!(wires(&snap), vec![(A, B, WireKind::Opened)]);
    assert_eq!(snap.page.focused(), Some(B));
}

#[test]
fn a_dialog_is_wired_to_its_parent() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    b.toplevel.set_parent(Some(&a.toplevel));
    b.surface.commit();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| !s.page.signal().wires().is_empty());
    assert_eq!(wires(&snap), vec![(A, B, WireKind::Parent)]);

    // A dialog that names its parent before it first shows is wired too.
    let c = client.unmapped_toplevel();
    c.toplevel.set_parent(Some(&a.toplevel));
    client.attach_buffer(&c.surface, WIN_W, WIN_H);
    let snap = eventually(&meniscus, |s| s.page.signal().wires().len() == 2);
    assert_eq!(
        wires(&snap),
        vec![(A, B, WireKind::Parent), (A, C, WireKind::Parent)]
    );
}

#[test]
fn closing_or_hiding_a_window_takes_its_wires() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    let _c = client.mapped_toplevel();
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &b.surface);
    let token = client.activation_token(Some(&b.surface));
    let c_surface = client.unmapped_toplevel();
    client.activate(&token, &c_surface.surface);
    client.attach_buffer(&c_surface.surface, WIN_W, WIN_H);
    eventually(&meniscus, |s| s.page.signal().wires().len() == 2);

    // B unmaps: both its wires go, and nothing points at its old id.
    b.surface.attach(None, 0, 0);
    b.surface.commit();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.signal().wires().is_empty());
    assert!(snap.page.drop(B).is_none());

    // Closing a window does the same.
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &c_surface.surface);
    eventually(&meniscus, |s| s.page.signal().wires().len() == 1);
    client.roundtrip();
    a.toplevel.destroy();
    a.xdg_surface.destroy();
    a.surface.destroy();
    client.roundtrip();
    eventually(&meniscus, |s| s.page.signal().wires().is_empty());
}

// ---- Wires by hand ----

use meniscus::{model::Point, shell::input::BTN_LEFT};

const KEY_LEFTALT: u32 = 56 + 8;

/// Two drops, B moved well to the right of A (with Alt+drag).
fn two_apart(meniscus: &Headless, client: &mut Client) -> Snapshot {
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    let _b = client.mapped_toplevel();
    let snap = eventually(meniscus, |s| s.page.windows_bottom_to_top().len() == 2);
    let c = snap.page.drop(B).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(c.x + 500.0, c.y);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
    client.roundtrip();
    client.state.buttons.clear();
    meniscus.snapshot()
}

/// A point on a drop's water ring, straight above its middle.
fn water_of(snap: &Snapshot, id: WindowId) -> Point {
    let d = snap.page.drop(id).unwrap();
    let inner = d.inner_half(snap.page.size());
    Point::new(d.centre.x, d.centre.y - inner.h - d.ring() / 2.0)
}

fn drag(meniscus: &Headless, from: Point, to: Point) {
    meniscus.pointer_motion(from.x, from.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
    meniscus.pointer_motion(to.x, to.y);
    meniscus.pointer_button(BTN_LEFT, false);
}

#[test]
fn dragging_from_the_water_to_another_drop_draws_a_wire() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let snap = two_apart(&meniscus, &mut client);
    let to = snap.page.drop(B).unwrap().centre;
    drag(&meniscus, water_of(&snap, A), to);
    let snap = meniscus.snapshot();
    assert_eq!(wires(&snap), vec![(A, B, WireKind::Manual)]);
    client.roundtrip();
    assert!(
        client.state.buttons.is_empty(),
        "apps saw {:?}",
        client.state.buttons
    );
}

#[test]
fn letting_go_over_the_page_or_the_same_drop_draws_nothing() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let snap = two_apart(&meniscus, &mut client);
    let a = snap.page.drop(A).unwrap().centre;
    drag(&meniscus, water_of(&snap, A), Point::new(a.x, 1000.0));
    drag(&meniscus, water_of(&snap, A), a);
    // A plain click on the water is still just a click (it focuses).
    let w = water_of(&snap, A);
    meniscus.pointer_motion(w.x, w.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = meniscus.snapshot();
    assert!(wires(&snap).is_empty());
    assert_eq!(snap.page.focused(), Some(A));
    client.roundtrip();
    assert!(client.state.buttons.is_empty());
}

#[test]
fn alt_click_on_a_wire_cuts_it() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let snap = two_apart(&meniscus, &mut client);
    drag(
        &meniscus,
        water_of(&snap, A),
        snap.page.drop(B).unwrap().centre,
    );
    let snap = meniscus.snapshot();
    let on = snap.page.wire_paths()[0].curve.at(0.5);
    assert!(
        snap.page.window_at(on).is_none(),
        "the test point must be out on the page"
    );
    let before = (snap.page.drop(A), snap.page.drop(B), snap.page.focused());

    // Alt+click away from the wire does nothing.
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_motion(on.x, on.y - 40.0);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    assert_eq!(wires(&meniscus.snapshot()).len(), 1);

    // Alt+click on it cuts it, and nothing moves or changes focus.
    meniscus.pointer_motion(on.x, on.y + 3.0);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
    let snap = meniscus.snapshot();
    assert!(wires(&snap).is_empty());
    assert_eq!(
        (snap.page.drop(A), snap.page.drop(B), snap.page.focused()),
        before
    );
}

#[test]
fn losing_focus_mid_wire_draws_nothing() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let snap = two_apart(&meniscus, &mut client);
    let w = water_of(&snap, A);
    meniscus.pointer_motion(w.x, w.y);
    meniscus.pointer_button(BTN_LEFT, true);
    let b = snap.page.drop(B).unwrap().centre;
    meniscus.pointer_motion(b.x, b.y);
    meniscus.focus_lost();
    // Back in meniscus: a click on B is an ordinary click.
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = meniscus.snapshot();
    assert!(wires(&snap).is_empty());
    assert_eq!(snap.page.focused(), Some(B));
}

// ---- Beads ----

use wayland_client::Proxy;

const KEY_M: u32 = 50 + 8;
/// xdg_toplevel state numbers.
const SUSPENDED: u32 = 9;

fn suspended(client: &Client, t: &common::Toplevel) -> bool {
    client
        .state
        .last_states
        .get(&t.toplevel.id())
        .is_some_and(|s| s.contains(&SUSPENDED))
}

fn alt_m(meniscus: &Headless) {
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_M, true);
    meniscus.key(KEY_M, false);
    meniscus.key(KEY_LEFTALT, false);
}

#[test]
fn alt_m_puts_a_drop_away_and_its_app_stops_drawing() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.focused() == Some(B));
    assert!(client.frame_fires(&meniscus, &b.surface), "draws before");

    alt_m(&meniscus);
    let snap = eventually(&meniscus, |s| s.page.is_away(B));
    assert!(snap.page.drop(B).is_none());
    assert_eq!(snap.page.focused(), Some(A));
    client.roundtrip();
    assert_eq!(client.state.keyboard_focus, Some(a.surface.id()));
    assert!(suspended(&client, &b));
    assert!(!suspended(&client, &a));
    assert!(
        !client.frame_fires(&meniscus, &b.surface),
        "a bead gets no frames"
    );
}

#[test]
fn clicking_a_bead_brings_its_drop_back() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused() == Some(B));
    let before = snap.page.drop(B).unwrap();
    alt_m(&meniscus);
    let snap = eventually(&meniscus, |s| s.page.is_away(B));
    let bead = snap.page.bead_position(B).unwrap();

    meniscus.pointer_motion(bead.x, bead.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = eventually(&meniscus, |s| !s.page.is_away(B));
    assert_eq!(snap.page.drop(B), Some(before), "same place and size");
    assert_eq!(snap.page.focused(), Some(B));
    assert_eq!(snap.page.windows_bottom_to_top().last(), Some(&B));
    client.roundtrip();
    assert!(!suspended(&client, &b));
    assert!(client.frame_fires(&meniscus, &b.surface), "draws again");
    assert!(client.state.buttons.is_empty(), "the click was the bead's");
}

#[test]
fn a_drop_over_an_unwired_bead_covers_it() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let a = client.mapped_toplevel();
    let _b = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.focused() == Some(B));
    alt_m(&meniscus);
    let snap = eventually(&meniscus, |s| s.page.is_away(B));
    let bead = snap.page.bead_position(B).unwrap();
    // Drag A so its app sits right under the bead in the corner.
    let c = snap.page.drop(A).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(bead.x, bead.y);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
    let snap = meniscus.snapshot();
    assert_eq!(
        snap.page.region_at(bead),
        Some((A, meniscus::model::Region::Content)),
        "the test needs A's app under the bead"
    );
    // B hangs from no drop, so its bead is beneath every drop: over it, A's
    // app gets the pointer and the click, and B stays away.
    meniscus.pointer_motion(bead.x + 1.0, bead.y);
    client.roundtrip();
    assert_eq!(client.state.pointer_focus, Some(a.surface.id()));
    client.state.buttons.clear();
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    client.roundtrip();
    assert!(!client.state.buttons.is_empty());
    assert!(meniscus.snapshot().page.is_away(B));
}

#[test]
fn a_bead_whose_app_closes_is_gone_with_its_wires() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &b.surface);
    eventually(&meniscus, |s| s.page.signal().wires().len() == 1);
    alt_m(&meniscus);
    eventually(&meniscus, |s| s.page.is_away(B));
    // Take the "suspended" configure first, as a real app would, then close
    // in the proper order.
    client.roundtrip();
    b.toplevel.destroy();
    b.xdg_surface.destroy();
    b.surface.destroy();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.beads().is_empty());
    assert!(snap.page.signal().wires().is_empty());
}

// ---- The half-ring ----

/// evdev key codes + 8.
const KEY_SPACE: u32 = 57 + 8;
const KEY_ESC: u32 = 1 + 8;
const KEY_ENTER: u32 = 28 + 8;
const KEY_BACKSPACE: u32 = 14 + 8;
const KEY_DOWN: u32 = 108 + 8;
const KEY_F: u32 = 33 + 8;
const KEY_I: u32 = 23 + 8;
const KEY_L: u32 = 38 + 8;

fn tap(meniscus: &Headless, key: u32) {
    meniscus.key(key, true);
    meniscus.key(key, false);
}

/// A folder of three apps; meniscus is told to look there.
fn with_apps(meniscus: &Headless, name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("meniscus-ring-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    app(
        "firefox.desktop",
        "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox %u\n",
    );
    app(
        "files.desktop",
        "[Desktop Entry]\nType=Application\nName=Files\nExec=dolphin --new-window\n",
    );
    app(
        "top.desktop",
        "[Desktop Entry]\nType=Application\nName=Top\nExec=htop\nTerminal=true\n",
    );
    meniscus.set_app_dirs(vec![dir.clone()]);
    dir
}

fn open_with_alt_space(meniscus: &Headless) -> Snapshot {
    meniscus.key(KEY_LEFTALT, true);
    tap(meniscus, KEY_SPACE);
    meniscus.key(KEY_LEFTALT, false);
    eventually(meniscus, |s| s.ring.is_some())
}

#[test]
fn alt_space_opens_the_ring_with_the_installed_apps() {
    let meniscus = Headless::start();
    let _dir = with_apps(&meniscus, "open");
    let snap = open_with_alt_space(&meniscus);
    let (_, names) = snap.ring.unwrap();
    assert_eq!(names, vec!["Files", "Firefox", "Top"]);
    tap(&meniscus, KEY_ESC);
    assert!(
        eventually(&meniscus, |s| s.ring.is_none())
            .spawned
            .is_empty()
    );
}

#[test]
fn typing_filters_and_return_launches_the_first_match() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    client.roundtrip();
    let _dir = with_apps(&meniscus, "type");
    open_with_alt_space(&meniscus);
    // (Alt itself reaches the app, as modifiers do; what's typed next must not.)
    client.roundtrip();
    client.state.keys = 0;
    for key in [KEY_F, KEY_I, KEY_L] {
        tap(&meniscus, key);
    }
    let snap = meniscus.snapshot();
    let (ring, names) = snap.ring.unwrap();
    assert_eq!(ring.filter, "fil");
    assert_eq!(names, vec!["Files"]);
    tap(&meniscus, KEY_BACKSPACE);
    tap(&meniscus, KEY_BACKSPACE);
    let (_, names) = meniscus.snapshot().ring.unwrap();
    assert_eq!(names, vec!["Files", "Firefox"], "'f' again");
    tap(&meniscus, KEY_DOWN);
    tap(&meniscus, KEY_ENTER);
    let snap = eventually(&meniscus, |s| s.ring.is_none());
    assert_eq!(snap.spawned, vec![vec!["firefox".to_string()]]);
    client.roundtrip();
    assert_eq!(client.state.keys, 0, "the app saw none of those keys");
}

#[test]
fn clicking_a_name_launches_it_and_clicking_away_closes() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    let _dir = with_apps(&meniscus, "click");

    // A click in the bottom-left corner opens the ring.
    let page = meniscus.snapshot().page.size();
    meniscus.pointer_motion(8.0, page.h - 8.0);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = eventually(&meniscus, |s| s.ring.is_some());

    // Click the third name: a terminal app, so it runs in the terminal
    // (Safyre Terminal where installed, else kitty).
    let (ring, names) = snap.ring.unwrap();
    let row = ring.rows(names.len(), page)[2];
    meniscus.pointer_motion(row.start.x + 15.0, row.start.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = eventually(&meniscus, |s| s.ring.is_none());
    assert_eq!(
        snap.spawned,
        vec![vec![
            meniscus::model::desktop::terminal_here(),
            "-e".into(),
            "htop".into()
        ]]
    );

    // Open again, then click on the app's drop: the ring closes and the app
    // doesn't get the click.
    open_with_alt_space(&meniscus);
    let c = meniscus.snapshot().page.drop(A).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = eventually(&meniscus, |s| s.ring.is_none());
    assert_eq!(snap.spawned.len(), 1);
    client.roundtrip();
    assert!(
        client.state.buttons.is_empty(),
        "app saw {:?}",
        client.state.buttons
    );
}

#[test]
fn a_desktop_file_cannot_run_shell_syntax() {
    let meniscus = Headless::start();
    let dir = with_apps(&meniscus, "shell");
    std::fs::write(
        dir.join("evil.desktop"),
        "[Desktop Entry]\nType=Application\nName=Aaa\nExec=sh -c \"echo pwned > /tmp/x\"; reboot\n",
    )
    .unwrap();
    open_with_alt_space(&meniscus);
    tap(&meniscus, KEY_ENTER);
    let snap = eventually(&meniscus, |s| s.ring.is_none());
    // Exactly the words in the file, as separate arguments: no shell runs it
    // unless the file names one, and ';' is just text.
    assert_eq!(
        snap.spawned,
        vec![vec![
            "sh".to_string(),
            "-c".into(),
            "echo pwned > /tmp/x;".into(),
            "reboot".into()
        ]]
    );
}

// ---- Remembered drops ----

fn memory_file(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("meniscus-mem-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("state").join("drops")
}

/// Move a drop by (dx, dy) with Alt+drag from its centre.
fn alt_drag(meniscus: &Headless, id: WindowId, dx: f64, dy: f64) {
    let c = meniscus.snapshot().page.drop(id).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(c.x + dx, c.y + dy);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
}

#[test]
fn an_app_comes_back_where_it_was() {
    let path = memory_file("back");
    let moved = {
        let meniscus = Headless::start();
        meniscus.use_memory_file(path.clone());
        let mut client = Client::connect(&meniscus);
        let _seat = client.bind_seat();
        let _t = client.mapped_toplevel_with_app_id("test.a");
        eventually(&meniscus, |s| s.page.drop(A).is_some());
        alt_drag(&meniscus, A, -300.0, 150.0);
        meniscus.snapshot().page.drop(A).unwrap().centre
        // Dropping meniscus stops it, which saves.
    };
    let text = std::fs::read_to_string(&path).expect("memory saved on quit");
    assert!(text.starts_with("test.a\t"), "{text}");

    let meniscus = Headless::start();
    meniscus.use_memory_file(path.clone());
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel_with_app_id("test.a");
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let back = snap.page.drop(A).unwrap().centre;
    assert!(
        (back.x - moved.x).abs() < 0.01 && (back.y - moved.y).abs() < 0.01,
        "{back:?} != {moved:?}"
    );

    // A second window of the same app doesn't land on top of the first.
    let _u = client.mapped_toplevel_with_app_id("test.a");
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert_ne!(snap.page.drop(B).unwrap().centre, back);
    // Another app isn't affected.
    let _v = client.mapped_toplevel_with_app_id("test.other");
    let snap = eventually(&meniscus, |s| s.page.drop(C).is_some());
    assert_ne!(snap.page.drop(C).unwrap().centre, back);
}

#[test]
fn memory_is_saved_once_things_go_quiet() {
    let path = memory_file("quiet");
    let meniscus = Headless::start();
    meniscus.use_memory_file(path.clone());
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _t = client.mapped_toplevel_with_app_id("test.q");
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    alt_drag(&meniscus, A, 120.0, 0.0);
    assert!(!path.exists(), "not straight away");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !path.exists() && std::time::Instant::now() < deadline {
        meniscus.snapshot();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(std::fs::read_to_string(&path).unwrap().contains("test.q\t"));
}

#[test]
fn a_broken_memory_file_is_ignored() {
    let path = memory_file("broken");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut junk = String::from("test.b\tNaN\t0.5\t1\t1\n\u{0}\u{1}\t\t\t\n");
    junk.push_str(&"x\t".repeat(100_000));
    std::fs::write(&path, junk).unwrap();
    let meniscus = Headless::start();
    meniscus.use_memory_file(path.clone());
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel_with_app_id("test.b");
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let d = snap.page.drop(A).unwrap();
    let page = snap.page.size();
    assert!(d.centre.x.is_finite() && d.centre.x >= 0.0 && d.centre.x <= page.w);
}

// ---- Focus by direction ----

const KEY_LEFT: u32 = 105 + 8;
const KEY_RIGHT: u32 = 106 + 8;

#[test]
fn alt_arrows_move_focus_to_the_nearest_drop_that_way() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let snap = two_apart(&meniscus, &mut client); // B is right of A, focused
    assert_eq!(snap.page.focused(), Some(B));
    meniscus.key(KEY_LEFTALT, true);
    tap(&meniscus, KEY_RIGHT); // nothing further right
    assert_eq!(meniscus.snapshot().page.focused(), Some(B));
    tap(&meniscus, KEY_LEFT);
    meniscus.key(KEY_LEFTALT, false);
    let snap = eventually(&meniscus, |s| s.page.focused() == Some(A));
    assert_eq!(snap.page.windows_bottom_to_top().last(), Some(&A), "raised");
    assert_eq!(snap.keyboard_focus, Some(A));
}

// ---- The wheel and Shift+Mod wires ----

const KEY_LEFTSHIFT: u32 = 42 + 8;

/// Shift+Alt+drag from `from` to `to`.
fn shift_alt_drag(meniscus: &Headless, from: Point, to: Point) {
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_LEFTSHIFT, true);
    drag(meniscus, from, to);
    meniscus.key(KEY_LEFTSHIFT, false);
    meniscus.key(KEY_LEFTALT, false);
}

/// A point on the wheel, in the page's bottom-left corner.
fn wheel(snap: &Snapshot) -> Point {
    Point::new(10.0, snap.page.size().h - 10.0)
}

#[test]
fn shift_alt_drag_from_inside_a_drop_draws_a_wire() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let snap = two_apart(&meniscus, &mut client);
    // From the middle of A's app, not its water.
    let a = snap.page.drop(A).unwrap().centre;
    let b = snap.page.drop(B).unwrap().centre;
    shift_alt_drag(&meniscus, a, b);
    let snap = meniscus.snapshot();
    assert_eq!(wires(&snap), vec![(A, B, WireKind::Manual)]);
    assert_eq!(snap.page.drop(A).unwrap().centre, a, "A didn't move");
    client.roundtrip();
    assert!(client.state.buttons.is_empty(), "apps saw no clicks");
}

#[test]
fn drops_wire_to_the_wheel_and_one_shortcut_there_moves_them_all() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let snap = two_apart(&meniscus, &mut client);
    let (a, b) = (
        snap.page.drop(A).unwrap().centre,
        snap.page.drop(B).unwrap().centre,
    );
    // A to the wheel, and the wheel to B.
    shift_alt_drag(&meniscus, a, wheel(&snap));
    shift_alt_drag(&meniscus, wheel(&snap), b);
    let snap = meniscus.snapshot();
    assert_eq!(
        wires(&snap),
        vec![
            (WindowId::WHEEL, A, WireKind::Manual),
            (WindowId::WHEEL, B, WireKind::Manual)
        ]
    );
    assert!(snap.ring.is_none(), "wiring doesn't open the ring");

    // Alt+M with the pointer on the wheel puts both away...
    let w = wheel(&snap);
    meniscus.pointer_motion(w.x, w.y);
    alt_m(&meniscus);
    let snap = eventually(&meniscus, |s| s.page.is_away(A) && s.page.is_away(B));
    for id in [A, B] {
        let bead = snap.page.bead_position(id).unwrap();
        assert!(
            bead.x < 200.0 && bead.y > snap.page.size().h - 200.0,
            "by the wheel"
        );
    }
    // ...and again brings both back where they were.
    alt_m(&meniscus);
    let snap = eventually(&meniscus, |s| !s.page.is_away(A) && !s.page.is_away(B));
    assert_eq!(snap.page.drop(A).unwrap().centre, a);
    assert_eq!(snap.page.drop(B).unwrap().centre, b);

    // Off the wheel, Alt+M is for the focused drop only.
    meniscus.pointer_motion(b.x, b.y);
    alt_m(&meniscus);
    let focused = snap.page.focused().unwrap();
    let snap = eventually(&meniscus, |s| s.page.is_away(focused));
    assert_eq!(snap.page.beads().len(), 1);
}
