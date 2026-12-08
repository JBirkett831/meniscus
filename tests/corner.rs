//! The Settings corner bead (app id `safyre-settings`) with real Wayland
//! clients against a headless meniscus: Settings swells out of the bottom-right
//! corner, goes back into it, and is never wired.

mod common;

use common::{Client, eventually};
use meniscus::{
    backend::none::{Headless, Snapshot},
    model::{Point, WindowId, motion::MotionKind},
    shell::input::BTN_LEFT,
};
use wayland_client::Proxy;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;

const A: WindowId = WindowId(1);
const B: WindowId = WindowId(2);
const SETTINGS: &str = "safyre-settings";

const KEY_LEFTALT: u32 = 56 + 8;
const KEY_M: u32 = 50 + 8;
const KEY_COMMA: u32 = 51 + 8;
const KEY_F: u32 = 33 + 8;

fn alt(meniscus: &Headless, key: u32) {
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(key, true);
    meniscus.key(key, false);
    meniscus.key(KEY_LEFTALT, false);
}

fn click(meniscus: &Headless, p: Point) {
    meniscus.pointer_motion(p.x, p.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
}

fn corner(snap: &Snapshot) -> Point {
    snap.desk.corner_bead_point()
}

fn kind_of(snap: &Snapshot, id: WindowId) -> Option<MotionKind> {
    snap.motions.iter().find(|(m, _)| *m == id).map(|(_, k)| *k)
}

fn spawned_settings(snap: &Snapshot) -> usize {
    snap.spawned
        .iter()
        .filter(|argv| argv.as_slice() == ["safyre-settings"])
        .count()
}

#[test]
fn settings_swells_out_of_the_corner_bead() {
    let meniscus = Headless::start();
    meniscus.set_clock(1_000);
    let mut client = Client::connect(&meniscus);
    let _s = client.mapped_toplevel_with_app_id(SETTINGS);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    assert!(snap.page.is_settings(A));
    assert_eq!(
        kind_of(&snap, A),
        Some(MotionKind::Restore {
            from: corner(&snap)
        })
    );
}

#[test]
fn a_second_settings_window_is_an_ordinary_drop() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _s = client.mapped_toplevel_with_app_id(SETTINGS);
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    let _t = client.mapped_toplevel_with_app_id(SETTINGS);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(snap.page.is_settings(A));
    assert!(!snap.page.is_settings(B));
}

#[test]
fn settings_goes_away_into_the_corner_bead_and_comes_back_from_it() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _s = client.mapped_toplevel_with_app_id(SETTINGS);
    let before = eventually(&meniscus, |s| s.page.focused() == Some(A))
        .page
        .drop(A)
        .unwrap();
    alt(&meniscus, KEY_M);
    let snap = eventually(&meniscus, |s| s.page.is_away(A));
    assert_eq!(snap.page.bead_position(A), Some(corner(&snap)));
    click(&meniscus, corner(&snap));
    let snap = eventually(&meniscus, |s| !s.page.is_away(A));
    assert_eq!(snap.page.drop(A), Some(before));
    assert_eq!(snap.page.focused(), Some(A));
    assert_eq!(spawned_settings(&snap), 0, "brought back, not started");
}

#[test]
fn clicking_the_corner_bead_starts_settings_once() {
    let meniscus = Headless::start();
    let snap = meniscus.snapshot();
    click(&meniscus, corner(&snap));
    let snap = eventually(&meniscus, |s| spawned_settings(s) == 1);
    assert_eq!(spawned_settings(&snap), 1);
    // A second click while it starts doesn't start another.
    click(&meniscus, corner(&snap));
    assert_eq!(spawned_settings(&meniscus.snapshot()), 1);
}

#[test]
fn alt_comma_starts_settings() {
    let meniscus = Headless::start();
    alt(&meniscus, KEY_COMMA);
    let snap = eventually(&meniscus, |s| spawned_settings(s) == 1);
    assert_eq!(spawned_settings(&snap), 1);
}

#[test]
fn the_corner_bead_brings_settings_forward() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _s = client.mapped_toplevel_with_app_id(SETTINGS);
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    let _b = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused() == Some(B));
    click(&meniscus, corner(&snap));
    let snap = eventually(&meniscus, |s| s.page.focused() == Some(A));
    assert_eq!(snap.page.windows_bottom_to_top().last(), Some(&A));
    assert_eq!(spawned_settings(&snap), 0);
}

#[test]
fn closing_settings_shrinks_it_into_the_corner() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let s = client.mapped_toplevel_with_app_id(SETTINGS);
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    meniscus.set_clock(5_000);
    client.roundtrip();
    s.toplevel.destroy();
    s.xdg_surface.destroy();
    s.surface.destroy();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_none());
    assert_eq!(
        snap.ghost_kinds,
        vec![MotionKind::PutAway { to: corner(&snap) }]
    );
}

#[test]
fn settings_from_the_wheel_still_swells_from_the_corner_and_takes_no_wire() {
    let meniscus = Headless::start();
    meniscus.set_clock(1_000);
    let mut client = Client::connect(&meniscus);
    // Started from the wheel, as this process.
    meniscus.wheel_launch(std::process::id());
    let _s = client.mapped_toplevel_with_app_id(SETTINGS);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    assert!(!snap.page.signal().linked(WindowId::WHEEL, A));
    assert_eq!(
        kind_of(&snap, A),
        Some(MotionKind::Restore {
            from: corner(&snap)
        })
    );
    // The launch is used up: the next window isn't hung on the wheel.
    let _b = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(snap.page.drop(B).is_some());
    assert!(!snap.page.signal().linked(WindowId::WHEEL, B));
}

#[test]
fn settings_closing_while_put_away_leaves_the_corner_bead_working() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let s = client.mapped_toplevel_with_app_id(SETTINGS);
    eventually(&meniscus, |s| s.page.focused() == Some(A));
    alt(&meniscus, KEY_M);
    eventually(&meniscus, |s| s.page.is_away(A));
    s.toplevel.destroy();
    s.xdg_surface.destroy();
    s.surface.destroy();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| !s.page.is_away(A));
    assert!(!snap.page.is_away(A));
    assert!(snap.page.beads().is_empty());
    assert!(snap.desk.corner_bead_at(corner(&snap)));
    click(&meniscus, corner(&snap));
    let snap = eventually(&meniscus, |s| spawned_settings(s) == 1);
    assert_eq!(spawned_settings(&snap), 1);
}

#[test]
fn a_notification_over_the_corner_takes_the_click() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let snap = meniscus.snapshot();
    let page = snap.page.size();
    // A tall panel down the right edge, over the corner bead.
    let note = client.layer_surface(200, page.h as u32, Layer::Overlay, 0);
    let c = corner(&snap);
    meniscus.pointer_motion(c.x, c.y);
    client.roundtrip();
    assert_eq!(client.state.pointer_focus, Some(note.id()));
    click(&meniscus, c);
    client.roundtrip();
    assert_eq!(spawned_settings(&meniscus.snapshot()), 0);
    assert!(
        client
            .state
            .buttons
            .iter()
            .any(|(s, _, _)| s.as_ref() == Some(&note.id())),
        "the panel got the click"
    );
}

#[test]
fn a_full_screen_app_gets_clicks_in_the_corner_while_settings_is_away() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _s = client.mapped_toplevel_with_app_id(SETTINGS);
    eventually(&meniscus, |s| s.page.focused() == Some(A));
    alt(&meniscus, KEY_M);
    eventually(&meniscus, |s| s.page.is_away(A));
    // The page's shape, so at full screen it reaches the corner.
    let b = client.mapped_toplevel_with_app_id_sized("test.video", 1600, 900);
    eventually(&meniscus, |s| s.page.focused() == Some(B));
    // Drop → puddle → full screen.
    alt(&meniscus, KEY_F);
    alt(&meniscus, KEY_F);
    let snap = eventually(&meniscus, |s| s.page.is_full(B));
    assert!(snap.page.is_full(B));
    // The app answers the full screen configure at that size.
    let page = snap.page.size();
    client.commit_buffer(&b.surface, page.w as i32, page.h as i32);
    client.roundtrip();
    client.state.buttons.clear();
    click(&meniscus, corner(&snap));
    client.roundtrip();
    let snap = meniscus.snapshot();
    assert!(snap.page.is_away(A), "Settings stayed put away");
    assert_eq!(spawned_settings(&snap), 0);
    assert!(
        client
            .state
            .buttons
            .iter()
            .any(|(s, _, _)| s.as_ref() == Some(&b.surface.id())),
        "the app got the click"
    );
}
