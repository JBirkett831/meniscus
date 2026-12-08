//! Gadgets (app id `safyre-battery`) with real Wayland clients against a
//! headless meniscus: they open top-left, keep their size and are never wired.

mod common;

use common::{Client, eventually};
use meniscus::{
    backend::none::{Headless, Snapshot},
    model::{PLACE_GAP, Point, WindowId},
    shell::input::BTN_LEFT,
};

const A: WindowId = WindowId(1);
const B: WindowId = WindowId(2);
const GADGET: &str = "safyre-battery";

const KEY_LEFTALT: u32 = 56 + 8;
const KEY_F: u32 = 33 + 8;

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
    let _g = client.mapped_toplevel_with_app_id(GADGET);
    eventually(&meniscus, |s| s.page.focused() == Some(A));
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_F, true);
    meniscus.key(KEY_F, false);
    meniscus.key(KEY_LEFTALT, false);
    let snap = meniscus.snapshot();
    let d = snap.page.drop(A).unwrap();
    assert!(d.round);
    assert_eq!(d.exponent(snap.page.size()), 2.0);
}
