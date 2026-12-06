//! Drawing: the page, then each drop in the model's order. A drop is its
//! water and shadow, the app inside it (shrunk in a mini view), and the
//! highlight on top.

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
    drops::{ClippedSurface, DropShaders, MeniscusElement},
};
use crate::model::{Drop, Size, motion::Look};

/// The Safyre page colour, #fbfbfa (matches the wallpaper art).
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

/// A drop's shader elements, reused while the drop doesn't change so the
/// damage tracker knows nothing needs redrawing.
pub(crate) struct CachedDrop {
    key: (Drop, Size, u64, u64),
    under: PixelShaderElement,
    over: PixelShaderElement,
}

/// A wire's pieces, reused while the wire doesn't move: (curve, scale bits).
pub(crate) type CachedWire = ((crate::model::Curve, u64), Vec<PixelShaderElement>);

impl MeniscusState {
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

    /// An app's own surfaces for a drop that really is `drop` but looks like
    /// `shown` right now: faded by `alpha`, clipped to `shown`, grown with it
    /// about the centre and moved with it (or, in a mini view, shrunk into
    /// it as before).
    #[allow(clippy::too_many_arguments)]
    fn app_elements(
        &self,
        renderer: &mut GlesRenderer,
        shaders: Option<&DropShaders>,
        window: &smithay::desktop::Window,
        drop: Drop,
        shown: Drop,
        alpha: f32,
        mini: Option<f64>,
        scale: f64,
    ) -> Vec<MeniscusElement> {
        let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else {
            return Vec::new();
        };
        if alpha <= 0.0 {
            return Vec::new();
        }
        let page = self.page.size();
        let origin = drop.content_origin();
        let loc = smithay::utils::Point::<i32, smithay::utils::Logical>::from((
            origin.x.round() as i32,
            origin.y.round() as i32,
        )) - window.geometry().loc;
        let app: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = render_elements_from_surface_tree(
            renderer,
            &surface,
            loc.to_f64().to_physical_precise_round(scale),
            Scale::from(scale),
            alpha,
            Kind::Unspecified,
        );
        let clipped = app.into_iter().map(|e| match shaders {
            Some(shaders) => shaders.clip(e, &shown, page, scale),
            None => ClippedSurface::new(e, None, &shown, page, scale),
        });
        if let Some(mini) = mini {
            // Live mini view: the app keeps its minimum size and is drawn
            // shrunk into the drop, around the content's corner.
            let o = physical(origin, scale);
            return clipped
                .map(|e| MeniscusElement::Scaled(RescaleRenderElement::from_element(e, o, mini)))
                .collect();
        }
        let swell =
            ((shown.content.w / drop.content.w) * (shown.content.h / drop.content.h)).sqrt();
        let shift = physical(
            crate::model::Point::new(
                shown.centre.x - drop.centre.x,
                shown.centre.y - drop.centre.y,
            ),
            scale,
        );
        if shift.x == 0 && shift.y == 0 && (swell - 1.0).abs() <= 1e-3 {
            return clipped.map(MeniscusElement::Surface).collect();
        }
        let c = physical(drop.centre, scale);
        clipped
            .map(|e| {
                MeniscusElement::Moved(
                    smithay::backend::renderer::element::utils::RelocateRenderElement::from_element(
                        RescaleRenderElement::from_element(e, c, swell),
                        shift,
                        smithay::backend::renderer::element::utils::Relocate::Relative,
                    ),
                )
            })
            .collect()
    }

    /// Everything to draw, topmost first (the order Smithay's damage tracker wants).
    pub fn render_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        scale: f64,
    ) -> Vec<MeniscusElement> {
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
        let page = self.page.size();
        let now = self.motion_now();
        // The pointer (when meniscus draws it) is above everything, locked or not.
        let mut elements = self.cursor_elements(renderer, scale);
        // Locked: the lock screen over black, and nothing else at all.
        if self.is_locked() {
            if let Some(lock) = self.lock_surface() {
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
            let size = smithay::utils::Size::<f64, smithay::utils::Logical>::from((page.w, page.h))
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
        // The ring is above everything: open, or resting small in its corner.
        if let Some(shaders) = &shaders {
            match self.launcher.clone() {
                Some(open) => elements.extend(super::launcher::ring_elements(
                    &open,
                    shaders,
                    &mut self.text,
                    renderer,
                    page,
                    scale,
                )),
                None => elements.push(MeniscusElement::Shader(shaders.resting_ring(page.h, scale))),
            }
        }
        // Notifications and other layers above the drops (below the ring).
        let above = self.layer_elements(renderer, &super::layers::ABOVE, scale);
        elements.extend(above);
        // Closed drops drying away, above the drops still here.
        if let Some(shaders) = &shaders {
            for ghost in &self.ghosts {
                let look = ghost.motion.look(ghost.drop, page, now);
                if look.water > 0.0 {
                    let water = look.water as f32;
                    elements.push(MeniscusElement::Shader(
                        shaders.over(&look.drop, page, scale, water),
                    ));
                    // A window being put away shows its app as it fades.
                    if let Some(window) = ghost.window.and_then(|id| self.window(id).cloned()) {
                        elements.extend(self.app_elements(
                            renderer,
                            Some(shaders),
                            &window,
                            ghost.drop,
                            look.drop,
                            look.app as f32,
                            None,
                            scale,
                        ));
                    }
                    elements.push(MeniscusElement::Shader(
                        shaders.under(&look.drop, page, scale, water),
                    ));
                }
            }
        }
        // Then beads.
        if let Some(shaders) = &shaders {
            for id in self.page.beads() {
                // Not while shrinking into it or waiting to appear; on its
                // way out of its drop while appearing.
                if let Some(at) = self.bead_shown_at(id) {
                    elements.push(MeniscusElement::Shader(shaders.bead(at, 1.0, scale)));
                }
            }
        }
        for id in self.page.windows_bottom_to_top().into_iter().rev() {
            let (Some(window), Some(loc), Some(drop)) = (
                self.window(id).cloned(),
                self.render_location(id),
                self.page.drop(id),
            ) else {
                continue;
            };

            // How the drop looks right now (moving, or at rest).
            let look = self
                .motions
                .get(&id)
                .map(|m| m.look(drop, page, now))
                .unwrap_or(Look::at_rest(drop));
            let shown = look.drop;
            let cached = shaders.as_ref().map(|shaders| {
                let key = (shown, page, scale.to_bits(), look.water.to_bits());
                match self.drop_cache.get(&id) {
                    Some(c) if c.key == key => (c.under.clone(), c.over.clone()),
                    _ => {
                        let water = look.water as f32;
                        let under = shaders.under(&shown, page, scale, water);
                        let over = shaders.over(&shown, page, scale, water);
                        self.drop_cache.insert(
                            id,
                            CachedDrop {
                                key,
                                under: under.clone(),
                                over: over.clone(),
                            },
                        );
                        (under, over)
                    }
                }
            });

            let mini = self.mini_scale(id);
            let location = loc.to_f64().to_physical_precise_round(scale);
            let surface = window.toplevel().map(|t| t.wl_surface().clone());

            // While the app is still hidden in moving water, draw only water.
            let app_alpha = look.app as f32;
            // Menus first (topmost): never clipped, and left out of a mini
            // view, where they can't be used anyway.
            if let (Some(surface), None, true) = (&surface, mini, app_alpha > 0.0) {
                for (popup, offset) in PopupManager::popups_for_surface(surface) {
                    let offset = (window.geometry().loc + offset - popup.geometry().loc)
                        .to_physical_precise_round(scale);
                    let popups: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                        render_elements_from_surface_tree(
                            renderer,
                            popup.wl_surface(),
                            location + offset,
                            Scale::from(scale),
                            app_alpha,
                            Kind::Unspecified,
                        );
                    elements.extend(popups.into_iter().map(MeniscusElement::Popup));
                }
            }
            if let Some((_, over)) = &cached {
                elements.push(MeniscusElement::Shader(over.clone()));
            }
            elements.extend(self.app_elements(
                renderer,
                shaders.as_ref(),
                &window,
                drop,
                shown,
                app_alpha,
                mini,
                scale,
            ));
            if let Some((under, _)) = cached {
                elements.push(MeniscusElement::Shader(under));
            }
        }
        // Wires and spreading rings lie on the page, under every drop.
        if let Some(shaders) = &shaders {
            for (id, motion) in &self.motions {
                if let Some(drop) = self.page.drop(*id) {
                    for ring in motion.rings(drop, page, now) {
                        elements.push(MeniscusElement::Shader(shaders.ripple(&ring, scale)));
                    }
                }
            }
            for ghost in &self.ghosts {
                for ring in ghost.motion.rings(ghost.drop, page, now) {
                    elements.push(MeniscusElement::Shader(shaders.ripple(&ring, scale)));
                }
            }
            let paths = self.page.wire_paths();
            self.wire_cache
                .retain(|k, _| paths.iter().any(|p| (p.a, p.b) == *k));
            for mut path in paths {
                // A bead that hasn't appeared yet has no wire yet either; one
                // on its way out pulls its wire along behind it.
                let mut hidden = false;
                for (end, other) in [(path.a, path.b), (path.b, path.a)] {
                    if !self.page.is_away(end) {
                        continue;
                    }
                    match self.bead_shown_at(end) {
                        None => hidden = true,
                        Some(at) if Some(at) != self.page.bead_position(end) => {
                            if let Some(d) = self.page.drop(other) {
                                path.curve = crate::model::Curve::hanging(d.centre, at);
                            }
                        }
                        Some(_) => {}
                    }
                }
                if hidden {
                    continue;
                }
                let key = (path.curve, scale.to_bits());
                let pieces = match self.wire_cache.get(&(path.a, path.b)) {
                    Some((k, e)) if *k == key => e.clone(),
                    _ => {
                        let e = shaders.wire(&path.curve, scale);
                        self.wire_cache.insert((path.a, path.b), (key, e.clone()));
                        e
                    }
                };
                elements.extend(pieces.into_iter().map(MeniscusElement::Shader));
            }
            // A wire being drawn by hand runs from its drop to the pointer.
            if let Some(from) = self.input.wiring.and_then(|id| self.page.drop(id)) {
                let p = self.input.pointer;
                let curve =
                    crate::model::Curve::hanging(from.centre, crate::model::Point::new(p.x, p.y));
                elements.extend(
                    shaders
                        .wire(&curve, scale)
                        .into_iter()
                        .map(MeniscusElement::Shader),
                );
            }
        }
        // Layers under the drops, on the page itself.
        let below = self.layer_elements(renderer, &super::layers::BELOW, scale);
        elements.extend(below);
        elements
    }

    /// Tell every app its last frame is on screen, so it can draw the next.
    /// Also the once-per-frame moment to ask apps for new sizes.
    pub fn send_frames(&mut self) {
        self.configure_sizes();
        // New popups and subsurfaces need their output and scale too.
        self.update_surface_outputs();
        let time = self.start.elapsed();
        let output = self.output.clone();
        // Locked: only the lock screen draws.
        if self.is_locked() {
            if let Some(lock) = self.lock_surface() {
                smithay::desktop::utils::send_frames_surface_tree(
                    lock.wl_surface(),
                    &output,
                    time,
                    Some(Duration::ZERO),
                    |_, _| Some(output.clone()),
                );
            }
            self.needs_redraw = false;
            return;
        }
        // Only drops on the page get frame callbacks: beads aren't in the
        // stack, so a put-away app stops drawing until it comes back.
        for (_, window) in self.windows_bottom_to_top() {
            window.send_frame(&output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
        for layer in self.layer_surfaces() {
            layer.send_frame(&output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
        self.needs_redraw = false;
    }
}
