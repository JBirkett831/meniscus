//! Drawing: the page, then each drop in the model's order. A drop is its
//! water and shadow, the whole app scaled into it, and the highlight on top.

use std::time::Duration;

use smithay::{
    backend::renderer::{
        Color32F,
        element::{
            Kind,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            utils::RescaleRenderElement,
        },
        gles::{GlesRenderer, element::PixelShaderElement},
    },
    desktop::PopupManager,
    utils::Scale,
};

use super::{
    MeniscusState,
    drops::{BACKDROP_DENSITY, Backdrop, ClippedSurface, DropShaders, MeniscusElement},
};
use crate::model::{BEAD_SIZE, CORNER_BEAD_SCALE, Drop, Point, Size, WindowId, motion::Look};

/// The Safyre page colour, #fbfbfa (matches the wallpaper art). The
/// settings' `background` replaces it: see `MeniscusState::page_colour`.
/// The app name shown above a put-away bead under the pointer: its size,
/// its gap above the bead, and how close it may come to the screen's edge.
const BEAD_LABEL_SIZE: f64 = 13.0;
const BEAD_LABEL_GAP: f64 = 12.0;
const BEAD_LABEL_EDGE: f64 = 6.0;

pub const PAGE: Color32F = Color32F::new(
    0xfb as f32 / 255.0,
    0xfb as f32 / 255.0,
    0xfa as f32 / 255.0,
    1.0,
);

/// Physical position of a logical point.
fn physical(
    p: crate::model::Point,
    scale: f64,
) -> smithay::utils::Point<i32, smithay::utils::Physical> {
    smithay::utils::Point::<f64, smithay::utils::Logical>::from((p.x, p.y))
        .to_physical_precise_round(scale)
}

/// `label` as plain white text with a thin black border all round (like a
/// bead's name), its left end at `start` (`start.y` mid-line), faded by
/// `alpha`. Topmost first.
pub(crate) fn outlined_text(
    text: &mut super::text::Text,
    renderer: &mut GlesRenderer,
    label: &str,
    size: f64,
    start: Point,
    scale: f64,
    alpha: f32,
) -> Vec<MeniscusElement> {
    // White first: the first element is drawn on top.
    const BORDER: [(f32, f64, f64); 9] = [
        (1.0, 0.0, 0.0),
        (0.0, -1.0, -1.0),
        (0.0, 0.0, -1.0),
        (0.0, 1.0, -1.0),
        (0.0, -1.0, 0.0),
        (0.0, 1.0, 0.0),
        (0.0, -1.0, 1.0),
        (0.0, 0.0, 1.0),
        (0.0, 1.0, 1.0),
    ];
    BORDER
        .iter()
        .filter_map(|&(grey, dx, dy)| {
            text.element_faded(
                renderer,
                label,
                size,
                grey,
                (start.x + dx, start.y + dy).into(),
                scale,
                alpha,
            )
        })
        .map(MeniscusElement::Text)
        .collect()
}

/// What to draw of a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// Everything, as on the screen.
    All,
    /// For another tool's screen copy: as on the screen, but never the
    /// screenshot flash.
    Copy,
    /// For a screenshot: everything but the pointer.
    Shot,
    /// For a screenshot of one drop: the page under it and that drop,
    /// nothing else (no pointer, ring, layers, ghosts, beads or other drops).
    Drop(WindowId),
}

/// A drop's shader elements, reused while the drop doesn't change so the
/// damage tracker knows nothing needs redrawing.
pub(crate) struct CachedDrop {
    key: (Drop, Size, u64, u64, u64),
    under: PixelShaderElement,
    over: PixelShaderElement,
    frost: Option<super::drops::Frost>,
}

/// What a backdrop was drawn from: the page's size and the (id, commit) of
/// each thing on it.
#[derive(PartialEq)]
pub(crate) struct BackdropKey {
    size: (u64, u64),
    parts: Vec<(
        smithay::backend::renderer::element::Id,
        smithay::backend::renderer::utils::CommitCounter,
    )>,
}

/// A wire's pieces, reused while the wire doesn't move: (curve on its
/// monitor, scale bits).
pub(crate) type CachedWire = ((crate::model::Curve, u64), Vec<PixelShaderElement>);

impl MeniscusState {
    /// How a drop (`drop` on a page of size `page`) looks at `now`: moving,
    /// or at rest.
    fn look(&self, id: WindowId, drop: Drop, page: Size, now: u64) -> Look {
        self.motions
            .get(&id)
            .map(|m| m.look(drop, page, now))
            .unwrap_or(Look::at_rest(drop))
    }

    /// The drop as drawn right now (desk coordinates), animations included.
    pub(crate) fn drawn_drop(&self, id: WindowId) -> Option<Drop> {
        let (drop, page) = (self.desk.drop(id)?, self.desk.size_of(id)?);
        Some(self.look(id, drop, page, self.motion_now()).drop)
    }

    /// Layer surfaces on `layers` (topmost layer first), topmost first.
    fn layer_elements(
        &self,
        renderer: &mut GlesRenderer,
        layers: &[smithay::wayland::shell::wlr_layer::Layer],
        scale: f64,
    ) -> Vec<MeniscusElement> {
        let map = smithay::desktop::layer_map_for_output(&self.output);
        let mut out = Vec::new();
        for &kind in layers {
            for layer in map.layers_on(kind).rev() {
                let Some(geo) = map.layer_geometry(layer) else {
                    continue;
                };
                let at = geo.loc.to_f64().to_physical_precise_round(scale);
                let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                    render_elements_from_surface_tree(
                        renderer,
                        layer.wl_surface(),
                        at,
                        Scale::from(scale),
                        1.0,
                        Kind::Unspecified,
                    );
                out.extend(elements.into_iter().map(MeniscusElement::Popup));
            }
        }
        out
    }

    /// Where an app is drawn for a drop that really is `drop` but looks
    /// like `shown` right now (both on this monitor): the corner of its
    /// content rectangle (whole logical px) and how much the app is scaled.
    /// At rest this is exactly `MeniscusState::view`, which input uses.
    fn app_view(window: &smithay::desktop::Window, drop: Drop, shown: Drop) -> (Point, f64) {
        let geo = window.geometry().size;
        let app = Size::new(geo.w as f64, geo.h as f64);
        // Growing or shrinking with a moving drop, about its centre.
        let swell =
            ((shown.content.w / drop.content.w) * (shown.content.h / drop.content.h)).sqrt();
        let base = crate::model::view::view_scale(drop.content, app);
        let k = if (swell - 1.0).abs() <= 1e-3 {
            base
        } else {
            base * swell
        };
        let o = shown.content_origin();
        (Point::new(o.x.round(), o.y.round()), k)
    }

    /// An app's own surfaces for a drop that really is `drop` but looks like
    /// `shown` right now: faded by `alpha`, clipped to `shown`, and the
    /// whole app scaled into it (see `model::view`).
    #[allow(clippy::too_many_arguments)]
    fn app_elements(
        &self,
        renderer: &mut GlesRenderer,
        shaders: Option<&DropShaders>,
        window: &smithay::desktop::Window,
        drop: Drop,
        shown: Drop,
        alpha: f32,
        page: Size,
        scale: f64,
    ) -> Vec<MeniscusElement> {
        let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else {
            return Vec::new();
        };
        if alpha <= 0.0 {
            return Vec::new();
        }
        let (origin, k) = Self::app_view(window, drop, shown);
        let loc = smithay::utils::Point::<i32, smithay::utils::Logical>::from((
            origin.x as i32,
            origin.y as i32,
        )) - window.geometry().loc;
        let app: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = render_elements_from_surface_tree(
            renderer,
            &surface,
            loc.to_f64().to_physical_precise_round(scale),
            Scale::from(scale),
            alpha,
            Kind::Unspecified,
        );
        let root = smithay::backend::renderer::element::Id::from_wayland_resource(&surface);
        let clipped = app.into_iter().map(|e| {
            let main = smithay::backend::renderer::element::Element::id(&e) == &root;
            let c = match shaders {
                Some(shaders) => shaders.clip(e, &shown, page, scale),
                None => ClippedSurface::new(e, None, &shown, page, scale),
            };
            if main { c.with_glass(k) } else { c }
        });
        if k == 1.0 {
            return clipped.map(MeniscusElement::Surface).collect();
        }
        // The whole app, scaled about the content's corner.
        let o = physical(origin, scale);
        clipped
            .map(|e| MeniscusElement::Scaled(RescaleRenderElement::from_element(e, o, k)))
            .collect()
    }

    /// What lies on monitor `name`'s page under every drop, topmost first:
    /// spreading rings, wires, layers under the drops, and the wallpaper. `cache` reuses
    /// wires that haven't moved (only at the screen's own scale).
    fn page_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        shaders: &DropShaders,
        name: &str,
        scale: f64,
        cache: bool,
    ) -> Vec<MeniscusElement> {
        let mut elements = Vec::new();
        let Some((origin, page)) = self
            .desk
            .monitors()
            .iter()
            .find(|m| m.name == name)
            .map(|m| (m.origin, m.page.size()))
        else {
            return elements;
        };
        let first = name == self.output.name();
        let at = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
        let shift = |c: &crate::model::Curve| crate::model::Curve {
            from: at(c.from),
            control: at(c.control),
            to: at(c.to),
        };
        let now = self.motion_now();
        for (id, motion) in &self.motions {
            if let (Some(drop), Some(page)) = (self.desk.drop(*id), self.desk.size_of(*id)) {
                for mut ring in motion.rings(drop, page, now) {
                    ring.centre = at(ring.centre);
                    elements.push(MeniscusElement::Shader(shaders.ripple(&ring, scale)));
                }
            }
        }
        for ghost in &self.ghosts {
            for mut ring in ghost.motion.rings(ghost.drop, ghost.page, now) {
                ring.centre = at(ring.centre);
                elements.push(MeniscusElement::Shader(shaders.ripple(&ring, scale)));
            }
        }
        let paths = self.desk.wire_paths();
        if cache {
            self.wire_cache
                .retain(|k, _| k.1 != name || paths.iter().any(|p| (p.a, p.b) == k.0));
        }
        for mut path in paths {
            // A bead that hasn't appeared yet has no wire yet either; one
            // on its way out pulls its wire along behind it.
            let mut hidden = false;
            for (end, other) in [(path.a, path.b), (path.b, path.a)] {
                if !self.desk.is_away(end) {
                    continue;
                }
                match self.bead_shown_at(end) {
                    None => hidden = true,
                    Some(p) if Some(p) != self.desk.bead_position(end) => {
                        if let Some(d) = self.desk.drop(other) {
                            path.curve = crate::model::Curve::hanging(d.centre, p);
                        }
                    }
                    Some(_) => {}
                }
            }
            if hidden {
                continue;
            }
            // A bead still running along its wire to a new drop draws the
            // wire behind it as it goes.
            for (end, from_a) in [(path.b, true), (path.a, false)] {
                if let Some(t) = self.motions.get(&end).and_then(|m| m.wire_reach(now)) {
                    path.curve = if from_a {
                        path.curve.piece(0.0, t)
                    } else {
                        path.curve.piece(1.0 - t, 1.0)
                    };
                }
            }
            let curve = shift(&path.curve);
            let pieces = if cache {
                let key = (curve, scale.to_bits());
                let slot = ((path.a, path.b), name.to_string());
                match self.wire_cache.get(&slot) {
                    Some((k, e)) if *k == key => e.clone(),
                    _ => {
                        let e = shaders.wire(&curve, scale);
                        self.wire_cache.insert(slot, (key, e.clone()));
                        e
                    }
                }
            } else {
                shaders.wire(&curve, scale)
            };
            elements.extend(pieces.into_iter().map(MeniscusElement::Shader));
        }
        // A wire being drawn by hand runs from its drop to the pointer.
        if let Some((id, from)) = self
            .input
            .wiring
            .and_then(|id| Some((id, self.desk.anchor(id)?)))
        {
            let p = at(Point::new(self.input.pointer.x, self.input.pointer.y));
            let curve = if id == WindowId::WHEEL {
                crate::model::Curve::swept(at(from), p)
            } else {
                crate::model::Curve::hanging(at(from), p)
            };
            elements.extend(
                shaders
                    .wire(&curve, scale)
                    .into_iter()
                    .map(MeniscusElement::Shader),
            );
        }
        // Layers under the drops, on the first monitor's page itself.
        if first {
            let below = self.layer_elements(renderer, &super::layers::BELOW, scale);
            elements.extend(below);
        }
        // The wallpaper, if the settings name one, under everything.
        if let Some(wallpaper) = self.wallpaper.element(renderer, page) {
            elements.push(MeniscusElement::Text(wallpaper));
        }
        elements
    }

    /// Monitor `name`'s backdrop for the frosted glass, drawn again only
    /// when what lies on its page (`page_elements`, at the screen's scale)
    /// has changed. None if it can't be drawn: drops then have no frost.
    fn backdrop(
        &mut self,
        renderer: &mut GlesRenderer,
        shaders: &DropShaders,
        name: &str,
        size: Size,
        page_elements: &[MeniscusElement],
    ) -> Option<Backdrop> {
        use smithay::backend::renderer::element::Element;
        let key = BackdropKey {
            size: (size.w.to_bits(), size.h.to_bits()),
            parts: page_elements
                .iter()
                .map(|e| (e.id().clone(), e.current_commit()))
                .collect(),
        };
        if let Some((k, b)) = self.backdrops.get(name)
            && *k == key
        {
            return Some(b.clone());
        }
        let small = self.page_elements(renderer, shaders, name, BACKDROP_DENSITY, false);
        let reuse = self.backdrops.remove(name).map(|(_, b)| b);
        let colour = self.page_colour();
        match Backdrop::draw(renderer, reuse, &small, size, BACKDROP_DENSITY, colour) {
            Ok(b) => {
                self.backdrops.insert(name.to_string(), (key, b.clone()));
                Some(b)
            }
            Err(err) => {
                tracing::warn!(%err, "could not draw the backdrop; drops have no frost");
                None
            }
        }
    }

    /// Everything to draw on the first monitor, topmost first.
    pub fn render_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        scale: f64,
    ) -> Vec<MeniscusElement> {
        let name = self.output.name();
        self.render_monitor(renderer, &name, scale)
    }

    /// Everything to draw on monitor `name`, topmost first (the order
    /// Smithay's damage tracker wants), in that monitor's pixels. Drops are
    /// drawn wherever they reach, so one hanging over the edge of its page
    /// shows on the next monitor too.
    pub fn render_monitor(
        &mut self,
        renderer: &mut GlesRenderer,
        name: &str,
        scale: f64,
    ) -> Vec<MeniscusElement> {
        self.render_monitor_as(renderer, name, scale, Show::All)
    }

    /// `render_monitor`, showing only what `show` asks for.
    pub fn render_monitor_as(
        &mut self,
        renderer: &mut GlesRenderer,
        name: &str,
        scale: f64,
        show: Show,
    ) -> Vec<MeniscusElement> {
        let only = match show {
            Show::Drop(id) => Some(id),
            Show::All | Show::Copy | Show::Shot => None,
        };
        let shaders = match DropShaders::get(renderer) {
            Ok(shaders) => Some(shaders),
            Err(err) => {
                tracing::error!(
                    ?err,
                    "drop shaders failed to compile; drawing apps without drops"
                );
                None
            }
        };
        let Some(monitor) = self.desk.monitors().iter().find(|m| m.name == name) else {
            return Vec::new();
        };
        let (origin, size) = (monitor.origin, monitor.page.size());
        // The login screen: on the first monitor, and the wallpaper alone
        // on the others. No ring, beads, drops or layers.
        if self.greeter.is_some() {
            let first = self.desk.monitors().first().is_some_and(|m| m.name == name);
            if first {
                match &shaders {
                    Some(shaders) => return self.greeter_elements(renderer, shaders, size, scale),
                    // No drop to log in with: stop, so the wrapper starts
                    // ReGreet instead of leaving a screen with no way in.
                    None => self.greeter_fail("drop shaders failed to compile"),
                }
            }
            let mut elements = self.cursor_elements(renderer, scale, origin);
            if let Some(wallpaper) = self.wallpaper.element(renderer, size) {
                elements.push(MeniscusElement::Text(wallpaper));
            }
            return elements;
        }
        let first = name == self.output.name();
        let at = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
        let on = |d: Drop| d.at(at(d.centre));
        let now = self.motion_now();
        // A drop filling this screen edge to edge hides everything under it.
        // (One drop alone is never covered.)
        let cover = self
            .desk
            .windows_bottom_to_top()
            .into_iter()
            .rev()
            .find(|&id| self.desk.is_full(id) && self.desk.monitor_of(id) == Some(name))
            .filter(|_| only.is_none());
        // The page under every drop (wires, ripples, wallpaper layers), and
        // the same drawn small for the frosted glass to blur.
        let page_elements = match &shaders {
            Some(shaders) => self.page_elements(renderer, shaders, name, scale, true),
            None => Vec::new(),
        };
        let backdrop = match &shaders {
            Some(shaders) if !self.is_locked() => {
                self.backdrop(renderer, shaders, name, size, &page_elements)
            }
            _ => None,
        };
        // The pointer (when meniscus draws it) is above everything, locked or not.
        let mut elements = if matches!(show, Show::All | Show::Copy) {
            self.cursor_elements(renderer, scale, origin)
        } else {
            Vec::new()
        };
        // Locked: the lock screen over black, and nothing else at all.
        if self.is_locked() {
            if let Some(lock) = self.lock_surface_on(name) {
                let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                    render_elements_from_surface_tree(
                        renderer,
                        lock.wl_surface(),
                        (0, 0),
                        Scale::from(scale),
                        1.0,
                        Kind::Unspecified,
                    );
                elements.extend(surfaces.into_iter().map(MeniscusElement::Popup));
            }
            let size = smithay::utils::Size::<f64, smithay::utils::Logical>::from((size.w, size.h))
                .to_physical_precise_round(scale);
            elements.push(MeniscusElement::Solid(
                smithay::backend::renderer::element::solid::SolidColorRenderElement::new(
                    self.lock_black.clone(),
                    smithay::utils::Rectangle::from_size(size),
                    0usize,
                    [0.0, 0.0, 0.0, 1.0],
                    Kind::Unspecified,
                ),
            ));
            return elements;
        }
        // A screenshot's white flash, above all but the pointer (never in
        // a picture).
        if show == Show::All {
            elements.extend(self.flash_elements(shaders.as_ref(), name, origin, size, scale, now));
        }
        // The ring is above everything, on the first monitor: open, or
        // resting small in its corner.
        if first
            && only.is_none()
            && let Some(shaders) = &shaders
        {
            match self.launcher.clone() {
                Some(open) => elements.extend(super::launcher::ring_elements(
                    &open,
                    shaders,
                    &mut self.text,
                    renderer,
                    size,
                    scale,
                )),
                None if cover.is_some() => {}
                None => elements.push(MeniscusElement::Shader(shaders.resting_ring(size.h, scale))),
            }
        }
        // Notifications and other layers above the drops (below the ring).
        if first && only.is_none() {
            let above = self.layer_elements(renderer, &super::layers::ABOVE, scale);
            elements.extend(above);
        }
        // Closed drops drying away, above the drops still here. One
        // shrinking into Settings' corner bead goes beneath the beads.
        let mut corner_ghosts = Vec::new();
        if let (Some(shaders), None) = (&shaders, only) {
            for ghost in &self.ghosts {
                let look = ghost.motion.look(ghost.drop, ghost.page, now);
                if look.water > 0.0 {
                    let elements = if ghost.into_corner {
                        &mut corner_ghosts
                    } else {
                        &mut elements
                    };
                    let water = look.water as f32;
                    let shown = on(look.drop);
                    elements.push(MeniscusElement::Shader(
                        shaders.over(&shown, ghost.page, scale, water),
                    ));
                    // A window being put away shows its app as it fades.
                    if let Some(window) = ghost.window.and_then(|id| self.window(id).cloned()) {
                        elements.extend(self.app_elements(
                            renderer,
                            Some(shaders),
                            &window,
                            on(ghost.drop),
                            shown,
                            look.app as f32,
                            ghost.page,
                            scale,
                        ));
                    }
                    elements.push(MeniscusElement::Shader(
                        shaders.under(&shown, ghost.page, scale, water),
                    ));
                    if let Some(backdrop) = &backdrop {
                        elements.push(MeniscusElement::Frost(
                            shaders.drop_frost(backdrop, &shown, ghost.page, scale, water),
                        ));
                    }
                }
            }
        }
        // Then beads (on the page, so hidden under a full drop). The corner
        // bead is above the drops; every other bead sits just above the drop
        // it hangs from (beneath all drops if none), so drops in front of
        // that one cover it.
        let mut hung: std::collections::HashMap<WindowId, Vec<MeniscusElement>> =
            std::collections::HashMap::new();
        let mut loose = Vec::new();
        if let (Some(shaders), None, None) = (&shaders, cover, only) {
            // The name of the put-away app under the pointer, above its bead.
            if let Some((id, label)) = &self.bead_hover
                && self.desk.is_away(*id)
                && self.desk.monitor_of(*id) == Some(name)
                && let Some(p) = self.bead_shown_at(*id)
            {
                let p = at(p);
                let width = self.text.width(label, BEAD_LABEL_SIZE);
                let x = (p.x - width / 2.0)
                    .min(size.w - width - BEAD_LABEL_EDGE)
                    .max(BEAD_LABEL_EDGE);
                let y = p.y - BEAD_SIZE / 2.0 - BEAD_LABEL_GAP;
                elements.extend(outlined_text(
                    &mut self.text,
                    renderer,
                    label,
                    BEAD_LABEL_SIZE,
                    Point::new(x, y),
                    scale,
                    1.0,
                ));
            }
            // The Settings bead, always there in the first page's corner
            // (Settings put away is drawn as this bead, not as its own).
            if self.desk.monitors().first().is_some_and(|m| m.name == name) {
                let p = at(self.desk.corner_bead_point());
                elements.push(MeniscusElement::Shader(shaders.bead(
                    p,
                    CORNER_BEAD_SCALE,
                    scale,
                )));
                if let Some(backdrop) = &backdrop {
                    elements.push(MeniscusElement::Frost(shaders.bead_frost(
                        backdrop,
                        p,
                        CORNER_BEAD_SCALE,
                        scale,
                    )));
                }
            }
            for id in self.desk.beads() {
                // Settings put away is the corner bead itself (on the first
                // page, whichever page its drop was on).
                if self.desk.is_settings(id) {
                    continue;
                }
                // Not while shrinking into it or waiting to appear; on its
                // way out of its drop while appearing.
                if let Some(p) = self.bead_shown_at(id) {
                    let elements = match self.desk.bead_anchor(id) {
                        Some(a) => hung.entry(a).or_default(),
                        None => &mut loose,
                    };
                    elements.push(MeniscusElement::Shader(shaders.bead(at(p), 1.0, scale)));
                    if let Some(backdrop) = &backdrop {
                        elements.push(MeniscusElement::Frost(shaders.bead_frost(
                            backdrop,
                            at(p),
                            1.0,
                            scale,
                        )));
                    }
                }
            }
        }
        elements.extend(corner_ghosts);
        let offset =
            smithay::utils::Point::<f64, smithay::utils::Logical>::from((origin.x, origin.y))
                .to_physical_precise_round::<f64, i32>(scale);
        for id in self.desk.windows_bottom_to_top().into_iter().rev() {
            if only.is_some_and(|only| only != id) {
                continue;
            }
            if let Some(beads) = hung.remove(&id) {
                elements.extend(beads);
            }
            let (Some(window), Some(loc), Some(drop), Some(page)) = (
                self.window(id).cloned(),
                self.render_location(id),
                self.desk.drop(id),
                self.desk.size_of(id),
            ) else {
                continue;
            };

            // How the drop looks right now (moving, or at rest).
            let look = self.look(id, drop, page, now);
            let shown = on(look.drop);
            let cached = shaders.as_ref().map(|shaders| {
                let generation = backdrop.as_ref().map_or(0, |b| b.generation);
                let key = (
                    shown,
                    page,
                    scale.to_bits(),
                    look.water.to_bits(),
                    generation,
                );
                let slot = (id, name.to_string());
                match self.drop_cache.get(&slot) {
                    Some(c) if c.key == key => (c.under.clone(), c.over.clone(), c.frost.clone()),
                    _ => {
                        let water = look.water as f32;
                        let under = shaders.under(&shown, page, scale, water);
                        let over = shaders.over(&shown, page, scale, water);
                        let frost = backdrop
                            .as_ref()
                            .map(|b| shaders.drop_frost(b, &shown, page, scale, water));
                        self.drop_cache.insert(
                            slot,
                            CachedDrop {
                                key,
                                under: under.clone(),
                                over: over.clone(),
                                frost: frost.clone(),
                            },
                        );
                        (under, over, frost)
                    }
                }
            });

            let location = loc.to_f64().to_physical_precise_round(scale) - offset;
            let surface = window.toplevel().map(|t| t.wl_surface().clone());

            // While the app is still hidden in moving water, draw only water.
            let app_alpha = look.app as f32;
            // Menus first (topmost): never clipped (they may stick out of
            // the drop), but scaled with their app.
            if let (Some(surface), true) = (&surface, app_alpha > 0.0) {
                let (origin, k) = Self::app_view(&window, on(drop), shown);
                let k = if Some(id) == cover { 1.0 } else { k };
                let corner = physical(origin, scale);
                for (popup, popup_offset) in PopupManager::popups_for_surface(surface) {
                    let at = (popup_offset - popup.geometry().loc).to_physical_precise_round(scale);
                    let popups: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                        render_elements_from_surface_tree(
                            renderer,
                            popup.wl_surface(),
                            corner + at,
                            Scale::from(scale),
                            app_alpha,
                            Kind::Unspecified,
                        );
                    if k == 1.0 {
                        elements.extend(popups.into_iter().map(MeniscusElement::Popup));
                    } else {
                        elements.extend(popups.into_iter().map(|e| {
                            MeniscusElement::ScaledPopup(RescaleRenderElement::from_element(
                                e, corner, k,
                            ))
                        }));
                    }
                }
            }
            // Full: the app as it is, unclipped, with no water; and
            // nothing under it.
            if Some(id) == cover {
                if let Some(surface) = &surface {
                    let app: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                        render_elements_from_surface_tree(
                            renderer,
                            surface,
                            location,
                            Scale::from(scale),
                            app_alpha,
                            Kind::Unspecified,
                        );
                    elements.extend(app.into_iter().map(MeniscusElement::Popup));
                }
                break;
            }
            if let Some((_, over, _)) = &cached {
                elements.push(MeniscusElement::Shader(over.clone()));
            }
            elements.extend(self.app_elements(
                renderer,
                shaders.as_ref(),
                &window,
                on(drop),
                shown,
                app_alpha,
                page,
                scale,
            ));
            if let Some((under, _, frost)) = cached {
                elements.push(MeniscusElement::Shader(under));
                if let Some(frost) = frost {
                    elements.push(MeniscusElement::Frost(frost));
                }
            }
        }
        if cover.is_none() {
            elements.extend(hung.into_values().flatten());
            elements.extend(loose);
            elements.extend(page_elements);
        }
        elements
    }

    /// The white flash over what a screenshot just took, if it is on
    /// monitor `name` (of page size `size`) and still fading at `now`.
    fn flash_elements(
        &self,
        shaders: Option<&DropShaders>,
        name: &str,
        origin: Point,
        size: Size,
        scale: f64,
        now: u64,
    ) -> Option<MeniscusElement> {
        use crate::model::screenshot::{ShotTarget, flash_alpha};
        let flash = self.flash.as_ref()?;
        let alpha = flash_alpha(flash.start, now)?;
        match &flash.target {
            ShotTarget::Screen { monitor } if monitor == name => {
                let size =
                    smithay::utils::Size::<f64, smithay::utils::Logical>::from((size.w, size.h))
                        .to_physical_precise_round(scale);
                Some(MeniscusElement::Solid(
                    smithay::backend::renderer::element::solid::SolidColorRenderElement::new(
                        self.flash_white.clone(),
                        smithay::utils::Rectangle::from_size(size),
                        now as usize,
                        // Premultiplied white.
                        [alpha, alpha, alpha, alpha],
                        Kind::Unspecified,
                    ),
                ))
            }
            ShotTarget::Drop { monitor, id } if monitor == name => {
                let (drop, page) = (self.desk.drop(*id)?, self.desk.size_of(*id)?);
                let drop = self.look(*id, drop, page, now).drop;
                let drop = drop.at(Point::new(
                    drop.centre.x - origin.x,
                    drop.centre.y - origin.y,
                ));
                // The whole outline: the app and its water ring.
                let ring = drop.ring();
                let outline = drop.sized(Size::new(
                    drop.content.w + 2.0 * ring,
                    drop.content.h + 2.0 * ring,
                ));
                Some(MeniscusElement::Shader(
                    shaders?.fake_app(&outline, page, scale, 1.0, alpha),
                ))
            }
            _ => None,
        }
    }

    /// Tell every app its last frame is on screen, so it can draw the next.
    /// Also the once-per-frame moment to ask apps for new sizes.
    pub fn send_frames(&mut self) {
        self.configure_sizes();
        // New popups and subsurfaces need their output and scale too.
        self.update_surface_outputs();
        let time = self.start.elapsed();
        let output = self.output.clone();
        // Locked: only the lock screens draw.
        if self.is_locked() {
            for o in self.outputs() {
                if let Some(lock) = self.lock_surface_on(&o.name()) {
                    smithay::desktop::utils::send_frames_surface_tree(
                        lock.wl_surface(),
                        &o,
                        time,
                        Some(Duration::ZERO),
                        |_, _| Some(o.clone()),
                    );
                }
            }
            self.needs_redraw = false;
            return;
        }
        // Only drops on the page get frame callbacks: beads aren't in the
        // stack, so a put-away app stops drawing until it comes back.
        for (id, window) in self.windows_bottom_to_top() {
            let on = self.output_of(id);
            window.send_frame(&on, time, Some(Duration::ZERO), |_, _| Some(on.clone()));
        }
        for layer in self.layer_surfaces() {
            layer.send_frame(&output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
        self.feed_motion();
        self.needs_redraw = false;
    }
}
