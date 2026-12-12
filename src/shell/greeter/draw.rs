//! Drawing the login screen: `look::scene`'s shapes as elements.

use smithay::backend::renderer::gles::GlesRenderer;

use crate::{
    model::{Point, Size, greeter::look::Shape},
    shell::{
        MeniscusState,
        drops::{DropShaders, MeniscusElement},
        render::outlined_text,
    },
};

/// The login drop's "app": near white, so the drop reads as a white bead of
/// water holding the name and the typed beads.
const DROP_GREY: f32 = 0.98;

impl MeniscusState {
    /// Everything on the first monitor (`page` big) while meniscus is the
    /// login screen (or first-start setup), topmost first: the pointer, the scene's shapes (top
    /// one first), then the wallpaper.
    pub(crate) fn greeter_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        shaders: &DropShaders,
        page: Size,
        scale: f64,
    ) -> Vec<MeniscusElement> {
        let origin = self
            .desk
            .monitors()
            .first()
            .map_or(Point::new(0.0, 0.0), |m| m.origin);
        let mut out = self.cursor_elements(renderer, scale, origin);
        let now = self.motion_now();
        let shapes = match &self.greeter {
            Some(g) => match &g.setup {
                Some(s) => crate::model::setup::look::scene(&s.setup, page, now),
                None => crate::model::greeter::look::scene(&g.greeter, page, now),
            },
            None => Vec::new(),
        };
        out.extend(self.shape_elements(renderer, shaders, page, scale, shapes));
        if let Some(wallpaper) = self.wallpaper.element(renderer, page) {
            out.push(MeniscusElement::Text(wallpaper));
        }
        out
    }

    /// The first-start setup screen on its own (offscreen pictures): its
    /// shapes over the wallpaper, topmost first.
    pub(crate) fn setup_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        setup: &crate::model::setup::flow::Setup,
        page: Size,
        scale: f64,
        now: u64,
    ) -> Result<Vec<MeniscusElement>, String> {
        let shaders =
            DropShaders::get(renderer).map_err(|e| format!("drop shaders failed: {e:?}"))?;
        let shapes = crate::model::setup::look::scene(setup, page, now);
        let mut out = self.shape_elements(renderer, &shaders, page, scale, shapes);
        if let Some(wallpaper) = self.wallpaper.element(renderer, page) {
            out.push(MeniscusElement::Text(wallpaper));
        }
        Ok(out)
    }

    /// `shapes` (bottom to top) as elements, topmost first.
    fn shape_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        shaders: &DropShaders,
        page: Size,
        scale: f64,
        shapes: Vec<Shape>,
    ) -> Vec<MeniscusElement> {
        let mut out = Vec::new();
        for shape in shapes.into_iter().rev() {
            match shape {
                Shape::Drop { drop, alpha } => {
                    if alpha <= 0.0 {
                        continue;
                    }
                    out.push(MeniscusElement::Shader(
                        shaders.over(&drop, page, scale, alpha),
                    ));
                    out.push(MeniscusElement::Shader(
                        shaders.fake_app(&drop, page, scale, DROP_GREY, alpha),
                    ));
                    out.push(MeniscusElement::Shader(
                        shaders.under(&drop, page, scale, alpha),
                    ));
                }
                Shape::Bead { at, size, alpha } => {
                    if alpha > 0.0 {
                        out.push(MeniscusElement::Shader(
                            shaders.bead_faded(at, size, scale, alpha),
                        ));
                    }
                }
                Shape::Ring(ring) => {
                    out.push(MeniscusElement::Shader(shaders.ripple(&ring, scale)));
                }
                Shape::Thread { curve, alpha } => {
                    if alpha > 0.0 {
                        out.extend(
                            shaders
                                .wire_faded(&curve, scale, alpha)
                                .into_iter()
                                .map(MeniscusElement::Shader),
                        );
                    }
                }
                Shape::Text {
                    text,
                    size,
                    grey,
                    centre,
                    outlined,
                    alpha,
                } => {
                    if alpha <= 0.0 {
                        continue;
                    }
                    let width = self.text.width(&text, size);
                    let start = Point::new(centre.x - width / 2.0, centre.y);
                    if outlined {
                        out.extend(outlined_text(
                            &mut self.text,
                            renderer,
                            &text,
                            size,
                            start,
                            scale,
                            alpha,
                        ));
                    } else if let Some(e) = self.text.element_faded(
                        renderer,
                        &text,
                        size,
                        grey,
                        (start.x, start.y).into(),
                        scale,
                        alpha,
                    ) {
                        out.push(MeniscusElement::Text(e));
                    }
                }
            }
        }
        out
    }
}
