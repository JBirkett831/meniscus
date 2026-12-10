//! Milestone 4 (Motion) against a headless meniscus, on a clock the tests
//! move by hand (so nothing sleeps or flakes).

mod common;

use common::{Client, WIN_H, WIN_W, eventually};
use meniscus::{
    backend::none::Headless,
    model::{
        WindowId,
        motion::{BEAD_TRAVEL, CLOSE_TOTAL, MotionKind, PUT_AWAY, RESTORE, RISE_WAIT},
    },
    shell::input::BTN_LEFT,
};

const A: WindowId = WindowId(1);
const B: WindowId = WindowId(2);

fn kind_of(meniscus: &Headless, id: WindowId) -> Option<MotionKind> {
    meniscus
        .snapshot()
        .motions
        .into_iter()
        .find(|(m, _)| *m == id)
        .map(|(_, k)| k)
}

#[test]
fn a_new_window_falls_and_then_rests() {
    let meniscus = Headless::start();
    meniscus.set_clock(1_000);
    let mut client = Client::connect(&meniscus);
    let _a = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    assert_eq!(kind_of(&meniscus, A), Some(MotionKind::Fall));
    assert!(meniscus.snapshot().animating);

    meniscus.set_clock(1_500);
    assert_eq!(
        kind_of(&meniscus, A),
        Some(MotionKind::Fall),
        "still moving"
    );
    meniscus.set_clock(3_000);
    let snap = meniscus.snapshot();
    assert!(snap.motions.is_empty());
    assert!(
        !snap.animating,
        "nothing left moving: no more redraws asked for"
    );
}

#[test]
fn a_window_opened_by_another_travels_from_it() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    meniscus.set_clock(5_000);
    let from = eventually(&meniscus, |s| s.motions.is_empty())
        .page
        .drop(A)
        .unwrap()
        .centre;
    let token = client.activation_token(Some(&a.surface));
    let b = client.unmapped_toplevel();
    client.activate(&token, &b.surface);
    client.attach_buffer(&b.surface, WIN_W, WIN_H);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert_eq!(kind_of(&meniscus, B), Some(MotionKind::Travel { from }));
    // It lands beside its opener, clear of it, so the wire shows.
    let (a_drop, b_drop) = (snap.page.drop(A).unwrap(), snap.page.drop(B).unwrap());
    let page = snap.page.size();
    assert!(
        (b_drop.centre.x - a_drop.centre.x).abs()
            >= a_drop.outline_half(page).w + b_drop.outline_half(page).w
            || (b_drop.centre.y - a_drop.centre.y).abs()
                >= a_drop.outline_half(page).h + b_drop.outline_half(page).h,
        "{a_drop:?} and {b_drop:?} overlap"
    );
}

#[test]
fn a_wire_soon_after_showing_turns_a_fall_into_a_travel() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    meniscus.set_clock(5_000);
    eventually(&meniscus, |s| s.motions.is_empty());

    // B shows and starts falling; its opener's token arrives 100 ms later.
    let b = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert_eq!(kind_of(&meniscus, B), Some(MotionKind::Fall));
    meniscus.set_clock(5_100);
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &b.surface);
    assert!(matches!(
        kind_of(&meniscus, B),
        Some(MotionKind::Travel { .. })
    ));

    // Too late (600 ms in): it keeps falling.
    let c = client.mapped_toplevel();
    let c_id = WindowId(3);
    eventually(&meniscus, |s| s.page.drop(c_id).is_some());
    meniscus.set_clock(5_700);
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &c.surface);
    assert_eq!(kind_of(&meniscus, c_id), Some(MotionKind::Fall));
}

#[test]
fn a_falling_drop_already_answers_where_it_will_land() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let a = client.mapped_toplevel();
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    meniscus.set_clock(50); // still high above the page
    assert_eq!(kind_of(&meniscus, A), Some(MotionKind::Fall));
    let d = snap.page.drop(A).unwrap();
    meniscus.pointer_motion(d.centre.x, d.centre.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    meniscus.snapshot();
    client.roundtrip();
    assert!(
        client
            .state
            .buttons
            .iter()
            .any(|(s, _, p)| *p && *s == Some(a.surface.id().clone())),
        "the click reached the app: {:?}",
        client.state.buttons
    );
    // And it was asked for its page size, from its real shape, not its
    // falling one.
    let want = common::layout_size(&d);
    assert_eq!(client.state.configure_sizes.last(), Some(&want));
}

#[test]
fn a_closed_window_dries_away_and_is_then_gone() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    meniscus.set_clock(5_000);
    client.roundtrip();
    a.toplevel.destroy();
    a.xdg_surface.destroy();
    a.surface.destroy();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_none());
    assert_eq!(snap.ghosts, 1, "the drop dries away");
    assert!(snap.animating);
    meniscus.set_clock(5_000 + CLOSE_TOTAL as u64 / 2);
    assert_eq!(meniscus.snapshot().ghosts, 1);
    meniscus.set_clock(5_000 + CLOSE_TOTAL as u64);
    let snap = meniscus.snapshot();
    assert_eq!(snap.ghosts, 0);
    assert!(!snap.animating);
}

#[test]
fn a_bead_closing_leaves_no_ghost() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    meniscus.set_clock(5_000);
    // Put it away (Alt+M), then close it.
    meniscus.key(56 + 8, true);
    meniscus.key(50 + 8, true);
    meniscus.key(50 + 8, false);
    meniscus.key(56 + 8, false);
    eventually(&meniscus, |s| s.page.is_away(A));
    meniscus.set_clock(6_000); // done shrinking into its bead
    assert_eq!(meniscus.snapshot().ghosts, 0);
    client.roundtrip();
    a.toplevel.destroy();
    a.xdg_surface.destroy();
    a.surface.destroy();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.beads().is_empty());
    assert_eq!(snap.ghosts, 0);
}

#[test]
fn with_motion_off_nothing_moves_but_opened_drops_still_land_beside() {
    let meniscus = Headless::start();
    meniscus.set_motion(false);
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let token = client.activation_token(Some(&a.surface));
    let b = client.unmapped_toplevel();
    client.activate(&token, &b.surface);
    client.attach_buffer(&b.surface, WIN_W, WIN_H);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(snap.motions.is_empty() && !snap.animating);
    let (a_drop, b_drop) = (snap.page.drop(A).unwrap(), snap.page.drop(B).unwrap());
    assert!(
        (b_drop.centre.x - a_drop.centre.x).abs()
            >= a_drop.outline_half(snap.page.size()).w + b_drop.outline_half(snap.page.size()).w,
        "beside its opener"
    );
    client.roundtrip();
    b.toplevel.destroy();
    b.xdg_surface.destroy();
    b.surface.destroy();
    client.roundtrip();
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_none());
    assert_eq!(snap.ghosts, 0, "no drying ghost");
}

#[test]
fn windows_open_without_overlapping() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let a = client.mapped_toplevel();
    let _b = client.mapped_toplevel();
    let _c = client.mapped_toplevel();
    // And one opened by A, which goes beside A in free space.
    let token = client.activation_token(Some(&a.surface));
    let d = client.unmapped_toplevel();
    client.activate(&token, &d.surface);
    client.attach_buffer(&d.surface, WIN_W, WIN_H);
    let snap = eventually(&meniscus, |s| s.page.windows_bottom_to_top().len() == 4);
    let page = snap.page.size();
    let boxes: Vec<_> = snap
        .page
        .windows_bottom_to_top()
        .iter()
        .map(|&id| snap.page.drop(id).unwrap().bounds(page))
        .collect();
    for (i, (p, s)) in boxes.iter().enumerate() {
        for (q, t) in &boxes[i + 1..] {
            let overlap = p.x < q.x + t.w && q.x < p.x + s.w && p.y < q.y + t.h && q.y < p.y + s.h;
            assert!(!overlap, "{boxes:?}");
        }
    }
}

#[test]
fn putting_away_shrinks_into_the_bead_and_bringing_back_grows() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _a = client.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    meniscus.set_clock(5_000);
    // Alt+M
    meniscus.key(56 + 8, true);
    meniscus.key(50 + 8, true);
    meniscus.key(50 + 8, false);
    meniscus.key(56 + 8, false);
    let snap = eventually(&meniscus, |s| s.page.is_away(A));
    assert!(
        snap.page.drop(A).is_none(),
        "already away for clicks and focus"
    );
    assert_eq!(snap.ghosts, 1, "but still shrinking into its bead");
    assert!(snap.animating);
    meniscus.set_clock(5_000 + PUT_AWAY as u64);
    let snap = meniscus.snapshot();
    assert_eq!(snap.ghosts, 0);
    assert!(!snap.animating);

    // Click the bead: it grows back from where the bead is.
    let bead = snap.page.bead_position(A).unwrap();
    meniscus.pointer_motion(bead.x, bead.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    eventually(&meniscus, |s| !s.page.is_away(A));
    assert_eq!(
        kind_of(&meniscus, A),
        Some(MotionKind::Restore { from: bead })
    );
    meniscus.set_clock(5_000 + PUT_AWAY as u64 + RESTORE as u64);
    assert!(!meniscus.snapshot().animating);
}

fn alt_m(meniscus: &Headless) {
    meniscus.key(56 + 8, true);
    meniscus.key(50 + 8, true);
    meniscus.key(50 + 8, false);
    meniscus.key(56 + 8, false);
}

#[test]
fn a_bead_hanging_from_a_returning_drop_travels_out_of_it_after_it_returns() {
    let meniscus = Headless::start();
    meniscus.set_clock(0);
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let a = client.mapped_toplevel();
    let b = client.mapped_toplevel();
    let token = client.activation_token(Some(&a.surface));
    client.activate(&token, &b.surface);
    eventually(&meniscus, |s| s.page.signal().wires().len() == 1);
    meniscus.set_clock(5_000);
    // Put both away: B first (its bead hangs from A), then A.
    assert_eq!(meniscus.snapshot().page.focused(), Some(B));
    alt_m(&meniscus);
    eventually(&meniscus, |s| s.page.is_away(B));
    alt_m(&meniscus);
    eventually(&meniscus, |s| s.page.is_away(A));
    meniscus.set_clock(6_000);

    // Bring A back: B's bead waits until A has grown back, then pops in.
    let snap = meniscus.snapshot();
    let bead = snap.page.bead_position(A).unwrap();
    meniscus.pointer_motion(bead.x, bead.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    let snap = eventually(&meniscus, |s| !s.page.is_away(A));
    assert_eq!(snap.page.bead_anchor(B), Some(A));
    assert_eq!(snap.appearing, vec![(B, 6_000 + RESTORE as u64)]);
    meniscus.set_clock(6_000 + RESTORE as u64 + BEAD_TRAVEL as u64);
    let snap = meniscus.snapshot();
    assert!(snap.appearing.is_empty());
    assert!(!snap.animating);
}

/// A fresh path for a motion socket.
fn motion_socket(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("meniscus-rise-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("sock")
}

/// Connects to the motion socket as the app (this test process), asks for
/// shape lines and waits for window 0's.
fn shape_asker(meniscus: &Headless, name: &str) -> std::os::unix::net::UnixStream {
    use std::io::{BufRead, Write};
    let path = motion_socket(name);
    meniscus.serve_motion(path.clone());
    let mut stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    stream.write_all(b"shape\n").unwrap();
    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
    reader
        .get_ref()
        .set_read_timeout(Some(std::time::Duration::from_millis(50)))
        .unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        assert!(
            std::time::Instant::now() < end,
            "no shape line for window 0"
        );
        // A frame is needed for meniscus to read and answer.
        meniscus.set_clock(5_000);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok() && line.starts_with("shape 0 ") {
            return stream;
        }
    }
}

/// Sends `rise` and waits until meniscus has read it.
fn send_rise(meniscus: &Headless, stream: &mut std::os::unix::net::UnixStream, line: &[u8]) {
    use std::io::Write;
    let before = meniscus.snapshot().pending_rises;
    stream.write_all(line).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while meniscus.snapshot().pending_rises == before {
        assert!(std::time::Instant::now() < end, "rise never read");
        meniscus.set_clock(5_000);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A mapped and at rest at 5 s, asking for shape lines.
fn opener(
    meniscus: &Headless,
    client: &mut Client,
    name: &str,
) -> (common::Toplevel, std::os::unix::net::UnixStream) {
    meniscus.set_clock(0);
    let a = client.mapped_toplevel();
    meniscus.set_clock(5_000);
    eventually(meniscus, |s| {
        s.page.drop(A).is_some() && s.motions.is_empty()
    });
    let stream = shape_asker(meniscus, name);
    (a, stream)
}

/// Opens a window with an activation token from `a`.
fn open_from(client: &mut Client, a: &common::Toplevel) -> common::Toplevel {
    let token = client.activation_token(Some(&a.surface));
    let b = client.unmapped_toplevel();
    client.activate(&token, &b.surface);
    client.attach_buffer(&b.surface, WIN_W, WIN_H);
    b
}

fn rise_point(snap: &meniscus::backend::none::Snapshot) -> meniscus::model::Point {
    meniscus::model::surface_to_page(
        &snap.page.drop(A).unwrap(),
        meniscus::model::Size::new(WIN_W as f64, WIN_H as f64),
        100.0,
        50.0,
    )
}

#[test]
fn a_window_after_rise_rises_from_the_point() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (a, mut stream) = opener(&meniscus, &mut client, "rises");
    let from = rise_point(&meniscus.snapshot());
    send_rise(&meniscus, &mut stream, b"rise 0 100 50\n");
    let _b = open_from(&mut client, &a);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert_eq!(kind_of(&meniscus, B), Some(MotionKind::Rise { from }));
    assert!(snap.page.signal().partners(B).any(|p| p == A), "wired to A");
}

#[test]
fn an_expired_rise_is_a_travel() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (a, mut stream) = opener(&meniscus, &mut client, "expired");
    send_rise(&meniscus, &mut stream, b"rise 0 100 50\n");
    meniscus.set_clock(5_000 + RISE_WAIT + 1);
    let _b = open_from(&mut client, &a);
    eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(matches!(
        kind_of(&meniscus, B),
        Some(MotionKind::Travel { .. })
    ));
}

#[test]
fn a_rise_read_just_after_the_window_showed_still_counts() {
    use std::io::Write;
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (a, mut stream) = opener(&meniscus, &mut client, "late");
    let from = rise_point(&meniscus.snapshot());
    let _b = open_from(&mut client, &a);
    eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(matches!(
        kind_of(&meniscus, B),
        Some(MotionKind::Travel { .. })
    ));
    meniscus.set_clock(5_100);
    stream.write_all(b"rise 0 100 50\n").unwrap();
    let snap = eventually(&meniscus, |s| {
        s.motions
            .iter()
            .any(|&(id, k)| id == B && matches!(k, MotionKind::Rise { .. }))
    });
    assert_eq!(kind_of(&meniscus, B), Some(MotionKind::Rise { from }));
    assert_eq!(snap.pending_rises, 0, "used up");
}

#[test]
fn a_rise_is_used_once() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (a, mut stream) = opener(&meniscus, &mut client, "once");
    send_rise(&meniscus, &mut stream, b"rise 0 100 50\n");
    let _b = open_from(&mut client, &a);
    eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(matches!(
        kind_of(&meniscus, B),
        Some(MotionKind::Rise { .. })
    ));
    let _c = open_from(&mut client, &a);
    let c_id = WindowId(3);
    eventually(&meniscus, |s| s.page.drop(c_id).is_some());
    assert!(matches!(
        kind_of(&meniscus, c_id),
        Some(MotionKind::Travel { .. })
    ));
}

#[test]
fn with_motion_off_a_rise_just_appears() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (a, mut stream) = opener(&meniscus, &mut client, "off");
    send_rise(&meniscus, &mut stream, b"rise 0 100 50\n");
    meniscus.set_motion(false);
    let _b = open_from(&mut client, &a);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert!(snap.motions.is_empty() && !snap.animating);
    assert_eq!(snap.pending_rises, 0, "used up all the same");
    let page = snap.page.size();
    let (a_drop, b_drop) = (snap.page.drop(A).unwrap(), snap.page.drop(B).unwrap());
    assert!(
        (b_drop.centre.x - a_drop.centre.x).abs()
            >= a_drop.outline_half(page).w + b_drop.outline_half(page).w
            || (b_drop.centre.y - a_drop.centre.y).abs()
                >= a_drop.outline_half(page).h + b_drop.outline_half(page).h,
        "beside its opener"
    );
}

#[test]
fn a_rise_from_beyond_the_window_stays_on_its_edge() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (a, mut stream) = opener(&meniscus, &mut client, "huge");
    let corner = meniscus::model::surface_to_page(
        &meniscus.snapshot().page.drop(A).unwrap(),
        meniscus::model::Size::new(WIN_W as f64, WIN_H as f64),
        WIN_W as f64,
        WIN_H as f64,
    );
    send_rise(&meniscus, &mut stream, b"rise 0 1e308 1e308\n");
    let _b = open_from(&mut client, &a);
    eventually(&meniscus, |s| s.page.drop(B).is_some());
    let Some(MotionKind::Rise { from }) = kind_of(&meniscus, B) else {
        panic!("B doesn't rise");
    };
    assert!(from.x.is_finite() && from.y.is_finite());
    assert_eq!(from, corner, "the opener's corner");
}

#[test]
fn a_fixed_small_window_rises_into_its_small_drop() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (a, mut stream) = opener(&meniscus, &mut client, "small");
    let from = rise_point(&meniscus.snapshot());
    send_rise(&meniscus, &mut stream, b"rise 0 100 50\n");
    let token = client.activation_token(Some(&a.surface));
    let surface = client.compositor.create_surface(&client.qh, ());
    let xdg = client.wm_base.get_xdg_surface(&surface, &client.qh, ());
    let t = xdg.get_toplevel(&client.qh, ());
    t.set_min_size(360, 360);
    t.set_max_size(360, 360);
    surface.commit();
    client.roundtrip();
    client.activate(&token, &surface);
    client.attach_buffer(&surface, 360, 360);
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert_eq!(kind_of(&meniscus, B), Some(MotionKind::Rise { from }));
    // The bead grows into the small drop, not a standard one.
    let d = snap.page.drop(B).unwrap();
    assert_eq!(d.content, meniscus::model::Size::new(360.0, 360.0));
}

#[test]
fn only_an_apps_newest_rise_is_kept() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (_a, mut stream) = opener(&meniscus, &mut client, "flood");
    let mut lines = Vec::new();
    for i in 0..200 {
        lines.extend_from_slice(format!("rise 0 {i} 1\n").as_bytes());
    }
    send_rise(&meniscus, &mut stream, &lines);
    for _ in 0..5 {
        meniscus.set_clock(5_000);
        assert_eq!(meniscus.snapshot().pending_rises, 1);
    }
}

use wayland_client::Proxy;
