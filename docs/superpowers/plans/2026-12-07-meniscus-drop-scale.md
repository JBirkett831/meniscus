# meniscus: drops show the whole page, scaled (drop-scale) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal (owner, verbatim):** "change the drops windows so that the full page content is visible at any size, such that the content within the page shrinks to be tinier alongside the drops rather than giving a narrower view of the content".

**Architecture:** each app gets ONE layout size that resizing a drop never changes: its *page size*. The drop's content rectangle (`Drop.content`) still changes as the user resizes; the app's surfaces are drawn uniformly scaled into it, and pointer input is mapped back by the inverse scale. The clip (corners cut by the superellipse), the glass ring and the frost keep working in drop space, as they did for the old "mini view" (which this replaces).

## Decisions

- **Page size = the puddle's content size** for the drop's aspect on its monitor (`Drop::puddle_content`), kept within the app's xdg min/max size hints (`model::view::layout_size`). Why not "the size at first map, grown as the drop grows": the owner wants a shrunken drop to show the *whole* page, and a web page laid out at half the screen is still a narrower view. With the puddle rule a puddle shows the app at 1:1, everything smaller is the same layout shrunk, and nothing is ever magnified.
- **Mod+F full screen:** the app is told "maximized" at the page's exact size (scale 1), as before, but never past its max size hint.
- **App-requested full screen** (YouTube, F11): told "fullscreen" at its page size, drawn scaled to its drop like any other.
- **New apps** are offered their page size in the first configure (so they don't re-lay out a frame later); the new drop is still at most `NEW_DROP_MAX` of the page, so a new app starts shrunk to about 0.6.
- **An app that draws another size than asked** (fixed-size apps, apps snapping to character cells): the drop takes the app's shape, keeping its width (`model::view::follow_app`), once per answer. Its page size keeps the shape the drop had when it appeared, so the app is not asked again (asking again never settled for cell-snapping apps). A fixed-size app grown by hand stays grown and is drawn magnified (review fix).
- **Scale** = the content rectangle over the app's real size (uniform, smaller ratio); snapped to exactly 1 when within a pixel, so puddles and full screens stay sharp. Minified with the renderer's default linear filtering; no mipmaps.
- **Input:** the pointer location handed to Smithay is in the target window's *app space* (`origin + (p - origin) / scale`). Every surface of a window (toplevel, subsurfaces, popups) shares that mapping, so Smithay's `location - surface_loc` is right for all of them. While a button is held (Smithay's click grab keeps the pressed surface), the mapping of the surface holding the grab is used. Relative motion is divided by the scale; pointer confinement clamps to the surface's on-screen (scaled) rectangle.
- **Clicks go to the app at every size** (the old mini view only focused). Scrolling on a drop narrower than `TINY_DROP` still resizes.
- **Popups** are drawn with the same scale and origin as their window, and unconstrained against the page as seen in app space.
- **Not done:** telling small drops' apps a lower preferred buffer scale (would save GPU, but makes apps re-render on every resize; skipped).
- **Test hook:** `MENISCUS_SHOT_NOTCHES=N` (offscreen `--shot-after` only) resizes the first drop by N scroll notches once it appears, to see shrunk/grown drops without input.

## Tasks

- [x] 1. `model/view.rs` (pure, unit tested): `layout_size`, `view_scale`, `to_app`, `to_screen`, `follow_app`.
- [x] 2. Shell: `configure_sizes` asks for the layout size; first configure offers it; `app_committed_size` uses `follow_app`; drop `mini_scale`; add `max_size`.
- [x] 3. Render: app surfaces and popups scaled about the shown drop's content origin; glass grows by `1/scale`.
- [x] 4. Input: `hit`/`surface_under` in app space; motion/relative motion/confine; popup unconstraining.
- [x] 5. Protocol tests updated (no configure while resizing; clicks reach a small drop at the right spot); offscreen hook; screenshots of kitty at puddle and small sizes; scenes and bench still fine.

**Gate before every commit:** `set -o pipefail; cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`.

## Verification (2026-12-07)

- Headless protocol test `a_small_drop_shows_the_whole_app_and_the_pointer_is_scaled_to_match`: a drop at half size keeps the app's layout, pointer motion reaches the app at twice the distance, clicks reach it, and a drag held past the drop keeps the same scale.
- Offscreen shots (`MENISCUS_SHOT_NOTCHES`, scale 2) of kitty and Firefox at puddle, default and small sizes: the same layout (same line breaks, same columns), only smaller; clip, glass ring and frost line up at every size, down to a droplet.
- Not checked live: menus (popups) in a scaled drop, pointer lock/confinement in a scaled drop, drag and drop between scaled drops.
- Seen, not new: at the bottom of a puddle the glass ring shows a faint blurred copy of the app's top row (also on the commit before this work).
