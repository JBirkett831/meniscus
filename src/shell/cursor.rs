//! The mouse pointer: drawing it (on the hardware there is no host to do
//! it), and pointer constraints and relative motion (Blender, games).

use std::collections::HashMap;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                texture::{TextureBuffer, TextureRenderElement},
            },
            gles::{GlesRenderer, GlesTexture},
        },
    },
    delegate_cursor_shape, delegate_pointer_constraints, delegate_relative_pointer,
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData, PointerHandle},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Scale, Transform},
    wayland::{
        compositor::with_states,
        pointer_constraints::{
            PointerConstraint, PointerConstraintsHandler, with_pointer_constraint,
        },
    },
};

use super::{MeniscusState, drops::MeniscusElement};

/// The theme to draw named cursors from.
const THEME: &str = "Adwaita";

/// A cursor image: its texture, hotspot (logical) and size in pixels.
type CursorImage = (TextureBuffer<GlesTexture>, Point<i32, Logical>, (i32, i32));

/// Cursor images loaded from the theme, by name and pixel size.
pub struct Cursors {
    images: HashMap<(String, u32), Option<CursorImage>>,
    /// The cursor's size in logical px.
    size: u32,
}

impl Default for Cursors {
    fn default() -> Self {
        Cursors {
            images: HashMap::new(),
            size: 24,
        }
    }
}

impl Cursors {
    /// Draw cursors `size` logical px big from now on.
    pub fn set_size(&mut self, size: u32) {
        self.size = size;
    }

    /// The image for `icon` at `scale`: texture, hotspot (logical) and its
    /// size in pixels. `None` if the theme has none.
    fn get(
        &mut self,
        renderer: &mut GlesRenderer,
        icon: CursorIcon,
        scale: f64,
    ) -> Option<&CursorImage> {
        let px = (self.size as f64 * scale).round() as u32;
        let key = (icon.name().to_string(), px);
        if !self.images.contains_key(&key) {
            let loaded = load(renderer, icon, px, scale);
            if loaded.is_none() {
                tracing::debug!(icon = icon.name(), "no such cursor in the theme");
            }
            self.images.insert(key.clone(), loaded);
        }
        self.images.get(&key)?.as_ref()
    }
}

fn load(renderer: &mut GlesRenderer, icon: CursorIcon, px: u32, scale: f64) -> Option<CursorImage> {
    let theme = xcursor::CursorTheme::load(THEME);
    let path = [icon.name()]
        .into_iter()
        .chain(icon.alt_names().iter().copied())
        .chain(std::iter::once("default"))
        .find_map(|name| theme.load_icon(name))?;
    let bytes = std::fs::read(path).ok()?;
    let images = xcursor::parser::parse_xcursor(&bytes)?;
    let image = images
        .iter()
        .min_by_key(|i| (i.size as i64 - px as i64).abs())?;
    let buffer = TextureBuffer::from_memory(
        renderer,
        &image.pixels_rgba,
        Fourcc::Abgr8888,
        (image.width as i32, image.height as i32),
        false,
        1,
        Transform::Normal,
        None,
    )
    .ok()?;
    let to_logical = |v: u32| (v as f64 / scale).round() as i32;
    Some((
        buffer,
        (to_logical(image.xhot), to_logical(image.yhot)).into(),
        (image.width as i32, image.height as i32),
    ))
}

impl MeniscusState {
    /// The pointer, topmost (only when meniscus draws it: on the hardware).
    pub(crate) fn cursor_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        scale: f64,
        origin: crate::model::Point,
    ) -> Vec<MeniscusElement> {
        if !self.draw_cursor {
            return Vec::new();
        }
        // On the monitor whose top-left is `origin` on the desk.
        let pos = self.input.pointer
            - smithay::utils::Point::<f64, smithay::utils::Logical>::from((origin.x, origin.y));
        match self.cursor.clone() {
            CursorImageStatus::Hidden => Vec::new(),
            CursorImageStatus::Surface(surface) => {
                let hotspot = with_states(&surface, |states| {
                    states
                        .data_map
                        .get::<CursorImageSurfaceData>()
                        .map(|d| d.lock().map(|a| a.hotspot).unwrap_or_default())
                        .unwrap_or_default()
                });
                let at = (pos - hotspot.to_f64()).to_physical_precise_round(scale);
                let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                    render_elements_from_surface_tree(
                        renderer,
                        &surface,
                        at,
                        Scale::from(scale),
                        1.0,
                        Kind::Cursor,
                    );
                elements.into_iter().map(MeniscusElement::Popup).collect()
            }
            CursorImageStatus::Named(icon) => {
                let Some((buffer, hotspot, (w, h))) = self.cursors.get(renderer, icon, scale)
                else {
                    return Vec::new();
                };
                let (w, h) = (*w, *h);
                let at = (pos - hotspot.to_f64()).to_physical_precise_round::<f64, i32>(scale);
                vec![MeniscusElement::Text(
                    TextureRenderElement::from_texture_buffer(
                        at.to_f64(),
                        buffer,
                        None,
                        Some(smithay::utils::Rectangle::from_size(
                            (w as f64, h as f64).into(),
                        )),
                        Some(
                            (
                                (w as f64 / scale).round() as i32,
                                (h as f64 / scale).round() as i32,
                            )
                                .into(),
                        ),
                        Kind::Cursor,
                    ),
                )]
            }
        }
    }

    /// The pointer is over `surface` now: switch on its constraint, if any.
    pub(crate) fn activate_constraint(&self, surface: &WlSurface) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        with_pointer_constraint(surface, &pointer, |c| {
            if let Some(c) = c
                && !c.is_active()
            {
                c.activate();
            }
        });
    }

    /// Whether the pointer is locked in place by the app under it.
    pub(crate) fn pointer_locked(&self) -> bool {
        let Some(pointer) = self.seat.get_pointer() else {
            return false;
        };
        let Some(surface) = pointer.current_focus() else {
            return false;
        };
        with_pointer_constraint(&surface, &pointer, |c| {
            c.is_some_and(|c| c.is_active() && matches!(&*c, PointerConstraint::Locked(_)))
        })
    }

    /// Where the pointer may go if the app under it confines it: inside that
    /// surface (its whole rectangle).
    pub(crate) fn confine(&self, to: Point<f64, Logical>) -> Point<f64, Logical> {
        let Some(pointer) = self.seat.get_pointer() else {
            return to;
        };
        let Some(surface) = pointer.current_focus() else {
            return to;
        };
        let confined = with_pointer_constraint(&surface, &pointer, |c| {
            c.is_some_and(|c| c.is_active() && matches!(&*c, PointerConstraint::Confined(_)))
        });
        if !confined {
            return to;
        }
        let Some((_, loc)) = self.surface_under(self.input.pointer) else {
            return to;
        };
        let Some(size) =
            smithay::backend::renderer::utils::with_renderer_surface_state(&surface, |s| {
                s.surface_size()
            })
            .flatten()
        else {
            return to;
        };
        // The surface as drawn: scaled with its window (see `model::view`).
        let (origin, scale) = self
            .view_of_surface(&surface)
            .unwrap_or((crate::model::Point::new(0.0, 0.0), 1.0));
        let corner = |x: f64, y: f64| {
            crate::model::view::to_screen(crate::model::Point::new(x, y), origin, scale)
        };
        let a = corner(loc.x, loc.y);
        let b = corner(loc.x + size.w as f64, loc.y + size.h as f64);
        (
            to.x.clamp(a.x, (b.x - 1.0).max(a.x)),
            to.y.clamp(a.y, (b.y - 1.0).max(a.y)),
        )
            .into()
    }
}

impl PointerConstraintsHandler for MeniscusState {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            self.activate_constraint(surface);
        }
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _location: Point<f64, Logical>,
    ) {
    }
}

delegate_pointer_constraints!(MeniscusState);
delegate_relative_pointer!(MeniscusState);
delegate_cursor_shape!(MeniscusState);

/// Needed by the cursor-shape protocol; meniscus has no tablet support yet.
impl smithay::wayland::tablet_manager::TabletSeatHandler for MeniscusState {}
