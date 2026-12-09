//! A scripted greetd for nested and offscreen runs:
//! `cargo run --example fake-greetd -- /tmp/greetd.sock`, then start
//! `meniscus --greeter` with GREETD_SOCK pointing at it.

#[path = "../tests/common/fake_greetd.rs"]
mod fake_greetd;

use std::{path::PathBuf, time::Duration};

fn main() {
    let Some(sock) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: fake-greetd <socket path>");
        std::process::exit(2);
    };
    let dir = sock.parent().map(PathBuf::from).unwrap_or_default();
    let fake = fake_greetd::start(
        &dir,
        fake_greetd::FakeOptions {
            password_delay_ms: 2000,
        },
    );
    if fake.path != sock {
        std::fs::rename(&fake.path, &sock).expect("move socket into place");
    }
    println!("fake greetd on {}", sock.display());
    let mut shown = 0;
    loop {
        {
            let log = fake.log.lock().unwrap();
            for line in &log[shown..] {
                println!("{line}");
            }
            shown = log.len();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
