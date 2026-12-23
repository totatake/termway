use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                texture::{TextureBuffer, TextureRenderElement},
                Element, Id, Kind, RenderElement,
            },
            pixman::{PixmanRenderer, PixmanTexture},
            utils::{with_renderer_surface_state, CommitCounter},
            Bind, Color32F, Frame, ImportMem, Offscreen, Renderer,
        },
    },
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::hash::{DefaultHasher, Hash, Hasher};

smithay::render_elements! {
    pub TermwayRenderElement<=PixmanRenderer>;
    Surface=WaylandSurfaceRenderElement<PixmanRenderer>,
    Texture=TextureRenderElement<PixmanTexture>,
}

use super::decoration::{decoration_bounds, DecorationRenderer};
use super::state::TermwayState;
use super::window::WindowSurface;
use crate::display::{DamageRect, TileSet};
use crate::error::TermwayError;

const OPAQUE_BACKGROUND: Color32F = Color32F::new(0.08, 0.08, 0.10, 1.0);

/// `UNPREMULTIPLY[a][c]` = round(c * 255 / a), clamped to 255. Built at compile time (64 KiB)
/// so the scalar conversion does table lookups instead of three divisions per pixel.
static UNPREMULTIPLY: [[u8; 256]; 256] = {
    let mut table = [[0u8; 256]; 256];
    let mut a = 1;
    while a < 256 {
        let mut c = 0;
        while c < 256 {
            let v = (c * 255 + a / 2) / a;
            table[a][c] = if v > 255 { 255 } else { v as u8 };
            c += 1;
        }
        a += 1;
    }
    table
};

/// Converts premultiplied RGBA pixels (Pixman's native layout) to straight RGBA in place,
/// as Kitty `f=32` expects. Fully transparent and fully opaque pixels are left untouched.
/// The SIMD kernels write the same bytes as the table.
pub fn unpremultiply_rgba_in_place(pixels: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
        // SAFETY: the CPU supports AVX2 and FMA.
        unsafe { unpremultiply_avx2(pixels) };
        return;
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is part of the aarch64 baseline.
    unsafe {
        unpremultiply_neon(pixels)
    };
    #[cfg(not(target_arch = "aarch64"))]
    unpremultiply_table(pixels);
}

/// Added to c * 255 / a before truncating. The f32 quotient is off by less than 1e-4 below 256,
/// and an exact quotient that is not an integer is at least 1/254 below the next one.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
const UNPREMULTIPLY_EPSILON: f32 = 0.001;

/// Converts 8 pixels at a time.
///
/// # Safety
/// The CPU must support AVX2 and FMA.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn unpremultiply_avx2(pixels: &mut [u8]) {
    use std::arch::x86_64::*;
    let max = _mm256_set1_epi32(255);
    let one = _mm256_set1_ps(1.0);
    let epsilon = _mm256_set1_ps(UNPREMULTIPLY_EPSILON);

    let (chunks, tail) = pixels.as_chunks_mut::<32>();
    for chunk in chunks {
        let ptr = chunk.as_mut_ptr() as *mut __m256i;
        let v = _mm256_loadu_si256(ptr);
        let a = _mm256_srli_epi32::<24>(v);
        let keep = _mm256_or_si256(
            _mm256_cmpeq_epi32(a, _mm256_setzero_si256()),
            _mm256_cmpeq_epi32(a, max),
        );
        if _mm256_movemask_epi8(keep) == -1 {
            continue;
        }
        let inv = _mm256_div_ps(one, _mm256_cvtepi32_ps(a));
        let half = _mm256_srli_epi32::<1>(a);
        let mut out = _mm256_slli_epi32::<24>(a);
        for shift in [0, 8, 16] {
            let shift = _mm_cvtsi32_si128(shift);
            let c = _mm256_and_si256(_mm256_srl_epi32(v, shift), max);
            let num = _mm256_cvtepi32_ps(_mm256_add_epi32(_mm256_mullo_epi32(c, max), half));
            let q = _mm256_cvttps_epi32(_mm256_fmadd_ps(num, inv, epsilon));
            out = _mm256_or_si256(out, _mm256_sll_epi32(_mm256_min_epi32(q, max), shift));
        }
        // Alpha 0 divides by zero: `keep` also discards those lanes.
        _mm256_storeu_si256(ptr, _mm256_blendv_epi8(out, v, keep));
    }
    unpremultiply_table(tail);
}

/// Converts 4 pixels at a time.
#[cfg(target_arch = "aarch64")]
unsafe fn unpremultiply_neon(pixels: &mut [u8]) {
    use std::arch::aarch64::*;
    let max = vdupq_n_u32(255);
    let one = vdupq_n_f32(1.0);
    let epsilon = vdupq_n_f32(UNPREMULTIPLY_EPSILON);

    let (chunks, tail) = pixels.as_chunks_mut::<16>();
    for chunk in chunks {
        let ptr = chunk.as_mut_ptr();
        let v = vreinterpretq_u32_u8(vld1q_u8(ptr));
        let a = vshrq_n_u32::<24>(v);
        let keep = vorrq_u32(vceqzq_u32(a), vceqq_u32(a, max));
        if vminvq_u32(keep) == u32::MAX {
            continue;
        }
        let inv = vdivq_f32(one, vcvtq_f32_u32(a));
        let half = vshrq_n_u32::<1>(a);
        let mut out = vshlq_n_u32::<24>(a);
        for shift in [0, 8, 16] {
            let c = vandq_u32(vshlq_u32(v, vdupq_n_s32(-shift)), max);
            let num = vcvtq_f32_u32(vmlaq_n_u32(half, c, 255));
            let q = vcvtq_u32_f32(vfmaq_f32(epsilon, num, inv));
            out = vorrq_u32(out, vshlq_u32(vminq_u32(q, max), vdupq_n_s32(shift)));
        }
        // Alpha 0 divides by zero: `keep` also discards those lanes.
        vst1q_u8(ptr, vreinterpretq_u8_u32(vbslq_u32(keep, v, out)));
    }
    unpremultiply_table(tail);
}

fn unpremultiply_table(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 || a == 255 {
            continue;
        }
        let row = &UNPREMULTIPLY[a as usize];
        for c in &mut px[..3] {
            *c = row[*c as usize];
        }
    }
}

/// One drawing step of a frame. The steps of a frame go from the bottom to the top.
enum DrawOp {
    /// The visible surfaces of a tree, front to back, drawn only inside the clips.
    Surfaces(Vec<TermwayRenderElement>, Clips),
    /// Opaque body of a window without a buffer.
    Placeholder(Rectangle<i32, Physical>),
    /// Server-side decorations of `state.wm.windows[window]`.
    Decorations {
        window: usize,
        bounds: Rectangle<i32, Physical>,
    },
}

enum Clips {
    One(Rectangle<i32, Physical>),
    Shape(Vec<Rectangle<i32, Physical>>),
}

impl Clips {
    fn as_slice(&self) -> &[Rectangle<i32, Physical>] {
        match self {
            Self::One(clip) => std::slice::from_ref(clip),
            Self::Shape(clips) => clips,
        }
    }
}

#[derive(PartialEq)]
enum ItemKey {
    Surface(Id),
    /// Surface drawn from its dmabuf readback.
    Readback(Id),
    Placeholder(usize),
    Decorations(usize),
}

/// What a frame draws, kept to find out what the next one changes.
struct DrawItem {
    key: ItemKey,
    /// Contains every pixel it draws.
    bounds: Rectangle<i32, Physical>,
    /// Hash of everything else that changes its pixels, except the content of the buffer.
    look: u64,
    /// Version of the content of the buffer.
    commit: CommitCounter,
    /// Index of its `DrawOp`, and of its element in it.
    source: (usize, usize),
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn hash_element(element: &TermwayRenderElement, clips: &Clips) -> u64 {
    let mut hasher = DefaultHasher::new();
    let src = element.src();
    [src.loc.x, src.loc.y, src.size.w, src.size.h]
        .map(f64::to_bits)
        .hash(&mut hasher);
    std::mem::discriminant(&element.transform()).hash(&mut hasher);
    element.alpha().to_bits().hash(&mut hasher);
    for clip in clips.as_slice() {
        (clip.loc.x, clip.loc.y, clip.size.w, clip.size.h).hash(&mut hasher);
    }
    hasher.finish()
}

fn mark(area: &mut TileSet, rect: Rectangle<i32, Physical>) {
    area.insert(rect.loc.x, rect.loc.y, rect.size.w, rect.size.h);
}

fn to_physical(rect: &DamageRect) -> Rectangle<i32, Physical> {
    Rectangle::new(
        (rect.x as i32, rect.y as i32).into(),
        (rect.width as i32, rect.height as i32).into(),
    )
}

/// Adds to `area` what the commits after `since` changed on the screen.
fn mark_content_damage(
    area: &mut TileSet,
    element: &TermwayRenderElement,
    since: CommitCounter,
    scale: f64,
) {
    let geometry = element.geometry(scale.into());
    let TermwayRenderElement::Surface(surface) = element else {
        return mark(area, geometry); // a dmabuf readback has no damage of its own
    };
    let src = surface.transform().transform_size(surface.src().size);
    let whole = Rectangle::from_size(surface.buffer_size().to_f64());
    // The bilinear filter spreads a changed pixel by half the magnification on each side.
    let spread = |src: f64, dst: i32| {
        if src == dst as f64 {
            0
        } else {
            (dst as f64 / src / 2.0).ceil() as i32 + 1
        }
    };
    let (dx, dy) = (
        spread(src.w, geometry.size.w),
        spread(src.h, geometry.size.h),
    );
    if surface.view().src != whole && (dx, dy) != (0, 0) {
        // It also reads the pixels next to the crop, which `damage_since` leaves out.
        return mark(area, geometry);
    }
    for damage in surface.damage_since(scale.into(), Some(since)) {
        let damage = Rectangle::new(
            geometry.loc + damage.loc - Point::from((dx, dy)),
            damage.size + Size::from((2 * dx, 2 * dy)),
        );
        mark(area, damage);
    }
}

/// Adds to `area` everything that differs between the frames made of `before` and `now`.
fn mark_changes(
    area: &mut TileSet,
    before: &[DrawItem],
    now: &[DrawItem],
    ops: &[DrawOp],
    scale: f64,
) {
    // Items at the two ends keep their order, so a pixel covered by nothing in between is drawn
    // by the same steps in both frames.
    let same = |(a, b): &(&DrawItem, &DrawItem)| a.key == b.key;
    let prefix = before.iter().zip(now).take_while(same).count();
    let (before_head, before) = before.split_at(prefix);
    let (now_head, now) = now.split_at(prefix);
    let suffix = before
        .iter()
        .rev()
        .zip(now.iter().rev())
        .take_while(same)
        .count();
    let (before, before_tail) = before.split_at(before.len() - suffix);
    let (now, now_tail) = now.split_at(now.len() - suffix);

    for item in before.iter().chain(now) {
        mark(area, item.bounds);
    }
    let head = before_head.iter().zip(now_head);
    for (old, new) in head.chain(before_tail.iter().zip(now_tail)) {
        if (old.bounds, old.look) != (new.bounds, new.look) {
            mark(area, old.bounds);
            mark(area, new.bounds);
        } else if old.commit != new.commit {
            if let DrawOp::Surfaces(elements, _) = &ops[new.source.0] {
                mark_content_damage(area, &elements[new.source.1], old.commit, scale);
            }
        }
    }
}

/// Settings that move or resize everything on the screen.
#[derive(Clone, Copy, PartialEq)]
struct View {
    scale: f64,
    viewport: (i32, i32, u32, u32),
    desktop: (u32, u32),
    transparent: bool,
}

pub struct TermwayRenderer {
    renderer: PixmanRenderer,
    /// Keeps the last frame, already converted to straight alpha when `transparent`.
    buffer: pixman::Image<'static, 'static>,
    decoration_renderer: DecorationRenderer,
    width: u32,
    height: u32,
    transparent: bool,
    /// `buffer` does not hold the frame described by `items`: the next one starts from scratch.
    stale: bool,
    view: Option<View>,
    /// The last frame had the splash or the IME HUD, which report no damage.
    had_overlay: bool,
    items: Vec<DrawItem>,
    previous_items: Vec<DrawItem>,
    area: TileSet,
    /// `area` as rectangles.
    rects: Vec<DamageRect>,
    damage: Vec<Rectangle<i32, Physical>>,
    opaque_regions: Vec<Rectangle<i32, Physical>>,
}

impl TermwayRenderer {
    pub fn new(width: u32, height: u32) -> crate::error::Result<Self> {
        let mut renderer = PixmanRenderer::new()?;
        let buffer_size: Size<i32, Buffer> = Size::from((width as i32, height as i32));
        // Use Abgr8888 so that in little-endian the bytes in memory are [R, G, B, A]
        let buffer = renderer.create_buffer(Fourcc::Abgr8888, buffer_size)?;
        let decoration_renderer = DecorationRenderer::new();

        Ok(Self {
            renderer,
            buffer,
            decoration_renderer,
            width,
            height,
            transparent: false,
            stale: true,
            view: None,
            had_overlay: false,
            items: Vec::new(),
            previous_items: Vec::new(),
            area: TileSet::new(width, height),
            rects: Vec::new(),
            damage: Vec::new(),
            opaque_regions: Vec::new(),
        })
    }

    /// Clears to alpha 0 and emits straight (non-premultiplied) alpha instead of an opaque frame.
    pub fn set_transparent(&mut self, transparent: bool) {
        self.transparent = transparent;
    }

    pub fn resize(&mut self, width: u32, height: u32) -> crate::error::Result<()> {
        if self.width == width && self.height == height {
            return Ok(());
        }
        let buffer_size: Size<i32, Buffer> = Size::from((width as i32, height as i32));
        self.buffer = self.renderer.create_buffer(Fourcc::Abgr8888, buffer_size)?;
        self.width = width;
        self.height = height;
        self.area = TileSet::new(width, height);
        self.stale = true;
        Ok(())
    }

    /// Makes the next frame redraw the whole screen.
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    fn collect_surface_elements(
        &mut self,
        state: &TermwayState,
        surface: &WlSurface,
        phys_loc: Point<i32, Physical>,
        scale: f64,
    ) -> Vec<TermwayRenderElement> {
        if !state.dmabuf_readbacks.is_empty() {
            if let Some(frame) = state.dmabuf_readbacks.get(&surface.id()) {
                let expected = (frame.width as usize).saturating_mul(frame.height as usize) * 4;
                if frame.width > 0 && frame.height > 0 && frame.rgba.len() >= expected {
                    if let Ok(tex) = self.renderer.import_memory(
                        &frame.rgba,
                        Fourcc::Abgr8888,
                        Size::from((frame.width as i32, frame.height as i32)),
                        false,
                    ) {
                        let tex_buf = TextureBuffer::from_texture(
                            &self.renderer,
                            tex,
                            1,
                            Transform::Normal,
                            None,
                        );
                        let src_rect: Rectangle<f64, Logical> = Rectangle::from_size(Size::from((
                            frame.width as f64,
                            frame.height as f64,
                        )));
                        let logical_size =
                            with_renderer_surface_state(surface, |s| s.surface_size())
                                .flatten()
                                .filter(|s| s.w > 0 && s.h > 0);
                        let elem = TextureRenderElement::from_texture_buffer(
                            phys_loc.to_f64(),
                            &tex_buf,
                            Some(1.0),
                            Some(src_rect),
                            logical_size,
                            Kind::Unspecified,
                        );
                        return vec![TermwayRenderElement::Texture(elem)];
                    }
                }
            }
        }

        render_elements_from_surface_tree(
            &mut self.renderer,
            surface,
            phys_loc,
            scale,
            1.0,
            Kind::Unspecified,
        )
    }

    /// Appends the step that draws a surface tree. Returns `false` if there is nothing to draw.
    fn push_surfaces(
        &mut self,
        ops: &mut Vec<DrawOp>,
        state: &TermwayState,
        surface: &WlSurface,
        phys_loc: Point<i32, Physical>,
        clips: Clips,
    ) -> bool {
        let scale = state.scale;
        let mut elements = self.collect_surface_elements(state, surface, phys_loc, scale);
        // Leave out what lies behind an opaque surface of the same tree: when it shows up again
        // it counts as new, and is redrawn whole.
        self.opaque_regions.clear();
        elements.retain(|element| {
            let geometry = element.geometry(scale.into());
            let visible = geometry.subtract_rects(self.opaque_regions.iter().copied());
            if visible.is_empty() {
                return false;
            }
            let opaque = element.opaque_regions(scale.into()).into_iter();
            self.opaque_regions.extend(opaque.map(|mut region| {
                region.loc += geometry.loc;
                region
            }));
            true
        });
        if elements.is_empty() {
            return false;
        }
        for (index, element) in elements.iter().enumerate().rev() {
            let (key, commit) = match element {
                TermwayRenderElement::Surface(element) => (
                    ItemKey::Surface(element.id().clone()),
                    element.current_commit(),
                ),
                _ => (
                    ItemKey::Readback(Id::from_wayland_resource(surface)),
                    with_renderer_surface_state(surface, |s| s.current_commit())
                        .unwrap_or_default(),
                ),
            };
            self.items.push(DrawItem {
                key,
                bounds: element.geometry(scale.into()),
                look: hash_element(element, &clips),
                commit,
                source: (ops.len(), index),
            });
        }
        ops.push(DrawOp::Surfaces(elements, clips));
        true
    }

    /// Redraws the whole screen. Does not count as a frame for [`Self::render_changes`], which
    /// starts from scratch afterwards.
    pub fn render(&mut self, state: &TermwayState) -> crate::error::Result<&[u8]> {
        self.stale = true;
        self.update(state)?;
        self.stale = true;
        Ok(self.pixels())
    }

    /// Redraws only what changed since the previous call. Returns the whole frame and the area
    /// outside of which it is identical to the previous one.
    pub fn render_changes(
        &mut self,
        state: &TermwayState,
    ) -> crate::error::Result<(&[u8], &TileSet)> {
        self.update(state)?;
        Ok((self.pixels(), &self.area))
    }

    fn pixels(&self) -> &[u8] {
        let len = self.height as usize * self.buffer.stride();
        unsafe { std::slice::from_raw_parts(self.buffer.data() as *const u8, len) }
    }

    /// Brings `buffer` up to date with `state` and leaves in `area` what it redrew.
    fn update(&mut self, state: &TermwayState) -> crate::error::Result<()> {
        let phys_size: Size<i32, Physical> = Size::from((self.width as i32, self.height as i32));
        let screen: Rectangle<i32, Physical> = Rectangle::from_size(phys_size);

        // 1. Collect the drawing steps, and the items they are made of.
        // Collect before creating `frame` to avoid multiple mutable borrows of `self.renderer`.
        self.items.clear();
        let mut ops: Vec<DrawOp> = Vec::with_capacity(state.wm.windows.len() * 2);
        let mut any_surface_elems = false;

        let scale = state.scale;
        let vp_x = state.viewport_x;
        let vp_y = state.viewport_y;
        let to_phys = |p: Point<i32, smithay::utils::Logical>| -> Point<i32, Physical> {
            let sx = p.x - vp_x;
            let sy = p.y - vp_y;
            if (scale - 1.0).abs() < 1e-5 {
                Point::from((sx, sy))
            } else {
                Point::from((
                    (sx as f64 * scale).round() as i32,
                    (sy as f64 * scale).round() as i32,
                ))
            }
        };
        let to_phys_size = |s: Size<i32, smithay::utils::Logical>| -> Size<i32, Physical> {
            if (scale - 1.0).abs() < 1e-5 {
                Size::from((s.w, s.h))
            } else {
                Size::from((
                    (s.w as f64 * scale).round() as i32,
                    (s.h as f64 * scale).round() as i32,
                ))
            }
        };

        for (window_index, window) in state.wm.windows.iter().enumerate() {
            if window.is_minimized {
                continue;
            }

            let win_clip: Rectangle<i32, Physical> =
                Rectangle::new(to_phys(window.loc), to_phys_size(window.size));
            let mut has_surface = false;
            if let Some(surface) = state.surface_for_managed_window(window) {
                // Shaped X11 windows: only draw inside the X Shape bounding region.
                // SSD windows: constrain client drawing inside the server-rendered window frame.
                // CSD windows: allow full client surface tree rendering (including decorations and shadows) clipped to screen.
                let clips = match &window.x11_shape {
                    Some(rects) => Clips::Shape(
                        rects
                            .iter()
                            .filter_map(|r| {
                                Rectangle::<i32, Physical>::new(
                                    to_phys(Point::from((
                                        window.loc.x + r.loc.x,
                                        window.loc.y + r.loc.y,
                                    ))),
                                    to_phys_size(r.size),
                                )
                                .intersection(win_clip)
                            })
                            .collect(),
                    ),
                    None if window.has_ssd => Clips::One(win_clip),
                    None => Clips::One(screen),
                };
                if !clips.as_slice().is_empty() {
                    let loc = to_phys(window.loc);
                    has_surface = self.push_surfaces(&mut ops, state, &surface, loc, clips);
                    any_surface_elems |= has_surface;
                }
            }
            // Opaque placeholder until the first buffer. In transparent mode a clear would
            // punch an alpha-0 hole through the windows below, so the body is left as is.
            if !has_surface && window.x11_shape.is_none() && !self.transparent {
                self.items.push(DrawItem {
                    key: ItemKey::Placeholder(window.id),
                    bounds: win_clip,
                    look: 0,
                    commit: CommitCounter::default(),
                    source: (ops.len(), 0),
                });
                ops.push(DrawOp::Placeholder(win_clip));
            }

            if state.enable_wm && window.has_ssd() {
                let bounds = decoration_bounds(window, scale, Point::from((vp_x, vp_y)));
                let frame = window.frame_geometry();
                self.items.push(DrawItem {
                    key: ItemKey::Decorations(window.id),
                    bounds,
                    look: hash_of((
                        (frame.loc.x, frame.loc.y, frame.size.w, frame.size.h),
                        window.active,
                        window.is_maximized,
                        &window.title,
                    )),
                    commit: CommitCounter::default(),
                    source: (ops.len(), 0),
                });
                ops.push(DrawOp::Decorations {
                    window: window_index,
                    bounds,
                });
            }

            if let WindowSurface::Wayland(ref toplevel) = window.surface {
                for (popup, popup_offset) in
                    smithay::desktop::PopupManager::popups_for_surface(toplevel.wl_surface())
                {
                    let popup_x = window.loc.x + popup_offset.x - popup.geometry().loc.x;
                    let popup_y = window.loc.y + popup_offset.y - popup.geometry().loc.y;
                    let bbox =
                        smithay::desktop::utils::bbox_from_surface_tree(popup.wl_surface(), (0, 0));
                    let popup_phys_loc = to_phys(Point::from((popup_x, popup_y)));
                    let popup_clip: Rectangle<i32, Physical> =
                        Rectangle::new(popup_phys_loc, to_phys_size(bbox.size));
                    self.push_surfaces(
                        &mut ops,
                        state,
                        popup.wl_surface(),
                        popup_phys_loc,
                        Clips::One(popup_clip),
                    );
                }
            }
        }

        // Unmanaged X11 popup/override-redirect surfaces, then fallback surfaces, go on top.
        for xwindow in &state.x11_windows {
            let is_managed = state
                .wm
                .windows
                .iter()
                .any(|mw| matches!(&mw.surface, WindowSurface::X11(w) if w == xwindow));
            if !is_managed {
                let geo = xwindow.geometry();
                if let Some(surface) = state.surface_for_x11(xwindow) {
                    let bbox = smithay::desktop::utils::bbox_from_surface_tree(&surface, (0, 0));
                    let w = if geo.size.w > 0 {
                        geo.size.w
                    } else {
                        bbox.size.w
                    };
                    let h = if geo.size.h > 0 {
                        geo.size.h
                    } else {
                        bbox.size.h
                    };
                    let phys_loc = to_phys(Point::from((geo.loc.x, geo.loc.y)));
                    let x11_clip: Rectangle<i32, Physical> =
                        Rectangle::new(phys_loc, to_phys_size(Size::from((w, h))));

                    self.push_surfaces(&mut ops, state, &surface, phys_loc, Clips::One(x11_clip));
                }
            }
        }

        let any_managed = !state.wm.windows.is_empty();
        let all_managed_minimized = any_managed && state.wm.windows.iter().all(|w| w.is_minimized);

        if !any_surface_elems && !all_managed_minimized {
            let managed_surfaces: Vec<
                smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
            > = state
                .wm
                .windows
                .iter()
                .filter_map(|w| state.surface_for_managed_window(w))
                .collect();

            for surface in &state.unassociated_surfaces {
                if managed_surfaces.contains(surface) {
                    continue;
                }
                self.push_surfaces(
                    &mut ops,
                    state,
                    surface,
                    to_phys(Point::from((0, 0))),
                    Clips::One(screen),
                );
            }
        }

        // 2. Find the area to redraw.
        let view = View {
            scale,
            viewport: (vp_x, vp_y, state.viewport_width, state.viewport_height),
            desktop: (state.width, state.height),
            transparent: self.transparent,
        };
        let has_overlay = state.show_splash || state.ime_preedit.is_some();
        self.area.clear();
        if self.stale || has_overlay || self.had_overlay || self.view != Some(view) {
            self.area.fill();
        } else {
            mark_changes(
                &mut self.area,
                &self.previous_items,
                &self.items,
                &ops,
                scale,
            );
        }
        self.view = Some(view);
        self.had_overlay = has_overlay;
        std::mem::swap(&mut self.items, &mut self.previous_items);
        if self.area.is_empty() {
            return Ok(());
        }
        self.area.rects_into(&mut self.rects);
        // Until the end the buffer is half drawn: after an error the next frame starts over.
        self.stale = true;

        // 3. Clear and draw inside the area, from the bottom to the top.
        // Re-binding is only done when SSD decorations require direct raw buffer access.
        let background = if self.transparent {
            Color32F::TRANSPARENT
        } else {
            OPAQUE_BACKGROUND
        };
        let mut target = self.renderer.bind(&mut self.buffer)?;
        let mut frame = self
            .renderer
            .render(&mut target, phys_size, Transform::Normal)?;
        self.damage.clear();
        self.damage.extend(self.rects.iter().map(to_physical));
        frame.clear(background, &self.damage)?;

        for op in &ops {
            match op {
                DrawOp::Surfaces(elements, clips) => {
                    for element in elements.iter().rev() {
                        let geometry = element.geometry(scale.into());
                        self.damage.clear();
                        for clip in clips.as_slice() {
                            let Some(visible) = clip.intersection(geometry) else {
                                continue;
                            };
                            self.damage.extend(self.rects.iter().filter_map(|rect| {
                                let mut damage = to_physical(rect).intersection(visible)?;
                                damage.loc -= geometry.loc;
                                Some(damage)
                            }));
                        }
                        if !self.damage.is_empty() {
                            element
                                .draw(&mut frame, element.src(), geometry, &self.damage, &[])
                                .map_err(|e| TermwayError::Renderer(format!("{:?}", e)))?;
                        }
                    }
                }
                DrawOp::Placeholder(body) => {
                    self.damage.clear();
                    let rects = self.rects.iter().map(to_physical);
                    self.damage
                        .extend(rects.filter_map(|rect| rect.intersection(*body)));
                    if !self.damage.is_empty() {
                        frame.clear(background, &self.damage)?;
                    }
                }
                DrawOp::Decorations { window, bounds } => {
                    if !self.rects.iter().any(|r| to_physical(r).overlaps(*bounds)) {
                        continue;
                    }
                    let _ = frame.finish()?;
                    drop(target);

                    self.decoration_renderer.draw_decorations_in(
                        &mut self.buffer,
                        &self.rects,
                        &state.wm.windows[*window],
                        scale,
                        Point::from((vp_x, vp_y)),
                    );

                    target = self.renderer.bind(&mut self.buffer)?;
                    frame = self
                        .renderer
                        .render(&mut target, phys_size, Transform::Normal)?;
                }
            }
        }

        let _ = frame.finish()?;
        drop(target);

        if state.is_virtual_panning() {
            self.decoration_renderer.draw_viewport_indicators(
                &mut self.buffer,
                self.width,
                self.height,
                &self.rects,
                state,
            );
        }
        // The IME HUD and the splash are not clipped: they always come with a full redraw.
        if state.ime_preedit.is_some() {
            self.decoration_renderer.draw_ime_preedit_hud(
                &mut self.buffer,
                self.width,
                self.height,
                state,
            );
        }

        // Draw startup splash screen if active
        if state.show_splash {
            let elapsed = state.start_time.elapsed().as_millis();
            self.decoration_renderer.draw_splash(
                &mut self.buffer,
                self.width,
                self.height,
                elapsed,
                &state.splash_info,
                &state.splash_command,
            );
        }

        // 4. Convert the area to straight alpha
        if self.transparent {
            let stride = self.buffer.stride();
            let len = self.height as usize * stride;
            // In place is safe: the area was cleared above and its rectangles do not overlap, so
            // no pixel is converted twice.
            let pixels =
                unsafe { std::slice::from_raw_parts_mut(self.buffer.data() as *mut u8, len) };
            for rect in &self.rects {
                let (x0, x1) = (rect.x as usize * 4, (rect.x + rect.width) as usize * 4);
                for row in pixels
                    .chunks_exact_mut(stride)
                    .skip(rect.y as usize)
                    .take(rect.height as usize)
                {
                    unpremultiply_rgba_in_place(&mut row[x0..x1]);
                }
            }
        }
        self.stale = false;
        Ok(())
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }
}
