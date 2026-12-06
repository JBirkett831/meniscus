//! Drawing: the page, then each window in the model's order.

use std::time::Duration;

use smithay::{
    backend::renderer::{
        Color32F, ImportAll, Renderer,
        element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
    },
    utils::Scale,
};

use super::MeniscusState;

/// The Safyre page colour, #fbfbfa (matches the wallpaper art).
pub const PAGE: Color32F = Color32F::new(
    0xfb as f32 / 255.0,
    0xfb as f32 / 255.0,
    0xfa as f32 / 255.0,
    1.0,
);

impl MeniscusState {
    /// Everything to draw, topmost first (the order Smithay's damage tracker wants).
    pub fn render_elements<R>(
        &self,
        renderer: &mut R,
        scale: f64,
    ) -> Vec<WaylandSurfaceRenderElement<R>>
    where
        R: Renderer + ImportAll,
        R::TextureId: Clone + 'static,
    {
        let mut elements = Vec::new();
        for (id, window) in self.windows_bottom_to_top().into_iter().rev() {
            let Some(loc) = self.render_location(id) else {
                continue;
            };
            elements.extend(window.render_elements::<WaylandSurfaceRenderElement<R>>(
                renderer,
                loc.to_f64().to_physical_precise_round(scale),
                Scale::from(scale),
                1.0,
            ));
        }
        elements
    }

    /// Tell every app its last frame is on screen, so it can draw the next.
    pub fn send_frames(&mut self) {
        // New popups and subsurfaces need their output and scale too.
        self.update_surface_outputs();
        let time = self.start.elapsed();
        let output = self.output.clone();
        for (_, window) in self.windows_bottom_to_top() {
            window.send_frame(&output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
        self.needs_redraw = false;
    }
}
