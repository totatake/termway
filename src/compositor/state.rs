//! Central compositor state.
//!
//! `TermwayState` is the single state type required by Smithay's event loop and protocol
//! delegates. It acts as an orchestrator that owns:
//! - Wayland protocol globals (compositor, xdg-shell, shm, seat, output, data device)
//! - [`WindowManager`]: the managed window stack, activation and drag interaction state
//! - XWayland integration state
//! - Render loop flags and splash screen state
//!
//! Protocol handler trait implementations live in `compositor::handlers`.

use std::collections::{HashMap, VecDeque};

use smithay::{
    desktop::PopupManager,
    input::{keyboard::KeyboardHandle, pointer::PointerHandle, Seat, SeatState},
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_protocols::wp::text_input::zv3::server::{
        zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3::ZwpTextInputV3,
    },
    reexports::wayland_server::{
        backend::{ClientData, ClientId, DisconnectReason, ObjectId},
        protocol::{wl_shm, wl_surface::WlSurface},
        DisplayHandle, Resource,
    },
    utils::{Logical, Point, Rectangle, Transform},
    wayland::{
        compositor::{
            with_surface_tree_downward, CompositorClientState, CompositorState, SurfaceAttributes,
            TraversalAction,
        },
        cursor_shape::CursorShapeManagerState,
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufState},
        output::OutputManagerState,
        pointer_constraints::{with_pointer_constraint, PointerConstraintsState},
        presentation::PresentationState,
        relative_pointer::RelativePointerManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        shell::xdg::{decoration::XdgDecorationState, XdgShellState},
        shm::ShmState,
        xdg_activation::XdgActivationState,
    },
};

#[derive(Debug, Clone)]
pub struct TrackedTextInput {
    pub instance: ZwpTextInputV3,
    pub serial: u32,
    pub enabled: bool,
    pub pending_enable: Option<bool>,
    pub pending_cursor_rect: Option<Rectangle<i32, Logical>>,
    pub cursor_rect: Option<Rectangle<i32, Logical>>,
}

/// Active `zwp_text_input_v3` preedit or brief commit flash shown in the IME HUD.
#[derive(Debug, Clone)]
pub struct ImePreeditState {
    pub text: String,
    pub cursor_begin: i32,
    pub cursor_end: i32,
    pub is_commit_flash: bool,
    pub updated_at: std::time::Instant,
}

#[derive(Debug, Clone)]
pub struct UnicodeKeySlot {
    pub keycode: u32,
    pub xkb_name: String,
    pub mapped_char: Option<char>,
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

use super::gpu::{
    linear_dmabuf_formats, prune_dmabuf_readback_map, readback_linear_dmabuf, DmabufReadbackFrame,
    GpuBackend,
};

/// Upper bound on total cached CPU dmabuf readback bytes (256 MiB).
pub const MAX_DMABUF_READBACK_BYTES: usize = 256 * 1024 * 1024;
/// Upper bound on cached CPU dmabuf readback surfaces.
pub const MAX_DMABUF_READBACK_ENTRIES: usize = 64;
use super::window::{ManagedWindow, WindowSurface};
use super::window_manager::WindowManager;

pub struct TermwayState {
    pub dh: DisplayHandle,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub shm_state: ShmState,
    pub dmabuf_state: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    pub gpu_enabled: bool,
    pub gpu_backend: Option<GpuBackend>,
    pub gpu_status: Option<String>,
    /// Pre-allocated per-surface CPU RGBA8888 frames read back from committed dmabufs.
    pub dmabuf_readbacks: HashMap<ObjectId, DmabufReadbackFrame>,
    dmabuf_readback_order: VecDeque<ObjectId>,
    pub popups: PopupManager,
    pub seat_state: SeatState<Self>,
    pub seat: Seat<Self>,
    pub keyboard: KeyboardHandle<Self>,
    pub pointer: PointerHandle<Self>,

    pub output: Output,
    pub output_manager_state: OutputManagerState,
    pub cursor_shape_manager_state: CursorShapeManagerState,
    pub xdg_activation_state: XdgActivationState,
    pub presentation_state: PresentationState,
    pub presentation_seq: u64,
    pub pointer_constraints_state: PointerConstraintsState,
    pub relative_pointer_manager_state: RelativePointerManagerState,
    pub last_raw_pointer_loc: Option<Point<f64, Logical>>,
    pub locked_cursor_hint: Option<Point<f64, Logical>>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub focused_surface: Option<WlSurface>,
    pub text_inputs: Vec<TrackedTextInput>,
    pub ime_preedit: Option<ImePreeditState>,
    pub clipboard_text: Vec<u8>,
    pub primary_selection_text: Vec<u8>,
    pub base_keymap_string: String,
    pub unicode_key_slots: Vec<UnicodeKeySlot>,
    pub unicode_slot_cursor: usize,

    pub x11_windows: Vec<smithay::xwayland::X11Surface>,
    /// Window management domain (Z-order, activation, minimize, drag interaction).
    pub wm: WindowManager,
    pub unassociated_surfaces: Vec<WlSurface>,
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    pub xwm: Option<smithay::xwayland::xwm::X11Wm>,
    /// Separate X11 client connection to XWayland used for X Shape queries and X11 input focus sync.
    pub x11_shape_conn: Option<x11rb::rust_connection::RustConnection>,
    pub focused_x11_window: Option<u32>,
    pub xwayland_ready: bool,
    pub xwayland_error: Option<String>,
    pub fractional_scale_manager_state:
        smithay::wayland::fractional_scale::FractionalScaleManagerState,
    pub viewporter_state: smithay::wayland::viewporter::ViewporterState,
    pub dirty: bool,
    pub needs_clear: bool,
    pub running: bool,
    pub scale: f64,
    pub physical_width: u32,
    pub physical_height: u32,
    pub width: u32,
    pub height: u32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub viewport_x: i32,
    pub viewport_y: i32,
    pub configured_virtual_size: Option<(u32, u32)>,
    pub enable_wm: bool,
    pub show_splash: bool,
    pub splash_info: String,
    pub splash_command: String,
    pub start_time: std::time::Instant,
    pub current_cursor_shape: String,
    /// True while the pointer hovers a compositor-owned decoration (titlebar / resize border).
    /// Set from the input path *before* `pointer.motion()`; read by `cursor_image()` which is
    /// invoked by smithay while the pointer mutex is held (so it must never lock the pointer).
    pub pointer_on_decoration: bool,
    /// Surface origin passed to the most recent `pointer.motion()` call.
    /// Combined with `pointer.current_focus()` and `pointer.current_location()` to skip
    /// redundant no-op `wl_pointer.motion` frames (which otherwise cause Xwayland to
    /// bounce between `xwayland-pointer` and `xwayland-relative-pointer` on every wheel tick).
    pub last_pointer_surface_origin: Option<Point<f64, Logical>>,
    /// Resize hit margin in logical px; widened when mouse tracking is cell-quantized.
    pub resize_margin: i32,
    pub current_terminal_title: String,
    pub pixel_mouse: bool,
    pub enable_cursor_shape: bool,
    pub enable_osc52: bool,
    /// Selection reads `(is_primary, mime)` deferred until after client dispatch: smithay calls
    /// `new_selection` before storing the new source, so reading inside it gets the old one.
    pub pending_selection_reads: Vec<(bool, String)>,
    /// Optional handle routing OSC 2/22/52 sequences through `TerminalBackend`'s worker thread
    /// so the main thread and clipboard reader threads never block on `stdout.lock()` during `writev`.
    pub terminal_control: Option<crate::backend::TerminalControlSender>,
}

impl TermwayState {
    pub fn new(dh: &DisplayHandle, width: u32, height: u32, enable_wm: bool) -> Self {
        Self::with_scale(dh, width, height, enable_wm, 1.0)
    }

    pub fn with_scale(
        dh: &DisplayHandle,
        width: u32,
        height: u32,
        enable_wm: bool,
        scale: f64,
    ) -> Self {
        let scale = if scale <= 0.0 { 1.0 } else { scale };
        let compositor_state = CompositorState::new::<Self>(dh);
        let xdg_shell_state = XdgShellState::new::<Self>(dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(dh);
        let shm_state =
            ShmState::new::<Self>(dh, vec![wl_shm::Format::Abgr8888, wl_shm::Format::Xbgr8888]);
        let dmabuf_state = DmabufState::new();
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(dh);
        let cursor_shape_manager_state = CursorShapeManagerState::new::<Self>(dh);
        let xdg_activation_state = XdgActivationState::new::<Self>(dh);
        let presentation_state = PresentationState::new::<Self>(dh, libc::CLOCK_MONOTONIC as u32);
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(dh);
        let relative_pointer_manager_state = RelativePointerManagerState::new::<Self>(dh);
        let xwayland_shell_state =
            smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(dh);
        let fractional_scale_manager_state =
            smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<Self>(dh);
        let viewporter_state = smithay::wayland::viewporter::ViewporterState::new::<Self>(dh);
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(dh, "termway");

        let keyboard = seat.add_keyboard(Default::default(), 200, 25).unwrap();
        let pointer = seat.add_pointer();

        // Advertise zwp_text_input_manager_v3 for native Wayland IME / UTF-8 text input
        dh.create_global::<Self, ZwpTextInputManagerV3, _>(1, ());

        let output_scale = if (scale.fract()).abs() < 1e-5 {
            Scale::Integer(scale as i32)
        } else {
            Scale::Fractional(scale)
        };

        // Initialize output and advertise it to Wayland clients
        let output = Output::new(
            "termway-0".into(),
            PhysicalProperties {
                size: (200, 150).into(),
                subpixel: Subpixel::HorizontalRgb,
                make: "termway".into(),
                model: "virtual-terminal".into(),
            },
        );
        let _global = output.create_global::<Self>(dh);
        output.change_current_state(
            Some(Mode {
                size: (width as i32, height as i32).into(),
                refresh: 60000,
            }),
            Some(Transform::Normal),
            Some(output_scale),
            Some((0, 0).into()),
        );
        output.set_preferred(Mode {
            size: (width as i32, height as i32).into(),
            refresh: 60000,
        });

        let data_device_state = DataDeviceState::new::<Self>(dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(dh);

        let logical_width = ((width as f64 / scale).round() as u32).max(1);
        let logical_height = ((height as f64 / scale).round() as u32).max(1);

        let mut state = Self {
            dh: dh.clone(),
            compositor_state,
            xdg_shell_state,
            xdg_decoration_state,
            shm_state,
            dmabuf_state,
            dmabuf_global: None,
            gpu_enabled: false,
            gpu_backend: None,
            gpu_status: None,
            dmabuf_readbacks: HashMap::new(),
            dmabuf_readback_order: VecDeque::new(),
            popups: PopupManager::default(),
            fractional_scale_manager_state,
            viewporter_state,
            seat_state,
            seat,
            keyboard,
            pointer,
            output,
            output_manager_state,
            cursor_shape_manager_state,
            xdg_activation_state,
            presentation_state,
            presentation_seq: 0,
            pointer_constraints_state,
            relative_pointer_manager_state,
            last_raw_pointer_loc: None,
            locked_cursor_hint: None,
            data_device_state,
            primary_selection_state,
            focused_surface: None,
            text_inputs: Vec::new(),
            ime_preedit: None,
            clipboard_text: Vec::new(),
            primary_selection_text: Vec::new(),
            base_keymap_string: String::new(),
            unicode_key_slots: Vec::new(),
            unicode_slot_cursor: 0,
            x11_windows: Vec::new(),
            wm: WindowManager::new(),
            unassociated_surfaces: Vec::new(),
            xwayland_shell_state,
            xwm: None,
            x11_shape_conn: None,
            focused_x11_window: None,
            xwayland_ready: false,
            xwayland_error: None,
            dirty: true,
            needs_clear: false,
            running: true,
            scale,
            physical_width: width,
            physical_height: height,
            width: logical_width,
            height: logical_height,
            viewport_width: logical_width,
            viewport_height: logical_height,
            viewport_x: 0,
            viewport_y: 0,
            configured_virtual_size: None,
            enable_wm,
            show_splash: true,
            splash_info: if (scale - 1.0).abs() < 1e-5 {
                format!("Wayland + XWayland | {}x{}", width, height)
            } else {
                format!("Wayland + XWayland | {}x{} (@{:.2}x)", width, height, scale)
            },
            splash_command: String::from("gui-app"),
            start_time: std::time::Instant::now(),
            current_cursor_shape: String::from("default"),
            pointer_on_decoration: false,
            last_pointer_surface_origin: None,
            resize_margin: crate::compositor::window::DEFAULT_RESIZE_MARGIN,
            current_terminal_title: String::from("termway"),
            pixel_mouse: false,
            enable_cursor_shape: std::env::var("TERMWAY_NO_CURSOR_SHAPE").is_err(),
            enable_osc52: std::env::var("TERMWAY_NO_OSC52").is_err(),
            pending_selection_reads: Vec::new(),
            terminal_control: None,
        };
        state.init_unicode_keymap_cache();
        state
    }

    /// Opts into `zwp_linux_dmabuf_v1` and runtime EGL/GBM dmabuf readback.
    ///
    /// Default CPU mode never calls this so GPU-less SSH hosts stay unaffected.
    /// If EGL/GBM initialization fails when `--gpu` is requested, this falls back
    /// cleanly to advertising linear dmabuf v3 backed by CPU mmap readback.
    pub fn enable_gpu(&mut self, device_override: Option<&str>) -> String {
        if let Some(ref existing) = self.gpu_status {
            return existing.clone();
        }

        let status = match GpuBackend::open(device_override) {
            Ok(backend) => {
                let dev_node = backend.device_path().display().to_string();
                let fmt_count = backend.supported_formats().len();
                let feedback = DmabufFeedbackBuilder::new(
                    backend.render_node_dev_t(),
                    backend.supported_formats().iter().copied(),
                )
                .build();

                let global = match feedback {
                    Ok(fb) => self
                        .dmabuf_state
                        .create_global_with_default_feedback::<Self>(&self.dh, &fb),
                    Err(_) => self
                        .dmabuf_state
                        .create_global::<Self>(&self.dh, backend.supported_formats().to_vec()),
                };

                self.gpu_backend = Some(backend);
                self.dmabuf_global = Some(global);
                self.gpu_enabled = true;
                format!(
                    "Enabled EGL/GBM on {} ({} dmabuf formats, GPU-to-CPU readback)",
                    dev_node, fmt_count
                )
            }
            Err(err) => {
                let global = self
                    .dmabuf_state
                    .create_global::<Self>(&self.dh, linear_dmabuf_formats());
                self.gpu_backend = None;
                self.dmabuf_global = Some(global);
                self.gpu_enabled = true;
                format!(
                    "EGL/GBM unavailable ({}); enabled linear-only zwp_linux_dmabuf_v1 v3 CPU fallback",
                    err
                )
            }
        };

        self.gpu_status = Some(status.clone());
        status
    }

    /// Registers linear-only `zwp_linux_dmabuf_v1` v3 without opening `/dev/dri` (for deterministic tests).
    pub fn enable_dmabuf_linear_only(&mut self) {
        if self.dmabuf_global.is_none() {
            let global = self
                .dmabuf_state
                .create_global::<Self>(&self.dh, linear_dmabuf_formats());
            self.dmabuf_global = Some(global);
        }
        self.gpu_backend = None;
        self.gpu_enabled = true;
        if self.gpu_status.is_none() {
            self.gpu_status = Some("Linear-only zwp_linux_dmabuf_v1 v3 CPU fallback".into());
        }
    }

    /// Removes a surface's cached dmabuf readback frame and its LRU tracking entry.
    pub fn remove_dmabuf_readback(&mut self, sid: &ObjectId) {
        self.dmabuf_readbacks.remove(sid);
        self.dmabuf_readback_order
            .retain(|existing| existing != sid);
    }

    /// Reads back a committed dmabuf into `self.dmabuf_readbacks` (reusing buffer capacity),
    /// or clears any cached entry if the surface switched back to SHM / unmapped.
    pub fn refresh_dmabuf_readback(&mut self, surface: &WlSurface) {
        let maybe_dmabuf =
            smithay::backend::renderer::utils::with_renderer_surface_state(surface, |surf_state| {
                surf_state
                    .buffer()
                    .and_then(|buf| smithay::wayland::dmabuf::get_dmabuf(buf).ok().cloned())
            })
            .flatten();

        let sid = surface.id();
        let Some(dmabuf) = maybe_dmabuf else {
            self.remove_dmabuf_readback(&sid);
            return;
        };

        // Only populate explicit readback cache when EGL backend is active or when
        // Pixman cannot directly sample the dmabuf natively (modifier / multi-plane / y_inverted).
        let needs_readback = self.gpu_backend.is_some()
            || dmabuf.has_modifier()
            || dmabuf.y_inverted()
            || dmabuf.num_planes() > 1;
        if !needs_readback {
            self.remove_dmabuf_readback(&sid);
            return;
        }

        let frame =
            self.dmabuf_readbacks
                .entry(sid.clone())
                .or_insert_with(|| DmabufReadbackFrame {
                    width: 0,
                    height: 0,
                    rgba: Vec::new(),
                });

        let res = if let Some(ref mut gpu) = self.gpu_backend {
            gpu.readback_dmabuf(&dmabuf, &mut frame.rgba)
                .or_else(|egl_err| {
                    if !dmabuf.has_modifier() && dmabuf.num_planes() == 1 {
                        readback_linear_dmabuf(&dmabuf, &mut frame.rgba)
                    } else {
                        Err(egl_err)
                    }
                })
        } else {
            readback_linear_dmabuf(&dmabuf, &mut frame.rgba)
        };

        match res {
            Ok((w, h)) => {
                frame.width = w;
                frame.height = h;
                prune_dmabuf_readback_map(
                    &mut self.dmabuf_readbacks,
                    &mut self.dmabuf_readback_order,
                    Some(&sid),
                    MAX_DMABUF_READBACK_BYTES,
                    MAX_DMABUF_READBACK_ENTRIES,
                );
            }
            Err(err) => {
                self.remove_dmabuf_readback(&sid);
                super::env::log_line(format!("[gpu] dmabuf readback failed: {}", err));
            }
        }
    }

    /// Dynamically synchronizes host terminal mouse cursor shape via OSC 22 (`\x1b]22;<name>\x07`).
    /// Deduplicates emissions to avoid unnecessary terminal I/O when cursor shape is unchanged.
    pub fn update_cursor_shape(&mut self, shape: &str) {
        if !self.enable_cursor_shape {
            return;
        }
        let safe_shape = crate::terminal::sanitize_terminal_text(shape);
        if self.current_cursor_shape != safe_shape {
            self.current_cursor_shape = safe_shape.clone();
            if let Some(ref tx) = self.terminal_control {
                tx.send(format!("\x1b]22;{}\x07", safe_shape).into_bytes());
            }
        }
    }

    /// Dynamically synchronizes active window title to the host terminal tab/titlebar via OSC 2 (`\x1b]2;<title>\x07`).
    /// Deduplicates emissions so that escape sequences are only sent when the title actually changes.
    pub fn update_active_window_title(&mut self) {
        let raw_title = self
            .wm
            .windows
            .iter()
            .rev()
            .find(|w| !w.is_minimized)
            .map(|w| w.title.trim())
            .unwrap_or("");

        let sanitized_title = crate::terminal::sanitize_terminal_text(raw_title);
        let title = sanitized_title.trim();

        let new_title = if title.is_empty() {
            "termway".to_string()
        } else {
            format!("termway: {}", title)
        };

        if self.current_terminal_title != new_title {
            self.current_terminal_title = new_title;
            if let Some(ref tx) = self.terminal_control {
                tx.send(format!("\x1b]2;{}\x07", self.current_terminal_title).into_bytes());
            }
        }
    }

    /// Initializes the base XKB keymap string and discovers spare XKB keycodes (140..=247)
    /// that can be dynamically remapped to Unicode keysyms (`Uxxxx`) for non-ASCII text input.
    fn init_unicode_keymap_cache(&mut self) {
        use smithay::input::keyboard::{xkb, Keycode};
        let keyboard = self.keyboard.clone();
        let (base_keymap, slots) = keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().unwrap();
            let keymap = unsafe { xkb.keymap() };
            let base_str = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
            let mut slots = Vec::new();
            for kc in 140..=247u32 {
                if let Some(name) = keymap.key_get_name(Keycode::new(kc)) {
                    let syms = keymap.key_get_syms_by_level(Keycode::new(kc), 0, 0);
                    if syms.is_empty() {
                        slots.push(UnicodeKeySlot {
                            keycode: kc,
                            xkb_name: name.to_string(),
                            mapped_char: None,
                        });
                        if slots.len() >= 64 {
                            break;
                        }
                    }
                }
            }
            if slots.len() < 64 {
                for kc in (180..=247u32).rev() {
                    if slots.iter().any(|s| s.keycode == kc) {
                        continue;
                    }
                    if let Some(name) = keymap.key_get_name(Keycode::new(kc)) {
                        slots.push(UnicodeKeySlot {
                            keycode: kc,
                            xkb_name: name.to_string(),
                            mapped_char: None,
                        });
                        if slots.len() >= 64 {
                            break;
                        }
                    }
                }
            }
            (base_str, slots)
        });
        self.base_keymap_string = base_keymap;
        self.unicode_key_slots = slots;
    }

    /// Synchronizes X11 server input focus (`XSetInputFocus` + `WM_TAKE_FOCUS`) with the
    /// active XWayland window so X11 apps (such as Chrome) maintain `_NET_ACTIVE_WINDOW` and
    /// `FocusIn` state required for override-redirect popup menus.
    pub fn sync_x11_input_focus(&mut self, target_x11_win: Option<u32>) {
        if self.focused_x11_window == target_x11_win {
            return;
        }
        if let Some(ref conn) = self.x11_shape_conn {
            use x11rb::connection::Connection as _;
            use x11rb::protocol::xproto::{
                ClientMessageEvent, ConnectionExt as _, EventMask, InputFocus,
            };
            match target_x11_win {
                Some(win_id) => {
                    if let Ok(cookie) =
                        conn.set_input_focus(InputFocus::NONE, win_id, x11rb::CURRENT_TIME)
                    {
                        if cookie.check().is_ok() {
                            self.focused_x11_window = Some(win_id);
                            if let (Ok(wm_protocols), Ok(wm_take_focus)) = (
                                conn.intern_atom(false, b"WM_PROTOCOLS"),
                                conn.intern_atom(false, b"WM_TAKE_FOCUS"),
                            ) {
                                if let (Ok(p), Ok(t)) =
                                    (wm_protocols.reply(), wm_take_focus.reply())
                                {
                                    let event = ClientMessageEvent::new(
                                        32,
                                        win_id,
                                        p.atom,
                                        [t.atom, x11rb::CURRENT_TIME, 0, 0, 0],
                                    );
                                    let _ =
                                        conn.send_event(false, win_id, EventMask::NO_EVENT, event);
                                }
                            }
                            let _ = conn.flush();
                        }
                    }
                }
                None => {
                    let _ =
                        conn.set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME);
                    let _ = conn.flush();
                    self.focused_x11_window = None;
                }
            }
        } else {
            self.focused_x11_window = target_x11_win;
        }
    }

    /// Moves keyboard focus to the given surface (or clears it).
    pub fn set_keyboard_focus(&mut self, surface: Option<WlSurface>) {
        let keyboard = self.keyboard.clone();
        keyboard.set_focus(self, surface, smithay::utils::SERIAL_COUNTER.next_serial());
    }

    /// Configures an oversized virtual desktop logical resolution for viewport panning (`--virtual-size`).
    pub fn set_virtual_size(&mut self, virtual_w: u32, virtual_h: u32) {
        self.configured_virtual_size = Some((virtual_w, virtual_h));
        self.width = virtual_w
            .clamp(320, super::MAX_DISPLAY_WIDTH)
            .max(self.viewport_width);
        self.height = virtual_h
            .clamp(240, super::MAX_DISPLAY_HEIGHT)
            .max(self.viewport_height);

        let scale = self.scale.max(0.1);
        let mode_phys_w = ((self.width as f64 * scale).round() as i32).max(1);
        let mode_phys_h = ((self.height as f64 * scale).round() as i32).max(1);
        let refresh = self
            .output
            .current_mode()
            .map(|m| m.refresh)
            .unwrap_or(60000);
        let mode = Mode {
            size: (mode_phys_w, mode_phys_h).into(),
            refresh,
        };
        self.output
            .change_current_state(Some(mode), None, None, None);
        self.output.set_preferred(mode);

        let (vx, vy) = (self.viewport_x, self.viewport_y);
        let _ = self.set_viewport(vx, vy);
        self.dirty = true;
    }

    /// Returns `true` when the virtual desktop exceeds the visible terminal viewport.
    pub fn is_virtual_panning(&self) -> bool {
        self.width > self.viewport_width || self.height > self.viewport_height
    }

    /// Returns maximum `(viewport_x, viewport_y)` offsets within the virtual desktop.
    pub fn max_viewport_offset(&self) -> (i32, i32) {
        (
            self.width.saturating_sub(self.viewport_width) as i32,
            self.height.saturating_sub(self.viewport_height) as i32,
        )
    }

    /// Clamps and updates viewport origin inside `[0..=max_x, 0..=max_y]`.
    pub fn set_viewport(&mut self, x: i32, y: i32) -> bool {
        let (max_x, max_y) = self.max_viewport_offset();
        let nx = x.clamp(0, max_x);
        let ny = y.clamp(0, max_y);
        if nx != self.viewport_x || ny != self.viewport_y {
            self.viewport_x = nx;
            self.viewport_y = ny;
            self.needs_clear = true;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    /// Pans the viewport by `(dx, dy)` logical pixels.
    pub fn pan_viewport_by(&mut self, dx: i32, dy: i32) -> bool {
        self.set_viewport(
            self.viewport_x.saturating_add(dx),
            self.viewport_y.saturating_add(dy),
        )
    }

    /// Pans the viewport if needed so that window `id` becomes visible.
    pub fn pan_viewport_to_window(&mut self, id: usize) -> bool {
        if !self.is_virtual_panning() {
            return false;
        }
        let Some(win) = self.wm.windows.iter().find(|w| w.id == id) else {
            return false;
        };
        let frame = win.frame_geometry();
        let vp_w = self.viewport_width as i32;
        let vp_h = self.viewport_height as i32;
        let mut nx = self.viewport_x;
        let mut ny = self.viewport_y;

        if frame.loc.x < nx || frame.loc.x >= nx + vp_w {
            nx = frame.loc.x.saturating_sub(16);
        }
        if frame.loc.y < ny || frame.loc.y >= ny + vp_h {
            ny = frame.loc.y.saturating_sub(16);
        }
        self.set_viewport(nx, ny)
    }

    /// Returns the window-origin + cursor-local rectangle for the active `zwp_text_input_v3`, if set.
    pub fn active_text_input_cursor_rect(
        &self,
    ) -> Option<(Point<i32, Logical>, Rectangle<i32, Logical>)> {
        use smithay::reexports::wayland_server::Resource;
        let focus = self.focused_surface.as_ref()?;
        let ti = self.text_inputs.iter().find(|ti| {
            ti.instance.is_alive()
                && ti.instance.id().same_client_as(&focus.id())
                && (ti.enabled || ti.pending_enable == Some(true))
                && ti.cursor_rect.is_some()
        })?;
        let rect = ti.cursor_rect?;
        let win_origin = self
            .wm
            .windows
            .iter()
            .find(|w| self.surface_for_managed_window(w).as_ref() == Some(focus))
            .map(|w| w.loc)
            .unwrap_or_else(|| Point::from((0, 0)));
        Some((win_origin, rect))
    }

    /// Expires a temporary IME commit flash after 600ms and marks the compositor dirty.
    pub fn expire_ime_commit_flash(&mut self) -> bool {
        if self.ime_preedit.as_ref().is_some_and(|p| {
            p.is_commit_flash && p.updated_at.elapsed() >= std::time::Duration::from_millis(600)
        }) {
            self.ime_preedit = None;
            self.needs_clear = true;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    /// Deactivates any active pointer lock or confinement held on `surface`.
    pub fn deactivate_pointer_constraint_on(&mut self, surface: &WlSurface) {
        with_pointer_constraint(surface, &self.pointer, |constraint| {
            if let Some(c) = constraint {
                if c.is_active() {
                    c.deactivate();
                }
            }
        });
    }

    /// Dismisses the startup splash screen (no-op if already hidden).
    pub fn dismiss_splash(&mut self) {
        if self.show_splash {
            self.show_splash = false;
            self.needs_clear = true;
        }
    }

    pub fn minimize_window(&mut self, id: usize) {
        if !self.enable_wm {
            return;
        }
        if let Some(surf) = self
            .wm
            .windows
            .iter()
            .find(|w| w.id == id)
            .and_then(|w| self.surface_for_managed_window(w))
        {
            self.deactivate_pointer_constraint_on(&surf);
        }
        self.wm.set_minimized(id, true);
        // Focus the next available non-minimized window (from top to bottom of Z-order)
        if let Some(top_id) = self.wm.top_visible_id() {
            self.raise_window(top_id);
        } else {
            self.set_keyboard_focus(None);
            self.sync_x11_input_focus(None);
            self.update_active_window_title();
        }
        self.dirty = true;
    }

    pub fn restore_window(&mut self, id: usize) {
        self.wm.set_minimized(id, false);
        self.raise_window(id);
        self.dirty = true;
    }

    /// Raises the window to the top of the Z-order, activates it and gives it keyboard focus.
    pub fn raise_window(&mut self, id: usize) {
        if !self.wm.bring_to_top(id) {
            return;
        }
        let x11_win_id = self.wm.windows.last().and_then(|w| match &w.surface {
            WindowSurface::X11(x) => Some(x.window_id()),
            _ => None,
        });
        let wl_surface = self
            .wm
            .windows
            .last()
            .and_then(|w| self.surface_for_managed_window(w));
        if let Some(surface) = wl_surface {
            self.set_keyboard_focus(Some(surface));
        }
        self.sync_x11_input_focus(x11_win_id);
        self.update_active_window_title();
        self.dirty = true;
    }

    /// Re-activates the topmost window and focuses it (used after a window is destroyed).
    pub fn focus_top_window(&mut self) {
        self.wm.activate_top();
        let x11_win_id = self.wm.windows.last().and_then(|w| match &w.surface {
            WindowSurface::X11(x) => Some(x.window_id()),
            _ => None,
        });
        let top_surface = self
            .wm
            .windows
            .last()
            .and_then(|top| self.surface_for_managed_window(top));
        if let Some(s) = top_surface {
            self.set_keyboard_focus(Some(s));
        }
        self.sync_x11_input_focus(x11_win_id);
        self.update_active_window_title();
    }

    pub fn surface_for_managed_window(&self, window: &ManagedWindow) -> Option<WlSurface> {
        match &window.surface {
            WindowSurface::Wayland(w) => Some(w.wl_surface().clone()),
            WindowSurface::X11(w) => w
                .wl_surface()
                .or_else(|| window.cached_wl_surface())
                .or_else(|| self.surface_for_x11(w)),
            WindowSurface::Dummy => None,
        }
    }

    /// Query the X Shape extension bounding region of an X11 window.
    /// Returns `None` if the window is unshaped (single rect covering the whole window)
    /// or if the query is unavailable.
    ///
    /// Shaped windows (e.g. xeyes) never repaint pixels outside their shape. When XWayland
    /// (Composite) reallocates the window pixmap on resize, it copies the old contents, so
    /// pixels outside the shape keep stale data. A real X server hides them via the shape,
    /// so we must clip rendering to the shape region as well.
    pub fn query_x11_shape(
        &self,
        xwindow: &smithay::xwayland::X11Surface,
    ) -> Option<Vec<smithay::utils::Rectangle<i32, smithay::utils::Logical>>> {
        use x11rb::protocol::shape::{ConnectionExt as _, SK};
        let conn = self.x11_shape_conn.as_ref()?;
        let reply = conn
            .shape_get_rectangles(xwindow.window_id(), SK::BOUNDING)
            .ok()?
            .reply()
            .ok()?;
        let rects: Vec<smithay::utils::Rectangle<i32, smithay::utils::Logical>> = reply
            .rectangles
            .iter()
            .map(|r| {
                smithay::utils::Rectangle::new(
                    (r.x as i32, r.y as i32).into(),
                    (r.width as i32, r.height as i32).into(),
                )
            })
            .collect();
        let geo = xwindow.geometry();
        if rects.len() == 1
            && rects[0].loc.x <= 0
            && rects[0].loc.y <= 0
            && rects[0].loc.x + rects[0].size.w >= geo.size.w
            && rects[0].loc.y + rects[0].size.h >= geo.size.h
        {
            return None;
        }
        Some(rects)
    }

    /// Retrieve the corresponding WlSurface for an X11Surface.
    /// Matches by `wl_surface()`, `wl_surface_serial()`, or legacy `wl_surface_id()`.
    /// Falls back to `unassociated_surfaces` only when unambiguous across `x11_windows`.
    pub fn surface_for_x11(&self, xwindow: &smithay::xwayland::X11Surface) -> Option<WlSurface> {
        use smithay::reexports::wayland_server::Resource;

        if let Some(s) = xwindow.wl_surface() {
            return Some(s);
        }
        if let Some(serial) = xwindow.wl_surface_serial() {
            if let Some(s) = self.xwayland_shell_state.surface_for_serial(serial) {
                return Some(s);
            }
        }
        #[allow(deprecated)]
        if let Some(wid) = xwindow.wl_surface_id() {
            if let Some(s) = self
                .unassociated_surfaces
                .iter()
                .rfind(|s| s.id().protocol_id() == wid)
            {
                return Some(s.clone());
            }
        }

        let mut claimed_ids: Vec<u32> = Vec::new();
        let mut unassociated_x11_count = 0usize;
        for w in &self.x11_windows {
            if let Some(s) = w.wl_surface() {
                claimed_ids.push(s.id().protocol_id());
                continue;
            }
            if let Some(serial) = w.wl_surface_serial() {
                if let Some(s) = self.xwayland_shell_state.surface_for_serial(serial) {
                    claimed_ids.push(s.id().protocol_id());
                    continue;
                }
            }
            #[allow(deprecated)]
            if let Some(wid) = w.wl_surface_id() {
                claimed_ids.push(wid);
                if self
                    .unassociated_surfaces
                    .iter()
                    .any(|s| s.id().protocol_id() == wid)
                {
                    continue;
                }
            }
            unassociated_x11_count += 1;
        }

        let unclaimed: Vec<&WlSurface> = self
            .unassociated_surfaces
            .iter()
            .filter(|s| !claimed_ids.contains(&s.id().protocol_id()))
            .collect();

        // Only associate heuristically when there is a single unambiguous pair
        // (or when only one X11 window exists overall on legacy Xwayland).
        if unclaimed.len() == 1 && unassociated_x11_count <= 1 {
            return Some(unclaimed[0].clone());
        }

        if self.x11_windows.len() == 1 {
            return unclaimed
                .last()
                .copied()
                .or_else(|| self.unassociated_surfaces.last())
                .cloned();
        }

        None
    }

    /// Dumps current GUI window and popup state as JSON for automated testing and inspection.
    pub fn dump_state_json(&self) -> String {
        use smithay::reexports::wayland_server::Resource;
        let mut out = String::from("{\n");
        out.push_str(&format!("  \"screen_width\": {},\n", self.width));
        out.push_str(&format!("  \"screen_height\": {},\n", self.height));
        out.push_str(&format!("  \"viewport_x\": {},\n", self.viewport_x));
        out.push_str(&format!("  \"viewport_y\": {},\n", self.viewport_y));
        out.push_str(&format!("  \"viewport_width\": {},\n", self.viewport_width));
        out.push_str(&format!(
            "  \"viewport_height\": {},\n",
            self.viewport_height
        ));

        // Windows
        out.push_str("  \"windows\": [\n");
        for (i, win) in self.wm.windows.iter().enumerate() {
            let kind = match win.surface {
                WindowSurface::Wayland(_) => "wayland",
                WindowSurface::X11(_) => "x11",
                WindowSurface::Dummy => "dummy",
            };
            let content_geo = win.content_geometry();
            let title_escaped = win.title.replace('\\', "\\\\").replace('\"', "\\\"");
            let comma = if i + 1 < self.wm.windows.len() {
                ","
            } else {
                ""
            };
            out.push_str(&format!(
                "    {{\"id\": {}, \"kind\": \"{}\", \"title\": \"{}\", \"active\": {}, \"is_maximized\": {}, \"is_minimized\": {}, \"x\": {}, \"y\": {}, \"width\": {}, \"height\": {}}}{}\n",
                win.id, kind, title_escaped, win.active, win.is_maximized, win.is_minimized, content_geo.loc.x, content_geo.loc.y, content_geo.size.w, content_geo.size.h, comma
            ));
        }
        out.push_str("  ],\n");

        // Popups
        out.push_str("  \"popups\": [\n");
        let mut popup_entries = Vec::new();
        for win in &self.wm.windows {
            if let WindowSurface::Wayland(ref toplevel) = win.surface {
                for (popup, popup_offset) in
                    smithay::desktop::PopupManager::popups_for_surface(toplevel.wl_surface())
                {
                    let popup_x = win.loc.x + popup_offset.x - popup.geometry().loc.x;
                    let popup_y = win.loc.y + popup_offset.y - popup.geometry().loc.y;
                    let geo = popup.geometry();
                    let id = popup.wl_surface().id().protocol_id();
                    let bbox =
                        smithay::desktop::utils::bbox_from_surface_tree(popup.wl_surface(), (0, 0));
                    popup_entries.push(format!(
                        "    {{\"id\": {}, \"parent_window_id\": {}, \"x\": {}, \"y\": {}, \"width\": {}, \"height\": {}, \"buffer_width\": {}, \"buffer_height\": {}}}",
                        id, win.id, popup_x, popup_y, geo.size.w, geo.size.h, bbox.size.w, bbox.size.h
                    ));
                }
            }
        }
        out.push_str(&popup_entries.join(",\n"));
        if !popup_entries.is_empty() {
            out.push('\n');
        }
        out.push_str("  ]\n");

        out.push('}');
        out
    }
}

pub fn send_frames_surface_tree(surface: &WlSurface, time: u32) {
    with_surface_tree_downward(
        surface,
        (),
        |_, _, &()| TraversalAction::DoChildren(()),
        |_surf, states, &()| {
            for callback in states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .frame_callbacks
                .drain(..)
            {
                callback.done(time);
            }
        },
        |_, _, &()| true,
    );
}

/// Returns current `CLOCK_MONOTONIC` duration for `wp_presentation` feedback.
pub fn monotonic_now() -> std::time::Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if rc == 0 && ts.tv_sec >= 0 && ts.tv_nsec >= 0 {
        std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
    } else {
        std::time::Duration::ZERO
    }
}

/// Completes committed `wp_presentation_feedback` callbacks across a surface tree.
pub fn send_presentation_feedback_surface_tree(
    surface: &WlSurface,
    output: &Output,
    clk_id: u32,
    time: std::time::Duration,
    refresh: smithay::wayland::presentation::Refresh,
    seq: u64,
) {
    use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
    use smithay::wayland::presentation::PresentationFeedbackCachedState;

    with_surface_tree_downward(
        surface,
        (),
        |_, _, &()| TraversalAction::DoChildren(()),
        |_surf, states, &()| {
            let mut cached = states.cached_state.get::<PresentationFeedbackCachedState>();
            let callbacks = std::mem::take(&mut cached.current().callbacks);
            for callback in callbacks {
                if callback.clk_id() == clk_id {
                    callback.presented(
                        output,
                        time,
                        refresh,
                        seq,
                        wp_presentation_feedback::Kind::empty(),
                    );
                } else {
                    callback.discarded();
                }
            }
        },
        |_, _, &()| true,
    );
}
