//! Real Wayland clients against a headless meniscus.

mod common;

use common::{Client, WIN_H, WIN_W, eventually};
use meniscus::{
    backend::none::{Headless, SIZE},
    model::{Point, WindowId},
    shell::input::BTN_LEFT,
};
use wayland_client::Proxy;
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, zxdg_toplevel_decoration_v1::Mode,
};

/// xkb keycodes (evdev + 8).
const KEY_LEFTALT: u32 = 56 + 8;
const KEY_Q: u32 = 16 + 8;
const BTN_RIGHT: u32 = 0x111;

fn origin(snap: &meniscus::backend::none::Snapshot, id: WindowId) -> Point {
    snap.page.shape(id).unwrap().bounds().0
}

#[test]
fn a_toplevel_with_a_buffer_appears_once() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| !s.page.windows_bottom_to_top().is_empty());
    let windows = snap.page.windows_bottom_to_top();
    assert_eq!(windows.len(), 1);
    let (origin, size) = snap.page.shape(windows[0]).unwrap().bounds();
    assert_eq!((size.w, size.h), (WIN_W as f64, WIN_H as f64));
    assert_eq!(
        (origin.x, origin.y),
        (((SIZE.0 - WIN_W) / 2) as f64, ((SIZE.1 - WIN_H) / 2) as f64),
        "new windows are centred"
    );
    assert_eq!(snap.page.focused(), Some(windows[0]));
}

#[test]
fn a_toplevel_without_a_buffer_is_not_shown() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _t = client.unmapped_toplevel();
    client.roundtrip();
    assert!(meniscus.snapshot().page.windows_bottom_to_top().is_empty());
}

#[test]
fn destroying_a_window_removes_it_and_focus_moves_down() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 2);
    let ids = snap.page.windows_bottom_to_top();
    assert_eq!(snap.page.focused(), Some(ids[1]));

    b.toplevel.destroy();
    b.xdg_surface.destroy();
    b.surface.destroy();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 1);
    assert_eq!(snap.page.windows_bottom_to_top(), vec![ids[0]]);
    assert_eq!(snap.page.focused(), Some(ids[0]));
    assert_eq!(snap.keyboard_focus, Some(ids[0]));
}

#[test]
fn a_client_that_vanishes_leaves_nothing_behind() {
    let meniscus = Headless::start();
    {
        let mut client = Client::connect(&meniscus);
        let _t = client.mapped_toplevel();
        let _u = client.unmapped_toplevel();
        eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 1);
        // Dropping the client closes its socket without any clean-up.
    }
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().is_empty());
    assert!(snap.page.windows_bottom_to_top().is_empty());
    assert_eq!(snap.keyboard_focus, None);

    // meniscus is still alive and accepts new clients.
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel();
    assert_eq!(
        eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 1)
            .page
            .windows_bottom_to_top()
            .len(),
        1
    );
}

#[test]
fn a_popup_is_configured_but_is_not_a_page_window() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let parent = client.mapped_toplevel();
    let (surface, xdg_surface, popup) = client.popup(&parent);
    assert!(client.state.popup_configured.contains(&popup.id()));
    assert!(client.state.configured.contains(&xdg_surface.id()));
    client.attach_buffer(&surface, 50, 30);
    let snap = meniscus.snapshot();
    assert_eq!(snap.page.windows_bottom_to_top().len(), 1);
}

#[test]
fn apps_are_told_to_draw_no_title_bar() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let manager: ZxdgDecorationManagerV1 = client
        .globals
        .bind(&client.qh, 1..=1, ())
        .expect("decoration manager");
    let t = client.unmapped_toplevel();
    let decoration = manager.get_toplevel_decoration(&t.toplevel, &client.qh, ());
    decoration.set_mode(Mode::ClientSide);
    client.roundtrip();
    t.surface.commit();
    client.roundtrip();
    assert_eq!(
        client.state.decoration_mode.get(&decoration.id()),
        Some(&Mode::ServerSide)
    );
}

#[test]
fn the_output_has_the_backend_size() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _output: wayland_client::protocol::wl_output::WlOutput = client
        .globals
        .bind(&client.qh, 1..=4, ())
        .expect("wl_output");
    client.roundtrip();
    assert_eq!(client.state.output_size, Some(SIZE));
}

#[test]
fn clicking_a_lower_window_focuses_it_and_its_keyboard() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let a = client.mapped_toplevel();
    let _b = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 2);
    let ids = snap.page.windows_bottom_to_top();
    let a_origin = origin(&snap, ids[0]);

    // Just inside a's top-left corner, where b (offset by 32 px) doesn't reach.
    meniscus.pointer_motion(a_origin.x + 5.0, a_origin.y + 5.0);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = eventually(&meniscus, |s| s.page.focused() == Some(ids[0]));
    assert_eq!(snap.page.focused(), Some(ids[0]));
    assert_eq!(
        snap.page.windows_bottom_to_top().last(),
        Some(&ids[0]),
        "clicked window comes to the front"
    );
    client.roundtrip();
    assert_eq!(client.state.keyboard_focus, Some(a.surface.id()));
}

#[test]
fn alt_q_asks_the_focused_window_to_close() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let t = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.focused().is_some());
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_Q, true);
    meniscus.key(KEY_Q, false);
    meniscus.key(KEY_LEFTALT, false);
    meniscus.snapshot();
    client.roundtrip();
    assert!(client.state.closed.contains(&t.toplevel.id()));
}

#[test]
fn alt_drag_moves_a_window_and_the_app_never_sees_the_click() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let start = origin(&snap, id);

    meniscus.pointer_motion(start.x + 10.0, start.y + 10.0);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(start.x + 60.0, start.y + 30.0);
    // Another button during the move must neither end it nor reach the app.
    meniscus.pointer_button(BTN_RIGHT, true);
    meniscus.pointer_button(BTN_RIGHT, false);
    meniscus.pointer_motion(start.x + 110.0, start.y + 60.0);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);

    let snap = meniscus.snapshot();
    assert_eq!(
        origin(&snap, id),
        Point::new(start.x + 100.0, start.y + 50.0)
    );
    client.roundtrip();
    assert!(
        client.state.buttons.is_empty(),
        "app saw {:?}",
        client.state.buttons
    );
}

#[test]
fn a_window_that_unmaps_leaves_the_page_and_can_come_back() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let t = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 1);

    // Unmap: commit with no buffer.
    t.surface.attach(None, 0, 0);
    t.surface.commit();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().is_empty());
    assert!(snap.page.windows_bottom_to_top().is_empty());
    assert_eq!(snap.keyboard_focus, None);

    // Map again: an empty commit gets a fresh configure, then a buffer shows it.
    client.state.configured.clear();
    t.surface.commit();
    client.roundtrip();
    assert!(
        client.state.configured.contains(&t.xdg_surface.id()),
        "no configure after unmap"
    );
    client.attach_buffer(&t.surface, WIN_W, WIN_H);
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 1);
    assert_eq!(snap.page.windows_bottom_to_top().len(), 1);
}

#[test]
fn a_click_goes_to_a_window_that_appeared_under_a_still_pointer() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let a = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 1);
    let a_origin = origin(&snap, snap.page.focused().unwrap());

    // Rest the pointer where the second window will appear (it cascades by 32 px).
    meniscus.pointer_motion(a_origin.x + 50.0, a_origin.y + 50.0);
    client.roundtrip();
    assert_eq!(client.state.pointer_focus, Some(a.surface.id()));

    let b = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 2);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.snapshot();
    client.roundtrip();
    let pressed_on: Vec<_> = client
        .state
        .buttons
        .iter()
        .filter(|(_, _, p)| *p)
        .map(|(s, _, _)| s.clone())
        .collect();
    assert_eq!(pressed_on, vec![Some(b.surface.id())]);
}

#[test]
fn losing_focus_lets_go_of_alt() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let start = origin(&snap, id);

    // Alt goes down, then the host takes focus (Alt+Tab); the release is lost.
    meniscus.key(KEY_LEFTALT, true);
    meniscus.focus_lost();
    // Back in meniscus, a plain click must be a click, not a move.
    meniscus.pointer_motion(start.x + 10.0, start.y + 10.0);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(start.x + 60.0, start.y + 60.0);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = meniscus.snapshot();
    assert_eq!(origin(&snap, id), start, "the window must not move");
    client.roundtrip();
    assert_eq!(client.state.buttons.len(), 2, "the app gets the click");
}
