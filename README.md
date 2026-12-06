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

| Key or gesture | Action |
|---|---|
| Alt+Space, or click the bottom-left corner | Open the half-ring (type to filter, Return or click to launch, Esc to close) |
| Alt+Return | Open a terminal (kitty) |
| Alt+Q | Close the focused drop |
| Alt+M | Put the focused drop away as a bead (click the bead to bring it back) |
| Alt+F | Spread the focused drop into a puddle, or back |
| Alt+arrows | Focus the nearest drop in that direction |
| Alt + left-drag | Move a drop |
| Alt + scroll, or scroll on the water ring | Resize a drop |
| Drag from a drop's water ring to another drop | Draw a wire |
| Alt + click on a wire | Cut it |
| Alt+Shift+E | Quit meniscus |

Apps that open other apps are wired to them automatically, and so are dialogs
to their windows. Each app's drop opens where it was last time (kept in
`~/.local/state/meniscus/drops`).

## Run on the real screen (testing)

From a spare text console (Ctrl+Alt+F3), log in and run:

```
cargo run --release -- --backend tty kitty
```

meniscus takes over that console's screen; Plasma keeps running on its own
console. **Super** is the modifier here (Super+Return, Super+Space, …).
Super+Shift+E quits back to the text console, and Ctrl+Alt+F1…F12 switch
consoles at any time. The log goes to `~/.local/state/meniscus/meniscus.log`.
`MENISCUS_SCALE=2` overrides the scale it picks from the screen's pixel
density.

As a login session, Safyre's "Safyre (meniscus preview)" entry runs
`meniscus --backend tty --session`, which also starts X11 apps
(xwayland-satellite), notifications (mako) and idle locking (swayidle).

## Checks

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

License: MIT.
