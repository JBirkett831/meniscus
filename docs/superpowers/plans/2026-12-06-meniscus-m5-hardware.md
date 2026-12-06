# meniscus Milestone 5 (On the hardware) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** meniscus becomes the real Safyre session on the Mac. Logging in to "Safyre" starts meniscus on the screen itself, not in a window. It has everything needed for daily use: notifications, screen lock and idle, X11 apps, screen sharing and several monitors. It ships as an RPM from the Safyre COPR. Niri stays available as the session "Safyre (Niri)".

**Architecture:** two halves.
- **Protocols for daily use** (Tasks 1–5) go into the shell and are tested nested and headless as before.
- **The hardware backend** (Tasks 6–7) is a new `backend/tty.rs`. It uses libseat (via logind) for the session, udev for devices, DRM/KMS + GBM for each monitor's output and libinput for input. Each monitor gets its own `Page`, and the model grows from one page to a list of them.
- **Packaging and the switch-over** (Tasks 8–9) live in `safyre-os`.

**Spec:** `JBirkett831/safyre-os` → `docs/superpowers/specs/2026-12-06-meniscus-design.md` §6, §7.5, §8, §11. Earlier plans: M1–M4.

## Global Constraints

Everything from M1–M4 still applies, including the accepted look and motion. Also:

- **Safety first, as in M1:** nothing replaces the owner's login until Task 9, and Niri stays installed and selectable as "Safyre (Niri)". The hardware backend is first tested as a dev-build entry at the login screen ("meniscus (dev build)", see the README), with Plasma and Niri still in the list. Quitting meniscus (Super+Shift+E) must always work. (Not from a text console: Fedora's consoles are kmscon, which keeps the screen.)
- **Owner steps** (Claude never types passwords or runs `sudo`):
  - Installing packages: `dnf install xdg-desktop-portal-wlr swayidle libdisplay-info-devel`.
  - Installing the dev login entry and the test runs (Task 7).
  - Installing the RPMs and logging in (Task 9).
- **On the hardware the modifier is Super** (spec §8). Nested it stays Alt.
- **Decided here (the owner can change any of them):**
  - **Monitors:** each monitor has its own page. New windows open on the monitor under the pointer. Dragging a drop (Super+drag) past a page's edge moves it onto the next monitor's page. Drop memory keeps the monitor's name with each spot.
  - **Notifications:** mako, as now, drawn through layer-shell above the page. They are drawn as they are, not in drops. A 400×100 notification clipped to a drop's oval would lose its text, and mako already has Safyre's black-and-white style. (This changed while working Task 1.)
  - **Lock:** swaylock (installed). swayidle locks after 10 minutes and turns screens off after 15, as niri's config does now.
  - **X11 apps:** `xwayland-satellite` (installed) starts with the session, and `DISPLAY` is set for apps.
  - **Screen sharing:** the wlr screencopy protocol, so `xdg-desktop-portal-wlr` can share a screen in browsers and the calls project.
  - **Cursor:** drawn by meniscus on the hardware, from the Adwaita cursor theme (cursor-shape protocol plus classic cursor surfaces).

## Review Focus

1. **Never lose the machine:** if meniscus crashes or hangs on the hardware, the console must come back. libseat releases the devices on exit, and a panic hook restores the console. Tested in Task 7 with a deliberate crash.
2. **The lock screen is really locked:** while locked, no app gets input or is drawn. Only the lock surface is shown. A lock client that crashes leaves the screen locked, blank, never unlocked. Tested in Task 2.
3. **Screencopy only gives what was asked:** frames go only to clients that bound the protocol, and screen sharing shows in the portal's own consent dialog. Tested in Task 4.
4. **The model stays pure** as it grows to many pages.

---

### Task 1: Layer-shell (notifications)

- [x] **Step 1:** failing tests (headless): a layer surface (top layer, anchored top-right, 400×100) maps. It gets a configure with its size and is drawn above drops. Its exclusive zone doesn't shrink pages (meniscus has no bars). Keyboard interactivity `on_demand` gets focus when clicked and gives it back when closed.
- [x] **Step 2:** implement with Smithay's `wlr_layer`. Layer surfaces are drawn in their own small drop (overlay/top above drops, bottom/background below them).
- [x] **Step 3:** live check with mako nested (`notify-send hello`). Gates, commit.

### Task 2: Session lock, idle

- [x] **Step 1:** failing tests:
  - A lock client locks (ext-session-lock).
  - Its surface is the only thing drawn and gets all input. Apps get nothing.
  - Unlock restores everything.
  - A lock client that dies leaves the screen locked and blank.
  - Idle notify fires after the timeout without input, and input resets it.
  - Idle inhibit (a video playing) stops it.
- [x] **Step 2:** implement with Smithay's `session_lock`, `idle_notify` and `idle_inhibit`.
- [x] **Step 3:** live check nested with swaylock and swayidle. Gates, commit.

### Task 3: Cursor and pointer extras

- [x] **Step 1:** draw the cursor ourselves: classic `wl_pointer.set_cursor` surfaces, the cursor-shape protocol, and an xcursor theme (Adwaita, scaled), hidden when an app hides it. (Nested, the host draws its own cursor, so this is turned on only on the hardware and in a test mode.)
- [x] **Step 2:** pointer constraints and relative pointer (Blender, games). Tests for lock/confine while the pointer is over the app.
- [x] **Step 3:** gates, commit.

### Task 4: Screencopy (screen sharing)

- [x] **Step 1:** implement `zwlr_screencopy_manager_v1` (shm and dmabuf copies of an output, with damage) using `wayland-protocols-wlr`.
- [x] **Step 2:** a headless test where a client asks for a frame and gets the page's pixels.
- [x] **Step 3:** live check nested with `grim` if installed. In Task 9: a browser sharing the screen through `xdg-desktop-portal-wlr` (owner installs it). Gates, commit.

### Task 5: X11 apps and session environment

- [x] **Step 1:** `--session` mode:
  - Start `xwayland-satellite` and set `DISPLAY` for apps.
  - Export `WAYLAND_DISPLAY` and the other variables to the D-Bus and systemd user environments, so portals and services find meniscus.
  - Start mako and swayidle.
  - Stop them all on exit.
- [x] **Step 2:** tests: the child environment and the start/stop order (with stand-in programs).
- [x] **Step 3:** gates, commit.

### Task 6: Many pages (pure model)

- [x] **Step 1:** failing tests for the model change from one `Page` to a `Desk` of pages keyed by monitor name:
  - Adding and removing monitors. Drops on a removed monitor move to the first remaining page.
  - Which page a new window opens on (the one under the pointer).
  - A drop dragged past an edge moves to the neighbouring page.
  - Focus moves across pages.
  - Memory remembers the monitor name.
  - Everything from M1–M4 still holds on each page.
- [x] **Step 2:** implement, and keep the single-page API working for the nested backend (one page).
- [x] **Step 3:** gates, commit.

### Task 7: The hardware backend (`--backend tty`)

- [x] **Step 1:** libseat session; udev for GPUs and monitors (hotplug); DRM/KMS and GBM for each connected monitor (its own `OutputDamageTracker`, VBlank-paced frames); libinput for keyboard, touchpad and mouse, including touchpad scroll and two-finger gestures; VT switching (Ctrl+Alt+F1…F6); keyboard layout from `XKB_DEFAULT_LAYOUT`.
- [x] **Step 2:** a panic hook and signal handling that hand the devices back to the console on any exit.
- [x] **Step 3:** **owner run:** install the dev login entry (README), log out, and pick "meniscus (dev build)". Claude reads the log afterwards from a file. Then check:
  - The screen shows.
  - Input works.
  - The touchpad scrolls and resizes.
  - Super shortcuts work.
  - Super+Shift+E returns to the login screen.
  - An external monitor, if one is to hand.
- [x] **Step 4:** frame time on the Mac at its native resolution: 10 drops under 4 ms (the spec's risk about shaders on the Asahi GPU).
- [x] **Step 5:** gates (the tty backend is built and unit tested in CI; it can't run there), commit.

### Task 8: Packaging

- [ ] **Step 1:** in `safyre-os`, add `packages/meniscus/meniscus.spec`: a Rust build from a release tarball with vendored crates (COPR builds offline), installing `/usr/bin/meniscus` and the license.
- [ ] **Step 2:** `safyre-session` becomes version 0.2.0:
  - Its "Safyre" session runs `safyre-session`, which now execs `meniscus --session`.
  - A new `safyre-niri.desktop` ("Safyre (Niri)") keeps the old session.
  - It requires meniscus, xwayland-satellite, swaylock, swayidle and xdg-desktop-portal-wlr.
  - The `safyre-os` tests (rpmlint, desktop files) pass.
- [ ] **Step 3:** build both RPMs locally (`make rpms`), then push for the COPR to build from `main`. Gates, commit.

### Task 9: Acceptance on the Mac (owner)

- [ ] Install the RPMs from the COPR (`sudo dnf upgrade --refresh`).
- [ ] Log out. At the login screen pick "Safyre". meniscus starts on the screen.
- [ ] A day's use: notifications show; locking works by hand and after idle; an X11 app runs; screen sharing works in a browser call; sleep and wake; brightness and volume keys (through the existing services); an external monitor if one is to hand.
- [ ] "Safyre (Niri)" still logs in.
- [ ] The owner judges it ready for daily use. That is spec §11, "Done when".

---

## Progress notes

- **Order changed:** Task 7 (the hardware backend) came before Task 6 (many monitors),
  because the owner's console test needs Task 7, and the MacBook's own screen is one
  monitor. Until Task 6 the hardware backend drives the first connected monitor only.
- **Changed from the plan, for safety:** packaging (Task 8) does **not** switch the
  "Safyre" session yet. COPR builds from `main` and the owner's next `dnf upgrade`
  installs the result, so "Safyre" would have become an untested meniscus. Instead
  `safyre-session` (0.1.0-2) adds a third entry, **"Safyre (meniscus preview)"**
  (`safyre-session --meniscus`). "Safyre" stays niri until Task 9 passes, then the
  names swap. All six lockstep Safyre packages move to release 2 together, because
  they require each other at exactly the same version-release.
- **Task 2 done:**
  - Lock screen: while locked only the lock surface is drawn (over black) and it gets all input; apps get nothing, and shortcuts are off. A lock client that dies leaves the screen locked and black.
  - Idle notify and idle inhibit.
  - Checked live with swaylock.
- **Task 3 done:**
  - meniscus draws the pointer: an app's cursor surface or an Adwaita cursor by name. This is off when nested.
  - Pointer lock and confine, and relative motion.
  - The cursor was checked offscreen with `MENISCUS_DRAW_CURSOR=1`.
- **Task 4 done:**
  - wlr-screencopy v3 (shm), checked live with grim.
  - Writing into the client's shm buffer needs one `unsafe` call. Flagged for the owner, with the other four (offscreen ×2, tty ×2).
- **Task 5 done:** `--session` (helpers, environment, cleanup). It is refused when nested.
- **Task 7, steps 1–2 done; not yet run on the Mac:**
  - The hardware backend: libseat, udev, DRM output manager, libinput, and console switching.
  - The log goes to a file, and crashes are logged too.
  - It was not run from inside Plasma: there, libseat could take the screen and input devices away from Plasma.
- **Task 1 done:**
  - Layer surfaces map, get their size, and draw and take input above (or below) the drops.
  - Clicking one that wants the keyboard gives it the keyboard, and clicking a drop takes it back. That second part was a bug the tests found.
  - Exclusive zones are ignored.
  - Checked live with fuzzel. mako can't run nested, because Plasma owns the notification service; it gets checked on the hardware.
- **Task 7, first owner runs (2026-12-06):**
  - From Ctrl+Alt+F3 it can't work: Fedora 45's text consoles are kmscon, a program that holds the GPU's master lock, so meniscus couldn't become master. It carried on, failed, and left kmscon unable to get the screen back (garbled consoles until `systemctl restart kmsconvt@ttyN`).
  - meniscus now stops at once with a message when it can't become the GPU's master.
  - Testing moved to a dev-build login-screen entry (README).
- **Task 7, login-screen runs (2026-12-06), fixed one at a time from the log:**
  - It picked udev's "primary" GPU, which on the Mac is the render-only Asahi GPU. It now picks the card with a connected, non-DSI screen (the Touch Bar is DSI).
  - It took the GPU before the session was active. It now waits for libseat to say so (up to 30 s).
  - The master check used SET_MASTER, which the kernel refuses on a logind-opened fd. It now asks the way libdrm's `drmIsMaster` does.
  - Page flips are busy for ~300 ms after the first modeset: a failed flip now resets the buffers and retries after 8 ms, logged once per streak.
  - Two "RefCell already borrowed" crashes (renderer and output borrows held too long), fixed.
  - The pointer was stop-motion: plain pointer motion didn't ask for a redraw, because nested backends use the host's cursor. Fixed; the owner says it is smooth now.
  - Result: the screen shows, kitty and the half-ring launcher work.
- **Task 7 Step 4, first numbers (2026-12-06, offscreen on the Mac's GPU with Plasma running):** 10 drops (`--scene stack --bench 600`), at 2560×1440 and 2844×1600 pixels: median 2.9–3.8 ms, 95th percentile 4.2–4.75 ms. The median is under the spec's 4 ms and the 95th percentile is just over it; all of it is far inside a 16.7 ms frame. The timing includes CPU work and waiting for the GPU, and Plasma shares the GPU. `--bench` now honours `--scale`. The hardware backend logs "frame draw time (ms)" every 10 s while drawing, so the next login-screen run gives the real figure.
- **Task 6, model done (2026-12-06):** `model::Desk` holds one `Page` per monitor, side by side in desk coordinates; `Page` is unchanged, so every M1–M4 rule still holds on each page. New windows open on the page under the pointer (or the nearest page, from a gap). A drop dragged so its centre lands on another monitor moves to that page. Focus and Super+arrows work across pages. A removed monitor's drops, beads and wires move to the first remaining page, in free space; the last monitor is never removed. Memory keeps an optional sixth column, the monitor name (old files still read). **Decided here (the owner can change either):** wires hang within one page, so a drop dragged to another monitor leaves its wires behind (cut); a window opened by another goes beside its opener, on the opener's page. Still to do: the shell and the hardware backend use the `Desk` (one output per monitor). Until then the hardware backend drives the built-in screen only.
- **Task 6 done (2026-12-06):**
  - The shell uses the `Desk`: one Wayland output per monitor; drawing, input, the cursor, the lock screen and screencopy all work per monitor.
  - The hardware backend drives every connected monitor (built-in one first, each paced by its own vblank) and follows plugging in and out through udev. If the first monitor goes away, its page stays.
  - Checked: nested (one page) live in Plasma, offscreen with kitty, and `tests/monitors.rs`. **Not yet run on the Mac's screen**, and a second monitor has never been plugged in.
- **Owner run, 2026-12-06 15:20 ("it crashed"):** it didn't crash. The screen was black and the owner pressed the power key; meniscus didn't hold logind's power-key lock, so the Mac powered off.
  - The black screen was probably the idle lock: `swaylock -c 000000` is pure black until you type. The ring now always shows (`--indicator-idle-visible -F`).
  - As the session, meniscus now holds the `handle-power-key` lock (a `systemd-inhibit` helper), and the power key sleeps the Mac.
- **Owner run, 2026-12-06 15:39 (1302af9 + 37c8fce), Task 7 Step 3 passed:** the owner did the checks (screen, input, touchpad scroll/resize, Super shortcuts, Super+Shift+E back to the login screen). From the log: one monitor (eDP-1, 2560×1600, scale 2) on its own page; the power key suspended the Mac and locked it, and swaylock unlocked on wake; Super+Shift+E stopped the session cleanly. Frame draw time on the real screen: median 0.5–0.6 ms (the 4 ms target is met). No external monitor yet. Harmless leftover: on exit Smithay can't restore the old screen state (EACCES, the session is no longer active), and the login screen takes the screen back anyway.
