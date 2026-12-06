# meniscus Milestone 4 (Motion) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** drops move like water. **Fall:** a new drop lands from above, then squashes, sends out a ripple, swells and lens-focuses. **Travel:** when one app opens another, a bead runs along the wire and swells into the new drop. **Close:** a closing drop shrinks to a bead that dries, leaving a faint ring that fades.

**Architecture:** motion is pure model code (`model/motion.rs`). A `Motion` is a kind plus a start time. Given the time, it says how the drop should *look* right now: an offset, a size factor per axis, how visible the app is, and how visible the water is. Ripples and drying rings are separate short-lived marks on the page. The model's real drop positions never change during motion, so hit testing, configure sizes and memory are unaffected. Only drawing reads the look. The shell starts motions on events, draws the looked-at drop instead of the real one, and keeps redrawing while anything moves. Closing windows leave a **ghost**: an empty drop (water only, the app's surfaces are gone) that plays the close motion and then disappears.

**Spec:** `JBirkett831/safyre-os` → `docs/superpowers/specs/2026-12-06-meniscus-design.md` §5.4. Earlier plans: M1–M3.

## Global Constraints

Everything from M1–M3 still applies, including the approved drop look. Also:

- **Decided here, within the spec (the owner can change any of them):**
  - **Which windows Fall:** every new window that wasn't opened by another app (launched from the half-ring, with Alt+Return, or at startup). A window opened by another app Travels. If its wire only appears just after it shows (within 300 ms, while it is still falling from above), the Fall becomes a Travel.
  - **Fall (≈ 720 ms):**
    - The drop drops from just above the top of the page, in 260 ms (ease-in, stretched 12% tall while falling).
    - It lands and squashes 90 ms (18% wide, 15% short).
    - It swells back with a small overshoot, 200 ms.
    - The app fades in from the water (lens-focus), over the last 250 ms.
    - A ripple ring spreads on the page from the landing spot, 650 ms.
  - **Travel (≈ 680 ms):**
    - A bead runs along the wire from the opener to the new drop's spot, 360 ms (ease-in-out).
    - It swells into the drop, with overshoot, 220 ms.
    - The app fades in over the last 200 ms.
    - With no visible opener (it is a bead itself, or off the page), the new drop Falls instead.
  - **Close (≈ 900 ms):**
    - The app's picture is gone the moment it closes, so the ghost is water only.
    - The drop shrinks to bead size, 260 ms.
    - The bead dries: it lightens and fades, 300 ms.
    - A faint ring spreads from where it was and fades, 600 ms, starting as it dries.
  - **No other motion this milestone.** Moving, resizing, puddles and beads stay instant. Smoothing them is easy to add later if wanted.
  - **Reduced motion:** with `MENISCUS_MOTION=off`, all motion is skipped (for slow machines and for people who'd rather not have it).
- **Performance:** while drops move, every frame is redrawn. Ten drops with ten wires and one Fall must stay under 4 ms per frame on the M2.

## Review Focus

1. **Motion never changes the model:** hit tests, configures and saved memory use real positions. A click on a falling drop hits where it will land, so the user can act at once. Tested in Task 2.
2. **Ghosts can't leak:** a ghost is removed when its motion ends, and a ghost never holds a closed client's surfaces. Tested in Task 3.
3. **Nothing animates forever:** when no motion is left, meniscus stops redrawing (no busy loop). Tested in Task 2 by counting frames.
4. **Time comes from one clock:** motions take `now` from `MeniscusState`. Tests can step a fake clock, so they don't sleep or flake.

---

## File Structure (new and changed)

```
src/model/motion.rs      # easing, Fall/Travel/Close timelines, ripples (pure, test first)
src/model/mod.rs         # Page keeps motions, ghosts and ripples per window; look_of(id, now)
src/shell/mod.rs         # one clock (real, or stepped by tests); start motions on map/close/link
src/shell/render.rs      # draw looks, ghosts, ripples; keep redrawing while anything moves
src/shell/shaders/ripple.frag
src/backend/offscreen.rs # --frames N: render a motion as a film strip of PNGs
tests/motion.rs          # headless: which motion starts when, ghosts end, frames stop
```

---

### Task 1: Motion timelines (pure, test first)

- [x] **Step 1:** failing tests:
  - Each motion's `look(t)` is exactly at rest at its end: offset 0, scale 1, app and water fully visible.
  - Fall starts above the page (the whole drop is off the top), lands at 260 ms (offset 0, squashed), and is back to scale 1 at the end. Its scale stays within its stated range and never goes negative.
  - The app is invisible until the lens-focus phase, then rises monotonically to 1.
  - Travel's look at t = 0 is a bead (drop scaled to bead size) at the opener's anchor, and it moves monotonically along the wire curve to the drop's centre.
  - Close ends with the water at 0 and reports `finished`. Its drying ring starts on time and fades to 0.
  - Ripples grow and fade monotonically and end.
  - Off-mode looks are always at rest.
- [x] **Step 2:** implement easing functions (ease-in, ease-out, ease-in-out, overshoot) and the three timelines as plain functions of elapsed milliseconds.
- [x] **Step 3:** gates, commit.

### Task 2: Driving motion in the shell

- [x] **Step 1:** failing headless tests (fake clock):
  - A new window starts a Fall, and a window opened by another (activation) starts a Travel.
  - A wire that appears 100 ms after a window shows turns its Fall into a Travel. At 600 ms it doesn't.
  - Clicking where a falling drop will land focuses it.
  - Configure sizes during a Fall are the drop's real size.
  - After the motion's duration, no motion remains and meniscus stops asking for redraws.
- [x] **Step 2:** implement the clock, start motions, and keep `needs_redraw` set while anything moves.
- [x] **Step 3:** gates, commit.

### Task 3: Drawing motion

- [x] **Step 1:** the drop's shader elements, the app's surfaces (scaled about the drop's centre and faded by app visibility), its clip, and its wires all use the looked-at drop.
- [x] **Step 2:** ghosts. When a window closes or unmaps, its last drop becomes a ghost playing Close (water only), removed when done. Tests: a ghost exists right after a close, is gone after 900 ms of fake time, and holds no surface.
- [x] **Step 3:** `ripple.frag`: a thin water ring spreading and fading. It's used for the Fall's landing ripple and Close's drying ring.
- [x] **Step 4:** the bead shader gets a "dryness" (lighter and more transparent) for Close.
- [x] **Step 5:** `--frames N` in offscreen mode renders a motion as N PNGs (a film strip), to check the look without a screen. Benchmark a frame mid-Fall in the 10-drop scene (under 4 ms).
- [x] **Step 6:** gates, screenshots to `docs/screenshots/m4/`, commit.

### Task 4: Acceptance (owner, live in Plasma)

- [x] Launch apps from the half-ring and with Alt+Return: they Fall.
- [x] Open Firefox from kitty (or a dialog): it Travels along the new wire.
- [x] Close a window (Alt+Q): it shrinks, dries and leaves a fading ring.
- [x] `MENISCUS_MOTION=off cargo run --release -- kitty`: everything is instant.
- [ ] The owner judges the timing and feel.

---

## Progress notes

2026-12-06: Tasks 1–3 done and pushed. Task 4 (the owner's live run) is next.

- **Owner's first live run:** Fall worked, but Firefox started from kitty didn't travel.
  A command typed in a shell passes no activation token, so no wire was made. Fixed
  in 372705e:
  - A new window with no token is now wired to the window whose app is its nearest
    ancestor process. The process id comes from the kernel and the parents from
    `/proc`.
  - Opened drops now land beside their opener instead of on top of it, shrinking to
    fit (to no less than 30%), so the wire and the Travel can be seen. This is a new
    placement rule the owner hasn't seen yet.
  - The test harness had a timing race that motion exposed. Simulated input now
    waits until meniscus has handled it.
- **M4 accepted by the owner** (2026-12-06), after a third round of feedback: a bead
  hanging from a drop that is brought back now waits until the drop has grown back,
  then travels out of it along its wire (4df4b4a).
- **Owner's second round of feedback:**
  - *Windows mustn't overlap while opening.* New windows now open in free space
    (5350815). That means the middle, a spot beside the opener, or the remembered
    spot, else the nearest free one. They shrink to 30% if they must, and overlap
    only if even that fails.
  - *Putting away should shrink rather than vanish.* The drop now shrinks and slides
    into its bead in 320 ms while its app fades out. A bead brought back grows into
    its drop in 340 ms. The growing back was my addition, for symmetry.
    Strips: `away-strip.png`, `back-strip.png`.
- **Film strips** in `docs/screenshots/m4/` (fall, travel, close), made with
  `meniscus --backend offscreen --scene fall --at MS` at several moments.
- **Found by a test:** the Fall's ripple outlasted the Fall (910 ms against 720 ms),
  so it would have been cut off. A motion now lasts until its rings fade.
- **Simplified from the plan:**
  - A drying bead fades its water instead of getting a separate "dry" look from
    the bead shader. In the film strip it reads as drying.
  - In a live mini view the app doesn't swell with its drop (it fades in).
  - Wires stay on real positions during motion, so the travelling bead runs along
    the wire that is already drawn.
- **Speed:** a moving drop adds under 0.3 ms. Ten drops with ten wires: 2.45 ms
  (budget 4 ms).
- **Tests:** 7 timeline unit tests and 6 headless motion tests on a hand-set clock
  (no sleeps), each checked by breaking what it guards. `MENISCUS_MOTION=off` isn't
  covered by a test: it is read from the environment once at startup, and tests
  share one environment.
