//! The login screen as drawn. Needs a GPU; skipped (passes with a note)
//! where there is none, such as in CI.

mod common;

use std::path::PathBuf;

use common::fake_greetd::{self, FakeOptions};
use meniscus::{
    backend::offscreen::{gpu_renderer, render_greeter, write_png},
    model::Point,
    shell::greeter::{GreeterOptions, GreeterPaths},
};

const SAFYRE: &str = "[Desktop Entry]\nName=Safyre\nExec=/usr/bin/safyre-session\nType=Application\nDesktopNames=meniscus\n";
const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash\n\
    safyre:x:1000:1000:Safyre:/home/safyre:/bin/bash\n";
const LOGIN_DEFS: &str = "UID_MIN 1000\nUID_MAX 60000\n";
/// The plain test wallpaper's colour.
const WALL: [u8; 3] = [0x50, 0x60, 0x70];

fn gpu_available() -> bool {
    match gpu_renderer() {
        Ok(_) => true,
        Err(err) => {
            eprintln!("skipping: no GPU ({err})");
            false
        }
    }
}

fn pixel(pixels: &[u8], w: u32, p: Point) -> [u8; 4] {
    let i = ((p.y as u32 * w + p.x as u32) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

fn setup(name: &str) -> (PathBuf, GreeterOptions) {
    let dir = std::env::temp_dir().join(format!(
        "meniscus-greeter-drawing-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sessions")).unwrap();
    std::fs::write(dir.join("passwd"), PASSWD).unwrap();
    std::fs::write(dir.join("login.defs"), LOGIN_DEFS).unwrap();
    std::fs::write(dir.join("sessions/safyre.desktop"), SAFYRE).unwrap();
    let wall: Vec<u8> = (0..64 * 64)
        .flat_map(|_| [WALL[0], WALL[1], WALL[2], 0xff])
        .collect();
    write_png(&dir.join("wallpaper.png"), 64, 64, &wall).unwrap();
    let fake = fake_greetd::start(&dir, FakeOptions::default());
    let o = GreeterOptions {
        paths: GreeterPaths {
            passwd: dir.join("passwd"),
            login_defs: dir.join("login.defs"),
            session_dirs: vec![dir.join("sessions")],
            state: dir.join("state.toml"),
            regreet_state: dir.join("regreet.toml"),
            config: dir.join("greeter.toml"),
            wallpaper: dir.join("wallpaper.png"),
            setup_socket: dir.join("setup.sock"),
        },
        greetd_sock: fake.path,
        ready: None,
        hardware: false,
    };
    (dir, o)
}

#[test]
fn the_login_drop_is_drawn_in_the_middle_over_the_wallpaper() {
    if !gpu_available() {
        return;
    }
    let (dir, o) = setup("middle");
    // Four typed characters: four beads in a row under the drop's centre,
    // 14 px apart, none of them over the centre itself.
    let (w, _, pixels) = render_greeter(o, "abcd", 1.0).expect("render");
    let centre = pixel(&pixels, w, Point::new(960.0, 580.0));
    assert!(
        centre[..3].iter().all(|&c| c >= 0xf0),
        "drop centre {centre:?} is not near white"
    );
    let outside = pixel(&pixels, w, Point::new(560.0, 580.0));
    for (got, want) in outside[..3].iter().zip(WALL) {
        assert!(
            got.abs_diff(want) <= 1,
            "400 px left of the drop {outside:?} is not the wallpaper {WALL:?}"
        );
    }
    let bead = pixel(&pixels, w, Point::new(960.0 - 7.0, 588.0));
    let lum = |p: [u8; 4]| p[..3].iter().map(|&c| c as u32).sum::<u32>();
    assert!(
        lum(bead) < lum(centre),
        "typed bead {bead:?} is not darker than the drop {centre:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
