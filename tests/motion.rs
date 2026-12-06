//! Milestone 4 (Motion) against a headless meniscus, on a clock the tests
//! move by hand (so nothing sleeps or flakes).

mod common;

use common::{Client, WIN_H, WIN_W, eventually};
use meniscus::{
    backend::none::Headless,
    model::{
        WindowId,
        motion::{BEAD_TRAVEL, CLOSE_TOTAL, MotionKind, PUT_AWAY, RESTORE},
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
    // And it was asked to be its real size, not its falling shape.
    let want = (d.content.w.round() as i32, d.content.h.round() as i32);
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

use wayland_client::Proxy;
