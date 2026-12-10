//! A window that asks for a fixed small size (min size = max size, as GTK
//! does for a non-resizable window) gets a small drop of that size.

mod common;

use common::{Client, WIN_H, WIN_W, eventually};
use meniscus::{backend::none::Headless, model::WindowId};

const A: WindowId = WindowId(1);
const B: WindowId = WindowId(2);

/// A toplevel that says min = max = `w` x `h` before its first commit, then
/// shows a buffer of the size it was first configured to.
fn fixed_toplevel(client: &mut Client, w: i32, h: i32) -> common::Toplevel {
    fixed_toplevel_of(client, None, w, h)
}

fn fixed_toplevel_of(
    client: &mut Client,
    app_id: Option<&str>,
    w: i32,
    h: i32,
) -> common::Toplevel {
    let surface = client.compositor.create_surface(&client.qh, ());
    let xdg_surface = client.wm_base.get_xdg_surface(&surface, &client.qh, ());
    let toplevel = xdg_surface.get_toplevel(&client.qh, ());
    if let Some(app_id) = app_id {
        toplevel.set_app_id(app_id.into());
    }
    toplevel.set_min_size(w, h);
    toplevel.set_max_size(w, h);
    surface.commit();
    client.roundtrip();
    let &(cw, ch) = client.state.configure_sizes.last().expect("a configure");
    client.attach_buffer(&surface, cw.max(1), ch.max(1));
    common::Toplevel {
        surface,
        xdg_surface,
        toplevel,
    }
}

#[test]
fn a_fixed_small_window_gets_a_small_drop_and_a_normal_one_does_not() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _normal = client.mapped_toplevel();
    let standard = client.state.configure_sizes[0];
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    let normal_before = meniscus.snapshot().page.drop(A).unwrap();
    client.roundtrip();

    client.state.configure_sizes.clear();
    let _fixed = fixed_toplevel(&mut client, 360, 360);
    // Its very first configure already carries the fixed size.
    assert_eq!(client.state.configure_sizes.first(), Some(&(360, 360)));
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    let d = snap.page.drop(B).unwrap();
    assert!(
        (d.content.w - 360.0).abs() <= 1.0 && (d.content.h - 360.0).abs() <= 1.0,
        "{:?}",
        d.content
    );
    // A square of content: its drop is a circle.
    assert_eq!(d.exponent(snap.page.size()), 2.0);
    // Later layouts keep asking for the fixed size. (The normal window is
    // told it lost focus, at its unchanged layout size.)
    meniscus.snapshot();
    client.roundtrip();
    let normal_layout = common::layout_size(&normal_before);
    assert!(
        client
            .state
            .configure_sizes
            .iter()
            .all(|&s| s == (360, 360) || s == normal_layout),
        "{:?}",
        client.state.configure_sizes
    );

    // The normal window beside it is as it was.
    assert!(standard.0 > 640 && standard.1 > 0, "{standard:?}");
    let normal = snap.page.drop(A).unwrap();
    assert_eq!(normal.content, normal_before.content);
    assert_eq!(
        normal.content,
        meniscus::model::Size::new(WIN_W as f64, WIN_H as f64)
    );
}

#[test]
fn too_big_or_not_fixed_gets_the_standard_first_size() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _plain = client.mapped_toplevel();
    let standard = client.state.configure_sizes[0];
    for (min, max) in [((800, 800), (800, 800)), ((200, 200), (360, 360))] {
        client.state.configure_sizes.clear();
        let surface = client.compositor.create_surface(&client.qh, ());
        let xdg = client.wm_base.get_xdg_surface(&surface, &client.qh, ());
        let t = xdg.get_toplevel(&client.qh, ());
        t.set_min_size(min.0, min.1);
        t.set_max_size(max.0, max.1);
        surface.commit();
        client.roundtrip();
        assert_eq!(
            client.state.configure_sizes.first(),
            Some(&standard),
            "{min:?} {max:?}"
        );
    }
}

#[test]
fn a_window_no_longer_fixed_goes_back_to_normal_sizing() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let fixed = fixed_toplevel(&mut client, 360, 360);
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let drop = snap.page.drop(A).unwrap();
    client.state.configure_sizes.clear();
    fixed.toplevel.set_min_size(0, 0);
    fixed.toplevel.set_max_size(0, 0);
    fixed.surface.commit();
    client.roundtrip();
    meniscus.snapshot();
    client.roundtrip();
    assert_eq!(
        client.state.configure_sizes.last(),
        Some(&common::layout_size(&drop)),
        "{:?}",
        client.state.configure_sizes
    );
}

#[test]
fn a_fixed_small_drop_is_not_remembered_for_its_app() {
    let dir = std::env::temp_dir().join(format!("meniscus-fixed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let meniscus = Headless::start();
    meniscus.use_memory_file(dir.join("state").join("drops"));
    let mut client = Client::connect(&meniscus);
    let place = fixed_toplevel_of(&mut client, Some("safnet"), 360, 360);
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    place.toplevel.destroy();
    place.xdg_surface.destroy();
    place.surface.destroy();
    client.roundtrip();
    eventually(&meniscus, |s| s.page.drop(A).is_none());

    // The app's next (normal) window opens at its own size, not the small one.
    let _main = client.mapped_toplevel_with_app_id("safnet");
    let snap = eventually(&meniscus, |s| s.page.drop(B).is_some());
    assert_eq!(
        snap.page.drop(B).unwrap().content,
        meniscus::model::Size::new(WIN_W as f64, WIN_H as f64)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
