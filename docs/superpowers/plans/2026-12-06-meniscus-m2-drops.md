# meniscus Milestone 2 (Drops) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every app window sits inside a water drop. The drop is an oval or circle, and the app gets the largest rectangle that fits inside it. Drops have lens shading, sit on the page with a soft shadow, and can be dragged anywhere. Their size runs on one continuous scale from a tiny droplet to a near-full-screen puddle; you resize by scrolling on the water ring (or Mod + scroll anywhere on the drop). Below the app's minimum size, the drop shows a live shrunken picture of the app.

**Architecture:** the geometry is pure model code (`model/drop.rs`): superellipse outlines, the app clipped to the drop with a thin water ring (changed 2026-12-06 at the owner's request; it was an inscribed rectangle), the size scale, and which part of a drop a point hits. The shell asks the model where content goes and what size to give the app. Drawing adds two custom GLES pixel shaders (water and shadow underneath the app, highlight and caustic on top), with the app's own surfaces drawn in between, rescaled when the drop is below the app's minimum size. An offscreen backend renders scenes to PNG so the look can be checked without a screen.

**Tech stack:** as M1, plus Smithay's `PixelShaderElement` / `compile_custom_pixel_shader`, `RescaleRenderElement`, an EGL device display for offscreen rendering, and the `png` crate for writing screenshots.

**Spec:** `JBirkett831/safyre-os` → `docs/superpowers/specs/2026-12-06-meniscus-design.md` §4 (drops). M1 plan: `2026-12-06-meniscus-m1-skeleton.md`.

## Global Constraints

Everything from M1's Global Constraints still applies (nested only, Alt as the modifier while nested, black/white/grey only, no `unsafe`, model free of Smithay, quality gates on every task). Also:

- **Drop geometry (decided here, within the spec):**
  - A drop's outline is a superellipse `|x/a|^n + |y/b|^n = 1`. `n = 2` is an ellipse (a circle when the app is square). As `n` grows, the outline becomes a soft-edged rectangle.
  - The app's content rectangle (half-size `w × h`) touches the outline at its corners: `a = w · 2^(1/n)`, `b = h · 2^(1/n)`. So the app is never cropped and the drop has the app's aspect ratio.
  - The size scale is the content width `cw`, from **droplet** (whole drop 32 px across) to **puddle** (drop fills the page minus a 24 px margin). The exponent rises from `n = 2` to `n = 12` over the top 40% of the scale, so drops stay oval until they get big, then spread into a puddle.
- **Resizing:** one scroll notch (120 v120 units, or 15 px of trackpad scroll) changes the size by 8%, centred on the drop's centre. Scroll on the **water ring** resizes. Scroll on the **content** goes to the app. With **Mod held**, scroll resizes from anywhere on the drop. A drop whose content is under 48 px wide resizes from anywhere.
- **App sizes:** the app is configured to the content size, but never below its minimum (`xdg_toplevel` min size, or 160 × 100 if it gives none). Below the minimum, the app stays at its minimum and is drawn scaled down to fit (the **live mini view**). Clicks inside a mini view focus and raise the drop but don't reach the app.
- **Mod+F** toggles a drop between puddle and its previous size.
- **New windows:** a new drop opens at the app's preferred size (its first buffer), capped at 60% of the page width and height.
- **Shading in M2 is static.** There's no animation yet; M4 adds motion.
- **Performance budget:** 10 drops at 1920 × 1080 must render in under 4 ms per frame on the Mac (measured offscreen in Task 6), leaving room for M4's animations.

## Review Focus

1. **Configure storms:** resizing sends the app a new size. A burst of scroll events must not queue dozens of configures; send at most one per frame and only when the size actually changed. Tested in Task 4.
2. **Apps that ignore their configured size:** if an app commits a different size than asked, the drop follows what the app actually drew (content rect = buffer geometry), and the outline is recomputed. Nothing is stretched. Tested in Task 4.
3. **Mini view input:** a click in a mini view must not reach the app at the wrong coordinates. In M2, clicks in mini view only focus. Tested in Task 5.
4. **Hit testing matches drawing:** `Region::{Content, Water, Outside}` uses the same superellipse the shader draws. Tested by rendering a drop offscreen and sampling pixels at points the model classifies (Task 6).
5. **The model stays pure** (existing test).

---

## File Structure (new and changed)

```
src/model/drop.rs        # superellipse maths, size scale, regions (pure, test first)
src/model/shape.rs       # Shape::Drop variant; Rect stays for popups/tests
src/model/mod.rs         # Page stores Drops; resize_by_notches, toggle_puddle
src/shell/render.rs      # shaders + element order: shadow/water, app (maybe rescaled), highlight
src/shell/shaders/       # water.frag, highlight.frag (GLSL ES 1.0 for Smithay pixel shaders)
src/shell/input.rs       # scroll → resize on water / Mod; mini-view click rule
src/shell/handlers.rs    # min-size tracking, configure throttling, follow actual size
src/backend/offscreen.rs # render a scene to PNG; frame-time benchmark
src/cli.rs               # --backend offscreen --scene <name> --out <png> [--bench N]
```

---

### Task 1: Drop geometry (pure, test first)

**Files:** `src/model/drop.rs`, `src/model/shape.rs`

- [x] **Step 1:** failing tests:
  - `exponent(cw, page)` is exactly 2.0 up to 60% of the scale and rises smoothly (monotonic, continuous) to 12.0 at the puddle;
  - `outline_half(content_half, n)` gives `a = w·2^(1/n)`; for `n = 2`, `a = w·√2`;
  - the content rectangle's corners lie on the outline (within 1e-9);
  - `region(point)`: centre → Content; just inside the outline but outside the content → Water; outside → Outside;
  - `droplet()` is 32 px across the outline's longer side; `puddle(page)` fills the page minus 24 px on the limiting side;
  - `scaled(factor)` keeps the aspect ratio and the centre, and clamps between droplet and puddle;
  - circle check: a square app gives `a == b`.
- [x] **Step 2:** implement `Drop { centre, content: Size }` with `exponent`, `outline`, `content_rect`, `region`, `scaled`, `bounds`. Add `Shape::Drop(Drop)`, with `contains` = inside the outline.
- [x] **Step 3:** commit `feat: drop geometry`.

### Task 2: The page holds drops

**Files:** `src/model/mod.rs`

- [x] **Step 1:** failing tests: `add` creates a drop centred like before, with the content capped at 60% of the page; `move_by` moves the centre, and at least `MIN_VISIBLE` of the outline stays on the page; `resize_by_notches(id, +1)` grows the content by 8% around the centre; `toggle_puddle` goes to the puddle and back to exactly the old size; `app_resized(id, size)` keeps the centre and adopts the size; `window_at` uses the outline, so a click in the empty corner of the bounding box misses; `region_at(point) -> Option<(WindowId, Region)>`.
- [x] **Step 2:** move `Page` from `Rect` entries to `Drop` entries. Remove the M1 rectangle placement code; keep `Shape::Rect` only where tests or popups still need it.
- [x] **Step 3:** commit `feat: page of drops`.

### Task 3: Offscreen rendering (so the look can be checked)

**Files:** `src/backend/offscreen.rs`, `src/cli.rs`, `Cargo.toml`

- [x] **Step 1:** create a GLES renderer on the GPU without a window (EGL device platform, surfaceless), render into an offscreen buffer, read it back (`ExportMem::copy_framebuffer`), and write a PNG.
- [x] **Step 2:** named scenes built from fake windows (solid grey rectangles standing in for apps): `one` (a single drop), `sizes` (droplet → puddle in a row), `stack` (overlapping drops). `meniscus --backend offscreen --scene sizes --out sizes.png`.
- [x] **Step 3:** a test (skipped when no GPU is found, e.g. in CI) renders `one` and checks that pixel colours match the model's regions at sample points: page colour outside, not page colour on the water, the fake app's grey at the centre.
- [x] **Step 4:** commit `feat: offscreen renderer and scenes`.

### Task 4: Water, shadow and highlight shaders

**Files:** `src/shell/shaders/*.frag`, `src/shell/render.rs`, `src/shell/handlers.rs`

- [x] **Step 1:** `water.frag` (drawn under the app, over the drop's bounds plus a shadow margin):
  - a soft cast shadow below the outline (offset +6 px down, about 18 px blur, about 18% black);
  - water inside the outline: near-white, darkening toward the rim (the darker rim);
  - a bright caustic crescent just inside the rim on the side away from the light (bottom-right).
  The light comes from the top left. Everything is grey: no colour.
- [x] **Step 2:** `highlight.frag` (drawn above the app): a soft specular highlight on the water band toward the top left. It never covers the content rectangle.
- [x] **Step 3:** element order per drop, top first: highlight, app surfaces (popups included), water and shadow. Drops are drawn in page order.
- [x] **Step 4:** configure the app to the content size (at least its minimum size), at most one configure per frame, and only when the size changed. When the app commits a different size, the drop follows it. Tests use the headless backend: a client that ignores the configured size, and a burst of 20 resize notches producing a single configure.
- [x] **Step 5:** render the three scenes offscreen, check them by eye, and tune the shading. Save the PNGs to `docs/screenshots/m2/`. Commit `feat: drops are drawn as water`.

### Task 5: Resizing and the mini view

**Files:** `src/shell/input.rs`, `src/shell/render.rs`

- [x] **Step 1:** scroll routing per the Global Constraints. Tests: a scroll over water resizes the drop and the app gets no axis event; a scroll over content reaches the app; Mod + scroll over content resizes.
- [x] **Step 2:** mini view: when the content is under the app's minimum size, draw the app scaled (`RescaleRenderElement`) into the content rectangle. Pointer input in a mini view only focuses and raises the drop. Test: a click on a mini view focuses it, and the client gets no button event.
- [x] **Step 3:** Mod+F toggles the puddle. Mod-drag now moves by the drop. Clicking the water focuses and raises without passing the click to the app.
- [x] **Step 4:** commit `feat: resize drops by scrolling; live mini view; puddle`.

### Task 6: Performance and pixel checks

- [x] **Step 1:** `meniscus --backend offscreen --scene stack --bench 300` prints the median and 95th-percentile frame time. Requirement: median under 4 ms for 10 drops at 1920 × 1080 on the Mac.
- [x] **Step 2:** the Review Focus 4 pixel test covers `sizes` too, including a drop at the puddle exponent.
- [x] **Step 3:** record the numbers in this plan. Commit `test: drop rendering performance`.

### Progress notes

- **2026-12-06: Tasks 1–6 done.** The tests: 34 unit, 19 protocol, and a GPU
  pixel test that is skipped without a GPU.
- **Performance (Task 6), M2 Mac GPU, 1920 × 1080, full redraw:** 10 drops
  (`stack`) median **1.49 ms**, 95th percentile 1.55 ms; one drop 0.60 ms.
  The budget is 4 ms.
- **Pixel test:** checks the content, the water and the page around each drop
  in the `one`, `sizes`, `spread` and `puddle` scenes. It was checked by
  making the shader's outline differ from the model's, which made it fail.
- **Added beyond the plan:**
  - `--backend offscreen --shot-after N -- app` runs meniscus with real apps
    and no window and saves a PNG. Screenshots are in `docs/screenshots/m2/`
    (kitty and Firefox at scale 2).
  - `wp_viewporter` and `wp_fractional_scale`: Firefox drew at double size
    without them.
- **Fixed on the way:** the first commits after a window appears used to undo
  the 60% size cap (Firefox). The protocol test for it can't recreate the
  exact timing in the headless backend; the live Firefox screenshot confirms
  the fix.
- **Shading:** tuned once by eye on the offscreen scenes. It is the
  first thing the owner should judge in Task 7.
- **`unsafe`:** the M1 rule "no `unsafe`" can't hold for GPU setup.
  `unsafe_code` is now denied crate-wide; only two Smithay constructor calls
  in `backend/offscreen.rs` are allowed, each with a SAFETY note.

### Task 7: Milestone 2 acceptance (the owner runs it, Claude watches)

- [ ] `cargo run --release -- kitty`, then check:
  1. kitty sits in an oval drop with a soft shadow, a darker rim, a highlight top-left and a caustic bottom-right. Nothing is cut off.
  2. Scrolling on the water grows and shrinks the drop smoothly, from a tiny droplet to a puddle. Big drops look like a soft-edged rectangle.
  3. Scrolling inside kitty scrolls kitty. Alt + scroll resizes.
  4. A tiny droplet shows kitty shrunk and still updating (type `top` first to see it move).
  5. Alt+F spreads to a puddle and back.
  6. Alt-drag moves drops. Drops overlap correctly, and clicking one raises it.
  7. Firefox and VS Code work in drops of different sizes, and their menus appear in the right place.
- [ ] Record the result. Commit `docs: milestone 2 acceptance`.
