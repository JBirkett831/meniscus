# meniscus

The drop desktop for Safyre OS: a Wayland compositor written in Rust on
[Smithay](https://github.com/Smithay/smithay). Open apps are water drops on a
near-white page, linked by wires and launched from a half-ring in the corner.

Early work: milestone 1 shows apps as plain rectangles. The design lives in
safyre-os:
[docs/superpowers/specs/2026-12-06-meniscus-design.md](https://github.com/JBirkett831/safyre-os/blob/main/docs/superpowers/specs/2026-12-06-meniscus-design.md).
The current plan is in [docs/superpowers/plans](docs/superpowers/plans).

## Build

You need Rust and a few development libraries. On Fedora:

```
sudo dnf install rust cargo rustfmt clippy gcc \
  wayland-devel libxkbcommon-devel mesa-libEGL-devel mesa-libgbm-devel \
  libdrm-devel libinput-devel systemd-devel libseat-devel pixman-devel
cargo build --release
```

## Run (inside your current desktop)

```
cargo run --release -- kitty
```

This opens meniscus as an ordinary window inside Plasma, with kitty running in it.
It is safe: nothing about your login or system changes, and closing the window
ends it. Apps started from inside it open inside meniscus.

While nested, meniscus uses **Alt** for its shortcuts, because Plasma keeps the
Super key for itself:

| Key | Action |
|---|---|
| Alt+Return | Open a terminal (kitty) |
| Alt+Q | Close the focused window |
| Alt + left-drag | Move a window |
| Alt+Shift+E | Quit meniscus |

## Checks

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

License: MIT.
