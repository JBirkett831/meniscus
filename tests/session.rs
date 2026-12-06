//! Milestone 5 (daily use) against a headless meniscus: layer surfaces, and
//! later the lock screen, idle and screen copies.

mod common;

use common::{Client, eventually};
use meniscus::{
    backend::none::{Headless, SIZE},
    model::WindowId,
    shell::input::BTN_LEFT,
};
use wayland_client::Proxy;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;

const A: WindowId = WindowId(1);

#[test]
fn a_notification_shows_above_the_drops_and_takes_clicks() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let app = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    let note = client.layer_surface(400, 100, Layer::Top, 0);
    assert_eq!(client.state.layer_sizes.values().next(), Some(&(400, 100)));

    // Anchored top-right: the pointer there is over the notification.
    let (x, y) = (SIZE.0 as f64 - 50.0, 50.0);
    meniscus.pointer_motion(x, y);
    client.roundtrip();
    assert_eq!(client.state.pointer_focus, Some(note.id()));

    // Clicking it gives it the keyboard; clicking the app's drop gives it back.
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    client.roundtrip();
    assert_eq!(client.state.keyboard_focus, Some(note.id()));
    assert_eq!(
        client
            .state
            .buttons
            .iter()
            .filter(|(s, _, _)| *s == Some(note.id()))
            .count(),
        2,
        "the notification got the click"
    );
    let c = meniscus.snapshot().page.drop(A).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    client.roundtrip();
    assert_eq!(client.state.keyboard_focus, Some(app.surface.id()));
}

#[test]
fn a_notification_over_a_drop_covers_it() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _app = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    // A full-width notification across the top, over where the drop is.
    let d = snap.page.drop(A).unwrap();
    let note = client.layer_surface(SIZE.0 as u32, (d.centre.y + 10.0) as u32, Layer::Overlay, 0);
    meniscus.pointer_motion(d.centre.x, d.centre.y);
    client.roundtrip();
    assert_eq!(client.state.pointer_focus, Some(note.id()));
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = meniscus.snapshot();
    assert_eq!(
        snap.page.drop(A),
        Some(d),
        "the drop under it wasn't touched"
    );
}

#[test]
fn exclusive_zones_dont_shrink_the_page() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let before = meniscus.snapshot().page.size();
    let _bar = client.layer_surface(SIZE.0 as u32, 40, Layer::Top, 40);
    assert_eq!(meniscus.snapshot().page.size(), before);
}
