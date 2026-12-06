# meniscus Milestone 3 (Signal) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** the Signal layout. Thin black wires link related drops: automatically when one app opens another, or by hand. An app can be put away as a bead, which shows no content, sits on its wire (or in the corner), saves power and comes back when clicked. A half-ring in the bottom-left corner lists installed apps and launches them. Drop positions and sizes are remembered per app between sessions. Super+arrows moves focus to the nearest drop.

**Architecture:** wires, beads, the ring's layout, desktop-entry parsing, focus-by-direction and the memory file format are pure model code (no Smithay), tested first. The shell feeds them from Wayland (xdg-activation tokens, `xdg_toplevel.set_parent`), draws them with new GLES pixel shaders (wire, bead, ring) and a small text renderer, and routes input. Motion (Fall, Travel, the close animation) is M4, not this milestone: everything here appears and disappears instantly.

**Tech stack:** as M2, plus `fontdue` to rasterise text (Inter, already installed by Safyre phase 1) into textures drawn with Smithay's `TextureRenderElement`.

**Spec:** `JBirkett831/safyre-os` → `docs/superpowers/specs/2026-12-06-meniscus-design.md` §5.1–5.3, §5.5 and §8. Earlier plans: M1 skeleton, M2 drops.

## Global Constraints

Everything from M1 and M2 still applies (nested only, Alt as the modifier while nested, black/white/grey only, model free of Smithay, quality gates on every task). The drop look the owner approved on 2026-12-06 is not to change in this milestone. Also:

- **Decisions made here, within the spec (the owner can change any of them):**
  - **Wire look:** a thin black line, 1.5 logical px at 75% opacity, with a slight sag like a hanging thread (the middle drops by 6% of its length). Wires are drawn on the page, under every drop, so each one disappears into the water at both ends.
  - **Automatic wires:** a wire links two drops when (a) a window activates using an xdg-activation token that another window created, or (b) a window sets another as its parent (dialogs). Each pair has at most one wire.
  - **Manual wires:** a plain drag (no modifier) that starts on a drop's water ring and is released over another drop draws a wire. A thin line follows the pointer while dragging. Dropping on empty page draws nothing.
  - **Cutting a wire:** Mod+click on a wire (within 6 px of it) cuts it. Wires also go when either drop closes.
  - **Bead:** a 14 px dark glass bead (black, with the same top-left highlight as a drop). Mod+M puts the focused drop away. A wired bead sits on its wire, a third of the way from the drop it's linked to. A bead with no wire sits in a row in the bottom-right corner (the bottom-left belongs to the half-ring). Clicking a bead brings its drop back where it was. A bead's app gets the xdg `suspended` state and no frame callbacks, so it stops drawing.
  - **Half-ring:** a quarter-circle band around the bottom-left corner. On screen it is the visible half of a ring centred on the corner. App names are in Inter, grey on white, along the band. There are no icons, because app icons are in colour and meniscus draws no colour. Scrolling turns the ring. Typing filters the list, Return or a click launches, and Escape or a click elsewhere closes it. Mod+Space or a click in the corner (a 48 px square) opens it.
  - **Memory:** for each app id, meniscus keeps the drop's centre (as a fraction of the page, so it survives a size change) and its content size. It saves to `$XDG_STATE_HOME/meniscus/drops` (default `~/.local/state/meniscus/drops`) in a plain text format, one app per line, after any change once things go quiet for 2 s, and on quit. Only the first window of an app uses the remembered spot; later ones cascade as before.
  - **Focus by direction:** Mod+arrow focuses the nearest drop whose centre lies within 45° of that direction, measured from the focused drop's centre. Ties go to the closer one.
- **Keys while nested:** Alt+Space (half-ring), Alt+M (put away), Alt+arrows (focus). Plasma may grab Alt+Space for KRunner. If it does, the corner click still works, and the real session (M5) uses Super.

## Review Focus

1. **Wires never point at dead windows:** closing, unmapping or putting away a window must leave no wire to a missing id. Tested in Task 1 (model) and Task 2 (protocol).
2. **Activation tokens can't be used to fake links:** a token only links windows if it was created with a surface belonging to a mapped window, and each token links at most once. Tokens expire after 10 s (Smithay's default). Tested in Task 2.
3. **Beads really save power:** a bead's app gets no frame callbacks and the `suspended` state, and restoring it clears both. Tested in Task 5.
4. **Launcher commands are safe:** `Exec` field codes (`%f %u %U %F %i %c %k`) are stripped, and the command runs without a shell, exactly like spawning kitty does now. A desktop file can't inject shell syntax. Tested in Task 6.
5. **The memory file is untrusted input:** a broken, huge or hostile file must never crash meniscus or place a drop off the page. Bad lines are skipped, the file is capped at 1 MiB, and values are clamped. Tested in Task 8.

---

## File Structure (new and changed)

```
src/model/signal.rs      # wires and beads: who is linked, who is put away, where beads sit (pure)
src/model/ring.rs        # half-ring layout: angles, filter, hit testing (pure)
src/model/desktop.rs     # .desktop parsing and Exec splitting (pure)
src/model/memory.rs      # remembered drops: parse/format the state file (pure)
src/model/mod.rs         # Page: put_away/restore, focus_direction; holds Signal
src/shell/signal.rs      # activation/parent links, manual wire drag, bead clicks
src/shell/launcher.rs    # scanning XDG data dirs, opening the ring, launching
src/shell/text.rs        # fontdue + Inter → cached grey text textures
src/shell/shaders/       # wire.frag, bead.frag, ring.frag
src/shell/drops.rs       # element enum gains Text (TextureRenderElement)
src/shell/render.rs      # draw order: ring, beads, drops (top first), wires, page
src/backend/offscreen.rs # scenes: wires, beads, ring
tests/protocol.rs        # activation and parent wires, beads, launcher, memory
```

---

### Task 1: Wires and beads in the model (pure, test first)

**Files:** `src/model/signal.rs`, `src/model/mod.rs`

- [x] **Step 1:** failing tests:
  - `Signal::link(a, b, kind)` adds one wire per unordered pair (`link(a,b)` then `link(b,a)` gives one). Linking a window to itself does nothing.
  - `Signal::cut(a, b)` removes it. `forget(id)` removes every wire touching `id` and its bead.
  - `wires()` lists the pairs in a stable order (oldest first).
  - `Page::put_away(id)` removes the drop from the stack, remembers it, and moves focus to the next drop down. `Page::restore(id)` puts the same drop back on top, focused.
  - `bead_position(id, page)`:
    - Wired to a visible drop: the bead sits on the wire's curve, a third of the way from the visible drop's rim.
    - Wired only to other beads, or not wired: it goes in a bottom-right row with 24 px spacing and a 24 px margin.
    - Positions are stable while nothing changes.
  - The `wire_curve(from, to)` sag: the midpoint drops by 6% of the length, and a point within 6 px of the curve counts as hitting it.
  - The model stays free of Smithay (the existing test covers the new files).
- [x] **Step 2:** implement.
- [x] **Step 3:** quality gates (fmt, clippy `-D warnings`, all tests). Commit.

### Task 2: Automatic wires (activation and parents)

**Files:** `src/shell/signal.rs`, `src/shell/handlers.rs`, `src/shell/mod.rs`

- [x] **Step 1:** failing protocol tests (headless backend):
  - Window A creates an activation token with its surface. Window B activates with that token, and a wire A–B appears.
  - Reusing the same token for C adds no wire.
  - A token made with no surface, or with a surface that isn't a mapped window, adds no wire.
  - B sets A as its parent (`xdg_toplevel.set_parent`), and a wire A–B appears.
  - Closing A removes the wire. Unmapping and remapping B keeps nothing pointing at a dead id.
  - An activation also raises and focuses the target, as it does today.
- [x] **Step 2:** implement. Record the token's surface in `request_activation`, link on activation, and link on `parent_changed` and when a window first maps with a parent. Replace the M1 `activations` log with a link table.
- [x] **Step 3:** gates, commit.

### Task 3: Drawing wires

**Files:** `src/shell/shaders/wire.frag`, `src/shell/drops.rs`, `src/shell/render.rs`, `src/backend/offscreen.rs`

- [x] **Step 1:** `wire.frag`: anti-aliased distance to a quadratic Bézier (centre to centre, control point lowered for the sag), 1.5 px, black at 75%. One element per wire, bounded by the curve's box plus 2 px. Cache elements by `(from, to, scale)` as drops do.
- [x] **Step 2:** draw order: page, wires, then the drops. Wires go under all drops, so they vanish into the water.
- [x] **Step 3:** add an offscreen `wires` scene (a few linked drops, including one wire that passes under a third drop). Extend the GPU pixel test so a point on the wire, between two drops, is darker than the page and a point 10 px off the wire is page colour.
- [x] **Step 4:** benchmark the stack scene with 10 wires. It must stay under 4 ms per frame.
- [x] **Step 5:** gates, screenshots to `docs/screenshots/m3/`, commit.

### Task 4: Drawing and cutting wires by hand

**Files:** `src/shell/input.rs`, `src/shell/signal.rs`, `src/shell/render.rs`

- [x] **Step 1:** failing tests:
  - Press on A's water ring, move, then release over B's content or water, and a manual wire A–B exists. The apps saw no button events.
  - Releasing over the page or over A itself makes no wire.
  - A plain click on the water still only focuses (no wire), as in M2.
  - Mod+click within 6 px of a wire, between two drops, cuts it and doesn't move or focus anything. A Mod+click elsewhere on the page does nothing.
- [x] **Step 2:** implement the drag state (`InputState::Wiring { from, pointer }`). Draw a live preview wire to the pointer. The existing drag rules (ending only on a left release, releasing everything on focus loss) apply.
- [x] **Step 3:** gates, commit.

### Task 5: Beads

**Files:** `src/model/signal.rs`, `src/shell/mod.rs`, `src/shell/input.rs`, `src/shell/render.rs`, `src/shell/shaders/bead.frag`

- [x] **Step 1:** failing tests:
  - Alt+M puts the focused window away. Its drop leaves the page, keyboard focus moves to the next drop, and the app's next configure has the `suspended` state.
  - While it's a bead the app gets no frame callbacks (it commits; no `done` arrives).
  - Clicking the bead restores the drop at its old position and size, raises and focuses it, clears `suspended`, and frame callbacks resume.
  - A bead's app closing removes the bead and its wires.
  - Pointer hits on a bead go to the bead, never to anything under it.
- [x] **Step 2:** `bead.frag`: a 14 px dark glass bead with a small top-left highlight and soft shadow, black and grey only. Wires to a bead end at the bead.
- [x] **Step 3:** offscreen `beads` scene, with screenshots.
- [x] **Step 4:** gates, commit.

### Task 6: Desktop entries (pure, test first)

**Files:** `src/model/desktop.rs`

- [x] **Step 1:** failing tests on sample files:
  - It reads `[Desktop Entry]` `Name`, `Exec`, `Type`, `NoDisplay`, `Hidden`, `Terminal` and `TryExec`. Other groups (`[Desktop Action …]`) are ignored.
  - It skips non-`Application` entries, entries with `NoDisplay=true` or `Hidden=true`, and broken files.
  - Splitting `Exec` follows the spec's quoting rules: double quotes, `\\` escapes, `%%` becomes `%`, and the field codes `%f %F %u %U %i %c %k` are dropped. A result with an empty program is rejected.
  - `Terminal=true` runs `kitty -e <argv>`.
  - Shell syntax stays literal: `Exec=sh -c "rm -rf ~"` gives the arguments `["sh", "-c", "rm -rf ~"]`, which only runs `sh` if the file asks for it. It's never interpreted by meniscus.
  - Duplicates go by desktop-file id: a file in `~/.local/share/applications` overrides the system one with the same id.
  - The list is sorted by name, ignoring case.
- [x] **Step 2:** implement. Scan `$XDG_DATA_HOME/applications` and each `$XDG_DATA_DIRS/*/applications`, recursing into subdirectories (the subdirectory becomes part of the id with `-`). Cap it at 5000 files and 64 KiB per file.
- [x] **Step 3:** gates, commit.

### Task 7: Text and the half-ring

**Files:** `src/shell/text.rs`, `src/model/ring.rs`, `src/shell/launcher.rs`, `src/shell/shaders/ring.frag`, `src/shell/input.rs`, `src/shell/render.rs`

- [x] **Step 1:** add `fontdue`. Load Inter from `/usr/share/fonts/rsms-inter-fonts/Inter-Regular.ttf`, falling back to the first match from `fc-match -f '%{file}' sans`. Turn a string into a grey alpha texture at the output scale, cached by `(text, size, scale)` with at most 512 entries. If there's no font, the ring still works but shows no names (logged once).
- [x] **Step 2:** `ring.rs` (pure, test first):
  - The layout for N entries places names along arcs at a fixed radius from the bottom-left corner, between 5° and 85°, 9 per arc. Extra entries go on further rings outward, at most 3 rings. Scrolling turns the list by whole entries.
  - `hit(point)` gives the entry under the point, or `Corner`, or `Outside`.
  - The filter matches case-insensitively by prefix of any word first, then by substring. A filter that matches nothing shows "no matches".
- [x] **Step 3:** protocol and input tests:
  - Alt+Space opens the ring, and so does a click in the 48 px corner.
  - While open it takes the keyboard: letters filter, Backspace deletes, Return launches the first match, and Escape closes.
  - Clicking a name launches it (assert on a recorded spawn request, not a real process) and closes the ring.
  - Clicking outside closes it without passing the click to any app.
  - Apps get no keys while it's open.
- [x] **Step 4:** `ring.frag`: a white, slightly translucent band with the same water rim as drops, plus a soft shadow. Names go along the band. The highlighted entry gets a darker grey pill.
- [x] **Step 5:** offscreen `ring` scene, screenshots, gates, commit.

### Task 8: Remembered drops

**Files:** `src/model/memory.rs`, `src/shell/mod.rs`

- [x] **Step 1:** failing tests (pure):
  - `format` then `parse` gives back the same entries.
  - Lines look like `app_id<TAB>cx<TAB>cy<TAB>w<TAB>h`, with `cx`/`cy` as page fractions.
  - It skips lines with the wrong field count, non-finite numbers, empty ids, or ids with control characters.
  - It clamps fractions to [0, 1] and sizes to between the droplet and the puddle.
  - It ignores everything past 1 MiB and keeps at most 1000 entries (most recent wins).
- [x] **Step 2:** protocol tests (with a temporary `XDG_STATE_HOME`):
  - Open app "test.a", move it, resize it, then quit meniscus, and the file holds its spot.
  - Start again and open "test.a", and the drop is at that spot and size.
  - A second "test.a" window cascades instead of stacking on top of the first.
  - Garbage in the file is ignored without a crash.
- [x] **Step 3:** implement the load at startup, a debounced save (2 s quiet, as a calloop timer) and the save on quit. Writes are atomic (write to a temporary file, then rename).
- [x] **Step 4:** gates, commit.

### Task 9: Focus by direction

**Files:** `src/model/mod.rs`, `src/model/bindings.rs`, `src/shell/input.rs`

- [x] **Step 1:** failing tests (pure):
  - `Page::nearest(from, Direction)` picks the closest drop within the 45° cone and ignores beads.
  - It returns `None` when nothing is in that direction.
  - Mod+Left/Right/Up/Down are bound.
- [x] **Step 2:** a protocol test: Alt+Right moves keyboard focus to the drop on the right and raises it.
- [x] **Step 3:** gates, commit.

### Task 10: Acceptance (owner, live in Plasma)

- [x] Run `cargo run --release -- kitty`, with Claude watching the log.
- [x] Open Firefox from kitty (`firefox &`, or by clicking a link in kitty), and a wire links them. If it doesn't, the log shows whether a token was passed. A missing token is the risk the spec expected; manual wires cover it.
- [x] Draw a wire by hand between two drops, then cut it with Alt+click.
- [x] Alt+M puts a drop away as a bead on its wire. Clicking the bead brings it back. Put away a drop with no wire, and its bead goes to the bottom-right corner.
- [x] Alt+Space (or a click in the bottom-left corner) opens the half-ring. Scroll it, type to filter, and launch an app.
- [x] Move and resize a drop, quit with Alt+Shift+E, start again, and the app comes back where it was.
- [x] Alt+arrows move focus between drops.
- [x] The owner judges the look of wires, beads and the ring.

---

## Progress notes

2026-12-06: Tasks 1–10 done. **M3 accepted by the owner** ("it looks good"). Their first live
run found two problems, fixed in 2271e7b: the half-ring had nothing showing in its corner
while closed (a small half-ring now rests there), and the faded app edge looked like
water but took clicks as the app, so wire drags from it went to the app (it now counts
as water).

- **Changed from the plan, ring layout:** names at fixed angles along an arc would
  pile up near the top of the arc, so the ring is a list (one row per app) bent
  along a circle round the corner. Each name starts on the circle and reads normally.
  10 rows show at once; scroll or arrows for more.
- **Added:** an activation from a window on the page now also raises and focuses
  its target. The plan wrongly said this already happened. Tokens from no window
  do nothing (no focus stealing).
- **Added:** `%c` in `Exec` becomes the app's name, as the spec says. KDE apps
  use `-qwindowtitle %c`, and dropping it left `-qwindowtitle` swallowing the
  next argument. 77 apps found on this machine.
- **Wire cost:** each drawn element costs ~12 µs on the M2 whatever its size, so
  wires are drawn as 160 px pieces. Ten drops with ten wires: about 2.4 ms per
  frame (the budget is 4 ms). The GPU's clock changes make single runs vary by
  ±0.5 ms.
- **Process slips, both fixed:** 4014cb5 broke the build (pushed without the gates
  passing), fixed in c01a614. d1cdc2b went in with one test failing, because the
  commit script ran the tests twice and only checked the second run. That test
  was flaky: it destroyed a window while a configure was in flight. Fixed in
  3fdcf23, along with the script, which now refuses to commit unless fmt, clippy
  and one test run all pass.
- **Tests:** 74 unit tests, 22 Signal protocol tests (wires, beads, ring, memory,
  focus), 20 earlier protocol tests and 2 GPU pixel tests. Each new behaviour was
  checked by breaking it and watching its test fail.
- **Screenshots:** `docs/screenshots/m3/` (wires, stack, beads, ring).
