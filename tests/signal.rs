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
    a.toplevel.destroy();
    a.surface.destroy();
    client.roundtrip();
    eventually(&meniscus, |s| s.page.signal().wires().is_empty());
}
