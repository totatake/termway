//! Core Wayland surface protocols: `wl_compositor` commit handling, `wl_buffer`,
//! `wl_shm` and `wl_output`.

use smithay::{
    backend::allocator::{dmabuf::Dmabuf, Buffer as _},
    reexports::wayland_server::{
        protocol::{wl_buffer, wl_surface::WlSurface},
        Client,
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::OutputHandler,
        shell::xdg::XDG_POPUP_ROLE,
        shm::{ShmHandler, ShmState},
    },
};

use crate::compositor::gpu::LINEAR_DMABUF_FOURCCS;
use crate::compositor::state::{ClientState, TermwayState};
use crate::compositor::window::{
    ManagedWindow, ResizeEdge, WindowDragState, WindowSurface, BORDER_WIDTH, TITLEBAR_HEIGHT,
};

// 1. BufferHandler
impl BufferHandler for TermwayState {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

// 2. CompositorHandler
impl CompositorHandler for TermwayState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn destroyed(&mut self, surface: &WlSurface) {
        use smithay::reexports::wayland_server::Resource;
        self.dmabuf_readbacks.remove(&surface.id());
    }

    fn commit(&mut self, surface: &WlSurface) {
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        if self.gpu_enabled {
            self.refresh_dmabuf_readback(surface);
        }
        self.popups.commit(surface);
        self.output.enter(surface);
        let scale = self.scale;
        smithay::wayland::compositor::with_states(surface, |states| {
            smithay::wayland::fractional_scale::with_fractional_scale(states, |fs| {
                fs.set_preferred_scale(scale);
            });
        });
        self.dirty = true;

        if crate::trace::enabled() {
            use smithay::reexports::wayland_server::Resource;
            let surf_id = surface.id().protocol_id();
            let matched_win_id = self
                .wm
                .windows
                .iter()
                .find(|w| {
                    w.wl_surface().as_ref() == Some(surface)
                        || self.surface_for_managed_window(w).as_ref() == Some(surface)
                })
                .map(|w| w.id);
            crate::trace::instant(
                crate::trace::ThreadRole::Main,
                crate::trace::EventId::ClientCommit,
                crate::trace::now_us(),
                matched_win_id.unwrap_or(0) as u32,
                surf_id,
                0,
                0,
            );
        }

        // 破棄済みサーフェスをフォーカス・描画候補から除く
        self.unassociated_surfaces
            .retain(smithay::reexports::wayland_server::Resource::is_alive);
        self.wm.windows.retain(|w| {
            w.wl_surface()
                .as_ref()
                .map(smithay::reexports::wayland_server::Resource::is_alive)
                .unwrap_or(true)
        });

        // Dismiss splash screen upon first real client surface commit
        self.dismiss_splash();

        // タイトルや状態の更新
        let matched_win_id = self
            .wm
            .windows
            .iter()
            .find(|w| {
                w.wl_surface().as_ref() == Some(surface)
                    || self.surface_for_managed_window(w).as_ref() == Some(surface)
            })
            .map(|w| w.id);

        if let Some(win_id) = matched_win_id {
            // X11: remember the resolved surface and refresh the shape region
            let x11_shape = self.wm.get(win_id).and_then(|w| match &w.surface {
                WindowSurface::X11(x) => Some(self.query_x11_shape(x)),
                _ => None,
            });
            if let Some(w) = self.wm.get_mut(win_id) {
                if let Some(shape) = x11_shape {
                    w.associated_wl_surface = Some(surface.clone());
                    w.x11_shape = shape;
                }
                w.update_title();
            }
            self.update_active_window_title();
            let drag_edge = match self.wm.drag_state {
                WindowDragState::Resizing { edge, .. } => Some(edge),
                _ => None,
            };
            if let Some(w) = self.wm.get_mut(win_id) {
                if self.enable_wm {
                    let bbox = smithay::desktop::utils::bbox_from_surface_tree(surface, (0, 0));
                    if bbox.size.w > 0 && bbox.size.h > 0 {
                        let top_margin = if w.has_ssd {
                            TITLEBAR_HEIGHT + BORDER_WIDTH * 2
                        } else {
                            0
                        };
                        let side_margin = if w.has_ssd { BORDER_WIDTH * 2 } else { 0 };
                        let max_allowed_w = (self.width as i32 - side_margin).max(160);
                        let max_allowed_h = (self.height as i32 - top_margin).max(100);

                        if !w.is_maximized {
                            if w.pending_unmaximize {
                                // While pending_unmaximize is true, the target unmaximized geometry is already set in w.size/w.loc.
                                // If the client commits a buffer that is still approximately the maximized size,
                                // it is an in-flight buffer from the previous maximized state. Skip at most 2 frames.
                                let is_old_large_buffer = (bbox.size.w >= self.width as i32 - 10
                                    && bbox.size.h >= self.height as i32 - top_margin - 10)
                                    && w.unmaximize_in_flight_count < 30;
                                if is_old_large_buffer {
                                    w.unmaximize_in_flight_count += 1;
                                    return;
                                }
                                w.pending_unmaximize = false;

                                let clamped_w = bbox.size.w.min(max_allowed_w);
                                let clamped_h = bbox.size.h.min(max_allowed_h);
                                w.size = (clamped_w, clamped_h).into();

                                // Center the unmaximized window based on its actual frame size
                                let total_frame_w = if w.has_ssd {
                                    w.size.w + BORDER_WIDTH * 2
                                } else {
                                    w.size.w
                                };
                                let total_frame_h = if w.has_ssd {
                                    w.size.h + TITLEBAR_HEIGHT + BORDER_WIDTH * 2
                                } else {
                                    w.size.h
                                };
                                let frame_x = ((self.width as i32 - total_frame_w) / 2).max(0);
                                let frame_y = ((self.height as i32 - total_frame_h) / 2).max(0);
                                w.loc.x = if w.has_ssd {
                                    frame_x + BORDER_WIDTH
                                } else {
                                    frame_x
                                };
                                w.loc.y = if w.has_ssd {
                                    frame_y + TITLEBAR_HEIGHT + BORDER_WIDTH
                                } else {
                                    frame_y
                                };

                                if clamped_w != bbox.size.w || clamped_h != bbox.size.h {
                                    w.configure_size(clamped_w, clamped_h);
                                }
                            } else {
                                let clamped_w = bbox.size.w.min(max_allowed_w);
                                let clamped_h = bbox.size.h.min(max_allowed_h);

                                // If the window is currently being resized by the user, preserve the opposite
                                // anchor (right/bottom) if edge is Left/Top, so in-flight buffer commits never
                                // cause the window to expand in the opposite direction.
                                if let Some(edge) = drag_edge {
                                    let anchor_right = w.loc.x + w.size.w;
                                    let anchor_bottom = w.loc.y + w.size.h;
                                    w.size = (clamped_w, clamped_h).into();
                                    match edge {
                                        ResizeEdge::Left
                                        | ResizeEdge::TopLeft
                                        | ResizeEdge::BottomLeft => {
                                            w.loc.x = anchor_right - w.size.w;
                                        }
                                        _ => {}
                                    }
                                    match edge {
                                        ResizeEdge::Top
                                        | ResizeEdge::TopLeft
                                        | ResizeEdge::TopRight => {
                                            w.loc.y = anchor_bottom - w.size.h;
                                        }
                                        _ => {}
                                    }
                                } else {
                                    w.size = (clamped_w, clamped_h).into();
                                }

                                // 画面枠外への適度な移動を許容しつつ位置を安全にクランプ
                                w.loc = ManagedWindow::clamp_content_loc(
                                    w.loc,
                                    w.size,
                                    w.has_ssd,
                                    self.width,
                                    self.height,
                                );

                                if clamped_w != bbox.size.w || clamped_h != bbox.size.h {
                                    w.configure_size(clamped_w, clamped_h);
                                }
                            }
                        } else if bbox.size != w.size && !w.maximize_reconfigured {
                            // Maximized but committed at another size: the client ignored the early
                            // configure (e.g. nested wlroots compositors). Re-send it once.
                            w.maximize_reconfigured = true;
                            if let WindowSurface::Wayland(toplevel) = &w.surface {
                                let size = w.size;
                                toplevel.with_pending_state(|state| {
                                    state.size = Some(size);
                                });
                                toplevel.send_configure();
                            }
                        }
                    }
                } else {
                    w.loc = (0, 0).into();
                    let bbox = smithay::desktop::utils::bbox_from_surface_tree(surface, (0, 0));
                    if bbox.size.w > 0 && bbox.size.h > 0 {
                        w.size = (
                            bbox.size.w.min(self.width as i32),
                            bbox.size.h.min(self.height as i32),
                        )
                            .into();
                        if bbox.size.w > self.width as i32 || bbox.size.h > self.height as i32 {
                            w.configure_size(self.width as i32, self.height as i32);
                        } else if (bbox.size.w < self.width as i32
                            || bbox.size.h < self.height as i32)
                            && !w.maximize_reconfigured
                        {
                            // Smaller than the screen: the client ignored the early configure
                            // (e.g. nested wlroots compositors). Re-send the full size once.
                            w.maximize_reconfigured = true;
                            if let WindowSurface::Wayland(toplevel) = &w.surface {
                                let size = (self.width as i32, self.height as i32).into();
                                toplevel.with_pending_state(|state| {
                                    state.size = Some(size);
                                });
                                toplevel.send_configure();
                            }
                        }
                    } else {
                        w.size = (self.width as i32, self.height as i32).into();
                    }
                }
            }
        }

        let mut tracked = false;
        for w in &self.x11_windows {
            if w.wl_surface().as_ref() == Some(surface)
                || self.surface_for_x11(w).as_ref() == Some(surface)
            {
                tracked = true;
                break;
            }
        }
        for w in &self.wm.windows {
            if w.wl_surface().as_ref() == Some(surface)
                || self.surface_for_managed_window(w).as_ref() == Some(surface)
            {
                tracked = true;
                break;
            }
        }
        // サブサーフェス（親あり）とカーソル画像は独立サーフェスとして扱わない
        if smithay::wayland::compositor::get_parent(surface).is_some() {
            tracked = true;
        }
        if smithay::wayland::compositor::get_role(surface) == Some("cursor_image") {
            tracked = true;
        }
        if smithay::wayland::compositor::get_role(surface) == Some(XDG_POPUP_ROLE) {
            tracked = true;
        }
        if !tracked {
            use smithay::reexports::wayland_server::Resource;
            let pid = surface.id().protocol_id();
            // 同一 ID の古いサーフェスがあれば破棄して最新版に置き換える
            self.unassociated_surfaces
                .retain(|s| s.id().protocol_id() != pid);
            self.unassociated_surfaces.push(surface.clone());

            // 既存の管理ウィンドウ（Chrome 本体など）がある状態では、未関連付けサーフェスや
            // XWayland の OR ポップアップのコミットでキーボードフォーカスを奪わない
            if self.wm.windows.is_empty() {
                let keyboard = self.keyboard.clone();
                keyboard.set_focus(
                    self,
                    Some(surface.clone()),
                    smithay::utils::SERIAL_COUNTER.next_serial(),
                );
            }
        }
    }
}

// 4. ShmHandler
impl ShmHandler for TermwayState {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

// 5. DmabufHandler (opt-in via --gpu)
impl DmabufHandler for TermwayState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        let format_ok = LINEAR_DMABUF_FOURCCS.contains(&dmabuf.format().code);
        let can_accept = format_ok
            && (self.gpu_backend.is_some() || (!dmabuf.has_modifier() && dmabuf.num_planes() == 1));
        if can_accept {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}

// 6. OutputHandler
impl OutputHandler for TermwayState {}

// 7. FractionalScaleHandler
impl smithay::wayland::fractional_scale::FractionalScaleHandler for TermwayState {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.scale;
        smithay::wayland::compositor::with_states(&surface, |states| {
            smithay::wayland::fractional_scale::with_fractional_scale(states, |fs| {
                fs.set_preferred_scale(scale);
            });
        });
    }
}
