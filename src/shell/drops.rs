//! Drawing drops: the water and shadow under an app, the highlight over it.
//!
//! The geometry comes from `model::drop`; the shaders in `shaders/` draw the
//! same superellipse, so what you see matches what the pointer hits.

use cgmath::{Matrix3, SquareMatrix, Vector2};
use smithay::{
    backend::renderer::{
        Texture,
        element::{
            Element, Id, Kind, RenderElement, UnderlyingStorage,
            surface::{WaylandSurfaceRenderElement, WaylandSurfaceTexture},
            utils::RescaleRenderElement,
        },
        gles::{
            GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture,
            Uniform, UniformName, UniformType, UniformValue, element::PixelShaderElement,
        },
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    utils::{Buffer, Logical, Physical, Rectangle, Scale, Transform},
};

use crate::model::{Curve, Size, drop::Drop};

/// Room around a drop for its cast shadow, in logical px.
pub const SHADOW_OFFSET: f64 = 6.0;
pub const SHADOW_BLUR: f64 = 18.0;
const SHADOW_MARGIN: f64 = SHADOW_OFFSET + SHADOW_BLUR;
/// A wire's thickness (logical px).
pub const WIRE_WIDTH: f64 = 1.5;
/// A wire is drawn in pieces about this long (logical px).
const WIRE_PIECE: f64 = 160.0;
/// How wide the app's soft edge is, in ring widths. Matches FEATHER in
/// shaders/common.glsl.
const FEATHER: f64 = 0.6;
/// How far the glass in the water ring blurs the app, in logical px (less on
/// thin rings).
const GLASS_BLUR: f64 = 6.0;

smithay::backend::renderer::element::render_elements! {
    /// Everything meniscus draws.
    pub MeniscusElement<=GlesRenderer>;
    /// A menu or other popup: never clipped, it may stick out of the drop.
    Popup=WaylandSurfaceRenderElement<GlesRenderer>,
    /// An app's surface, clipped to its drop.
    Surface=ClippedSurface,
    /// The same, the whole app scaled into its drop.
    Scaled=RescaleRenderElement<ClippedSurface>,
    /// A menu scaled with its app.
    ScaledPopup=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    /// A flat colour (the black behind a lock screen).
    Solid=smithay::backend::renderer::element::solid::SolidColorRenderElement,
    /// Text (the half-ring's names).
    Text=smithay::backend::renderer::element::texture::TextureRenderElement<smithay::backend::renderer::gles::GlesTexture>,
    Shader=PixelShaderElement,
    /// Frosted glass: the page blurred under a drop's ring or a bead.
    Frost=Frost,
}

/// The compiled drop shaders. Cheap to clone.
#[derive(Clone)]
pub struct DropShaders {
    water: GlesPixelProgram,
    highlight: GlesPixelProgram,
    fake_app: GlesPixelProgram,
    clip: GlesTexProgram,
    wire: GlesPixelProgram,
    bead: GlesPixelProgram,
    ring: GlesPixelProgram,
    ripple: GlesPixelProgram,
    frost: GlesTexProgram,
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
        let fake_app = renderer.compile_custom_pixel_shader(
            format!("{COMMON}\n{}", include_str!("shaders/fake_app.frag")),
            &uniform_names(&["grey"]),
        )?;
        let clip = renderer.compile_custom_texture_shader(
            include_str!("shaders/clip.frag"),
            &[
                UniformName::new("to_drop", UniformType::Matrix3x3),
                UniformName::new("from_drop", UniformType::Matrix3x3),
                UniformName::new("ring", UniformType::_1f),
                UniformName::new("blur", UniformType::_1f),
                UniformName::new("half_size", UniformType::_2f),
                UniformName::new("n", UniformType::_1f),
                UniformName::new("px", UniformType::_1f),
                UniformName::new("feather", UniformType::_1f),
            ],
        )?;
        let wire = renderer.compile_custom_pixel_shader(
            include_str!("shaders/wire.frag"),
            &[
                UniformName::new("area", UniformType::_2f),
                UniformName::new("p0", UniformType::_2f),
                UniformName::new("c", UniformType::_2f),
                UniformName::new("p1", UniformType::_2f),
                UniformName::new("width", UniformType::_1f),
                UniformName::new("px", UniformType::_1f),
            ],
        )?;
        let bead = renderer.compile_custom_pixel_shader(
            include_str!("shaders/bead.frag"),
            &[
                UniformName::new("area", UniformType::_2f),
                UniformName::new("centre", UniformType::_2f),
                UniformName::new("radius", UniformType::_1f),
                UniformName::new("px", UniformType::_1f),
            ],
        )?;
        let ring = renderer.compile_custom_pixel_shader(
            include_str!("shaders/ring.frag"),
            &[
                UniformName::new("area", UniformType::_2f),
                UniformName::new("inner", UniformType::_1f),
                UniformName::new("outer", UniformType::_1f),
                UniformName::new("pill", UniformType::_4f),
                UniformName::new("px", UniformType::_1f),
            ],
        )?;
        let ripple = renderer.compile_custom_pixel_shader(
            include_str!("shaders/ripple.frag"),
            &[
                UniformName::new("area", UniformType::_2f),
                UniformName::new("centre", UniformType::_2f),
                UniformName::new("radius", UniformType::_1f),
                UniformName::new("strength", UniformType::_1f),
                UniformName::new("px", UniformType::_1f),
            ],
        )?;
        let frost = renderer.compile_custom_texture_shader(
            include_str!("shaders/frost.frag"),
            &[
                UniformName::new("page", UniformType::_2f),
                UniformName::new("centre", UniformType::_2f),
                UniformName::new("outline", UniformType::_2f),
                UniformName::new("hole", UniformType::_2f),
                UniformName::new("n", UniformType::_1f),
                UniformName::new("blur", UniformType::_1f),
                UniformName::new("px", UniformType::_1f),
            ],
        )?;
        let shaders = DropShaders {
            water,
            highlight,
            fake_app,
            clip,
            wire,
            bead,
            ring,
            ripple,
            frost,
        };
        renderer
            .egl_context()
            .user_data()
            .insert_if_missing(|| shaders.clone());
        Ok(shaders)
    }

    /// A ring spreading on the page.
    pub fn ripple(&self, ring: &crate::model::motion::Ring, scale: f64) -> PixelShaderElement {
        let reach = (ring.radius + 4.0).ceil();
        let x0 = (ring.centre.x - reach).floor();
        let y0 = (ring.centre.y - reach).floor();
        let x1 = (ring.centre.x + reach).ceil();
        let y1 = (ring.centre.y + reach).ceil();
        PixelShaderElement::new(
            self.ripple.clone(),
            Rectangle::new(
                (x0 as i32, y0 as i32).into(),
                ((x1 - x0) as i32, (y1 - y0) as i32).into(),
            ),
            None,
            1.0,
            vec![
                Uniform::new("area", ((x1 - x0) as f32, (y1 - y0) as f32)),
                Uniform::new(
                    "centre",
                    ((ring.centre.x - x0) as f32, (ring.centre.y - y0) as f32),
                ),
                Uniform::new("radius", ring.radius as f32),
                Uniform::new("strength", ring.strength as f32),
                Uniform::new("px", (1.0 / scale) as f32),
            ],
            Kind::Unspecified,
        )
    }

    /// Shadow and water: drawn under the app. `alpha` fades the whole drop.
    pub fn under(&self, drop: &Drop, page: Size, scale: f64, alpha: f32) -> PixelShaderElement {
        let (area, uniforms) = shader_inputs(drop, page, scale, SHADOW_MARGIN);
        let mut uniforms = uniforms;
        uniforms.push(Uniform::new("shadow_offset", SHADOW_OFFSET as f32));
        uniforms.push(Uniform::new("shadow_blur", SHADOW_BLUR as f32));
        PixelShaderElement::new(
            self.water.clone(),
            area,
            None,
            alpha,
            uniforms,
            Kind::Unspecified,
        )
    }

    /// The specular highlight and the veil over the app's edge: drawn over
    /// the app. `alpha` fades it with the drop.
    pub fn over(&self, drop: &Drop, page: Size, scale: f64, alpha: f32) -> PixelShaderElement {
        let (area, uniforms) = shader_inputs(drop, page, scale, 0.0);
        PixelShaderElement::new(
            self.highlight.clone(),
            area,
            None,
            alpha,
            uniforms,
            Kind::Unspecified,
        )
    }
}

impl DropShaders {
    /// A flat grey stand-in app, shaped like a real one (offscreen scenes, tests).
    pub fn fake_app(
        &self,
        drop: &Drop,
        page: Size,
        scale: f64,
        grey: f32,
        alpha: f32,
    ) -> PixelShaderElement {
        let (area, mut uniforms) = shader_inputs(drop, page, scale, 0.0);
        uniforms.push(Uniform::new("grey", grey));
        PixelShaderElement::new(
            self.fake_app.clone(),
            area,
            None,
            alpha,
            uniforms,
            Kind::Unspecified,
        )
    }

    /// The open half-ring's band on a page of height `page_h`, with a pill
    /// behind `pill` (x, y-up from the bottom, width, height; width 0 = none).
    pub fn ring(&self, page_h: f64, pill: (f64, f64, f64, f64), scale: f64) -> PixelShaderElement {
        use crate::model::ring::{BAND_IN, BAND_OUT, RADIUS};
        self.ring_band(page_h, RADIUS - BAND_IN, RADIUS + BAND_OUT, pill, scale)
    }

    /// The small half-ring resting in the corner while the ring is closed.
    pub fn resting_ring(&self, page_h: f64, scale: f64) -> PixelShaderElement {
        use crate::model::ring::{RESTING_IN, RESTING_OUT};
        self.ring_band(page_h, RESTING_IN, RESTING_OUT, (0.0, 0.0, 0.0, 0.0), scale)
    }

    fn ring_band(
        &self,
        page_h: f64,
        inner: f64,
        outer: f64,
        pill: (f64, f64, f64, f64),
        scale: f64,
    ) -> PixelShaderElement {
        let reach = (outer + 30.0).ceil();
        let top = (page_h - reach).floor();
        PixelShaderElement::new(
            self.ring.clone(),
            Rectangle::new(
                (0, top as i32).into(),
                (reach as i32, (page_h - top).ceil() as i32).into(),
            ),
            None,
            1.0,
            vec![
                Uniform::new("area", (reach as f32, (page_h - top) as f32)),
                Uniform::new("inner", inner as f32),
                Uniform::new("outer", outer as f32),
                Uniform::new(
                    "pill",
                    (pill.0 as f32, pill.1 as f32, pill.2 as f32, pill.3 as f32),
                ),
                Uniform::new("px", (1.0 / scale) as f32),
            ],
            Kind::Unspecified,
        )
    }

    /// A bead centred on `at`.
    /// A bead centred on `at`, `size` times its usual size (for popping in).
    pub fn bead(&self, at: crate::model::Point, size: f64, scale: f64) -> PixelShaderElement {
        self.bead_faded(at, size, scale, 1.0)
    }

    /// `bead`, faded by `alpha` (the login screen's beads fade with it).
    pub fn bead_faded(
        &self,
        at: crate::model::Point,
        size: f64,
        scale: f64,
        alpha: f32,
    ) -> PixelShaderElement {
        let r = (crate::model::BEAD_SIZE / 2.0 * size).max(0.01);
        let reach = (r * 2.2).ceil();
        let x0 = (at.x - reach).floor();
        let y0 = (at.y - reach).floor();
        let x1 = (at.x + reach).ceil();
        let y1 = (at.y + reach).ceil();
        PixelShaderElement::new(
            self.bead.clone(),
            Rectangle::new(
                (x0 as i32, y0 as i32).into(),
                ((x1 - x0) as i32, (y1 - y0) as i32).into(),
            ),
            None,
            alpha,
            vec![
                Uniform::new("area", ((x1 - x0) as f32, (y1 - y0) as f32)),
                Uniform::new("centre", ((at.x - x0) as f32, (at.y - y0) as f32)),
                Uniform::new("radius", r as f32),
                Uniform::new("px", (1.0 / scale) as f32),
            ],
            Kind::Unspecified,
        )
    }

    /// A wire hanging along `curve`, as short pieces so each one only
    /// shades a small box around itself.
    pub fn wire(&self, curve: &Curve, scale: f64) -> Vec<PixelShaderElement> {
        self.wire_faded(curve, scale, 1.0)
    }

    /// `wire`, faded by `alpha` (the login screen's threads and marks).
    pub fn wire_faded(&self, curve: &Curve, scale: f64, alpha: f32) -> Vec<PixelShaderElement> {
        let pieces = (curve.length() / WIRE_PIECE).ceil().clamp(1.0, 256.0) as usize;
        curve
            .pieces(pieces)
            .iter()
            .map(|piece| self.wire_piece(piece, scale, alpha))
            .collect()
    }

    fn wire_piece(&self, curve: &Curve, scale: f64, alpha: f32) -> PixelShaderElement {
        let pad = WIRE_WIDTH + 2.0;
        let xs = [curve.from.x, curve.control.x, curve.to.x];
        let ys = [curve.from.y, curve.control.y, curve.to.y];
        let x0 = (xs.iter().copied().fold(f64::INFINITY, f64::min) - pad).floor();
        let y0 = (ys.iter().copied().fold(f64::INFINITY, f64::min) - pad).floor();
        let x1 = (xs.iter().copied().fold(f64::NEG_INFINITY, f64::max) + pad).ceil();
        let y1 = (ys.iter().copied().fold(f64::NEG_INFINITY, f64::max) + pad).ceil();
        let local = |p: crate::model::Point| ((p.x - x0) as f32, (p.y - y0) as f32);
        PixelShaderElement::new(
            self.wire.clone(),
            Rectangle::new(
                (x0 as i32, y0 as i32).into(),
                ((x1 - x0) as i32, (y1 - y0) as i32).into(),
            ),
            None,
            alpha,
            vec![
                Uniform::new("area", ((x1 - x0) as f32, (y1 - y0) as f32)),
                Uniform::new("p0", local(curve.from)),
                Uniform::new("c", local(curve.control)),
                Uniform::new("p1", local(curve.to)),
                Uniform::new("width", WIRE_WIDTH as f32),
                Uniform::new("px", (1.0 / scale) as f32),
            ],
            Kind::Unspecified,
        )
    }

    /// The frosted glass in a drop's water ring: the page under it, blurred.
    pub fn drop_frost(
        &self,
        backdrop: &Backdrop,
        drop: &Drop,
        page: Size,
        scale: f64,
        alpha: f32,
    ) -> Frost {
        let outline = drop.outline_half(page);
        let inner = drop.inner_half(page);
        // Clear under the app, except where its edge fades into the water.
        let feather = drop.ring() * FEATHER;
        let hole = ((inner.w - feather).max(0.0), (inner.h - feather).max(0.0));
        let blur = FROST_BLUR.min(drop.ring() * 1.5).max(2.0);
        self.frost_at(
            backdrop,
            drop.centre,
            (outline.w, outline.h),
            hole,
            drop.exponent(page),
            blur,
            scale,
            alpha,
        )
    }

    /// The frosted glass of a bead centred on `at`, `size` times its usual
    /// size (matches `bead`).
    pub fn bead_frost(
        &self,
        backdrop: &Backdrop,
        at: crate::model::Point,
        size: f64,
        scale: f64,
    ) -> Frost {
        let r = (crate::model::BEAD_SIZE / 2.0 * size).max(0.01);
        self.frost_at(
            backdrop,
            at,
            (r, r),
            (0.0, 0.0),
            2.0,
            FROST_BLUR.min(r).max(2.0),
            scale,
            1.0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn frost_at(
        &self,
        backdrop: &Backdrop,
        centre: crate::model::Point,
        outline: (f64, f64),
        hole: (f64, f64),
        n: f64,
        blur: f64,
        scale: f64,
        alpha: f32,
    ) -> Frost {
        let x0 = (centre.x - outline.0 - 1.0).floor();
        let y0 = (centre.y - outline.1 - 1.0).floor();
        let x1 = (centre.x + outline.0 + 1.0).ceil();
        let y1 = (centre.y + outline.1 + 1.0).ceil();
        let area = Rectangle::new(
            (x0 as i32, y0 as i32).into(),
            ((x1 - x0) as i32, (y1 - y0) as i32).into(),
        );
        let size = backdrop.texture.size();
        let page = (
            size.w as f64 / backdrop.density,
            size.h as f64 / backdrop.density,
        );
        Frost {
            id: Id::new(),
            commit: CommitCounter::from(backdrop.generation as usize),
            texture: backdrop.texture.clone(),
            program: self.frost.clone(),
            area,
            density: backdrop.density,
            alpha,
            uniforms: vec![
                Uniform::new("page", (page.0 as f32, page.1 as f32)),
                Uniform::new("centre", (centre.x as f32, centre.y as f32)),
                Uniform::new("outline", (outline.0 as f32, outline.1 as f32)),
                Uniform::new("hole", (hole.0 as f32, hole.1 as f32)),
                Uniform::new("n", n as f32),
                Uniform::new("blur", blur as f32),
                Uniform::new("px", (1.0 / scale) as f32),
            ],
        }
    }

    /// Clip an app surface to its drop.
    pub fn clip(
        &self,
        surface: WaylandSurfaceRenderElement<GlesRenderer>,
        drop: &Drop,
        page: Size,
        scale: f64,
    ) -> ClippedSurface {
        ClippedSurface::new(surface, Some(self.clip.clone()), drop, page, scale)
    }
}

/// How far the frosted glass blurs the page under it (logical px).
const FROST_BLUR: f64 = 12.0;
/// Backdrop texture px per logical px: small, since it is only ever blurred.
pub const BACKDROP_DENSITY: f64 = 0.5;

/// The page under the drops (its wallpaper layers, wires and ripples) drawn
/// small into a texture, for the frosted glass to blur.
#[derive(Debug, Clone)]
pub struct Backdrop {
    pub texture: GlesTexture,
    /// Texture px per logical px.
    pub density: f64,
    /// Goes up every time the texture is drawn again.
    pub generation: u64,
}

impl Backdrop {
    /// Draw `elements` (made at `density`) on a page of `page` logical px,
    /// into `reuse` when it is the right size.
    pub fn draw(
        renderer: &mut GlesRenderer,
        reuse: Option<Backdrop>,
        elements: &[MeniscusElement],
        page: Size,
        density: f64,
        colour: smithay::backend::renderer::Color32F,
    ) -> Result<Backdrop, Box<dyn std::error::Error>> {
        use smithay::backend::{
            allocator::Fourcc,
            renderer::{Bind, Offscreen, damage::OutputDamageTracker},
        };
        let size = smithay::utils::Size::<i32, Buffer>::from((
            (page.w * density).ceil().max(1.0) as i32,
            (page.h * density).ceil().max(1.0) as i32,
        ));
        let (mut texture, generation) = match reuse {
            Some(b) if b.texture.size() == size && b.density == density => {
                (b.texture, b.generation + 1)
            }
            other => (
                renderer.create_buffer(Fourcc::Abgr8888, size)?,
                other.map_or(1, |b| b.generation + 1),
            ),
        };
        {
            let mut fb = renderer.bind(&mut texture)?;
            let mut damage = OutputDamageTracker::new((size.w, size.h), density, Transform::Normal);
            damage
                .render_output(renderer, &mut fb, 0, elements, colour)
                .map_err(|e| format!("{e:?}"))?;
        }
        Ok(Backdrop {
            texture,
            density,
            generation,
        })
    }
}

/// Frosted glass: part of the backdrop drawn blurred through a shape.
#[derive(Debug, Clone)]
pub struct Frost {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    program: GlesTexProgram,
    /// Logical rectangle on the page.
    area: Rectangle<i32, Logical>,
    density: f64,
    alpha: f32,
    uniforms: Vec<Uniform<'static>>,
}

impl Element for Frost {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        let d = self.density;
        Rectangle::new(
            (self.area.loc.x as f64 * d, self.area.loc.y as f64 * d).into(),
            (self.area.size.w as f64 * d, self.area.size.h as f64 * d).into(),
        )
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.area.to_physical_precise_round(scale)
    }
    fn alpha(&self) -> f32 {
        self.alpha
    }
}

impl RenderElement<GlesRenderer> for Frost {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        frame.render_texture_from_to(
            &self.texture,
            src,
            dst,
            damage,
            &[],
            Transform::Normal,
            self.alpha,
            Some(&self.program),
            &self.uniforms,
        )
    }
}

/// Where a drop clips its app, in logical px.
#[derive(Debug, Clone, Copy)]
struct Clip {
    centre: (f64, f64),
    half: (f64, f64),
    n: f64,
    feather: f64,
    /// The water ring's width: the glass, where the app shows blurred.
    ring: f64,
    scale: f64,
}

/// An app surface drawn through the clip shader, so only the part inside
/// the drop's inner superellipse shows. Without the shader (it failed to
/// compile) it draws the plain rectangle.
#[derive(Debug)]
pub struct ClippedSurface {
    inner: WaylandSurfaceRenderElement<GlesRenderer>,
    program: Option<GlesTexProgram>,
    clip: Clip,
    /// Logical px the surface is drawn past its own edges, so its blurred
    /// edge can fill the water ring (0 for subsurfaces and without the shader).
    grow: f64,
}

impl ClippedSurface {
    pub fn new(
        inner: WaylandSurfaceRenderElement<GlesRenderer>,
        program: Option<GlesTexProgram>,
        drop: &Drop,
        page: Size,
        scale: f64,
    ) -> Self {
        let half = drop.inner_half(page);
        Self {
            inner,
            program,
            clip: Clip {
                centre: (drop.centre.x, drop.centre.y),
                half: (half.w, half.h),
                n: drop.exponent(page),
                feather: drop.ring() * FEATHER,
                ring: drop.ring(),
                scale,
            },
            grow: 0.0,
        }
    }

    /// Let this (the app's main surface) spill into the water ring, where it
    /// shows blurred and see-through: the glass between the app and the rim.
    /// `view_scale` is how much the app is then scaled into its drop: it
    /// spills that much further, so the spill still fills the ring.
    pub fn with_glass(mut self, view_scale: f64) -> Self {
        if self.program.is_some() && self.inner.transform() == Transform::Normal {
            self.grow = (self.clip.ring + GLASS_BLUR) / view_scale.max(0.01);
        }
        self
    }

    /// `grow` in physical px at `scale`.
    fn grow_px(&self, scale: Scale<f64>) -> i32 {
        (self.grow * scale.x).ceil() as i32
    }

    /// Uniforms for the clip shader, for one draw of this surface's texture.
    fn uniforms(
        &self,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        texture: smithay::utils::Size<i32, Buffer>,
    ) -> Option<Vec<Uniform<'static>>> {
        let tex_mat = texture_matrix(src, dst, texture, self.inner.transform());
        // Texture coordinates back to pixels inside `dst`...
        let to_dst = tex_mat.invert()?;
        // ...then to logical px from the drop's centre.
        let s = self.clip.scale;
        let to_drop = Matrix3::from_nonuniform_scale(1.0 / s, 1.0 / s)
            * Matrix3::from_translation(Vector2::new(
                dst.loc.x as f64 - self.clip.centre.0 * s,
                dst.loc.y as f64 - self.clip.centre.1 * s,
            ))
            * to_dst;
        let from_drop = to_drop.invert()?;
        let mat = |m: Matrix3<f64>| {
            let m: &[f64; 9] = m.as_ref();
            UniformValue::Matrix3x3 {
                matrices: vec![m.map(|v| v as f32)],
                transpose: false,
            }
        };
        Some(vec![
            Uniform::new("to_drop", mat(to_drop)),
            Uniform::new("from_drop", mat(from_drop)),
            Uniform::new("ring", self.clip.ring as f32),
            Uniform::new("blur", GLASS_BLUR.min(self.clip.ring * 0.8).max(1.0) as f32),
            Uniform::new(
                "half_size",
                (self.clip.half.0 as f32, self.clip.half.1 as f32),
            ),
            Uniform::new("n", self.clip.n as f32),
            Uniform::new("px", (1.0 / s) as f32),
            Uniform::new("feather", self.clip.feather as f32),
        ])
    }
}

/// The matrix Smithay's GLES renderer uses to turn pixel positions inside
/// `dst` into texture coordinates (a copy of its private `build_texture_mat`).
fn texture_matrix(
    src: Rectangle<f64, Buffer>,
    dst: Rectangle<i32, Physical>,
    texture: smithay::utils::Size<i32, Buffer>,
    transform: Transform,
) -> Matrix3<f64> {
    let dst_src = transform.transform_size(src.size);
    let sx = dst_src.w / dst.size.w.max(1) as f64;
    let sy = dst_src.h / dst.size.h.max(1) as f64;
    let mut mat = Matrix3::from_nonuniform_scale(sx, sy);
    let t: Matrix3<f64> = transform.matrix().cast().unwrap_or(Matrix3::identity());
    let (w, h) = (dst_src.w, dst_src.h);
    let translation = match transform {
        Transform::Normal | Transform::Flipped90 => (0.0, 0.0),
        Transform::_90 => (0.0, w),
        Transform::_180 => (w, h),
        Transform::_270 => (h, 0.0),
        Transform::Flipped => (w, 0.0),
        Transform::Flipped180 => (0.0, h),
        Transform::Flipped270 => (h, w),
    };
    mat = Matrix3::from_translation(Vector2::new(translation.0, translation.1)) * t * mat;
    mat = Matrix3::from_translation(Vector2::new(src.loc.x, src.loc.y)) * mat;
    Matrix3::from_nonuniform_scale(1.0 / texture.w.max(1) as f64, 1.0 / texture.h.max(1) as f64)
        * mat
}

impl Element for ClippedSurface {
    fn id(&self) -> &Id {
        self.inner.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        let src = self.inner.src();
        if self.grow == 0.0 {
            return src;
        }
        // Grow by the same amount as the geometry, in buffer px.
        let scale = Scale::from(self.clip.scale);
        let geo = self.inner.geometry(scale);
        let g = self.grow_px(scale) as f64;
        let gx = g * src.size.w / geo.size.w.max(1) as f64;
        let gy = g * src.size.h / geo.size.h.max(1) as f64;
        Rectangle::new(
            (src.loc.x - gx, src.loc.y - gy).into(),
            (src.size.w + 2.0 * gx, src.size.h + 2.0 * gy).into(),
        )
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        let mut geo = self.inner.geometry(scale);
        let g = self.grow_px(scale);
        geo.loc -= (g, g).into();
        geo.size += (2 * g, 2 * g).into();
        geo
    }
    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        let damage = self.inner.damage_since(scale, commit);
        let g = self.grow_px(scale);
        if g == 0 {
            return damage;
        }
        // Moved into the grown rectangle, and spread by the blur's reach.
        damage
            .into_iter()
            .map(|mut r| {
                r.size += (2 * g, 2 * g).into();
                r
            })
            .collect()
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        if self.program.is_some() {
            // The clipped corners are see-through.
            OpaqueRegions::default()
        } else {
            self.inner.opaque_regions(scale)
        }
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for ClippedSurface {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let uniforms = match (&self.program, self.inner.texture()) {
            (Some(_), WaylandSurfaceTexture::Texture(texture)) => {
                self.uniforms(src, dst, texture.size())
            }
            _ => None,
        };
        let Some((program, uniforms)) = self.program.clone().zip(uniforms) else {
            return self.inner.draw(frame, src, dst, damage, opaque_regions);
        };
        frame.override_default_tex_program(program, uniforms);
        let result = self.inner.draw(frame, src, dst, damage, opaque_regions);
        frame.clear_tex_program_override();
        result
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        // Never hand the raw buffer to a plane: it would skip the clip.
        None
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
        Uniform::new("content", {
            let inner = drop.inner_half(page);
            (inner.w as f32, inner.h as f32)
        }),
        Uniform::new("offset", (offset.0 as f32, offset.1 as f32)),
        Uniform::new("n", drop.exponent(page) as f32),
        Uniform::new("px", (1.0 / scale) as f32),
    ];
    (area, uniforms)
}
