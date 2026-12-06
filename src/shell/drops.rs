//! Drawing drops: the water and shadow under an app, the highlight over it.
//!
//! The geometry comes from `model::drop`; the shaders in `shaders/` draw the
//! same superellipse, so what you see matches what the pointer hits.

use smithay::{
    backend::renderer::{
        element::{
            Kind, solid::SolidColorRenderElement, surface::WaylandSurfaceRenderElement,
            utils::RescaleRenderElement,
        },
        gles::{
            GlesError, GlesPixelProgram, GlesRenderer, Uniform, UniformName, UniformType,
            element::PixelShaderElement,
        },
    },
    utils::{Logical, Rectangle},
};

use crate::model::{Size, drop::Drop};

/// Room around a drop for its cast shadow, in logical px.
pub const SHADOW_OFFSET: f64 = 6.0;
pub const SHADOW_BLUR: f64 = 18.0;
const SHADOW_MARGIN: f64 = SHADOW_OFFSET + SHADOW_BLUR;

smithay::backend::renderer::element::render_elements! {
    /// Everything meniscus draws.
    pub MeniscusElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Scaled=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Solid=SolidColorRenderElement,
    Shader=PixelShaderElement,
}

/// The compiled drop shaders. Cheap to clone.
#[derive(Clone)]
pub struct DropShaders {
    water: GlesPixelProgram,
    highlight: GlesPixelProgram,
}

const COMMON: &str = include_str!("shaders/common.glsl");

fn uniform_names(extra: &[&'static str]) -> Vec<UniformName<'static>> {
    let mut names = vec![
        UniformName::new("area", UniformType::_2f),
        UniformName::new("outline", UniformType::_2f),
        UniformName::new("content", UniformType::_2f),
        UniformName::new("offset", UniformType::_2f),
        UniformName::new("n", UniformType::_1f),
        UniformName::new("px", UniformType::_1f),
    ];
    names.extend(
        extra
            .iter()
            .map(|name| UniformName::new(*name, UniformType::_1f)),
    );
    names
}

impl DropShaders {
    /// Compile the shaders once per renderer and keep them with it.
    pub fn get(renderer: &mut GlesRenderer) -> Result<Self, GlesError> {
        if let Some(shaders) = renderer.egl_context().user_data().get::<DropShaders>() {
            return Ok(shaders.clone());
        }
        let water = renderer.compile_custom_pixel_shader(
            format!("{COMMON}\n{}", include_str!("shaders/water.frag")),
            &uniform_names(&["shadow_offset", "shadow_blur"]),
        )?;
        let highlight = renderer.compile_custom_pixel_shader(
            format!("{COMMON}\n{}", include_str!("shaders/highlight.frag")),
            &uniform_names(&[]),
        )?;
        let shaders = DropShaders { water, highlight };
        renderer
            .egl_context()
            .user_data()
            .insert_if_missing(|| shaders.clone());
        Ok(shaders)
    }

    /// Shadow and water: drawn under the app.
    pub fn under(&self, drop: &Drop, page: Size, scale: f64) -> PixelShaderElement {
        let (area, uniforms) = shader_inputs(drop, page, scale, SHADOW_MARGIN);
        let mut uniforms = uniforms;
        uniforms.push(Uniform::new("shadow_offset", SHADOW_OFFSET as f32));
        uniforms.push(Uniform::new("shadow_blur", SHADOW_BLUR as f32));
        PixelShaderElement::new(
            self.water.clone(),
            area,
            None,
            1.0,
            uniforms,
            Kind::Unspecified,
        )
    }

    /// The specular highlight: drawn over the app (never over its rectangle).
    pub fn over(&self, drop: &Drop, page: Size, scale: f64) -> PixelShaderElement {
        let (area, uniforms) = shader_inputs(drop, page, scale, 0.0);
        PixelShaderElement::new(
            self.highlight.clone(),
            area,
            None,
            1.0,
            uniforms,
            Kind::Unspecified,
        )
    }
}

/// The element's rectangle (whole logical pixels around the drop plus
/// `margin`) and the uniforms that describe the drop inside it.
fn shader_inputs(
    drop: &Drop,
    page: Size,
    scale: f64,
    margin: f64,
) -> (Rectangle<i32, Logical>, Vec<Uniform<'static>>) {
    let half = drop.outline_half(page);
    let c = drop.centre;
    let x0 = (c.x - half.w - margin).floor();
    let y0 = (c.y - half.h - margin).floor();
    let x1 = (c.x + half.w + margin).ceil();
    let y1 = (c.y + half.h + margin).ceil();
    let area = Rectangle::new(
        (x0 as i32, y0 as i32).into(),
        ((x1 - x0) as i32, (y1 - y0) as i32).into(),
    );
    let offset = (c.x - (x0 + x1) / 2.0, c.y - (y0 + y1) / 2.0);
    let uniforms = vec![
        Uniform::new("area", ((x1 - x0) as f32, (y1 - y0) as f32)),
        Uniform::new("outline", (half.w as f32, half.h as f32)),
        Uniform::new(
            "content",
            ((drop.content.w / 2.0) as f32, (drop.content.h / 2.0) as f32),
        ),
        Uniform::new("offset", (offset.0 as f32, offset.1 as f32)),
        Uniform::new("n", drop.exponent(page) as f32),
        Uniform::new("px", (1.0 / scale) as f32),
    ];
    (area, uniforms)
}
