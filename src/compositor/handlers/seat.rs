//! Input seat focus tracking, zwp_text_input_v3 IME protocol, and clipboard selection bridging
//! (Wayland data device <-> host terminal via OSC 52).

use std::os::unix::io::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicUsize, Ordering};

const MAX_ACTIVE_CLIPBOARD_READERS: usize = 2;
static ACTIVE_CLIPBOARD_READERS: AtomicUsize = AtomicUsize::new(0);

struct ClipboardReaderGuard;

impl Drop for ClipboardReaderGuard {
    fn drop(&mut self) {
        ACTIVE_CLIPBOARD_READERS.fetch_sub(1, Ordering::AcqRel);
    }
}

use smithay::{
    input::{pointer::PointerHandle, Seat, SeatHandler, SeatState},
    reexports::{
        wayland_protocols::wp::text_input::zv3::server::{
            zwp_text_input_manager_v3::{self, ZwpTextInputManagerV3},
            zwp_text_input_v3::{self, ZwpTextInputV3},
        },
        wayland_server::{
            protocol::wl_surface::WlSurface, Client, DataInit, DisplayHandle, GlobalDispatch, New,
            Resource,
        },
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        pointer_constraints::{with_pointer_constraint, PointerConstraintsHandler},
        selection::{
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
            SelectionHandler, SelectionSource, SelectionTarget,
        },
        tablet_manager::TabletSeatHandler,
    },
};

use crate::compositor::state::{TermwayState, TrackedTextInput};

// 5. SeatHandler
impl SeatHandler for TermwayState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.dh.get_client(s.id()).ok());
        smithay::wayland::selection::data_device::set_data_device_focus(&self.dh, seat, client);

        self.text_inputs.retain(|ti| ti.instance.is_alive());
        let new_focus = focused.cloned();
        if self.focused_surface != new_focus {
            self.ime_preedit = None;
            let prev_focus = self.focused_surface.take();
            if let Some(ref old_surface) = prev_focus {
                if old_surface.is_alive() {
                    self.deactivate_pointer_constraint_on(old_surface);
                    for ti in &mut self.text_inputs {
                        if ti.instance.id().same_client_as(&old_surface.id()) {
                            ti.instance.leave(old_surface);
                            ti.enabled = false;
                            ti.pending_enable = None;
                        }
                    }
                }
            }
            self.focused_surface = new_focus;
            if let Some(ref new_surface) = self.focused_surface {
                if new_surface.is_alive() {
                    for ti in &mut self.text_inputs {
                        if ti.instance.id().same_client_as(&new_surface.id()) {
                            ti.instance.enter(new_surface);
                        }
                    }
                }
            }
        }
    }

    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        if !matches!(
            self.wm.drag_state,
            crate::compositor::window::WindowDragState::None
        ) {
            return;
        }
        // While hovering an SSD titlebar / resize border, the compositor owns the cursor shape.
        // NOTE: smithay calls this while holding the pointer mutex (PointerHandle::motion), so we
        // must NOT call self.pointer.current_location() here (self-deadlock). Use the flag instead.
        if self.pointer_on_decoration {
            return;
        }
        match image {
            smithay::input::pointer::CursorImageStatus::Hidden => {
                self.update_cursor_shape("none");
            }
            smithay::input::pointer::CursorImageStatus::Named(icon) => {
                let name = icon.name();
                self.update_cursor_shape(name);
            }
            smithay::input::pointer::CursorImageStatus::Surface(_) => {
                // Client provides custom surface; default cursor is fallback
            }
        }
    }
}

impl TabletSeatHandler for TermwayState {}

impl PointerConstraintsHandler for TermwayState {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        let is_focused = pointer.current_focus().as_ref() == Some(surface);
        if is_focused {
            with_pointer_constraint(surface, pointer, |constraint| {
                if let Some(c) = constraint {
                    if !c.is_active() {
                        c.activate();
                    }
                }
            });
        }
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        self.locked_cursor_hint = Some(location);
    }
}

// 6. zwp_text_input_v3 (Wayland native IME / UTF-8 text input)
impl GlobalDispatch<ZwpTextInputManagerV3, ()> for TermwayState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpTextInputManagerV3>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl smithay::reexports::wayland_server::Dispatch<ZwpTextInputManagerV3, ()> for TermwayState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &ZwpTextInputManagerV3,
        request: zwp_text_input_manager_v3::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_text_input_manager_v3::Request::GetTextInput { id, .. } = request {
            let instance: ZwpTextInputV3 = data_init.init(id, ());
            if let Some(ref surface) = state.focused_surface {
                if surface.is_alive() && surface.id().same_client_as(&instance.id()) {
                    instance.enter(surface);
                }
            }
            state.text_inputs.push(TrackedTextInput {
                instance,
                serial: 0,
                enabled: false,
                pending_enable: None,
                pending_cursor_rect: None,
                cursor_rect: None,
            });
        }
    }
}

impl smithay::reexports::wayland_server::Dispatch<ZwpTextInputV3, ()> for TermwayState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwpTextInputV3,
        request: zwp_text_input_v3::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if matches!(request, zwp_text_input_v3::Request::Destroy) {
            state.text_inputs.retain(|ti| &ti.instance != resource);
            return;
        }
        if let Some(ti) = state
            .text_inputs
            .iter_mut()
            .find(|ti| &ti.instance == resource)
        {
            match request {
                zwp_text_input_v3::Request::Enable => {
                    ti.pending_enable = Some(true);
                }
                zwp_text_input_v3::Request::Disable => {
                    ti.pending_enable = Some(false);
                }
                zwp_text_input_v3::Request::SetCursorRectangle {
                    x,
                    y,
                    width,
                    height,
                } => {
                    ti.pending_cursor_rect =
                        Some(Rectangle::new((x, y).into(), (width, height).into()));
                }
                zwp_text_input_v3::Request::Commit => {
                    ti.serial = ti.serial.wrapping_add(1);
                    if let Some(en) = ti.pending_enable.take() {
                        ti.enabled = en;
                        if !en {
                            state.ime_preedit = None;
                        }
                    }
                    if let Some(rect) = ti.pending_cursor_rect.take() {
                        ti.cursor_rect = Some(rect);
                    }
                }
                _ => {}
            }
        }
    }
}

// 7. SelectionHandler & DataDeviceHandler
impl SelectionHandler for TermwayState {
    type SelectionUserData = Vec<u8>;

    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        _seat: Seat<Self>,
    ) {
        if !self.enable_osc52 {
            return;
        }
        let is_primary = matches!(ty, SelectionTarget::Primary);
        self.pending_selection_reads
            .retain(|(p, _)| *p != is_primary);
        let Some(source) = source else {
            return;
        };
        let mimes = source.mime_types();
        let text_mime = mimes
            .iter()
            .find(|m| {
                m.as_str() == "text/plain;charset=utf-8"
                    || m.as_str() == "UTF8_STRING"
                    || m.as_str() == "text/plain"
                    || m.starts_with("text/")
            })
            .cloned();

        if let Some(mime) = text_mime {
            // Read later: the seat still holds the previous source at this point.
            self.pending_selection_reads
                .retain(|(p, _)| *p != is_primary);
            self.pending_selection_reads.push((is_primary, mime));
        }
    }

    fn send_selection(
        &mut self,
        _ty: SelectionTarget,
        _mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        user_data: &Self::SelectionUserData,
    ) {
        use std::io::Write;
        let mut file = std::fs::File::from(fd);
        let _ = file.write_all(user_data);
    }
}

impl DataDeviceHandler for TermwayState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for TermwayState {}
impl ServerDndGrabHandler for TermwayState {
    fn send(&mut self, _mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {}
}

impl smithay::wayland::selection::primary_selection::PrimarySelectionHandler for TermwayState {
    fn primary_selection_state(
        &self,
    ) -> &smithay::wayland::selection::primary_selection::PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl TermwayState {
    /// Reads the deferred text selections and forwards them to the host terminal via OSC 52.
    /// Called after client dispatch, when the seat already holds the new selection source.
    pub fn process_pending_selection_reads(&mut self) {
        for (is_primary, mime) in std::mem::take(&mut self.pending_selection_reads) {
            let seat = self.seat.clone();
            let osc_target = if is_primary { "p" } else { "c" };
            if ACTIVE_CLIPBOARD_READERS.fetch_add(1, Ordering::AcqRel)
                >= MAX_ACTIVE_CLIPBOARD_READERS
            {
                ACTIVE_CLIPBOARD_READERS.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            let _guard = ClipboardReaderGuard;

            if let Ok((read_fd, write_fd)) = nix::unistd::pipe() {
                let req_ok = if is_primary {
                    smithay::wayland::selection::primary_selection::request_primary_client_selection(
                        &seat,
                        mime,
                        write_fd,
                    ).is_ok()
                } else {
                    smithay::wayland::selection::data_device::request_data_device_client_selection(
                        &seat, mime, write_fd,
                    )
                    .is_ok()
                };

                if req_ok {
                    let osc_target = osc_target.to_string();
                    let control_tx = self.terminal_control.clone();
                    std::thread::spawn(move || {
                        let _reader_guard = _guard;
                        use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
                        use std::io::Read;
                        // Limit clipboard reading to 1MB and 1000ms timeout to prevent OOM, pipe blocking, or PTY flooding
                        const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
                        let mut file = std::fs::File::from(read_fd);
                        let mut data = Vec::new();
                        let mut chunk = [0u8; 8192];
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_millis(1000);

                        while data.len() < MAX_CLIPBOARD_BYTES {
                            let Some(remaining) =
                                deadline.checked_duration_since(std::time::Instant::now())
                            else {
                                break;
                            };
                            let timeout_ms = remaining.as_millis().min(1000) as u16;
                            let mut poll_fds = [nix::poll::PollFd::new(
                                file.as_fd(),
                                nix::poll::PollFlags::POLLIN,
                            )];
                            match nix::poll::poll(
                                &mut poll_fds,
                                nix::poll::PollTimeout::from(timeout_ms),
                            ) {
                                Ok(0) => break,
                                Ok(_) => {
                                    let max_read =
                                        chunk.len().min(MAX_CLIPBOARD_BYTES - data.len());
                                    match file.read(&mut chunk[..max_read]) {
                                        Ok(0) => break,
                                        Ok(n) => data.extend_from_slice(&chunk[..n]),
                                        Err(_) => break,
                                    }
                                }
                                Err(_) => break,
                            }
                        }

                        if let Ok(text) = std::str::from_utf8(&data) {
                            if !text.is_empty() {
                                let b64 = BASE64.encode(text);
                                let label = if osc_target == "p" {
                                    "primary selection"
                                } else {
                                    "clipboard"
                                };
                                crate::compositor::log_line(format!(
                                    "[termway] Synced {} bytes to host {}",
                                    text.len(),
                                    label
                                ));
                                if let Some(ref tx) = control_tx {
                                    tx.send(
                                        format!("\x1b]52;{};{}\x07", osc_target, b64).into_bytes(),
                                    );
                                }
                            }
                        }
                    });
                }
            }
        }
    }
}
