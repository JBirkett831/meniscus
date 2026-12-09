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

// ---- The lock screen ----

const KEY_LEFTALT: u32 = 56 + 8;
const KEY_Q: u32 = 16 + 8;
const KEY_M: u32 = 50 + 8;
const KEY_A: u32 = 30 + 8;

fn tap(meniscus: &Headless, key: u32) {
    meniscus.key(key, true);
    meniscus.key(key, false);
}

#[test]
fn while_locked_only_the_lock_screen_gets_anything() {
    let meniscus = Headless::start();
    let mut app = Client::connect(&meniscus);
    let _seat = app.bind_seat();
    let window = app.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    app.roundtrip();
    assert_eq!(app.state.keyboard_focus, Some(window.surface.id()));

    let mut locker = Client::connect(&meniscus);
    let _lseat = locker.bind_seat();
    let (lock, lock_surface) = locker.lock_session();
    assert!(locker.state.locked, "the lock was confirmed");
    assert_eq!(
        locker.state.lock_sizes.last(),
        Some(&(SIZE.0 as u32, SIZE.1 as u32))
    );
    assert!(meniscus.snapshot().locked);

    // The app loses the keyboard and gets no keys, clicks or shortcuts.
    let d = meniscus.snapshot().page.drop(A).unwrap();
    app.state.keys = 0;
    app.state.buttons.clear();
    meniscus.pointer_motion(d.centre.x, d.centre.y);
    meniscus.pointer_button(BTN_LEFT, true);
    meniscus.pointer_button(BTN_LEFT, false);
    tap(&meniscus, KEY_A);
    meniscus.key(KEY_LEFTALT, true);
    tap(&meniscus, KEY_Q);
    tap(&meniscus, KEY_M);
    meniscus.key(KEY_LEFTALT, false);
    app.roundtrip();
    assert_ne!(app.state.keyboard_focus, Some(window.surface.id()));
    assert_eq!(app.state.keys, 0);
    assert!(app.state.buttons.is_empty());
    assert!(
        !app.state.closed.contains(&window.toplevel.id()),
        "Alt+Q is off"
    );
    assert!(!meniscus.snapshot().page.is_away(A), "Alt+M is off");
    // ...the lock screen gets them all.
    locker.roundtrip();
    assert_eq!(locker.state.keyboard_focus, Some(lock_surface.id()));
    assert!(locker.state.keys >= 2, "keys: {}", locker.state.keys);
    assert_eq!(locker.state.buttons.len(), 2);

    // Unlocking gives everything back.
    lock.unlock_and_destroy();
    locker.roundtrip();
    let snap = eventually(&meniscus, |s| !s.locked);
    assert_eq!(snap.page.drop(A), Some(d));
    app.roundtrip();
    assert_eq!(app.state.keyboard_focus, Some(window.surface.id()));
}

#[test]
fn a_lock_screen_that_dies_leaves_the_screen_locked() {
    let meniscus = Headless::start();
    let mut app = Client::connect(&meniscus);
    let _seat = app.bind_seat();
    let window = app.mapped_toplevel();
    eventually(&meniscus, |s| s.page.drop(A).is_some());
    {
        let mut locker = Client::connect(&meniscus);
        let _ = locker.lock_session();
        assert!(meniscus.snapshot().locked);
        // The lock client goes away without unlocking (it crashed).
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    let snap = meniscus.snapshot();
    assert!(snap.locked, "still locked");
    app.state.keys = 0;
    tap(&meniscus, KEY_A);
    app.roundtrip();
    assert_eq!(app.state.keys, 0);
    assert_ne!(app.state.keyboard_focus, Some(window.surface.id()));
}

// ---- Idle ----

#[test]
fn idle_is_noticed_and_input_ends_it() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let seat = client.bind_seat();
    let _n = client.idle_notification(&seat, 100);
    std::thread::sleep(std::time::Duration::from_millis(300));
    client.roundtrip();
    assert_eq!(client.state.idled, 1);
    meniscus.pointer_motion(10.0, 10.0);
    client.roundtrip();
    assert_eq!(client.state.resumed, 1);
}

#[test]
fn a_video_playing_keeps_the_screen_awake() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let seat = client.bind_seat();
    let video = client.mapped_toplevel();
    let inhibitor = client.inhibit_idle(&video.surface);
    let _n = client.idle_notification(&seat, 100);
    std::thread::sleep(std::time::Duration::from_millis(300));
    client.roundtrip();
    assert_eq!(client.state.idled, 0, "inhibited");
    inhibitor.destroy();
    client.roundtrip();
    std::thread::sleep(std::time::Duration::from_millis(300));
    client.roundtrip();
    assert_eq!(client.state.idled, 1, "idle again once the video stops");
}

// ---- Pointer lock (Blender, games) ----

#[test]
fn an_app_can_lock_the_pointer_and_still_get_raw_motion() {
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let app = client.mapped_toplevel();
    let c = eventually(&meniscus, |s| s.page.drop(A).is_some())
        .page
        .drop(A)
        .unwrap()
        .centre;
    meniscus.pointer_motion(c.x, c.y);
    client.roundtrip();
    client.lock_pointer(&app.surface);
    meniscus.pointer_motion(c.x + 1.0, c.y); // the lock takes hold over the app
    client.roundtrip();
    assert!(client.state.pointer_locked, "the lock is on");

    let here = meniscus.snapshot().pointer;
    client.state.motions.clear();
    client.state.relative.clear();
    meniscus.pointer_motion(c.x + 41.0, c.y + 10.0);
    client.roundtrip();
    assert_eq!(meniscus.snapshot().pointer, here, "the pointer stays put");
    assert!(client.state.motions.is_empty(), "no ordinary motion");
    assert_eq!(
        client.state.relative,
        vec![(40.0, 10.0)],
        "but raw motion arrives"
    );
}

// ---- Screen copies (sharing, screenshots) ----

#[test]
fn a_screen_copy_gets_the_page() {
    if meniscus::backend::offscreen::gpu_renderer().is_err() {
        eprintln!("skipping: no GPU");
        return;
    }
    let meniscus = Headless::start();
    let mut client = Client::connect(&meniscus);
    let (w, h, pixels) = client.copy_screen(&meniscus, None).expect("copy failed");
    assert_eq!((w, h), (SIZE.0 as u32, SIZE.1 as u32));
    // The empty page, #fbfbfa, as ARGB8888 bytes (B, G, R, A), in the middle.
    let i = ((h / 2 * w + w / 2) * 4) as usize;
    assert_eq!(&pixels[i..i + 4], &[0xfa, 0xfb, 0xfb, 0xff]);

    // A region: just that part, its own size.
    let (rw, rh, _) = client
        .copy_screen(&meniscus, Some((100, 50, 64, 32)))
        .expect("region copy failed");
    assert_eq!((rw, rh), (64, 32));
}

#[test]
fn a_screen_copy_shows_the_drops() {
    if meniscus::backend::offscreen::gpu_renderer().is_err() {
        eprintln!("skipping: no GPU");
        return;
    }
    let meniscus = Headless::start();
    meniscus.set_motion(false);
    let mut client = Client::connect(&meniscus);
    let _app = client.mapped_toplevel(); // filled with 0x80 grey
    let c = eventually(&meniscus, |s| s.page.drop(A).is_some())
        .page
        .drop(A)
        .unwrap()
        .centre;
    let (w, _, pixels) = client.copy_screen(&meniscus, None).expect("copy failed");
    let i = ((c.y as u32 * w + c.x as u32) * 4) as usize;
    assert_ne!(
        &pixels[i..i + 4],
        &[0xfa, 0xfb, 0xfb, 0xff],
        "the app is in the copy"
    );
}

// ---- Screenshots (Print, Alt+Print) ----

const KEY_SYSRQ: u32 = 99 + 8;
const KEY_LEFTSHIFT: u32 = 42 + 8;
const KEY_3: u32 = 4 + 8;

/// A fresh, empty folder for one test's screenshots.
fn shots_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "meniscus-shots-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The screenshots saved in `dir`, sorted.
fn pngs(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("Screenshot ") && name.ends_with(".png")
        })
        .collect();
    out.sort();
    out
}

/// (width, height, RGBA pixels) of a saved PNG.
fn decode(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::fs::File::open(path).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

fn no_gpu() -> bool {
    if meniscus::backend::offscreen::gpu_renderer().is_err() {
        eprintln!("skipping: no GPU");
        return true;
    }
    false
}

#[test]
fn print_saves_the_pointers_monitor_as_a_png() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("print");
    meniscus.set_shots_dir(dir.clone());
    meniscus.add_monitor("HDMI-A-1", 1280, 720, 1.0);
    meniscus.pointer_motion(SIZE.0 as f64 + 300.0, 200.0);
    tap(&meniscus, KEY_SYSRQ);
    eventually(&meniscus, |_| !pngs(&dir).is_empty());
    let files = pngs(&dir);
    assert_eq!(files.len(), 1, "{files:?}");
    let (w, h, px) = decode(&files[0]);
    assert_eq!((w, h), (1280, 720));
    for i in (0..px.len() / 4).step_by(997) {
        assert_eq!(px[i * 4 + 3], 255, "pixel {i} is opaque");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alt_print_saves_the_focused_drop_on_transparent() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    meniscus.set_motion(false);
    let dir = shots_dir("alt-print");
    meniscus.set_shots_dir(dir.clone());
    let mut client = Client::connect(&meniscus);
    let _seat = client.bind_seat();
    let _app = client.mapped_toplevel(); // filled with 0x80 grey
    let snap = eventually(&meniscus, |s| s.page.drop(A).is_some());
    let drop = snap.page.drop(A).unwrap();
    let crop = meniscus::model::screenshot::crop(&drop, snap.page.size(), 1.0, SIZE).unwrap();
    meniscus.key(KEY_LEFTALT, true);
    tap(&meniscus, KEY_SYSRQ);
    meniscus.key(KEY_LEFTALT, false);
    eventually(&meniscus, |_| !pngs(&dir).is_empty());
    let files = pngs(&dir);
    assert_eq!(files.len(), 1, "{files:?}");
    let (w, h, px) = decode(&files[0]);
    assert_eq!((w as i32, h as i32), (crop.w, crop.h));
    assert_eq!(px[3], 0, "the corner is transparent");
    let (cx, cy) = (drop.centre.x as i32 - crop.x, drop.centre.y as i32 - crop.y);
    let i = ((cy * crop.w + cx) * 4) as usize;
    assert_eq!(px[i + 3], 255, "the middle is opaque");
    assert_ne!(&px[i..i + 3], &[0xfb, 0xfb, 0xfa], "the app is in it");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alt_print_with_no_drop_takes_the_screen() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("alt-print-none");
    meniscus.set_shots_dir(dir.clone());
    meniscus.key(KEY_LEFTALT, true);
    tap(&meniscus, KEY_SYSRQ);
    meniscus.key(KEY_LEFTALT, false);
    eventually(&meniscus, |_| !pngs(&dir).is_empty());
    let files = pngs(&dir);
    assert_eq!(files.len(), 1, "{files:?}");
    let (w, h, _) = decode(&files[0]);
    assert_eq!((w as i32, h as i32), SIZE);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_shots_in_a_second_keep_both() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("two");
    meniscus.set_shots_dir(dir.clone());
    tap(&meniscus, KEY_SYSRQ);
    tap(&meniscus, KEY_SYSRQ);
    eventually(&meniscus, |_| pngs(&dir).len() >= 2);
    let files = pngs(&dir);
    assert_eq!(files.len(), 2, "{files:?}");
    for f in &files {
        let (w, h, _) = decode(f);
        assert_eq!((w as i32, h as i32), SIZE);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn locked_print_takes_nothing() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("locked");
    meniscus.set_shots_dir(dir.clone());
    let mut locker = Client::connect(&meniscus);
    let _seat = locker.bind_seat();
    let (lock, _lock_surface) = locker.lock_session();
    assert!(meniscus.snapshot().locked);
    tap(&meniscus, KEY_SYSRQ);
    meniscus.snapshot();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(pngs(&dir).is_empty(), "nothing saved while locked");
    // Unlocked, Print works again (so the test above proves something).
    lock.unlock_and_destroy();
    locker.roundtrip();
    eventually(&meniscus, |s| !s.locked);
    tap(&meniscus, KEY_SYSRQ);
    eventually(&meniscus, |_| !pngs(&dir).is_empty());
    assert_eq!(pngs(&dir).len(), 1, "Print saves once unlocked");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_shot_goes_to_the_clipboard_and_says_so() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("clipboard");
    meniscus.set_shots_dir(dir.clone());
    tap(&meniscus, KEY_SYSRQ);
    let snap = eventually(&meniscus, |s| s.clipboard_png.is_some());
    let files = pngs(&dir);
    assert_eq!(files.len(), 1, "{files:?}");
    let len = std::fs::metadata(&files[0]).unwrap().len() as usize;
    assert_eq!(
        snap.clipboard_png,
        Some(len),
        "the clipboard holds the picture"
    );
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        snap.spawned.iter().any(|argv| {
            argv.first().is_some_and(|c| c == "notify-send")
                && argv.iter().any(|a| a.contains("Screenshot saved"))
                && argv.iter().any(|a| a.contains(&name))
        }),
        "a notice names the file: {:?}",
        snap.spawned
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_flash_is_brief_and_not_in_the_picture() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("flash");
    meniscus.set_shots_dir(dir.clone());
    meniscus.set_clock(10_000);
    tap(&meniscus, KEY_SYSRQ);
    let snap = eventually(&meniscus, |s| s.clipboard_png.is_some());
    assert!(snap.clipboard_png.is_some(), "the shot was taken");
    assert!(snap.animating, "the flash is showing");
    // A second shot while the flash is live: the flash is not in it.
    meniscus.set_clock(10_050);
    assert!(meniscus.snapshot().animating, "the flash is still showing");
    tap(&meniscus, KEY_SYSRQ);
    eventually(&meniscus, |_| pngs(&dir).len() >= 2);
    let files = pngs(&dir);
    assert_eq!(files.len(), 2, "{files:?}");
    let second = files
        .iter()
        .max_by_key(|f| std::fs::metadata(f).unwrap().modified().unwrap())
        .unwrap();
    let (w, h, px) = decode(second);
    let i = (((h / 2) * w + w / 2) * 4) as usize;
    assert_eq!(&px[i..i + 3], &[0xfb, 0xfb, 0xfa], "no white flash in it");
    meniscus.set_clock(10_050 + 300);
    assert!(!meniscus.snapshot().animating, "the flash is over");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Motion off is an accessibility choice: no white flash then.
#[test]
fn with_motion_off_a_shot_does_not_flash() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    meniscus.set_motion(false);
    let dir = shots_dir("no-flash");
    meniscus.set_shots_dir(dir.clone());
    meniscus.set_clock(10_000);
    tap(&meniscus, KEY_SYSRQ);
    let snap = eventually(&meniscus, |s| s.clipboard_png.is_some());
    assert!(snap.clipboard_png.is_some(), "the shot was taken");
    assert!(!snap.animating, "no flash");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Mac shortcut (Mod+Shift+3; Mod is Alt in headless, Super on a Mac)
/// goes through the real key path: with Shift held xkb reports `#`, so it
/// only works by falling back to the key's unshifted symbol.
#[test]
fn mod_shift_3_takes_a_screenshot() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("mod-shift-3");
    meniscus.set_shots_dir(dir.clone());
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_LEFTSHIFT, true);
    tap(&meniscus, KEY_3);
    meniscus.key(KEY_LEFTSHIFT, false);
    meniscus.key(KEY_LEFTALT, false);
    eventually(&meniscus, |_| !pngs(&dir).is_empty());
    let files = pngs(&dir);
    assert_eq!(files.len(), 1, "{files:?}");
    let (w, h, _) = decode(&files[0]);
    assert_eq!((w as i32, h as i32), SIZE);
    let _ = std::fs::remove_dir_all(&dir);
}

const KEY_SPACE: u32 = 57 + 8;

/// Mod+Shift+3 with the ring open takes the shot, like Print does; the
/// `#` is not typed into the ring.
#[test]
fn mod_shift_3_with_the_ring_open_takes_the_shot() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("ring-open");
    meniscus.set_shots_dir(dir.clone());
    meniscus.key(KEY_LEFTALT, true);
    tap(&meniscus, KEY_SPACE);
    meniscus.key(KEY_LEFTALT, false);
    eventually(&meniscus, |s| s.ring.is_some());
    meniscus.key(KEY_LEFTALT, true);
    meniscus.key(KEY_LEFTSHIFT, true);
    tap(&meniscus, KEY_3);
    meniscus.key(KEY_LEFTSHIFT, false);
    meniscus.key(KEY_LEFTALT, false);
    eventually(&meniscus, |_| !pngs(&dir).is_empty());
    let snap = meniscus.snapshot();
    let (ring, _) = snap.ring.expect("the ring is still open");
    assert_eq!(ring.filter, "", "nothing typed into the ring");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy taken by another tool while the flash is live has no flash in it.
#[test]
fn a_screen_copy_during_the_flash_has_no_flash() {
    if no_gpu() {
        return;
    }
    let meniscus = Headless::start();
    let dir = shots_dir("copy-flash");
    meniscus.set_shots_dir(dir.clone());
    let mut client = Client::connect(&meniscus);
    meniscus.set_clock(10_000);
    tap(&meniscus, KEY_SYSRQ);
    eventually(&meniscus, |s| s.clipboard_png.is_some());
    meniscus.set_clock(10_050);
    assert!(meniscus.snapshot().animating, "the flash is showing");
    let (w, h, pixels) = client.copy_screen(&meniscus, None).expect("copy failed");
    let i = ((h / 2 * w + w / 2) * 4) as usize;
    assert_eq!(
        &pixels[i..i + 4],
        &[0xfa, 0xfb, 0xfb, 0xff],
        "no flash in it"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
