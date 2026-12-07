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
| Alt+Shift + drag from anywhere in a drop (or from the corner) to another drop (or the corner) | Draw a wire (to the corner: the drop hangs from the half-ring) |
| Alt+M, Alt+Q or Alt+F with the pointer on the bottom-left corner | Do it to every drop wired to the half-ring at once (Alt+M again brings them all back) |
| Alt + click on a wire | Cut it |
| Alt+Shift+E | Quit meniscus |

Apps that open other apps are wired to them automatically, and so are dialogs
to their windows. Apps opened from the half-ring hang from it: each arrives as
a bead running out of the corner along its wire. Each app's drop opens where it was last time (kept in
`~/.local/state/meniscus/drops`).

## Run on the real screen (testing)

Start it from the login screen. (Not from a text console: on Fedora those are
drawn by kmscon, which keeps the screen for itself, so meniscus can't have it
and stops with a message saying so.)

Build it, then add a login-screen entry for this build (once; it points at
this checkout):

```
cargo build --release
sudo tee /usr/share/wayland-sessions/meniscus-dev.desktop <<EOF
[Desktop Entry]
Name=meniscus (dev build)
Comment=meniscus from $PWD, for testing
Exec=$PWD/target/release/meniscus --backend tty --session kitty
Type=Application
DesktopNames=meniscus
EOF
```

Log out, pick "meniscus (dev build)" at the login screen, and log in. Plasma
and the other sessions stay in the list, so the next login can pick them.
Later `cargo build --release` runs are used on the next login without
touching the entry. To remove it:
`sudo rm /usr/share/wayland-sessions/meniscus-dev.desktop`.

**Super** is the modifier here (Super+Return, Super+Space, …). Super+Shift+E
quits back to the login screen. The log goes to
`~/.local/state/meniscus/meniscus.log`. `MENISCUS_SCALE=2` overrides the
scale it picks from the screen's pixel density.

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
