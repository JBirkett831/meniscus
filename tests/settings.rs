//! settings.toml read live by a headless meniscus.

mod common;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use meniscus::backend::none::{Headless, Snapshot};

fn file(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("meniscus-settings-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("settings.toml")
}

/// Replace the file the way the Settings app does (temp + rename).
fn write(path: &PathBuf, text: &str) {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

/// Wait (up to 4 s: the file is checked every second) for `check`.
fn soon(meniscus: &Headless, check: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let snap = meniscus.snapshot();
        if check(&snap) || Instant::now() > deadline {
            return snap;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn settings_are_read_at_start_and_again_when_the_file_changes() {
    let path = file("live");
    write(
        &path,
        "[power]\nlock_after = 120\n[keyboard]\nrepeat_rate = 50\n",
    );
    let meniscus = Headless::start();
    meniscus.watch_settings(path.clone());
    let snap = meniscus.snapshot();
    assert_eq!(snap.settings.power.lock_after, 120);
    assert_eq!(snap.settings.keyboard.repeat_rate, 50);

    write(&path, "[power]\nlock_after = 0\n");
    let snap = soon(&meniscus, |s| s.settings.power.lock_after == 0);
    assert_eq!(snap.settings.power.lock_after, 0, "picked up the change");
    assert_eq!(
        snap.settings.keyboard.repeat_rate, 30,
        "removed: default again"
    );

    // A broken file changes nothing.
    write(&path, "[power\n");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(meniscus.snapshot().settings.power.lock_after, 0);

    // No file at all: meniscus's defaults.
    std::fs::remove_file(&path).unwrap();
    let snap = soon(&meniscus, |s| s.settings.power.lock_after == 600);
    assert_eq!(snap.settings.power.lock_after, 600);
}

#[test]
fn a_keyboard_layout_xkb_cannot_make_keeps_the_one_before() {
    let path = file("xkb");
    write(&path, "[keyboard]\nlayouts = [\"us\", \"de\"]\n");
    let meniscus = Headless::start();
    meniscus.watch_settings(path.clone());
    assert_eq!(meniscus.snapshot().settings.keyboard.layouts, ["us", "de"]);
    write(
        &path,
        "[keyboard]\nlayouts = [\"no-such-layout-anywhere\"]\nrepeat_rate = 20\n",
    );
    let snap = soon(&meniscus, |s| s.settings.keyboard.repeat_rate == 20);
    assert_eq!(snap.settings.keyboard.repeat_rate, 20);
    assert_eq!(snap.settings.keyboard.layouts, ["us", "de"], "kept");
}

#[test]
fn monitors_go_where_the_settings_put_them() {
    let path = file("place");
    write(
        &path,
        "[display.\"DP-1\"]\nposition = [0, 0]\n[display.\"meniscus-1\"]\nposition = [1280, 100]\n",
    );
    let meniscus = Headless::start();
    meniscus.watch_settings(path.clone());
    meniscus.add_monitor("DP-1", 2560, 1440, 2.0);
    let snap = meniscus.snapshot();
    let at = |name: &str| {
        let m = snap
            .desk
            .monitors()
            .iter()
            .find(|m| m.name == name)
            .unwrap();
        (m.origin.x, m.origin.y)
    };
    assert_eq!(at("DP-1"), (0.0, 0.0));
    assert_eq!(at("meniscus-1"), (1280.0, 100.0));
    // Moved live.
    write(&path, "");
    let snap = soon(&meniscus, |s| {
        s.desk.monitors().iter().all(|m| m.origin.y == 0.0)
    });
    let first = snap
        .desk
        .monitors()
        .iter()
        .find(|m| m.name == "meniscus-1")
        .unwrap();
    assert_eq!(
        (first.origin.x, first.origin.y),
        (0.0, 0.0),
        "back to the default layout"
    );
}
