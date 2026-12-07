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
    snap.page.drop(id).unwrap().content_origin()
}

#[test]
fn a_toplevel_with_a_buffer_appears_once() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| !s.page.windows_bottom_to_top().is_empty());
    let windows = snap.page.windows_bottom_to_top();
    assert_eq!(windows.len(), 1);
    let drop = snap.page.drop(windows[0]).unwrap();
    let (origin, size) = (drop.content_origin(), drop.content);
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
    let a_drop = snap.page.drop(ids[0]).unwrap();

    // Just inside a's left edge, where b (offset by 32 px) doesn't reach.
    let inner = a_drop.inner_half(snap.page.size());
    meniscus.pointer_motion(a_drop.centre.x - inner.w + 5.0, a_drop.centre.y);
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
    let c = snap.page.drop(id).unwrap().centre;

    meniscus.pointer_motion(c.x, c.y);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(c.x + 50.0, c.y + 20.0);
    // Another button during the move must neither end it nor reach the app.
    meniscus.pointer_button(BTN_RIGHT, true);
    meniscus.pointer_button(BTN_RIGHT, false);
    meniscus.pointer_motion(c.x + 100.0, c.y + 50.0);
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
    let a_id = snap.page.focused().unwrap();
    let a_centre = snap.page.drop(a_id).unwrap().centre;

    // A gets the pointer while it's under it. Then A moves off to the left,
    // so the next window opens in the free middle, under the resting pointer.
    meniscus.pointer_motion(a_centre.x, a_centre.y);
    client.roundtrip();
    assert_eq!(client.state.pointer_focus, Some(a.surface.id()));
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(a_centre.x - 600.0, a_centre.y);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
    // Rest the pointer where the second window will appear (the middle).
    meniscus.pointer_motion(a_centre.x, a_centre.y);
    client.roundtrip();
    client.state.buttons.clear();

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
    let c = snap.page.drop(id).unwrap().centre;
    meniscus.pointer_motion(c.x, c.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(c.x + 50.0, c.y + 50.0);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = meniscus.snapshot();
    assert_eq!(origin(&snap, id), start, "the window must not move");
    client.roundtrip();
    assert_eq!(client.state.buttons.len(), 2, "the app gets the click");
}

// ---- Milestone 2: drops ----

/// A point on the water just below the content of a drop.
fn below_content(snap: &meniscus::backend::none::Snapshot, id: WindowId) -> Point {
    let d = snap.page.drop(id).unwrap();
    Point::new(d.centre.x, d.centre.y + d.content.h / 2.0 + d.ring() / 2.0)
}

#[test]
fn scrolling_on_the_water_resizes_without_asking_the_app_and_the_app_sees_no_scroll() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let water = below_content(&snap, id);
    client.state.configure_sizes.clear();

    meniscus.pointer_motion(water.x, water.y);
    for _ in 0..20 {
        meniscus.scroll(-15.0); // one notch up: grow
    }
    let snap = meniscus.snapshot();
    let content = snap.page.drop(id).unwrap().content;
    let expected = WIN_W as f64 * 1.08f64.powi(20);
    assert!(
        (content.w - expected).abs() < 0.01,
        "{} vs {expected}",
        content.w
    );
    client.roundtrip();
    assert_eq!(
        client.state.axis_events, 0,
        "the app must not see the scroll"
    );
    // The app keeps its layout: it is only drawn bigger.
    let sizes = &client.state.configure_sizes;
    assert!(sizes.is_empty(), "configures: {sizes:?}");
}

#[test]
fn scrolling_on_the_app_goes_to_the_app_and_alt_scroll_resizes() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let centre = snap.page.drop(id).unwrap().centre;

    meniscus.pointer_motion(centre.x, centre.y);
    meniscus.scroll(30.0);
    let before = meniscus.snapshot().page.drop(id).unwrap().content;
    assert_eq!(
        before.w, WIN_W as f64,
        "plain scroll over the app doesn't resize"
    );
    client.roundtrip();
    assert!(client.state.axis_events > 0, "the app gets the scroll");

    meniscus.key(KEY_LEFTALT, true);
    meniscus.scroll(15.0); // one notch down: shrink
    meniscus.key(KEY_LEFTALT, false);
    let after = meniscus.snapshot().page.drop(id).unwrap().content;
    assert!((after.w - WIN_W as f64 / 1.08).abs() < 0.01);
}

#[test]
fn an_app_that_picks_its_own_size_is_followed() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let water = below_content(&snap, id);

    meniscus.pointer_motion(water.x, water.y);
    meniscus.scroll(-15.0);
    meniscus.snapshot();
    client.roundtrip(); // gets and acks its page size...
    client.attach_buffer(&t.surface, 300, 300); // ...but draws 300 x 300 anyway
    // The drop takes the app's (square) shape, keeping its width.
    let w = meniscus.snapshot().page.drop(id).unwrap().content.w;
    let snap = eventually(&meniscus, |s| s.page.drop(id).unwrap().content.h == w);
    assert_eq!(snap.page.drop(id).unwrap().content.w, w);
}

#[test]
fn a_small_drop_shows_the_whole_app_and_the_pointer_is_scaled_to_match() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let t = client.unmapped_toplevel();
    t.toplevel.set_min_size(160, 100);
    client.attach_buffer(&t.surface, WIN_W, WIN_H);
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let centre = snap.page.drop(id).unwrap().centre;

    // Shrink it to half its size, below the app's minimum (Alt + scroll
    // over its middle): 1.08^9 is about 2.
    meniscus.pointer_motion(centre.x, centre.y);
    meniscus.key(KEY_LEFTALT, true);
    for _ in 0..9 {
        meniscus.scroll(15.0);
    }
    meniscus.key(KEY_LEFTALT, false);
    let d = meniscus.snapshot().page.drop(id).unwrap();
    let scale = d.content.w / WIN_W as f64;
    assert!((scale - 0.5).abs() < 0.01, "{:?}", d.content);
    client.roundtrip();
    // The app keeps its layout (its page size); it is drawn shrunk.
    assert_eq!(
        client.state.configure_sizes.last(),
        Some(&common::layout_size(&d))
    );

    // The pointer, as the app sees it, is scaled up by the same amount.
    let o = d.content_origin();
    let o = (o.x.round(), o.y.round());
    client.state.motions.clear();
    meniscus.pointer_motion(o.0 + 40.0, o.1 + 20.0);
    client.roundtrip();
    let (x, y) = *client.state.motions.last().expect("a motion");
    assert!(
        (x - 40.0 / scale).abs() < 0.01 && (y - 20.0 / scale).abs() < 0.01,
        "{x}, {y}"
    );
    // Clicks reach the app at any size...
    client.state.buttons.clear();
    meniscus.pointer_button(BTN_LEFT, true);
    // ...and a drag out of the drop keeps the same scale.
    meniscus.pointer_motion(o.0 + 140.0, o.1 + 20.0);
    meniscus.pointer_button(BTN_LEFT, false);
    client.roundtrip();
    assert!(
        client
            .state
            .buttons
            .iter()
            .any(|(s, _, p)| *p && *s == Some(t.surface.id().clone())),
        "the click reached the app: {:?}",
        client.state.buttons
    );
    let (x, _) = *client.state.motions.last().expect("a motion");
    assert!((x - 140.0 / scale).abs() < 0.01, "{x}");
}

#[test]
fn alt_f_spreads_into_a_puddle_then_the_full_screen_and_back() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    const KEY_F: u32 = 33 + 8;
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_F, true);
    meniscus.key(KEY_F, false);
    let puddle = meniscus.snapshot().page.drop(id).unwrap();
    let expected = meniscus::model::Drop::puddle_content(
        2.0,
        meniscus::model::Size::new(SIZE.0 as f64, SIZE.1 as f64),
    );
    assert!((puddle.content.w - expected.w).abs() < 0.01);
    meniscus.key(KEY_F, true);
    meniscus.key(KEY_F, false);
    let full = meniscus.snapshot().page.drop(id).unwrap();
    assert_eq!(full.content.w, SIZE.0 as f64);
    assert_eq!(full.content.h, SIZE.1 as f64);
    // The app is asked to fill the screen, maximized (xdg state 1).
    client.roundtrip();
    assert_eq!(client.state.configure_sizes.last(), Some(&SIZE));
    let maximized = |c: &Client| c.state.last_states[&t.toplevel.id()].contains(&1);
    assert!(maximized(&client));
    meniscus.key(KEY_F, true);
    meniscus.key(KEY_F, false);
    meniscus.key(KEY_LEFTALT, false);
    let back = meniscus.snapshot().page.drop(id).unwrap();
    assert_eq!(back.content.w, WIN_W as f64);
    client.roundtrip();
    assert!(!maximized(&client));
}

#[test]
fn a_big_app_is_capped_and_asked_for_its_page_size_not_followed() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let t = client.unmapped_toplevel();
    client.state.configure_sizes.clear();
    // The app draws twice at its own size before it reads our request
    // (Firefox does this). Note: the headless backend answers with a frame
    // right away, so this doesn't recreate the exact race seen with Firefox
    // on a real 60 Hz screen; the live Firefox screenshot covers that.
    client.commit_buffer(&t.surface, 2000, 1000);
    client.commit_buffer(&t.surface, 2000, 1000);
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let content = snap.page.drop(id).unwrap().content;
    let cap = 1080.0 * meniscus::model::NEW_DROP_MAX;
    assert!(
        content.h <= cap + 0.01,
        "drop must stay capped: {content:?}"
    );
    client.roundtrip();
    let asked = *client.state.configure_sizes.last().expect("a size request");
    assert_eq!(asked, common::layout_size(&snap.page.drop(id).unwrap()));
}

#[test]
fn a_new_app_is_offered_a_sensible_size_instead_of_guessing() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _t = client.unmapped_toplevel();
    let want = meniscus::model::Page::new(meniscus::model::Size::new(SIZE.0 as f64, SIZE.1 as f64))
        .new_app_size();
    assert_eq!(
        client.state.configure_sizes.first(),
        Some(&(want.w as i32, want.h as i32)),
        "the first configure must carry a size"
    );
}

#[test]
fn a_resize_keeps_to_its_drop_when_the_pointer_ends_up_over_another() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let a = snap.page.focused().unwrap();
    let _b = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some_and(|f| f != a));
    let b = snap.page.focused().unwrap();

    // Put B exactly on top of A (same size), so B's ring covers A's.
    let ca = snap.page.drop(a).unwrap().centre;
    let cb = snap.page.drop(b).unwrap().centre;
    meniscus.pointer_motion(cb.x, cb.y);
    meniscus.key(KEY_LEFTALT, true);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_motion(ca.x, ca.y);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.key(KEY_LEFTALT, false);
    let snap = meniscus.snapshot();
    let a_before = snap.page.drop(a).unwrap().content;

    // Shrink B from its ring: B's ring soon leaves the pointer, which is
    // then over A's ring. The gesture must stay with B.
    let water = below_content(&snap, b);
    meniscus.pointer_motion(water.x, water.y);
    for _ in 0..10 {
        meniscus.scroll(15.0); // one notch down: shrink
    }
    let snap = meniscus.snapshot();
    assert_eq!(
        snap.page.drop(a).unwrap().content,
        a_before,
        "A must not change"
    );
    let b_w = snap.page.drop(b).unwrap().content.w;
    assert!(
        (b_w - WIN_W as f64 / 1.08f64.powi(10)).abs() < 0.01,
        "B: {b_w}"
    );
}

#[test]
fn an_app_can_go_full_screen_and_come_back() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let drop_size = |s: &meniscus::backend::none::Snapshot| {
        let c = s.page.drop(id).unwrap().content;
        (c.w.round() as i32, c.h.round() as i32)
    };
    let before = drop_size(&snap);
    // xdg_toplevel states: 1 maximized, 2 fullscreen.
    let states = |c: &Client| c.state.last_states[&t.toplevel.id()].clone();
    // Roundtrip until the app has been told (or not told) "fullscreen".
    let wait_for = |c: &mut Client, on: bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while states(c).contains(&2) != on && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
            c.roundtrip();
        }
    };

    // Full screen fills the drop, whatever its size: the drop stays put.
    t.toplevel.set_fullscreen(None);
    wait_for(&mut client, true);
    assert!(states(&client).contains(&2), "told it is fullscreen");
    assert!(!states(&client).contains(&1), "not maximized");
    // At its page size, like any app: it is drawn scaled into its drop.
    let layout = common::layout_size(&meniscus.snapshot().page.drop(id).unwrap());
    assert_eq!(client.state.configure_sizes.last(), Some(&layout));
    let snap = meniscus.snapshot();
    assert_eq!(drop_size(&snap), before, "the drop keeps its size");
    assert!(!snap.page.is_full(id), "the drop is not grown to the page");

    t.toplevel.unset_fullscreen();
    wait_for(&mut client, false);
    assert!(!states(&client).contains(&2));
    assert_eq!(drop_size(&meniscus.snapshot()), before);
}

/// Snap a size down to whole 9 x 19 character cells, as Emacs (pgtk) and
/// cell-snapping terminals do.
fn snap_to_cells((w, h): (i32, i32)) -> (i32, i32) {
    (w / 9 * 9, h / 19 * 19)
}

#[test]
fn an_app_that_snaps_to_character_cells_settles_at_once() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    // 16:10, so its page size is limited by the page's height and every
    // snap makes it a little narrower.
    let t = client.unmapped_toplevel();
    client.attach_buffer(&t.surface, 1280, 800);
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    // Answer every size request the way a cell-snapping app does.
    let mut answered = 0;
    for _ in 0..10 {
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            meniscus.snapshot();
            client.roundtrip();
        }
        let n = client.state.configure_sizes.len();
        if n == answered {
            break;
        }
        answered = n;
        let asked = *client.state.configure_sizes.last().unwrap();
        let (w, h) = snap_to_cells(asked);
        client.attach_buffer(&t.surface, w, h);
        meniscus.snapshot();
    }
    let sizes = &client.state.configure_sizes;
    // Asked once before it shows and once more as it shows (both for its
    // page size); its snapped answer is taken, not argued with.
    assert!(sizes.len() <= 2, "configures: {sizes:?}");
    // The drop has the app's shape, and stays a sensible size.
    let content = meniscus.snapshot().page.drop(id).unwrap().content;
    let (w, h) = snap_to_cells(*sizes.last().unwrap());
    assert!(
        (content.w / content.h - w as f64 / h as f64).abs() < 0.01,
        "{content:?} vs {w}x{h}"
    );
}

#[test]
fn a_fixed_size_app_grown_by_hand_stays_grown() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    client.roundtrip(); // gets and acks its page size, but stays WIN_W x WIN_H
    client.attach_buffer(&t.surface, WIN_W, WIN_H);
    let water = below_content(&meniscus.snapshot(), id);
    meniscus.pointer_motion(water.x, water.y);
    for _ in 0..5 {
        meniscus.scroll(-15.0); // grow
    }
    let grown = meniscus.snapshot().page.drop(id).unwrap().content;
    assert!(grown.w > WIN_W as f64 * 1.4);
    // The app draws again, still at its own size: the drop stays grown.
    client.attach_buffer(&t.surface, WIN_W, WIN_H);
    meniscus.snapshot();
    assert_eq!(meniscus.snapshot().page.drop(id).unwrap().content, grown);
}

#[test]
fn when_the_app_changes_size_under_a_still_pointer_it_hears_the_new_position() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let d = snap.page.drop(id).unwrap();
    let o = d.content_origin();
    let o = (o.x.round(), o.y.round());
    meniscus.pointer_motion(o.0 + 80.0, o.1 + 45.0);
    meniscus.pointer_motion(o.0 + 90.0, o.1 + 45.0);
    client.roundtrip();
    assert_eq!(client.state.motions.last(), Some(&(90.0, 45.0)));
    // The app draws twice as big (same shape): it is now shown at half
    // scale, so the still pointer is twice as far into it.
    client.state.motions.clear();
    client.attach_buffer(&t.surface, WIN_W * 2, WIN_H * 2);
    meniscus.snapshot();
    client.roundtrip();
    assert_eq!(client.state.motions.last(), Some(&(180.0, 90.0)));
}

#[test]
fn raw_motion_during_a_held_click_is_scaled_like_the_click() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _t = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.focused().is_some());
    let id = snap.page.focused().unwrap();
    let centre = snap.page.drop(id).unwrap().centre;
    // Shrink to half size (Alt + scroll over its middle).
    meniscus.pointer_motion(centre.x, centre.y);
    meniscus.key(KEY_LEFTALT, true);
    for _ in 0..9 {
        meniscus.scroll(15.0);
    }
    meniscus.key(KEY_LEFTALT, false);
    let d = meniscus.snapshot().page.drop(id).unwrap();
    let scale = d.content.w / WIN_W as f64;
    client.listen_for_raw_motion();
    meniscus.pointer_motion(d.centre.x, d.centre.y);
    meniscus.pointer_button(BTN_LEFT, true);
    // Out of the drop, with the button held: the app still has the pointer.
    meniscus.pointer_motion(d.centre.x + 400.0, d.centre.y);
    client.roundtrip();
    client.state.relative.clear();
    meniscus.pointer_motion(d.centre.x + 410.0, d.centre.y);
    meniscus.pointer_button(BTN_LEFT, false);
    client.roundtrip();
    let (dx, _) = *client.state.relative.last().expect("raw motion");
    assert!((dx - 10.0 / scale).abs() < 0.01, "{dx}");
}
