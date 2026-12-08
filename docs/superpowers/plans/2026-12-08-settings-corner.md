# Settings Corner Bead Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A larger glass bead in the bottom-right corner that swells into Safyre Settings (and takes it back), parked beads moved to its left, and the Settings home showing the time instead of "Settings".

**Architecture:** meniscus (`~/meniscus`) marks the window with app_id `safyre-settings` as the *settings drop* in the model (like gadgets are marked): never wired, its bead is the corner bead. The shell always draws the corner bead on the primary page, opens Settings on click / Super+, and plays Restore-from-corner on open and PutAway-to-corner on close. The Settings app (`~/safyre-settings`) shows a 12-hour clock in the home title.

**Tech Stack:** Rust, Smithay (meniscus); winit + glow (safyre-settings).

**Spec:** `~/safyre-os/docs/superpowers/specs/2026-12-08-settings-corner-design.md`

## Global Constraints

- Settings is recognised only by app_id `safyre-settings`; program to launch: `safyre-settings`.
- Corner bead: same bead shader/frost as other beads, `CORNER_BEAD_SCALE = 1.6` × `BEAD_SIZE`, bottom-right of the primary page.
- Shortcut: Mod+`,` (keysym comma `0x002c`), label `","`, description `"Open Settings"`.
- Clock: 12-hour, `"3:42 PM"` (no leading zero on the hour, two-digit minutes, space, `AM`/`PM`); `"Type to search"` stays underneath.
- No unsafe in safyre-settings (`unsafe_code = "deny"`); no new crates in either repo.
- Commit gate in each repo: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, ONE `cargo test` run, check its status.

## Review Focus

- **Second Settings window** (Settings opens a dialog or a second toplevel with the same app_id): only one window is the settings drop; a second one is an ordinary drop. Test in Task 2.
- **Settings launched from the app wheel** (not the corner): it still gets no wire and swells from the corner, never plays the wheel Launch run. Test in Task 3.
- **Corner click while Settings is starting** (double click): a second click within 5 s of a launch doesn't spawn a second process. Test in Task 3.
- **Settings crashes / quits while put away**: the corner bead stays and the next click launches it again. Test in Task 3.
- **Clock at midnight and noon**: 00:05 → `"12:05 AM"`, 12:00 → `"12:00 PM"`. Test in Task 4.

---

### Task 1: Model — the settings drop and the corner bead position

**Files:**
- Modify: `src/model/mod.rs` (constants near `BEAD_SIZE`; `Entry`; `Page::link`, `Page::bead_position`, `Page::bead_at`; tests)
- Modify: `src/model/desk.rs` (pass-throughs)
- Modify: `src/model/bindings.rs` (`is_settings_app`)

**Interfaces:**
- Produces:
  - `pub const CORNER_BEAD_SCALE: f64 = 1.6;` `pub const CORNER_BEAD_HIT: f64 = 16.0;` `pub const CORNER_ROW_GAP: f64 = 30.0;` (centre of corner bead → centre of first parked bead)
  - `Page::corner_bead_point(&self) -> Point` = `(w - BEAD_MARGIN - r_extra, h - BEAD_MARGIN - r_extra)` with `r_extra = (CORNER_BEAD_SCALE - 1.0) * BEAD_SIZE / 2.0`
  - `Page::set_settings(&mut self, id: WindowId)`, `Page::is_settings(&self, id) -> bool` (new `settings: bool` on `Entry`, kept across page moves like `gadget`; `set_settings` also cuts any wires it has)
  - `Desk::set_settings(id)`, `Desk::is_settings(id) -> bool`, `Desk::corner_bead_point() -> Point` (primary page, desk coords), `Desk::corner_bead_at(p: Point) -> bool`
  - `bindings::is_settings_app(app_id: &str) -> bool` (`== "safyre-settings"`)

- [ ] **Step 1: Write failing tests in `src/model/mod.rs` tests**

```rust
#[test]
fn parked_beads_sit_left_of_the_corner_bead() {
    let mut page = three();
    page.put_away(WindowId(1));
    page.put_away(WindowId(3));
    let c = page.corner_bead_point();
    assert_eq!(page.bead_position(WindowId(1)), Some(Point::new(c.x - CORNER_ROW_GAP, PAGE.h - BEAD_MARGIN)));
    assert_eq!(page.bead_position(WindowId(3)), Some(Point::new(c.x - CORNER_ROW_GAP - BEAD_SPACING, PAGE.h - BEAD_MARGIN)));
}

#[test]
fn the_settings_drop_puts_away_into_the_corner_bead_and_is_never_wired() {
    let mut page = three();
    page.set_settings(WindowId(2));
    assert!(!page.link(WindowId(1), WindowId(2), WireKind::Manual));
    assert!(!page.link(WindowId::WHEEL, WindowId(2), WireKind::Manual));
    page.put_away(WindowId(2));
    page.put_away(WindowId(1));
    assert_eq!(page.bead_position(WindowId(2)), Some(page.corner_bead_point()));
    // It takes no slot in the row.
    assert_eq!(page.bead_position(WindowId(1)).unwrap().x, page.corner_bead_point().x - CORNER_ROW_GAP);
    // Clicking anywhere on the larger bead finds it.
    let c = page.corner_bead_point();
    assert_eq!(page.bead_at(Point::new(c.x + 14.0, c.y)), Some(WindowId(2)));
}
```

Update `an_unwired_bead_goes_to_the_bottom_right_corner` (rename `an_unwired_bead_goes_to_the_bottom_row`) and the corner assertion near line 1236 to the new row start `corner_bead_point().x - CORNER_ROW_GAP`.

- [ ] **Step 2: Run** `cargo test -q --lib model::` — Expected: the new tests FAIL (no `corner_bead_point`).
- [ ] **Step 3: Implement** the Interfaces above. In `bead_position`, the settings entry returns `corner_bead_point()` before the wire/wheel checks, and is filtered out of the row; row x = `corner.x - CORNER_ROW_GAP - slot * BEAD_SPACING`. `bead_at` uses `CORNER_BEAD_HIT` for the settings entry. `link` refuses when either end `is_settings`.
- [ ] **Step 4: Run** `cargo test -q` — Expected: all pass.
- [ ] **Step 5: Commit** via the gate: `feat(model): settings drop and corner bead position`

### Task 2: Shell — the corner bead, opening and closing Settings

**Files:**
- Modify: `src/model/bindings.rs` (`Action::OpenSettings`, `keysym::COMMA`, shortcut row)
- Modify: `src/shell/mod.rs` (`map_window`: mark settings; new `open_settings`; `settings_launch: Option<Instant>` field)
- Modify: `src/shell/motion.rs` (`start_launch`, `start_travel` skip settings; `start_close` for settings plays `PutAway { to: corner }` ghost with `window: None`; new `start_settings_open(id)`)
- Modify: `src/shell/input.rs` (click on `corner_bead_at` → `open_settings`, before the `bead_at` check; `Action::OpenSettings` → `open_settings`)
- Modify: `src/shell/render.rs` (draw corner bead + frost at `CORNER_BEAD_SCALE` on the primary page always, unless covered by a full drop; skip the settings entry in the bead loop)
- Test: existing shell test harness (`tests/` files that drive `MeniscusState` headless — follow the nearest wheel/bead test)

**Interfaces:**
- Consumes: Task 1's `Desk::set_settings/is_settings/corner_bead_point/corner_bead_at`, `is_settings_app`.
- Produces: `MeniscusState::open_settings(&mut self)`; `Action::OpenSettings`.

Behaviour of `open_settings`: settings window exists and away → `restore(id)` (Restore from its bead = corner); exists on page → raise + focus; else if `settings_launch` is within 5 s → nothing; else `spawn(["safyre-settings"])`, set `settings_launch = Some(now)`. In `map_window`: if `is_settings_app(app_id)` and no other window is already the settings drop → `desk.set_settings(id)`, clear `settings_launch`, `start_settings_open(id)` = insert `MotionKind::Restore { from: desk.corner_bead_point() }` (overriding Fall).

- [ ] **Step 1: Write failing tests**
  - `bindings`: `Bindings::new(Modifier::Logo).action(logo, keysym::COMMA) == Some(Action::OpenSettings)`; `--list-bindings` contains `","`.
  - shell (headless): a window mapped with app_id `safyre-settings` → `desk.is_settings(id)`, motion is `Restore { from: corner_bead_point() }`; a second `safyre-settings` toplevel → `!is_settings`; put away → `bead_position == corner_bead_point()`; click at the corner bead point → brought back; destroying it pushes a ghost with `MotionKind::PutAway { to: corner_bead_point() }`.
- [ ] **Step 2: Run** them — Expected: FAIL.
- [ ] **Step 3: Implement** the files above.
- [ ] **Step 4: Run** `cargo test -q` — Expected: all pass. Then offscreen look: `./target/release/meniscus --backend offscreen --shot-after 40 --scale 2 --out /tmp/claude-1000/corner.png -- kitty` and check the corner bead is drawn bottom-right.
- [ ] **Step 5: Commit** via the gate: `feat: settings corner bead swells into Settings`

### Task 3: Shell — wheel launches, double clicks, crashes

**Files:**
- Modify: `src/shell/motion.rs`, `src/shell/signal.rs` (`link_to_wheel` already refused by model; make sure the wheel launch entry is consumed so no other window takes it)
- Test: same harness as Task 2

- [ ] **Step 1: Write failing tests**
  - Settings mapped while a wheel launch is pending for its pid → no wire to `WindowId::WHEEL`, motion `Restore { from: corner }` (not `Launch`), and the pending wheel launch is removed.
  - `open_settings()` twice in a row with no window yet → `settings_launch` set once, one spawn (count spawns via the existing spawn test hook, or assert `settings_launch` unchanged on the 2nd call).
  - Settings put away, then its toplevel destroyed → no bead remains for it; `corner_bead_at(corner)` still true; `open_settings()` spawns again.
- [ ] **Step 2: Run** — Expected: FAIL where behaviour is missing.
- [ ] **Step 3: Implement** the missing bits.
- [ ] **Step 4: Run** `cargo test -q` — Expected: all pass.
- [ ] **Step 5: Commit** via the gate: `fix: settings from the wheel, double clicks, restart after a crash`

### Task 4: Settings app — the home clock

**Files:**
- Create: `src/clock.rs` (in `~/safyre-settings`), `pub mod clock;` in `src/lib.rs`
- Modify: `src/scene.rs:368` (title = clock text), `src/state.rs` (`home_clock: String`, refreshed; `wake_at` includes the next minute while Home is shown)

**Interfaces:**
- Produces:
  - `clock::twelve_hour(h: u32, mi: u32) -> String`
  - `clock::local_now() -> Option<(u32, u32)>`: runs `date +%H:%M` (std::process::Command), parses; `None` on failure (title falls back to `"Settings"`).
  - `clock::next_minute(now: std::time::SystemTime) -> std::time::Duration` (time to the next whole UTC minute; whole-minute boundaries are the same in every zone).

- [ ] **Step 1: Write failing tests in `src/clock.rs`**

```rust
#[test]
fn twelve_hour_times() {
    assert_eq!(twelve_hour(0, 5), "12:05 AM");
    assert_eq!(twelve_hour(9, 7), "9:07 AM");
    assert_eq!(twelve_hour(12, 0), "12:00 PM");
    assert_eq!(twelve_hour(15, 42), "3:42 PM");
    assert_eq!(twelve_hour(23, 59), "11:59 PM");
}

#[test]
fn next_minute_waits_for_the_boundary() {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_millis(60_000 * 5 + 12_500);
    assert_eq!(next_minute(t), std::time::Duration::from_millis(47_500));
}
```

- [ ] **Step 2: Run** `cargo test -q clock` — Expected: FAIL (module missing).
- [ ] **Step 3: Implement** `clock.rs`; State keeps `home_clock` and `clock_due: Instant`; when `Instant::now() >= clock_due`, re-read `local_now()` and set `clock_due = now + next_minute(SystemTime::now())`; `wake_at` returns `min(pages, clock_due)` while on Home. `scene.rs` draws `home_clock` (or `"Settings"` if empty) with the same `HOME_TITLE` size.
- [ ] **Step 4: Run** `cargo test -q` — Expected: all pass. Run the app nested under meniscus offscreen (`meniscus --backend offscreen --shot-after 40 --scale 2 --out …png -- ./target/release/safyre-settings`) and check the time shows.
- [ ] **Step 5: Commit** via the gate: `feat: the home shows the time`

### Task 5: Ship

- [ ] Push meniscus + safyre-settings, bump pins in `~/safyre-os` (recompute sha256 in fetch-sources.sh; `git status` shows no `??` before committing; `make clean`), push, start COPR builds, check they succeed. (Owner asked to build this; shipping follows the earlier "ship it all when done" — confirm with the owner first if unsure.)
