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
fn a_bead_covers_whatever_is_under_it() {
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
    // Over the bead, A's app doesn't get the pointer; a click restores B.
    meniscus.pointer_motion(bead.x + 1.0, bead.y);
    client.roundtrip();
    assert_ne!(client.state.pointer_focus, Some(a.surface.id()));
    client.state.buttons.clear();
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = eventually(&meniscus, |s| !s.page.is_away(B));
    assert_eq!(snap.page.focused(), Some(B));
    client.roundtrip();
    assert!(client.state.buttons.is_empty());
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
