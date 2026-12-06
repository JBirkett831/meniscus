# meniscus Milestone 1 (Skeleton) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Rust Wayland compositor, `meniscus`, that runs as a window inside Plasma. Ordinary apps (kitty, Firefox, VS Code) open in it as plain rectangles on the near-white Safyre page. You can type into them, click to focus and raise them, drag them, and close them. There are no drops yet: this milestone builds the foundation the drops sit on.

**Architecture:** Two layers, kept apart so the logic can be tested without a screen:
- **Model (pure Rust, no Smithay):** the page, window positions, stacking order, focus, hit testing and key bindings. Later milestones replace "rectangle" with "drop" here, so geometry goes through one `Shape` seam from the start.
- **Shell (Smithay glue):** Wayland protocol handlers, the backend (winit window in M1, DRM in M5), rendering and input. It translates events into model calls and draws what the model says.

Protocol behaviour is tested with an in-process compositor and a real Wayland test client (`wayland-client`), using a "no output" backend that renders nothing.

**Tech stack:** Rust (Fedora's packaged toolchain), Smithay 0.7 (`backend_winit`, `renderer_gl`, `wayland_frontend`, `desktop`), calloop, xkbcommon, tracing, wayland-client and wayland-protocols for tests, GitHub Actions in a Fedora container.

**Spec:** `JBirkett831/safyre-os` → `docs/superpowers/specs/2026-12-06-meniscus-design.md` (approved 2026-12-06). Read §4, §6, §7 and §8 before any task.

## Global Constraints

- **Nested only.** M1 never runs as a login session or touches the system: no DRM, no udev, no logind, no systemd units, no `sudo` except installing build packages in Task 0. Testing happens inside a Plasma window that can be closed at any time.
- **Owner runs `sudo`.** Task 0's `dnf install` is run by the owner. Claude doesn't type passwords.
- **Colours:** black, white and grey only. The page is `#fbfbfa`, matching `safyre-os/art/wallpaper.svg`.
- **Modifier key:** Plasma keeps the Super key for itself, so when meniscus runs nested, its bindings use **Alt**. The real session (M5) uses Super. The modifier is one setting, chosen by backend, and nowhere else hard-coded.
- **Bindings in M1:** Mod+Return opens kitty, Mod+Q closes the focused window, Mod+Shift+E quits meniscus, and Mod+left-drag moves a window. (Mod+Space, Mod+F, Mod+M and the arrow keys come with later milestones.)
- **No client-side title bars:** meniscus asks apps to skip their own decorations (xdg-decoration, server-side), because the drop becomes the frame later.
- **Quality gates for every task:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. No `unsafe` in meniscus's own code.
- **Smithay version:** use the crates.io release (0.7.x). If something M1 needs is only on Smithay's main branch, pin an exact git commit in `Cargo.toml`, give the reason in a comment, and tell the owner.
- **Public repo:** no tokens, addresses or personal data in code, tests or logs.
- **Plain words:** the README and code comments explain things for someone new to Linux internals.

## Review Focus

1. **Client crashes and misbehaviour:** a client that disconnects mid-configure, destroys its surface before mapping, or never commits a buffer must not crash meniscus or leave a ghost window. Tested in Task 4.
2. **Focus after close:** when the focused window closes, focus moves to the next window down the stack, or to nothing. Keyboard input never goes to a dead surface. Tested in Tasks 2 and 4.
3. **Popups (menus, dropdowns):** they appear next to their parent, close properly and never become windows of their own in the model. Tested in Task 4 and checked in Firefox in Task 8.
4. **Child processes:** apps started by meniscus get `WAYLAND_DISPLAY` set to meniscus's own socket, never Plasma's. Quitting meniscus doesn't take Plasma down with it. Tested in Task 7.
5. **The model never imports Smithay.** `src/model/` stays pure so it can be unit-tested and reused by the greeter later. Checked by a test in Task 2.

---

## File Structure

```
meniscus/
  Cargo.toml
  README.md                         # what meniscus is, how to build and run it nested
  LICENSE                           # MIT
  .github/workflows/ci.yml          # fmt, clippy, test in a Fedora container
  docs/superpowers/plans/           # this plan
  src/
    main.rs                         # CLI: parse args, set up logging, pick backend, run
    lib.rs                          # re-exports for integration tests
    model/
      mod.rs                        # Page: windows, stacking, focus, hit testing
      shape.rs                      # Shape seam: Rect in M1, drop shapes in M2
      bindings.rs                   # (modifier, key) → Action
    shell/
      mod.rs                        # MeniscusState: owns the model and the Smithay state
      handlers.rs                   # compositor, xdg-shell, shm, seat, output, decoration, data device
      input.rs                      # keyboard/pointer events → model and clients
      render.rs                     # draw the page and the windows in model order
      spawn.rs                      # start apps with the right environment
    backend/
      mod.rs                        # Backend trait
      winit.rs                      # nested: a window inside Plasma
      none.rs                       # no output: used by integration tests
  tests/
    common/mod.rs                   # start an in-process compositor + a test client
    protocol.rs                     # toplevels, popups, close, misbehaving clients
```

---

### Task 0: Toolchain (the owner runs this)

- [x] **Step 1:** the owner runs:
  ```
  sudo dnf install rust cargo rustfmt clippy gcc \
    wayland-devel libxkbcommon-devel mesa-libEGL-devel mesa-libgbm-devel \
    libdrm-devel libinput-devel systemd-devel libseat-devel pixman-devel
  ```
  (The last few are for M5, installed now so the build setup is settled once.)
- [x] **Step 2:** check that `cargo --version` reports Rust 1.100 or newer.

### Task 1: Cargo project, CI and README

**Files:** `Cargo.toml`, `src/main.rs`, `src/lib.rs`, `.github/workflows/ci.yml`, `README.md`, `.gitignore`

- [x] **Step 1:** `cargo init --name meniscus`. In `Cargo.toml`, set `edition = "2024"`, `license = "MIT"`, `publish = false`, and depend on `smithay = { version = "0.7", default-features = false, features = ["backend_winit", "renderer_gl", "wayland_frontend", "desktop"] }`, plus `tracing` and `tracing-subscriber`. Dev-dependencies: `wayland-client` and `wayland-protocols` (feature `client`).
- [x] **Step 2:** in `main.rs`, set up logging (`RUST_LOG`, default `info`) and a minimal CLI: `meniscus [--backend winit] [-- <command to start>]`. For now it prints "meniscus: nothing to run yet" and exits 0.
- [x] **Step 3:** CI: in the `fedora:latest` container, install Task 0's packages and run the three quality gates on push and pull request.
- [x] **Step 4:** update the README with how to build (`cargo build --release`) and run nested (`cargo run --release`).
- [x] **Step 5:** all quality gates pass locally. Commit `chore: cargo project, CI, README`. Push, and confirm CI is green.

### Task 2: The model (pure, test first)

**Files:** `src/model/{mod,shape,bindings}.rs`

The model only knows about `WindowId` (an opaque number the shell hands out), positions in logical pixels (`f64`), and sizes.

- [x] **Step 1:** write failing tests for `Page`:
  - `add(id, size)` places a new window centred on the page, offset 32 px from the last placement when that spot is taken, and focuses it;
  - `raise(id)` puts it on top of the stack, and `focus(id)` focuses and raises it;
  - `move_by(id, dx, dy)` moves a window; windows may go partly off-page but at least 48 px stay on-page;
  - `remove(id)` hands focus to the next window down the stack, or to `None`;
  - `window_at(point)` returns the topmost window whose `Shape` contains the point;
  - `windows_bottom_to_top()` is the drawing order;
  - removing an unknown id is a no-op, not a panic.
- [x] **Step 2:** implement `Shape` as an enum with one variant, `Rect { origin, size }`, and methods `contains(point)` and `bounds()`. (M2 adds drop shapes as more variants, and nothing outside `shape.rs` will need to change.)
- [x] **Step 3:** implement `Page` to pass the tests.
- [x] **Step 4:** write failing tests for `bindings`: `Bindings::new(Modifier::Alt)` maps Alt+Return → `SpawnTerminal`, Alt+Q → `CloseFocused`, Alt+Shift+E → `Quit`. With `Modifier::Super`, the same keys need Super instead. Keys without the modifier → `None`. Then implement it. Keys are compared as xkb keysym values (plain `u32`), so the model stays free of Smithay.
- [x] **Step 5:** add a test that reads every file under `src/model/` and fails if any contains `smithay` (Review Focus 5).
- [x] **Step 6:** quality gates pass. Commit `feat: page model, shapes and bindings`.

### Task 3: Backends and the event loop

**Files:** `src/backend/{mod,winit,none}.rs`, `src/shell/mod.rs`, `src/main.rs`

- [x] **Step 1:** create `MeniscusState`, which owns the `Page`, Smithay's `DisplayHandle`, the calloop loop handle, a `WindowId ↔ smithay::desktop::Window` map, and the `Bindings`.
- [x] **Step 2:** create the `Backend` trait: `output_size()`, `render(&mut MeniscusState)`, `modifier()`. The `none` backend reports a 1920×1080 output, renders nothing and uses Alt. The `winit` backend opens a resizable 1600×1000 window titled "meniscus", creates a Smithay `Output` that follows its size, and uses Alt.
- [x] **Step 3:** open a Wayland listening socket (`wayland-N`, chosen automatically), print its name and set `WAYLAND_DISPLAY` for children only (Task 7), never for meniscus's own process environment. Run the calloop loop until quit or the window is closed.
- [x] **Step 4:** `cargo run` opens an empty window. Closing it exits cleanly with code 0. Commit `feat: event loop with winit and test backends`.

### Task 4: Wayland protocols (test first)

**Files:** `src/shell/handlers.rs`, `tests/common/mod.rs`, `tests/protocol.rs`

- [x] **Step 1:** test harness: `common::start()` runs a `MeniscusState` with the `none` backend on a thread with a private socket and returns a handle that can (a) connect `wayland-client` test clients and (b) read a snapshot of the `Page`. The test client can create a surface, attach a small shm buffer, create an `xdg_toplevel` or `xdg_popup`, and wait for configures.
- [x] **Step 2:** write failing tests:
  - a toplevel that commits a buffer appears in the page once and gets a configure;
  - a toplevel that never attaches a buffer doesn't appear (not mapped);
  - destroying the toplevel removes it, and focus moves down the stack;
  - a client that disconnects abruptly leaves no window behind and the compositor keeps running;
  - a popup on a mapped toplevel gets a configure and doesn't appear as a page window;
  - xdg-decoration negotiation returns server-side mode;
  - the output is advertised with the backend's size.
- [x] **Step 3:** implement the handlers: `wl_compositor`, `wl_subcompositor`, `wl_shm`, `wl_seat` (keyboard and pointer), `wl_output` + xdg-output, `xdg_wm_base` (toplevels and popups via Smithay's `PopupManager`), `zxdg_decoration_manager_v1` (always server-side), `wl_data_device_manager` and primary selection (copy and paste between apps), and `xdg_activation_v1`. The activation handler only records tokens in M1; M3 uses them for wires. Map a window into the `Page` on its first buffer commit.
- [x] **Step 4:** tests pass. Commit `feat: core wayland protocols`.

### Task 5: Rendering

**Files:** `src/shell/render.rs`, `src/backend/winit.rs`

- [x] **Step 1:** each frame: clear to `#fbfbfa`, then draw each window's surface tree (including subsurfaces and popups) at its model position, in `windows_bottom_to_top()` order. Use Smithay's `space`-free render elements (`render_elements_from_surface_tree`), because the model, not a Smithay `Space`, decides the layout.
- [x] **Step 2:** send frame callbacks after each frame, and only redraw when something changed or a client asked for a frame.
- [ ] **Step 3:** manual check: `cargo run -- kitty` shows kitty on the near-white page. Resizing the meniscus window keeps the page filled. Commit `feat: draw the page and windows`.

### Task 6: Input

**Files:** `src/shell/input.rs`

- [x] **Step 1:** keyboard: run each key through `Bindings` first. If no binding matches, send the key to the focused window's surface. Keyboard focus always follows `Page::focused()`.
- [x] **Step 2:** pointer: on motion, find the window under the pointer with `Page::window_at`, then the exact surface, including popups and subsurfaces. Send enter, leave, motion and axis (scroll) events there. A button press on a window focuses and raises it, then passes the click through.
- [x] **Step 3:** Mod+left-press on a window starts a move, and pointer motion calls `Page::move_by` until release. The app doesn't see that click.
- [x] **Step 4:** add a test to `tests/protocol.rs`: two toplevels; a simulated click on the lower one (through a test hook on `MeniscusState` that injects pointer events) focuses it, and the test client gets `wl_keyboard.enter` for it.
- [ ] **Step 5:** manual check with two kitty windows: typing goes to the clicked one, Alt-drag moves it, and scrolling in kitty scrolls. Commit `feat: keyboard and pointer input`.

### Task 7: Starting and closing apps

**Files:** `src/shell/spawn.rs`

- [x] **Step 1:** write a failing test: `child_env(socket_name)` sets `WAYLAND_DISPLAY` to meniscus's socket and removes `DISPLAY`, `WAYLAND_SOCKET` and `XDG_ACTIVATION_TOKEN` inherited from Plasma, so apps never land in Plasma by accident. It also sets `XDG_CURRENT_DESKTOP=meniscus`, plus `MOZ_ENABLE_WAYLAND=1` and `ELECTRON_OZONE_PLATFORM_HINT=wayland`, so Firefox and VS Code use Wayland.
- [x] **Step 2:** implement `spawn(command)` with `child_env`, started in its own process group so it isn't killed with meniscus and doesn't become a zombie (reap children on `SIGCHLD`). Mod+Return spawns `kitty`. The `-- <command>` CLI argument spawns once at startup.
- [x] **Step 3:** Mod+Q sends `xdg_toplevel.close` to the focused window. Mod+Shift+E quits meniscus. On quit, meniscus closes its socket and exits 0; apps it started see their Wayland connection end and exit on their own.
- [ ] **Step 4:** tests pass. Manual check: Alt+Return opens kitty inside meniscus, never in Plasma. Commit `feat: start and close apps`.

### Task 8: Milestone 1 acceptance (the owner runs it, Claude watches)

- [ ] **Step 1:** `cargo build --release`, then `./target/release/meniscus -- kitty` inside Plasma.
- [ ] **Step 2:** the owner checks each item:
  1. kitty appears on the near-white page. Typing and scrolling work.
  2. Alt+Return opens a second kitty. Clicking switches focus, and the clicked window comes to the front.
  3. Alt + left-drag moves windows. They can't be dragged completely off the page.
  4. `firefox` started from kitty opens inside meniscus. Its menus and dropdowns show next to it, and copy and paste works between Firefox and kitty.
  5. `code` (VS Code) opens inside meniscus with no title bar of its own.
  6. Alt+Q closes the focused window, and focus moves to the one below.
  7. Resizing the meniscus window keeps the page filled. Alt+Shift+E quits, and Plasma is unaffected.
  8. `RUST_LOG=warn` output during all of the above shows no panics or errors.
- [ ] **Step 3:** record the result and the date at the end of this plan. Tick the boxes. Commit `docs: milestone 1 acceptance`. Push.

---

## Progress notes

- **2026-12-06, Tasks 0–7 built.** 35 tests pass (25 unit, 10 protocol, with
  real Wayland test clients); clippy and fmt are clean; CI is green.
- **Added to Task 4: `linux-dmabuf` (v5, with GPU feedback).** Without it, apps
  that draw with the GPU (kitty, Firefox, VS Code) can't start their graphics
  ("EGL: Failed to initialize EGL"). The plan had missed it.
- **Changed in Task 5: draw only when the host is ready.** meniscus waits for
  winit's `Redraw` (the host's frame callback) before drawing. Drawing earlier
  blocked in the buffer swap whenever Plasma hid the window (screen locked),
  which froze every app inside meniscus.
- **Tried on the Mac with the screen locked (no picture possible):** kitty,
  Firefox and VS Code each start inside meniscus and show a window, according
  to meniscus's log. The visual checks in Tasks 5–7 and the Task 8 acceptance
  need the owner at the screen.

- **Independent review (2026-12-06), fixed:**
  - a crash when an app sent a GPU buffer right after a frame (RefCell double borrow);
  - keys and buttons stuck after the host took focus (Alt+Tab), which turned clicks into moves;
  - a window that unmapped became an invisible ghost and could never come back;
  - apps weren't told their output or scale, so they were blurry at scale 2;
  - clicks went to stale surfaces when windows moved under a still pointer;
  - any button release ended an Alt-drag;
  - keyboard focus could disagree with the model after a menu closed;
  - two slow leaks (popup bookkeeping, activation records).
  Each fix that can be tested has a protocol test. These were checked by
  removing the fix and watching the test fail.
- **Known, not fixed:** after an Alt shortcut or Alt-drag, the app sees Alt go
  down and up with nothing in between, so Firefox may toggle its menu bar.
  This only happens while nested (the real session uses Super), so it's left
  as is.

## Not in this milestone

The drop shapes and shading, the size scale, wires, the half-ring, beads, animations, remembered positions, the DRM/udev backend, layer-shell, session lock, screencopy, Xwayland, and packaging. Each arrives in the milestone the spec assigns it (§7).
