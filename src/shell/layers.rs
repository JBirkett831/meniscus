//! Layer surfaces (wlr-layer-shell): notifications from mako and the like.
//! They are drawn as they are (not in drops): `overlay` and `top` above the
//! drops, `bottom` and `background` under them. meniscus has no bars, so
//! exclusive zones don't shrink the page.

use smithay::{
    delegate_layer_shell,
    desktop::{LayerSurface, WindowSurfaceType, layer_map_for_output},
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point},
    wayland::{
        compositor::with_states,
        shell::wlr_layer::{
            KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData,
            WlrLayerShellHandler, WlrLayerShellState,
        },
    },
};

use super::MeniscusState;

impl WlrLayerShellHandler for MeniscusState {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        _output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        tracing::debug!(namespace, "layer surface");
        let mut map = layer_map_for_output(&self.output);
        if let Err(err) = map.map_layer(&LayerSurface::new(surface, namespace)) {
            tracing::warn!(?err, "could not add a layer surface");
        }
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        {
            let mut map = layer_map_for_output(&self.output);
            let gone: Vec<LayerSurface> = map
                .layers()
                .filter(|l| l.layer_surface() == &surface)
                .cloned()
                .collect();
            for layer in gone {
                map.unmap_layer(&layer);
            }
        }
        self.needs_redraw = true;
        // If it had the keyboard, give it back to the focused drop.
        self.layer_focus = None;
        self.sync_focus();
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }
}

delegate_layer_shell!(MeniscusState);

/// Layers above the drops, topmost first.
pub const ABOVE: [Layer; 2] = [Layer::Overlay, Layer::Top];
/// Layers under the drops, topmost first.
pub const BELOW: [Layer; 2] = [Layer::Bottom, Layer::Background];

impl MeniscusState {
    /// A layer surface committed: lay it out and answer its first commit.
    /// Returns false if `root` isn't a layer surface.
    pub(crate) fn commit_layer(&mut self, root: &WlSurface) -> bool {
        let mut map = layer_map_for_output(&self.output);
        let Some(layer) = map
            .layer_for_surface(root, WindowSurfaceType::TOPLEVEL)
            .cloned()
        else {
            return false;
        };
        map.arrange();
        let sent = with_states(root, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .and_then(|d| d.lock().ok().map(|d| d.initial_configure_sent))
                .unwrap_or(true)
        });
        if !sent {
            layer.layer_surface().send_configure();
        }
        drop(map);
        self.needs_redraw = true;
        true
    }

    /// The layer surface (on `layers`) under a point, and where its surface is.
    pub(crate) fn layer_surface_under(
        &self,
        pos: Point<f64, Logical>,
        layers: &[Layer],
    ) -> Option<(WlSurface, Point<f64, Logical>, LayerSurface)> {
        let map = layer_map_for_output(&self.output);
        for &kind in layers {
            for layer in map.layers_on(kind).rev() {
                let Some(geo) = map.layer_geometry(layer) else {
                    continue;
                };
                if let Some((surface, loc)) =
                    layer.surface_under(pos - geo.loc.to_f64(), WindowSurfaceType::ALL)
                {
                    return Some((surface, (loc + geo.loc).to_f64(), layer.clone()));
                }
            }
        }
        None
    }

    /// A click on a layer surface that wants the keyboard gives it the keyboard.
    pub(crate) fn click_layer(&mut self, layer: &LayerSurface) {
        let wants = layer.cached_state().keyboard_interactivity;
        if wants != KeyboardInteractivity::None {
            self.layer_focus = Some(layer.wl_surface().clone());
            self.sync_focus();
        }
    }

    /// Every layer surface, for frame callbacks and outputs.
    pub(crate) fn layer_surfaces(&self) -> Vec<LayerSurface> {
        layer_map_for_output(&self.output)
            .layers()
            .cloned()
            .collect()
    }
}
