use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                texture::{TextureBuffer, TextureRenderElement},
                Kind,
            },
            pixman::{PixmanRenderer, PixmanTexture},
            utils::{draw_render_elements, with_renderer_surface_state},
            Bind, Color32F, Frame, ImportMem, Offscreen, Renderer,
        },
    },
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};

smithay::render_elements! {
    pub TermwayRenderElement<=PixmanRenderer>;
    Surface=WaylandSurfaceRenderElement<PixmanRenderer>,
    Texture=TextureRenderElement<PixmanTexture>,
}

use super::decoration::DecorationRenderer;
use super::state::TermwayState;
use super::window::WindowSurface;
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
            let c255 = _mm256_sub_epi32(_mm256_slli_epi32::<8>(c), c);
            let num = _mm256_cvtepi32_ps(_mm256_add_epi32(c255, half));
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

pub struct TermwayRenderer {
    renderer: PixmanRenderer,
    buffer: pixman::Image<'static, 'static>,
    decoration_renderer: DecorationRenderer,
    width: u32,
    height: u32,
    transparent: bool,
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
        Ok(())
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

    pub fn render(&mut self, state: &TermwayState) -> crate::error::Result<&[u8]> {
        let phys_size: Size<i32, Physical> = Size::from((self.width as i32, self.height as i32));
        let screen_damage: Rectangle<i32, Physical> = Rectangle::from_size(phys_size);

        type SurfaceLayer = (Vec<TermwayRenderElement>, Vec<Rectangle<i32, Physical>>);
        type PopupLayer = (Vec<TermwayRenderElement>, Rectangle<i32, Physical>);

        struct ManagedWindowRenderLayer {
            window_index: usize,
            surface_layer: Option<SurfaceLayer>,
            popup_layers: Vec<PopupLayer>,
        }

        // 1. Collect render elements from surfaces with their clipping rectangles
        // Collect before creating `frame` to avoid multiple mutable borrows of `self.renderer`.
        let mut managed_layers: Vec<ManagedWindowRenderLayer> =
            Vec::with_capacity(state.wm.windows.len());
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

            let mut surface_layer = None;
            if let Some(surface) = state.surface_for_managed_window(window) {
                let win_clip: Rectangle<i32, Physical> =
                    Rectangle::new(to_phys(window.loc), to_phys_size(window.size));
                // Shaped X11 windows: only draw inside the X Shape bounding region.
                // SSD windows: constrain client drawing inside the server-rendered window frame.
                // CSD windows: allow full client surface tree rendering (including decorations and shadows) clipped to screen.
                let clips: Vec<Rectangle<i32, Physical>> = match &window.x11_shape {
                    Some(rects) => rects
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
                    None => {
                        if window.has_ssd {
                            vec![win_clip]
                        } else {
                            vec![screen_damage]
                        }
                    }
                };
                if !clips.is_empty() {
                    let elems =
                        self.collect_surface_elements(state, &surface, to_phys(window.loc), scale);
                    if !elems.is_empty() {
                        any_surface_elems = true;
                        surface_layer = Some((elems, clips));
                    }
                }
            }

            let mut popup_layers = Vec::new();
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
                    let elems = self.collect_surface_elements(
                        state,
                        popup.wl_surface(),
                        popup_phys_loc,
                        scale,
                    );
                    if !elems.is_empty() {
                        popup_layers.push((elems, popup_clip));
                    }
                }
            }

            managed_layers.push(ManagedWindowRenderLayer {
                window_index,
                surface_layer,
                popup_layers,
            });
        }

        let mut x11_layers: Vec<PopupLayer> = Vec::new();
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

                    let elems = self.collect_surface_elements(state, &surface, phys_loc, scale);
                    if !elems.is_empty() {
                        x11_layers.push((elems, x11_clip));
                    }
                }
            }
        }

        let any_managed = !state.wm.windows.is_empty();
        let all_managed_minimized = any_managed && state.wm.windows.iter().all(|w| w.is_minimized);
        let mut fallback_layers: Vec<PopupLayer> = Vec::new();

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
                let elems = self.collect_surface_elements(
                    state,
                    surface,
                    to_phys(Point::from((0, 0))),
                    scale,
                );
                if !elems.is_empty() {
                    fallback_layers.push((elems, screen_damage));
                }
            }
        }

        // 2. Render passes:
        // Consolidate background clear, surface rendering, popups, and fallbacks into minimal passes.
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
        frame.clear(background, &[screen_damage])?;

        // 3. Draw managed windows in strict bottom-to-top Z-order
        for layer in &managed_layers {
            let window = &state.wm.windows[layer.window_index];

            if let Some((ref elems, ref win_clips)) = layer.surface_layer {
                draw_render_elements(&mut frame, scale, elems, win_clips)
                    .map_err(|e| TermwayError::Renderer(format!("{:?}", e)))?;
            } else if window.x11_shape.is_none() && !self.transparent {
                // Opaque placeholder until the first buffer. In transparent mode a clear would
                // punch an alpha-0 hole through the windows below, so the body is left as is.
                let win_clip: Rectangle<i32, Physical> =
                    Rectangle::new(to_phys(window.loc), to_phys_size(window.size));
                if let Some(clipped) = win_clip.intersection(screen_damage) {
                    frame.clear(background, &[clipped])?;
                }
            }

            if state.enable_wm && window.has_ssd() {
                let _ = frame.finish()?;
                drop(target);

                self.decoration_renderer.draw_decorations_at_viewport(
                    &mut self.buffer,
                    self.width,
                    self.height,
                    window,
                    scale,
                    Point::from((vp_x, vp_y)),
                );

                target = self.renderer.bind(&mut self.buffer)?;
                frame = self
                    .renderer
                    .render(&mut target, phys_size, Transform::Normal)?;
            }

            for (elems, popup_clip) in &layer.popup_layers {
                draw_render_elements(&mut frame, scale, elems, &[*popup_clip])
                    .map_err(|e| TermwayError::Renderer(format!("{:?}", e)))?;
            }
        }

        // 4. Draw unmanaged X11 popup/override-redirect surfaces and fallback surfaces on top
        for (elems, x11_clip) in &x11_layers {
            draw_render_elements(&mut frame, scale, elems, &[*x11_clip])
                .map_err(|e| TermwayError::Renderer(format!("{:?}", e)))?;
        }
        for (elems, clip) in &fallback_layers {
            draw_render_elements(&mut frame, scale, elems, &[*clip])
                .map_err(|e| TermwayError::Renderer(format!("{:?}", e)))?;
        }

        let _ = frame.finish()?;
        drop(target);

        if state.is_virtual_panning() {
            self.decoration_renderer.draw_viewport_indicators(
                &mut self.buffer,
                self.width,
                self.height,
                state,
            );
        }
        if state.ime_preedit.is_some() {
            self.decoration_renderer.draw_ime_preedit_hud(
                &mut self.buffer,
                self.width,
                self.height,
                state,
            );
        }

        // 5. Draw startup splash screen if active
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

        // 3. Extract RGBA pixel slice
        let stride = self.buffer.stride();
        let data_ptr = unsafe { self.buffer.data() };
        if self.transparent {
            // In place is safe: every frame clears the whole screen, so no pixel is converted twice.
            let pixels = unsafe {
                std::slice::from_raw_parts_mut(data_ptr as *mut u8, (self.height as usize) * stride)
            };
            unpremultiply_rgba_in_place(pixels);
        }
        let slice = unsafe {
            std::slice::from_raw_parts(data_ptr as *const u8, (self.height as usize) * stride)
        };

        Ok(slice)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }
}
