pub mod adaptive;
pub mod bitmap_font;
pub mod decoration;
pub mod env;
pub mod gpu;
mod handlers;
pub mod input;
pub mod profile;
pub mod renderer;
pub mod screenshot;
pub mod state;
pub mod taskbar;
pub mod window;
pub mod window_manager;
pub mod xwayland;

pub use self::adaptive::{AdaptiveConfig, AdaptiveController, AdaptiveDecision, AdaptiveSample};
pub use self::env::{
    ensure_xdg_runtime_dir, free_x11_display_candidates, log_line, setup_signals,
    CAPTURE_REQUESTED, STATE_DUMP_REQUESTED,
};
pub use self::profile::{CompositorMetrics, LatencyHistogram};
pub use self::taskbar::{Taskbar, TaskbarChip, TaskbarPanAction, TaskbarPanControl};

use crate::terminal::winsize::WINCH_RECEIVED;
use std::io::{self, Read};
use std::process::{Child, Command};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay::reexports::{
    wayland_protocols::xdg::shell::server::xdg_toplevel,
    wayland_server::{Display, ListeningSocket},
};

use crate::backend::TerminalBackend;
use crate::error::{Result, TermwayError};
use crate::protocol::{KeyCode, KeyboardParser, SgrMouseParser};
use crate::terminal::{CellSizeQuery, RawModeGuard, SizeReplies, TerminalSize};

use self::env::find_xwayland_binary;
use self::renderer::TermwayRenderer;
use self::state::{
    monotonic_now, send_frames_surface_tree, send_presentation_feedback_surface_tree, ClientState,
    TermwayState,
};
use self::window::WindowSurface;

/// Maximum allowed virtual display width (8K UHD) to prevent excessive framebuffer allocations.
pub const MAX_DISPLAY_WIDTH: u32 = 7680;
/// Maximum allowed virtual display height (8K UHD) to prevent excessive framebuffer allocations.
pub const MAX_DISPLAY_HEIGHT: u32 = 4320;
/// Maximum buffered bytes while waiting for a Bracketed Paste closing sequence (`\x1b[201~`).
const MAX_PASTE_BUFFER_BYTES: usize = 1024 * 1024;

/// Decides when the next render may start.
#[derive(Default)]
pub struct RenderPacer {
    /// When the last frame that changed something was sent.
    last_frame: Option<Instant>,
    /// When the last render that changed nothing ended, and how many came in a row.
    last_idle: Option<Instant>,
    idle_renders: u32,
}

impl RenderPacer {
    /// Minimum time between renders that change nothing: they cost next to nothing, and a client
    /// that commits at every frame callback would otherwise keep a core busy.
    pub const IDLE_INTERVAL: Duration = Duration::from_millis(16);
    /// Tolerance for the jitter of the millisecond poll timer, to avoid polling twice.
    const TOLERANCE: Duration = Duration::from_micros(500);

    pub fn frame_sent(&mut self, now: Instant) {
        self.last_frame = Some(now);
        self.idle_renders = 0;
    }

    /// A render changed nothing. The first in a row does not delay the next one: it is often a
    /// commit of metadata right before the real frame.
    pub fn idle_render(&mut self, now: Instant) {
        self.last_idle = Some(now);
        self.idle_renders += 1;
    }

    /// Time left before the next render may start, zero if it can start now.
    pub fn time_left(&self, now: Instant, frame_duration: Duration) -> Duration {
        let left = |since: Option<Instant>, interval: Duration| {
            since.map_or(Duration::ZERO, |at| {
                interval.saturating_sub(now.saturating_duration_since(at))
            })
        };
        let mut wait = left(self.last_frame, frame_duration);
        if self.idle_renders > 1 {
            wait = wait.max(left(self.last_idle, Self::IDLE_INTERVAL));
        }
        if wait <= Self::TOLERANCE {
            Duration::ZERO
        } else {
            wait
        }
    }
}

/// The frame for a terminal of `requested` size: the pixel size clamped to the cell grid and
/// the display limits, over the image rows `backend` draws (`TerminalBackend::image_rows`),
/// or the frame stops matching the cell grid. `None` when the applied grid and physical
/// pixels, and the cell `backend` draws, all match: a cell change alone is a new frame.
pub fn next_frame_size(
    backend: &TerminalBackend,
    (cols, rows): (u16, u16),
    (physical_width, physical_height): (u32, u32),
    mut requested: TerminalSize,
) -> Option<TerminalSize> {
    // Physical sizes never exceed MAX_DISPLAY_WIDTH / MAX_DISPLAY_HEIGHT: they fit a u16.
    let current = TerminalSize {
        cols,
        rows,
        width_px: physical_width as u16,
        height_px: physical_height as u16,
        ..backend.term_size()
    };
    let max_grid_w = (requested.cols as u32).saturating_mul(requested.cell_width_px as u32);
    if max_grid_w > 0 {
        requested.width_px = ((requested.width_px as u32)
            .min(max_grid_w)
            .clamp(320, MAX_DISPLAY_WIDTH)) as u16;
    }
    let image_rows = backend.image_rows(requested.rows);
    let raw_h = (image_rows as u32).saturating_mul(requested.cell_height_px as u32);
    let height = if backend.is_sixel() {
        raw_h / 6 * 6
    } else {
        raw_h
    };
    requested.height_px = height.clamp(240, MAX_DISPLAY_HEIGHT) as u16;
    (requested != current).then_some(requested)
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub virtual_size: Option<(u32, u32)>,
    pub cell_size: Option<(u16, u16)>,
    pub fps: u32,
    pub scale: f64,
    pub enable_wm: bool,
    /// Keep window alpha up to the terminal (Kitty only; disables partial overlays and JPEG).
    pub transparent: bool,
    pub use_sixel: bool,
    pub use_jpeg: Option<bool>,
    pub jpeg_quality: Option<u8>,
    pub jpeg_subsampling: crate::protocol::JpegSubsampling,
    pub sixel_palette: crate::protocol::SixelPaletteMode,
    pub use_shm: Option<bool>,
    pub kitty_placement_id: Option<bool>,
    pub no_compress: bool,
    pub hud: bool,
    pub adaptive: bool,
    pub profile: bool,
    pub gpu: bool,
    pub gpu_device: Option<String>,
    pub no_splash: bool,
    pub no_host_keyring: bool,
    pub no_osc52: bool,
    pub no_polkit: bool,
    pub pixel_mouse: Option<bool>,
    pub trace: bool,
    pub trace_file: Option<String>,
    pub trace_buffer: Option<usize>,
    pub trace_flush_secs: Option<u64>,
    pub trace_no_input: bool,
    pub command: Vec<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        let fps = std::env::var("TERMWAY_FPS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&f| (1..=240).contains(&f))
            .unwrap_or(30);

        let env_bool = |name: &str| {
            std::env::var(name)
                .map(|v| crate::config::parse_env_bool_flag(&v))
                .unwrap_or(false)
        };
        let trace_file = std::env::var("TERMWAY_TRACE_FILE").ok();
        let trace = env_bool("TERMWAY_TRACE") || trace_file.is_some();
        let trace_buffer = std::env::var("TERMWAY_TRACE_BUFFER")
            .ok()
            .and_then(|s| crate::trace::parse_buffer_capacity(&s));
        let trace_flush_secs = std::env::var("TERMWAY_TRACE_FLUSH_SECS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok());
        let trace_no_input = env_bool("TERMWAY_TRACE_NO_INPUT");
        let no_host_keyring = env_bool("TERMWAY_NO_HOST_KEYRING");
        let no_osc52 = env_bool("TERMWAY_NO_OSC52");
        let no_polkit = env_bool("TERMWAY_NO_POLKIT");
        let adaptive = env_bool("TERMWAY_ADAPTIVE");
        let no_compress = env_bool("TERMWAY_NO_COMPRESS");
        let profile = env_bool("TERMWAY_PROFILE");
        let jpeg_subsampling = std::env::var("TERMWAY_JPEG_SUBSAMPLING")
            .ok()
            .and_then(|v| crate::protocol::JpegSubsampling::from_str_opt(&v))
            .unwrap_or_default();
        let sixel_palette = std::env::var("TERMWAY_SIXEL_PALETTE")
            .ok()
            .and_then(|v| crate::protocol::SixelPaletteMode::from_str_opt(&v))
            .unwrap_or_default();
        let virtual_size = std::env::var("TERMWAY_VIRTUAL_SIZE")
            .ok()
            .and_then(|v| crate::config::parse_virtual_size_str(&v));
        let gpu = env_bool("TERMWAY_GPU");
        let gpu_device = std::env::var("TERMWAY_GPU_DEVICE")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Self {
            width: None,
            height: None,
            virtual_size,
            cell_size: None,
            fps,
            scale: 1.0,
            enable_wm: true,
            transparent: false,
            use_sixel: false,
            use_jpeg: None,
            jpeg_quality: None,
            jpeg_subsampling,
            sixel_palette,
            use_shm: None,
            kitty_placement_id: None,
            no_compress,
            hud: false,
            adaptive,
            profile,
            gpu,
            gpu_device,
            no_splash: false,
            no_host_keyring,
            no_osc52,
            no_polkit,
            pixel_mouse: None,
            trace,
            trace_file,
            trace_buffer,
            trace_flush_secs,
            trace_no_input,
            command: Vec::new(),
        }
    }
}

pub struct TermwayCompositor {
    display: Display<TermwayState>,
    listener: ListeningSocket,
    state: TermwayState,
    renderer: TermwayRenderer,
    backend: TerminalBackend,
    socket_name: String,
    x11_display: Option<String>,
    // ターミナルのセル数（マウス座標変換に使用）
    term_cols: u16,
    term_rows: u16,
    taskbar: Taskbar,
    input_buffer: Vec<u8>,
    pending_command: Option<Vec<String>>,
    client_child: Option<Child>,
    client_log_file: Option<tempfile::NamedTempFile>,
    has_opened_windows: bool,
    spawn_time: Option<std::time::Instant>,
    xwayland_source: Option<smithay::xwayland::XWayland>,
    _xwayland_client: Option<smithay::reexports::wayland_server::Client>,
    xauthority_path: Option<std::path::PathBuf>,
    x11_auth_cookie: Option<[u8; 16]>,
    runtime_dir: std::path::PathBuf,
    pending_test_capture: bool,
    pending_test_state: bool,
    test_state_file: Option<String>,
    session: crate::session::SessionManager,
    no_polkit: bool,
    cell_query: CellSizeQuery,
    wrap_dir: Option<tempfile::TempDir>,
    damage_tracker: crate::display::DamageTracker,
    /// `TERMWAY_RENDER=full`: redraw and scan the whole screen at every frame.
    full_redraw: bool,
    prev_taskbar: Option<String>,
    target_frame_duration: std::time::Duration,
    adaptive: Option<AdaptiveController>,
    last_adaptive_eval: std::time::Instant,
    prev_adaptive_stall_us: u64,
    prev_adaptive_idle_us: u64,
    prev_adaptive_dropped: u64,
    profile_enabled: bool,
    metrics: CompositorMetrics,
    trace_file: Option<String>,
    trace_flush_secs: u64,
    last_trace_flush: Option<std::time::Instant>,
}

impl TermwayCompositor {
    pub fn new(config: EngineConfig) -> Result<Self> {
        setup_signals();

        // Single-threaded initialization phase: establish XDG_RUNTIME_DIR, cache log path,
        // and snapshot one-shot test hooks before spawning any background threads.
        Self::ensure_xdg_runtime_dir();
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
        let runtime_dir_path = std::path::PathBuf::from(&runtime_dir);
        env::init_log_path(&runtime_dir_path);
        let pending_test_capture = std::env::var("TERMWAY_TEST_CAPTURE_NOW")
            .map(|v| crate::config::parse_env_bool_flag(&v))
            .unwrap_or(false);
        let pending_test_state = std::env::var("TERMWAY_TEST_STATE_NOW")
            .map(|v| crate::config::parse_env_bool_flag(&v))
            .unwrap_or(false);
        let test_state_file = std::env::var("TERMWAY_TEST_STATE_FILE").ok();

        // Trust resolved EngineConfig fields (ADR-0008 SSOT; avoids TERMWAY_*=0 bugs).
        let trace_enabled = config.trace || config.trace_file.is_some();
        let input_enabled = !config.trace_no_input;
        let buffer_cap = config.trace_buffer.unwrap_or(65536);
        let trace_file = config.trace_file.clone().or_else(|| {
            if trace_enabled {
                Some(crate::trace::writer::default_trace_file_path())
            } else {
                None
            }
        });
        let trace_flush_secs = config.trace_flush_secs.unwrap_or(0);

        crate::trace::set_trace_file_path(trace_file.clone());
        crate::trace::init(trace_enabled, input_enabled, buffer_cap);
        let mut term_size =
            TerminalSize::query().unwrap_or_else(|_| TerminalSize::fallback(80, 24));
        let cell_size_forced = config.cell_size.is_some();
        if let Some((cw, ch)) = config.cell_size {
            term_size.cell_width_px = cw;
            term_size.cell_height_px = ch;
            term_size.width_px = term_size.cols * cw;
            term_size.height_px = term_size.rows * ch;
        }
        let max_grid_w = term_size.cols as u32 * term_size.cell_width_px as u32;
        let effective_w = if max_grid_w > 0 {
            (term_size.width_px as u32).min(max_grid_w)
        } else {
            term_size.width_px as u32
        };
        let width = config
            .width
            .unwrap_or(effective_w)
            .clamp(320, MAX_DISPLAY_WIDTH);
        // The bottom row is kept for the taskbar (and, with Sixel, to avoid scrolling);
        // without the WM and with Kitty graphics (C=1, cursor never moves) it is usable too.
        let reserve_bottom_row =
            config.enable_wm || config.use_sixel || config.virtual_size.is_some();
        let avail_rows =
            crate::backend::terminal::compute_image_rows(term_size.rows, reserve_bottom_row);
        let raw_h = avail_rows as u32 * term_size.cell_height_px as u32;
        let height = if let Some(h) = config.height {
            h.clamp(240, MAX_DISPLAY_HEIGHT)
        } else if config.use_sixel {
            // Sixel 出力時は最下行（ステータス表示行）を空け、高さを 6 の倍数に切り捨てて端末スクロールを完全に防止
            (raw_h / 6 * 6).clamp(240, MAX_DISPLAY_HEIGHT)
        } else {
            // Kitty 出力時も最下行（タスクバー・ステータス表示行）を空けてウィンドウとの重なりを防止
            raw_h.clamp(240, MAX_DISPLAY_HEIGHT)
        };

        let enable_host_keyring = !config.no_host_keyring;

        let display = Display::new()?;
        let dh = display.handle();

        // 1. Create Wayland listening socket (never touch wayland-0 or active sockets)
        let (listener, socket_name) = {
            let mut id = 1;
            loop {
                let name = format!("wayland-{}", id);
                if !runtime_dir.is_empty() {
                    let sock_path = std::path::Path::new(&runtime_dir).join(&name);
                    if let Ok(meta) = std::fs::symlink_metadata(&sock_path) {
                        if meta.file_type().is_symlink()
                            || std::os::unix::net::UnixStream::connect(&sock_path).is_ok()
                        {
                            id += 1;
                            if id > 32 {
                                return Err(TermwayError::NoFreeWaylandSocket);
                            }
                            continue;
                        }
                    }
                }
                if let Ok(socket) = ListeningSocket::bind(&name) {
                    break (socket, name);
                }
                id += 1;
                if id > 32 {
                    return Err(TermwayError::NoFreeWaylandSocket);
                }
            }
        };

        log_line("[termway] Headless Wayland Compositor (Smithay)");
        log_line(format!("[termway] Socket: WAYLAND_DISPLAY={}", socket_name));
        log_line(format!(
            "[termway] Resolution: {}x{} (@{:.2}x)",
            width, height, config.scale
        ));

        // 2. Initialize Compositor State
        let pixel_mouse = config
            .pixel_mouse
            .unwrap_or_else(crate::terminal::query_pixel_mouse_support);
        let mut state =
            TermwayState::with_scale(&dh, width, height, config.enable_wm, config.scale);
        state.pixel_mouse = pixel_mouse;
        state.enable_osc52 = !config.no_osc52;
        if config.gpu {
            let gpu_msg = state.enable_gpu(config.gpu_device.as_deref());
            log_line(format!("[termway] GPU/dmabuf: {}", gpu_msg));
        }
        if pixel_mouse {
            log_line("[termway] Mouse tracking: SGR-Pixels (DECSET 1016h) enabled");
        } else {
            log_line("[termway] Mouse tracking: SGR extended cell mode (DECSET 1006h)");
        }
        let refresh_mhz = (config.fps.clamp(1, 240) * 1000) as i32;
        let mode = smithay::output::Mode {
            size: (width as i32, height as i32).into(),
            refresh: refresh_mhz,
        };
        state
            .output
            .change_current_state(Some(mode), None, None, None);
        state.output.set_preferred(mode);
        if let Some((vw, vh)) = config.virtual_size {
            state.set_virtual_size(vw, vh);
            log_line(format!(
                "[termway] Virtual desktop: {}x{} logical px (viewport {}x{})",
                state.width, state.height, state.viewport_width, state.viewport_height
            ));
        }

        // Sixel has no alpha channel, so transparency only applies to Kitty (main.rs warns).
        let transparent = config.transparent && !config.use_sixel;

        // 3. Check writability of /tmp/.X11-unix and start XWayland strictly BEFORE spawning
        // SessionManager's secret bridge or TerminalBackend's encode/write threads so temporary
        // PATH adjustments execute while single-threaded (no environ data race / UB).
        crate::session::check_x11_unix_writability()?;

        // Try starting XWayland for legacy X11 compatibility with per-session Xauthority auth.
        // Workaround for environments where WAYLAND_SOCKET FD gets closed (e.g. by security wrappers):
        // We create a wrapper script that unsets WAYLAND_SOCKET, uses WAYLAND_DISPLAY instead,
        // and enforces MIT-MAGIC-COOKIE-1 authentication via `-auth` (never `-ac`).
        let mut wrap_dir_guard = None;
        let mut saved_path: Option<Option<String>> = None;
        let mut xauthority_path: Option<std::path::PathBuf> = None;
        let mut x11_auth_cookie: Option<[u8; 16]> = None;
        if let Some(xwayland_real) = find_xwayland_binary() {
            let wrap_parent = (!runtime_dir.is_empty() && runtime_dir_path.is_dir())
                .then_some(runtime_dir_path.as_path());
            let temp_res = match wrap_parent {
                Some(dir) => tempfile::Builder::new()
                    .prefix("termway_wrap_")
                    .tempdir_in(dir),
                None => tempfile::Builder::new().prefix("termway_wrap_").tempdir(),
            };
            if let Ok(temp_dir) = temp_res {
                match env::generate_xauth_cookie() {
                    Ok(cookie) => {
                        let xauth_file = temp_dir.path().join("Xauthority");
                        let shell_q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
                        let wrapper_path = temp_dir.path().join("Xwayland");
                        let wrapper_script = format!(
                            "#!/bin/bash\nunset WAYLAND_SOCKET\nexport WAYLAND_DISPLAY={}\nARGS=()\nfor arg in \"$@\"; do\n    if [ \"$arg\" != \"-terminate\" ]; then\n        ARGS+=(\"$arg\")\n    fi\ndone\nexec {} \"${{ARGS[@]}}\" -auth {}\n",
                            shell_q(&socket_name),
                            shell_q(&xwayland_real.to_string_lossy()),
                            shell_q(&xauth_file.to_string_lossy())
                        );
                        if std::fs::write(&wrapper_path, wrapper_script).is_ok() {
                            let _ = std::fs::set_permissions(
                                &wrapper_path,
                                std::os::unix::fs::PermissionsExt::from_mode(0o700),
                            );
                            let prev_path = std::env::var("PATH").ok();
                            let new_path = match &prev_path {
                                Some(p) if !p.is_empty() => {
                                    format!("{}:{}", temp_dir.path().display(), p)
                                }
                                _ => temp_dir.path().display().to_string(),
                            };
                            std::env::set_var("PATH", new_path);
                            saved_path = Some(prev_path);
                            xauthority_path = Some(xauth_file);
                            x11_auth_cookie = Some(cookie);
                            wrap_dir_guard = Some(temp_dir);
                        }
                    }
                    Err(e) => {
                        log_line(format!(
                            "[termway] Failed to generate Xauthority cookie: {}; skipping XWayland.",
                            e
                        ));
                    }
                }
            }
        }

        let mut state = state;
        // Allocate an X11 display number >= 10 and verify neither the lockfile nor the socket
        // exists on disk. Passing `None` to Smithay starts at `:0` and only checks `/tmp/.X0-lock`,
        // which on WSL2 (WSLg) unlinks `/tmp/.X11-unix/X0` because WSLg's lockfile lives in the
        // system container rather than the distro's `/tmp`.
        let mut xwayland_res = Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            "No free X11 display slot in 10..=64",
        ));
        if xauthority_path.is_some() {
            for disp_candidate in Self::free_x11_display_candidates() {
                if let (Some(ref xauth_file), Some(cookie)) = (&xauthority_path, x11_auth_cookie) {
                    if let Err(e) = env::write_xauthority_file(xauth_file, disp_candidate, &cookie)
                    {
                        xwayland_res = Err(e);
                        break;
                    }
                }
                match smithay::xwayland::XWayland::spawn(
                    &dh,
                    Some(disp_candidate),
                    std::iter::empty::<(std::ffi::OsString, std::ffi::OsString)>(),
                    true,
                    std::process::Stdio::null(),
                    std::process::Stdio::null(),
                    |_| (),
                ) {
                    Ok(res) => {
                        xwayland_res = Ok(res);
                        break;
                    }
                    Err(e) => {
                        xwayland_res = Err(e);
                    }
                }
            }
        } else {
            xwayland_res = Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Xauthority setup unavailable",
            ));
        }

        if let Some(prev_path) = saved_path {
            match prev_path {
                Some(p) => std::env::set_var("PATH", p),
                None => std::env::remove_var("PATH"),
            }
        }

        let (xwayland, x11_display) = match xwayland_res {
            Ok((xwayland, client)) => {
                let disp_num = xwayland.display_number();
                let disp_str = format!(":{}", disp_num);
                log_line(format!(
                    "[termway] XWayland initialized on DISPLAY={} (Xauthority enabled)",
                    disp_str
                ));
                (Some((xwayland, client)), Some(disp_str))
            }
            Err(e) => {
                log_line(format!("[termway] XWayland not available: {}.", e));
                state.xwayland_error = Some(format!("XWayland server could not be started: {}", e));
                xauthority_path = None;
                x11_auth_cookie = None;
                (None, None)
            }
        };

        // 4. Initialize D-Bus session manager & secret bridge (all env setup finishes before relay threads).
        let session = crate::session::SessionManager::with_options(enable_host_keyring);

        // 5. Initialize Pixman Offscreen Renderer
        let mut renderer = TermwayRenderer::new(width, height)?;
        renderer.set_transparent(transparent);

        // 6. Initialize Terminal Output Backend (spawns encode/write threads LAST).
        // JPEG (f=101) has no alpha channel: in transparent mode a JPEG request is dropped before
        // the transfer-mode chain, so SHM / --no-compress / zlib keep their usual precedence.
        let jpeg_request = if transparent {
            Some(false)
        } else {
            config.use_jpeg
        };
        let (use_jpeg, jpeg_quality, use_shm, no_compress) = if config.use_sixel {
            (false, 75, false, false)
        } else {
            let q = config.jpeg_quality.map(|v| v.clamp(1, 100)).unwrap_or(75);
            if jpeg_request == Some(true) {
                (true, q, false, false)
            } else if config.use_shm == Some(true) {
                (false, q, true, false)
            } else if config.no_compress {
                (false, q, false, true)
            } else if config.use_shm.is_none() && crate::terminal::query::query_kitty_shm_support()
            {
                (false, q, true, false)
            } else {
                let j = jpeg_request.unwrap_or_else(crate::terminal::query_kitty_jpeg_support);
                (j, q, false, false)
            }
        };
        let mut backend = TerminalBackend::new(term_size, config.use_sixel, use_jpeg, jpeg_quality);
        state.terminal_control = Some(backend.control_sender());
        backend.set_kitty_shm(use_shm);
        backend.set_kitty_no_compress(no_compress);
        backend.set_kitty_transparent(transparent);
        if !config.use_sixel {
            let (placement_id, forced) = match config.kitty_placement_id {
                Some(v) => (v, true),
                None => (crate::terminal::query::query_kitty_placement_id(), false),
            };
            backend.set_kitty_placement_id(placement_id);
            if !placement_id {
                log_line(if forced {
                    "[termway] Kitty placement id: omitted (forced)"
                } else {
                    "[termway] Kitty placement id: omitted (WezTerm)"
                });
            }
        }
        backend.set_jpeg_subsampling(config.jpeg_subsampling);
        backend.set_sixel_palette_mode(config.sixel_palette);
        backend.reserve_bottom_row = reserve_bottom_row;
        if config.hud {
            backend.set_hud_enabled(true);
        }
        if config.adaptive {
            backend.set_adaptive_enabled(true);
        }
        let adaptive = if config.adaptive {
            Some(AdaptiveController::new(AdaptiveConfig::new(
                config.fps,
                jpeg_quality,
            )))
        } else {
            None
        };

        // 6. We will spawn the child process inside `run()` to avoid blocking the Wayland event loop.
        let pending_command = if !config.command.is_empty() {
            Some(config.command.clone())
        } else {
            None
        };

        state.show_splash = !config.no_splash;
        let proto_name = if config.use_sixel {
            "SIXEL"
        } else if use_jpeg {
            "KITTY-JPEG"
        } else {
            "KITTY-ZLIB"
        };
        let x11_str = x11_display.as_deref().unwrap_or("off");
        state.splash_info = format!(
            "{} | {} | X11{} | {}x{}",
            proto_name, socket_name, x11_str, width, height
        );
        state.splash_command = if let Some(first) = config.command.first() {
            if first == "python3" && config.command.len() > 2 {
                String::from("termway-demo")
            } else {
                std::path::Path::new(first)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(first)
                    .to_string()
            }
        } else {
            String::from("gui-session")
        };

        let (xwayland_source, _xwayland_client) = match xwayland {
            Some((source, client)) => (Some(source), Some(client)),
            None => (None, None),
        };

        let damage_tracker = crate::display::DamageTracker::new(
            renderer.width(),
            renderer.height(),
            crate::display::TILE_SIZE,
        );
        let full_redraw =
            std::env::var("TERMWAY_RENDER").is_ok_and(|v| v.trim().eq_ignore_ascii_case("full"));
        Ok(Self {
            display,
            listener,
            state,
            renderer,
            backend,
            client_child: None,
            client_log_file: None,
            has_opened_windows: false,
            spawn_time: None,
            pending_command,
            xwayland_source,
            _xwayland_client,
            xauthority_path,
            x11_auth_cookie,
            runtime_dir: runtime_dir_path,
            pending_test_capture,
            pending_test_state,
            test_state_file,
            socket_name,
            x11_display,
            session,
            no_polkit: config.no_polkit,
            cell_query: CellSizeQuery::new(cell_size_forced),
            wrap_dir: wrap_dir_guard,
            term_cols: term_size.cols.max(1),
            term_rows: term_size.rows.max(1),
            taskbar: Taskbar::new(),
            input_buffer: Vec::with_capacity(1024),
            damage_tracker,
            full_redraw,
            prev_taskbar: None,
            target_frame_duration: std::time::Duration::from_nanos(
                1_000_000_000 / (config.fps.clamp(1, 240) as u64),
            ),
            adaptive,
            last_adaptive_eval: std::time::Instant::now(),
            prev_adaptive_stall_us: 0,
            prev_adaptive_idle_us: 0,
            prev_adaptive_dropped: 0,
            profile_enabled: config.profile,
            metrics: CompositorMetrics::new(),
            trace_file,
            trace_flush_secs,
            last_trace_flush: None,
        })
    }

    pub fn socket_name(&self) -> &str {
        &self.socket_name
    }

    pub fn x11_display(&self) -> Option<&str> {
        self.x11_display.as_deref()
    }

    pub fn run(&mut self) -> Result<()> {
        // Raw mode guard ensures terminal is restored upon exit
        let _guard = RawModeGuard::enter_with_options(self.state.pixel_mouse)?;
        self.cell_query.open_startup(std::time::Instant::now());

        let mut chunk = [0u8; 512];
        let stdin = io::stdin();
        // EOF on a TTY means the terminal is gone; on a pipe or /dev/null (non-TTY capture) it only
        // means there is no more input, so stdin is dropped from the poll set instead.
        let stdin_is_tty = io::IsTerminal::is_terminal(&stdin);
        let mut stdin_closed = false;

        let mut event_loop = smithay::reexports::calloop::EventLoop::<TermwayState>::try_new()?;
        let loop_handle = event_loop.handle();

        struct CalloopTokenGuard<'a, D> {
            handle: smithay::reexports::calloop::LoopHandle<'a, D>,
            token: Option<smithay::reexports::calloop::RegistrationToken>,
        }
        impl<'a, D> Drop for CalloopTokenGuard<'a, D> {
            fn drop(&mut self) {
                if let Some(token) = self.token.take() {
                    self.handle.remove(token);
                }
            }
        }

        let mut _xwayland_token_guard = CalloopTokenGuard {
            handle: loop_handle.clone(),
            token: None,
        };

        if let (Some(xwayland), Some(client)) =
            (self.xwayland_source.take(), self._xwayland_client.clone())
        {
            let handle = loop_handle.clone();
            let auth_cookie = self.x11_auth_cookie;
            if let Ok(token) =
                loop_handle.insert_source(xwayland, move |event, _, state| match event {
                    smithay::xwayland::XWaylandEvent::Ready {
                        x11_socket,
                        display_number,
                    } => {
                        let disp_str = format!(":{}", display_number);
                        log_line(format!(
                            "[termway] XWayland ready on {}, starting XWM...",
                            disp_str
                        ));
                        if let Ok(wm) = smithay::xwayland::xwm::X11Wm::start_wm(
                            handle.clone(),
                            x11_socket,
                            client.clone(),
                        ) {
                            state.xwm = Some(wm);
                            state.xwayland_ready = true;
                            log_line("[termway] XWM started successfully.");
                            match connect_x11_with_cookie(display_number, auth_cookie) {
                                Ok(conn) => state.x11_shape_conn = Some(conn),
                                Err(e) => log_line(format!(
                                    "[termway] X11 shape connection failed: {}",
                                    e
                                )),
                            }
                        } else {
                            state.xwayland_ready = true;
                            log_line("[termway] Failed to start XWM.");
                        }
                    }
                    smithay::xwayland::XWaylandEvent::Error => {
                        state.xwayland_ready = false;
                        state.xwayland_error = Some(
                            "XWayland failed to start (check permissions on /tmp/.X11-unix)"
                                .to_string(),
                        );
                        log_line("[termway] XWayland encountered an error.");
                    }
                })
            {
                _xwayland_token_guard.token = Some(token);
            }
        } else {
            self.state.xwayland_ready = true;
        }

        let mut loop_count = 0;
        let mut polkit_started_at: Option<std::time::Instant> = None;
        let mut all_windows_closed_time: Option<std::time::Instant> = None;
        let mut pacer = RenderPacer::default();
        while self.state.running {
            if self::env::EXIT_REQUESTED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                self.backend.cancel_writes();
                log_line("[termway] Exit requested via signal, terminating main loop.");
                break;
            }
            loop_count += 1;

            // Dispatch calloop (processes XWM and other registered sources) with 0 timeout
            let _ = event_loop.dispatch(Some(std::time::Duration::ZERO), &mut self.state);

            if WINCH_RECEIVED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                crate::trace::instant(
                    crate::trace::ThreadRole::Main,
                    crate::trace::EventId::Sigwinch,
                    crate::trace::now_us(),
                    0,
                    0,
                    0,
                    0,
                );
                if let Ok(new_size) = TerminalSize::query() {
                    self.apply_terminal_size(crate::terminal::size_after_winch(
                        new_size,
                        self.backend.term_size(),
                        self.cell_query.cell_known(),
                    ));
                    // A font change keeps the grid only by chance: ask the terminal again.
                    self.cell_query.on_winch(std::time::Instant::now());
                }
            }
            // The write thread drains the control queue between two frames, so the query
            // never lands inside a kitty APC and the main loop never waits on stdout.
            if self.cell_query.poll(std::time::Instant::now()) {
                self.backend
                    .control_sender()
                    .send(crate::terminal::CELL_SIZE_QUERY.to_vec());
            }

            if let Some(ref err) = self.state.xwayland_error {
                return Err(TermwayError::XWayland(err.clone()));
            }

            // Spawn pending command after Wayland globals are advertised and XWayland (if present) is ready
            let xwayland_is_ready = self.state.xwayland_ready || self.x11_display.is_none();
            if loop_count >= 5 && xwayland_is_ready {
                // Start Polkit Authentication Agent once Wayland and XWayland are fully ready
                if !self.no_polkit && !self.session.is_polkit_initialized() {
                    self.session.update_activation_environment_with_xauth(
                        Some(&self.socket_name),
                        self.x11_display.as_deref(),
                        self.xauthority_path.as_deref(),
                    );
                    self.session.start_polkit_with_xauth(
                        Some(&self.socket_name),
                        self.x11_display.as_deref(),
                        self.xauthority_path.as_deref(),
                    );
                    // Do not sleep on the compositor thread: Wayland-native Polkit agents need the
                    // event loop running to complete `wl_display_roundtrip()` and register with polkitd.
                    if self.session.is_polkit_running() {
                        polkit_started_at = Some(std::time::Instant::now());
                    }
                }

                let polkit_ready = match polkit_started_at {
                    Some(started) => started.elapsed() >= std::time::Duration::from_millis(500),
                    None => true,
                };
                if polkit_ready {
                    if let Some(cmd_args) = self.pending_command.take() {
                        let mut cmd = Command::new(&cmd_args[0]);
                        if cmd_args.len() > 1 {
                            cmd.args(&cmd_args[1..]);
                        }
                        if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
                            cmd.env("XDG_RUNTIME_DIR", runtime_dir);
                        }
                        cmd.env("WAYLAND_DISPLAY", &self.socket_name);
                        cmd.env("GDK_BACKEND", "wayland,x11");
                        cmd.env("QT_QPA_PLATFORM", "wayland;xcb");
                        cmd.env("CLUTTER_BACKEND", "wayland");
                        cmd.env("SDL_VIDEODRIVER", "wayland,x11");
                        cmd.env("MOZ_ENABLE_WAYLAND", "1");
                        cmd.env_remove("GTK_IM_MODULE");
                        cmd.env_remove("QT_IM_MODULE");
                        cmd.env_remove("SDL_IM_MODULE");
                        cmd.env_remove("XMODIFIERS");
                        if self.state.enable_wm {
                            cmd.env("GTK_CSD", "0");
                            cmd.env("QT_WAYLAND_DISABLE_WINDOWDECORATION", "1");
                        }
                        if let Some(ref disp) = self.x11_display {
                            cmd.env("DISPLAY", disp);
                            if let Some(ref xauth) = self.xauthority_path {
                                cmd.env("XAUTHORITY", xauth);
                            }
                        } else {
                            cmd.env_remove("DISPLAY");
                            cmd.env_remove("XAUTHORITY");
                        }
                        if let Some(dbus) = self.session.dbus_address_for_client(&cmd_args[0]) {
                            cmd.env("DBUS_SESSION_BUS_ADDRESS", dbus);
                        }
                        let log_temp = tempfile::Builder::new()
                            .prefix("termway_client_")
                            .suffix(".log")
                            .tempfile()
                            .ok();
                        if let Some(ref file) = log_temp {
                            if let Ok(out_file) = file.reopen() {
                                if let Ok(err_file) = out_file.try_clone() {
                                    cmd.stdout(out_file);
                                    cmd.stderr(err_file);
                                }
                            }
                        }
                        self.client_log_file = log_temp;
                        match cmd.spawn() {
                            Ok(child) => {
                                log_line(format!("[termway] Spawned client: {:?}", cmd_args));
                                self.client_child = Some(child);
                                self.spawn_time = Some(std::time::Instant::now());
                            }
                            Err(e) => {
                                log_line(format!(
                                    "[termway] Failed to spawn client {:?}: {}",
                                    cmd_args, e
                                ));
                                return Err(TermwayError::ClientSpawn {
                                    command: cmd_args[0].clone(),
                                    source: e,
                                });
                            }
                        }
                    }
                }
            }

            // Clean up destroyed windows/surfaces
            let prev_count = self.state.wm.windows.len();
            self.state.wm.windows.retain(|w| match &w.surface {
                WindowSurface::Wayland(t) => {
                    t.alive()
                        && smithay::reexports::wayland_server::Resource::is_alive(t.wl_surface())
                }
                WindowSurface::X11(x) => x.alive(),
                WindowSurface::Dummy => true,
            });
            if self.state.wm.windows.len() != prev_count {
                if let Some(top) = self.state.wm.windows.last_mut() {
                    top.active = true;
                }
                self.state.dirty = true;
            }

            let polkit_pid = self.session.polkit_pid();
            let is_x11_polkit = |xwin: &smithay::xwayland::xwm::X11Surface| -> bool {
                if let (Some(ppid), Some(wpid)) = (polkit_pid, xwin.pid()) {
                    if ppid == wpid {
                        return true;
                    }
                }
                let title = xwin.title().to_lowercase();
                let class = xwin.class().to_lowercase();
                title.contains("authentication")
                    || title.contains("polkit")
                    || class.contains("polkit")
                    || class.contains("policykit")
            };

            let is_unmanaged_real_x11 = |w: &smithay::xwayland::X11Surface| -> bool {
                let is_managed = self
                    .state
                    .wm
                    .windows
                    .iter()
                    .any(|mw| matches!(&mw.surface, WindowSurface::X11(x) if x == w));
                let geo = w.geometry();
                !is_managed && geo.size.w > 1 && geo.size.h > 1
            };

            let active_window_count = self.state.wm.windows.len()
                + self
                    .state
                    .x11_windows
                    .iter()
                    .filter(|w| is_unmanaged_real_x11(w))
                    .count();

            let client_window_count = self
                .state
                .wm
                .windows
                .iter()
                .filter(|w| {
                    if w.is_polkit(polkit_pid) {
                        return false;
                    }
                    // Also match Wayland Polkit windows by client PID so localized titles
                    // (e.g. "認証") are never miscounted as the main client window.
                    if let (Some(ppid), WindowSurface::Wayland(t)) = (polkit_pid, &w.surface) {
                        use smithay::reexports::wayland_server::Resource;
                        let is_polkit_wl = self
                            .state
                            .dh
                            .get_client(t.wl_surface().id())
                            .ok()
                            .and_then(|c| c.get_credentials(&self.state.dh).ok())
                            .is_some_and(|cred| cred.pid as u32 == ppid);
                        if is_polkit_wl {
                            return false;
                        }
                    }
                    true
                })
                .count()
                + self
                    .state
                    .x11_windows
                    .iter()
                    .filter(|w| !is_x11_polkit(w) && is_unmanaged_real_x11(w))
                    .count();

            if client_window_count > 0 {
                self.has_opened_windows = true;
            }

            // Check if client child process is still running
            let is_child_alive = self
                .client_child
                .as_mut()
                .map(|c| matches!(c.try_wait(), Ok(None)))
                .unwrap_or(false);

            // A. Check exit condition based on window lifecycle
            if self.has_opened_windows {
                if active_window_count == 0 {
                    if is_child_alive {
                        // While the child process is still running, do not exit immediately on 0 windows;
                        // wait up to 3 seconds grace period in case a new window is about to open (e.g. after dialog or splash).
                        if let Some(t) = all_windows_closed_time {
                            if t.elapsed() > std::time::Duration::from_millis(3000) {
                                log_line("[termway] All windows closed and grace period expired while client running, exiting compositor.");
                                break;
                            }
                        } else {
                            all_windows_closed_time = Some(std::time::Instant::now());
                        }
                    } else {
                        // Client child has finished and all windows are closed
                        log_line(
                            "[termway] All windows closed and client exited, exiting compositor.",
                        );
                        break;
                    }
                } else {
                    all_windows_closed_time = None;
                }
            } else if let Some(ref mut child) = self.client_child {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if !status.success() {
                            let err_msg = self
                                .client_log_file
                                .as_ref()
                                .and_then(|f| std::fs::read_to_string(f.path()).ok())
                                .unwrap_or_default();
                            let preview = err_msg.lines().take(5).collect::<Vec<_>>().join("\n  ");
                            log_line(format!(
                                "[termway] Client process exited with error ({:?}) before opening any window: {}",
                                status,
                                if preview.is_empty() { "(no output)" } else { &preview }
                            ));
                            let mut msg = if preview.is_empty() {
                                format!("Client process exited with error ({}) before opening any window.", status)
                            } else {
                                format!("Client process exited with error ({}) before opening any window:\n  {}", status, preview)
                            };
                            if !self.session.is_polkit_running() {
                                msg.push_str(
                                    "\n\nHint: If this application requires administrative/root privileges (e.g. gparted, pkexec),\n\
                                           no Polkit authentication agent was found in the environment.\n\
                                           To display authentication password dialogs in Termway, install an agent via:\n\
                                               sudo apt install -y policykit-1-gnome (or lxpolkit, mate-polkit)\n\
                                           Alternatively, run directly with:\n\
                                               sudo termway -- <command>"
                                );
                            }
                            return Err(TermwayError::ClientFailed(msg));
                        }
                        // If client exited with success (e.g. gvim fork or gnome-terminal launcher), wait up to 6s grace period for window to appear
                        if let Some(st) = self.spawn_time {
                            if st.elapsed() > std::time::Duration::from_secs(6) {
                                log_line("[termway] Client exited and grace period expired with no window opened.");
                                let err_msg = self
                                    .client_log_file
                                    .as_ref()
                                    .and_then(|f| std::fs::read_to_string(f.path()).ok())
                                    .unwrap_or_default();
                                let preview =
                                    err_msg.lines().take(5).collect::<Vec<_>>().join("\n  ");
                                let mut msg = if preview.is_empty() {
                                    "Client process exited and grace period expired with no window opened.".to_string()
                                } else {
                                    format!(
                                        "Client process exited and no window was opened:\n  {}",
                                        preview
                                    )
                                };
                                if !self.session.is_polkit_running() {
                                    msg.push_str(
                                        "\n\nHint: If this application requires administrative/root privileges (e.g. gparted, pkexec),\n\
                                               no Polkit authentication agent was found in the environment.\n\
                                               To display authentication password dialogs in Termway, install an agent via:\n\
                                                   sudo apt install -y policykit-1-gnome (or lxpolkit, mate-polkit)\n\
                                               Alternatively, run directly with:\n\
                                                   sudo termway -- <command>"
                                    );
                                }
                                return Err(TermwayError::ClientFailed(msg));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        return Err(TermwayError::ClientFailed(format!(
                            "Error waiting for client process: {}",
                            e
                        )))
                    }
                }
            }

            // B. Accept new Wayland clients
            while let Ok(Some(stream)) = self.listener.accept() {
                let _ = self
                    .display
                    .handle()
                    .insert_client(stream, Arc::new(ClientState::default()));
            }

            // C. Unified polling: terminal stdin, Wayland listener, Wayland client display FD, and calloop event loop
            let mut poll_fds = [
                nix::poll::PollFd::new(
                    std::os::fd::AsFd::as_fd(&stdin),
                    nix::poll::PollFlags::POLLIN,
                ),
                nix::poll::PollFd::new(
                    std::os::fd::AsFd::as_fd(&self.listener),
                    nix::poll::PollFlags::POLLIN,
                ),
                nix::poll::PollFd::new(
                    self.display.backend().poll_fd(),
                    nix::poll::PollFlags::POLLIN,
                ),
                nix::poll::PollFd::new(
                    std::os::fd::AsFd::as_fd(&event_loop),
                    nix::poll::PollFlags::POLLIN,
                ),
            ];

            // While splash screen is displayed, trigger dirty for animated spinner/pulse
            if self.state.show_splash {
                if self.state.start_time.elapsed() > std::time::Duration::from_secs(4) {
                    self.state.show_splash = false;
                    self.state.needs_clear = true;
                    self.state.dirty = true;
                } else {
                    self.state.dirty = true;
                }
            }

            let poll_timeout = if self.state.dirty {
                let remaining = pacer.time_left(Instant::now(), self.target_frame_duration);
                if remaining.is_zero() || self.state.needs_clear || self.backend.needs_clear {
                    nix::poll::PollTimeout::ZERO
                } else {
                    // Round up microseconds to milliseconds to prevent waking up slightly too early (< target_frame_duration)
                    let ms = (remaining.as_micros().div_ceil(1000) as u16).max(1);
                    nix::poll::PollTimeout::from(ms)
                }
            } else {
                nix::poll::PollTimeout::from(50u16)
            };

            let mut stdin_eof = false;
            let first_fd = usize::from(stdin_closed);
            if let Ok(res) = nix::poll::poll(&mut poll_fds[first_fd..], poll_timeout) {
                if res > 0 {
                    if let Some(revents) = poll_fds[0].revents().filter(|_| !stdin_closed) {
                        if revents.contains(nix::poll::PollFlags::POLLNVAL) {
                            stdin_eof = true;
                        } else if revents.intersects(
                            nix::poll::PollFlags::POLLIN
                                | nix::poll::PollFlags::POLLHUP
                                | nix::poll::PollFlags::POLLERR,
                        ) {
                            // A vanished terminal (closed PTY, killed Zellij session) makes poll() return
                            // POLLHUP at once forever: without handling EOF here the loop spins at full CPU.
                            match stdin.lock().read(&mut chunk) {
                                Ok(0) => stdin_eof = true,
                                Ok(n) => {
                                    if crate::trace::input_enabled() {
                                        crate::trace::instant(
                                            crate::trace::ThreadRole::Main,
                                            crate::trace::EventId::InputRawRecv,
                                            crate::trace::now_us(),
                                            0,
                                            n as u32,
                                            0,
                                            0,
                                        );
                                    }
                                    self.input_buffer.extend_from_slice(&chunk[..n]);
                                }
                                Err(e) => {
                                    if !matches!(
                                        e.kind(),
                                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                                    ) {
                                        stdin_eof = true;
                                    }
                                }
                            }
                        }
                    }
                    if let Some(revents) = poll_fds[1].revents() {
                        if revents.contains(nix::poll::PollFlags::POLLIN) {
                            while let Ok(Some(stream)) = self.listener.accept() {
                                let _ = self
                                    .display
                                    .handle()
                                    .insert_client(stream, Arc::new(ClientState::default()));
                            }
                        }
                    }
                }
            }

            if stdin_eof {
                if stdin_is_tty {
                    log_line(
                        "[termway] Terminal closed (stdin hangup or EOF), terminating main loop.",
                    );
                    break;
                }
                log_line(
                    "[termway] Non-TTY stdin reached EOF; no further terminal input will be read.",
                );
                stdin_closed = true;
            }

            if self::env::EXIT_REQUESTED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                self.backend.cancel_writes();
                log_line("[termway] Exit requested via signal, terminating main loop.");
                break;
            }

            // D. Process terminal input events
            self.process_terminal_input();

            // E. Dispatch Wayland client protocol messages
            let _ = self.display.dispatch_clients(&mut self.state);
            self.state.process_pending_selection_reads();
            let _ = self.display.flush_clients();
            self.state.popups.cleanup();
            self.state.expire_ime_commit_flash();

            // F. Render if damaged and frame pacing interval has elapsed
            let should_render = self.state.dirty
                && (pacer
                    .time_left(Instant::now(), self.target_frame_duration)
                    .is_zero()
                    || self.state.needs_clear
                    || self.backend.needs_clear);

            if should_render {
                if self.state.needs_clear {
                    self.state.needs_clear = false;
                    self.backend.needs_clear = true;
                    self.damage_tracker.reset();
                }
                if self.backend.needs_clear {
                    self.renderer.invalidate();
                }
                let w = self.renderer.width();
                let h = self.renderer.height();
                let viewport_info = self.state.is_virtual_panning().then_some((
                    self.state.viewport_x,
                    self.state.viewport_y,
                    self.state.width,
                    self.state.height,
                ));
                let ime_text = self
                    .state
                    .ime_preedit
                    .as_ref()
                    .filter(|p| !p.is_commit_flash && !p.text.is_empty())
                    .map(|p| p.text.as_str());
                let taskbar = self.taskbar.build_full(
                    &self.state.wm.windows,
                    self.state.enable_wm,
                    self.backend.name(),
                    self.term_cols,
                    viewport_info,
                    ime_text,
                );
                let t_r0 = std::time::Instant::now();
                let fid = if crate::trace::enabled() {
                    crate::trace::frame::alloc_frame_id()
                } else {
                    0
                };
                let r_start_us = if crate::trace::enabled() {
                    crate::trace::now_us()
                } else {
                    0
                };
                let render_res = if self.full_redraw {
                    self.renderer.render(&self.state).map(|px| (px, None))
                } else {
                    let changes = self.renderer.render_changes(&self.state);
                    changes.map(|(px, area)| (px, Some(area)))
                };
                let r_dur = t_r0.elapsed();

                if let Ok((pixels, area)) = render_res {
                    // Send Wayland frame callbacks immediately after Pixman composite completes reading client SHM buffers.
                    // This lets the client (e.g. Firefox WebRender) start preparing the next frame concurrently
                    // while Termway performs SIMD damage tracking and hands off the frame to the background worker.
                    let time = self.state.start_time.elapsed().as_millis() as u32;
                    for window in &self.state.wm.windows {
                        if let Some(surface) = self.state.surface_for_managed_window(window) {
                            send_frames_surface_tree(&surface, time);
                        }
                        if let WindowSurface::Wayland(ref toplevel) = window.surface {
                            for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(
                                toplevel.wl_surface(),
                            ) {
                                send_frames_surface_tree(popup.wl_surface(), time);
                            }
                        }
                    }
                    for window in &self.state.x11_windows {
                        if let Some(surface) = self.state.surface_for_x11(window) {
                            send_frames_surface_tree(&surface, time);
                        }
                    }
                    for surface in &self.state.unassociated_surfaces {
                        send_frames_surface_tree(surface, time);
                    }

                    let mono_now = monotonic_now();
                    let pres_seq = self.state.presentation_seq;
                    let refresh =
                        smithay::wayland::presentation::Refresh::Fixed(self.target_frame_duration);
                    let clk_id = libc::CLOCK_MONOTONIC as u32;
                    for window in &self.state.wm.windows {
                        if let Some(surface) = self.state.surface_for_managed_window(window) {
                            send_presentation_feedback_surface_tree(
                                &surface,
                                &self.state.output,
                                clk_id,
                                mono_now,
                                refresh,
                                pres_seq,
                            );
                        }
                        if let WindowSurface::Wayland(ref toplevel) = window.surface {
                            for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(
                                toplevel.wl_surface(),
                            ) {
                                send_presentation_feedback_surface_tree(
                                    popup.wl_surface(),
                                    &self.state.output,
                                    clk_id,
                                    mono_now,
                                    refresh,
                                    pres_seq,
                                );
                            }
                        }
                    }
                    for window in &self.state.x11_windows {
                        if let Some(surface) = self.state.surface_for_x11(window) {
                            send_presentation_feedback_surface_tree(
                                &surface,
                                &self.state.output,
                                clk_id,
                                mono_now,
                                refresh,
                                pres_seq,
                            );
                        }
                    }
                    for surface in &self.state.unassociated_surfaces {
                        send_presentation_feedback_surface_tree(
                            surface,
                            &self.state.output,
                            clk_id,
                            mono_now,
                            refresh,
                            pres_seq,
                        );
                    }
                    self.state.presentation_seq = self.state.presentation_seq.wrapping_add(1);

                    // Immediately flush Wayland client sockets so clients (e.g. Firefox)
                    // receive wl_callback.done without waiting for the next poll() timeout.
                    let _ = self.display.flush_clients();

                    let r_us = r_dur.as_micros() as u64;
                    let t_d0 = std::time::Instant::now();
                    let damage = match area {
                        Some(area) => self.damage_tracker.track_damage_in(pixels, area),
                        None => self.damage_tracker.track_damage(pixels),
                    };
                    let d_dur = t_d0.elapsed();
                    let d_us = d_dur.as_micros() as u64;
                    self.metrics.record_render(r_us, d_us);

                    if crate::trace::enabled() {
                        crate::trace::slice(
                            crate::trace::ThreadRole::Main,
                            crate::trace::EventId::Render,
                            r_start_us,
                            r_us as u32,
                            fid,
                            self.state.wm.windows.len() as u32,
                            w,
                            h as u16,
                        );
                        let damaged_px = damage.iter().fold(0u32, |acc, r| {
                            acc.saturating_add(r.width.saturating_mul(r.height))
                        });
                        crate::trace::slice(
                            crate::trace::ThreadRole::Main,
                            crate::trace::EventId::DamageScan,
                            r_start_us + r_us,
                            d_us as u32,
                            fid,
                            damage.len() as u32,
                            damaged_px,
                            self.backend.needs_clear as u16,
                        );
                    }

                    let taskbar_changed = taskbar != self.prev_taskbar;
                    self.prev_taskbar = taskbar.clone();

                    if !damage.is_empty() || taskbar_changed || self.backend.needs_clear {
                        // Only a real frame submitted to the backend worker takes a frame pacing slot,
                        // so empty commits (e.g. metadata/frame callback registration) do not delay
                        // subsequent video frames.
                        pacer.frame_sent(Instant::now());

                        let damage_arg = if self.backend.needs_clear {
                            None
                        } else {
                            Some(damage.clone())
                        };

                        if crate::trace::enabled() {
                            crate::trace::flow_start(
                                crate::trace::ThreadRole::Main,
                                crate::trace::EventId::EnqueueSubmit,
                                crate::trace::now_us(),
                                fid,
                                damage.len() as u32,
                                self.backend.needs_clear as u16,
                            );
                        }

                        let _ = self.backend.render_pixels_with_damage_and_id(
                            pixels,
                            w,
                            h,
                            taskbar.as_deref(),
                            damage_arg,
                            fid,
                        );
                    } else {
                        self.metrics.record_clean_skip();
                        // A full redraw takes long enough to slow such a client down by itself.
                        if !self.full_redraw {
                            pacer.idle_render(Instant::now());
                        }
                    }
                }
                self.state.dirty = false;
            }

            // G. Process test capture / inspection requests
            let dump_requested = CAPTURE_REQUESTED.swap(false, Ordering::Relaxed);
            let state_requested = STATE_DUMP_REQUESTED.swap(false, Ordering::Relaxed);

            if dump_requested || std::mem::take(&mut self.pending_test_capture) {
                screenshot::save_screenshot(&mut self.renderer, &self.state);
                if crate::trace::enabled() {
                    let default_path = crate::trace::writer::default_trace_file_path();
                    let base_path = self.trace_file.as_deref().unwrap_or(&default_path);
                    let _ = crate::trace::writer::dump_snapshot(base_path);
                }
            }

            if state_requested || std::mem::take(&mut self.pending_test_state) {
                let default_state_file;
                let state_file = match self.test_state_file.as_deref() {
                    Some(p) => p,
                    None => {
                        default_state_file = env::default_runtime_output_path(&format!(
                            "termway_gui_state-{}.json",
                            std::process::id()
                        ));
                        &default_state_file
                    }
                };
                let json = self.state.dump_state_json();
                let _ = env::write_private_file(std::path::Path::new(state_file), json.as_bytes());
                log_line(format!("[test] Dumped GUI state to {}", state_file));
                if crate::trace::enabled() {
                    let default_path = crate::trace::writer::default_trace_file_path();
                    let base_path = self.trace_file.as_deref().unwrap_or(&default_path);
                    let _ = crate::trace::writer::dump_snapshot(base_path);
                }
            }

            // Closed-loop adaptive pipeline control (500ms windows)
            if let Some(ref mut ctrl) = self.adaptive {
                if self.last_adaptive_eval.elapsed() >= std::time::Duration::from_millis(500) {
                    self.last_adaptive_eval = std::time::Instant::now();
                    let b_metrics = self.backend.metrics();
                    let cur_stall = b_metrics.total_encode_stall_us.load(Ordering::Relaxed);
                    let cur_idle = b_metrics.total_write_idle_us.load(Ordering::Relaxed);
                    let cur_dropped = b_metrics.frames_dropped.load(Ordering::Relaxed);
                    let sample = AdaptiveSample {
                        timestamp_ms: self.state.start_time.elapsed().as_millis() as u64,
                        tiocoutq_bytes: b_metrics.last_tiocoutq_bytes.load(Ordering::Relaxed),
                        delta_encode_stall_us: cur_stall
                            .saturating_sub(self.prev_adaptive_stall_us),
                        delta_write_idle_us: cur_idle.saturating_sub(self.prev_adaptive_idle_us),
                        p99_encode_ms: b_metrics.percentile_encode(99.0),
                        p99_write_ms: b_metrics.percentile_write(99.0),
                        delta_frames_dropped: cur_dropped
                            .saturating_sub(self.prev_adaptive_dropped),
                    };
                    self.prev_adaptive_stall_us = cur_stall;
                    self.prev_adaptive_idle_us = cur_idle;
                    self.prev_adaptive_dropped = cur_dropped;

                    if let Some(decision) = ctrl.evaluate(&sample) {
                        self.target_frame_duration = std::time::Duration::from_nanos(
                            1_000_000_000 / (decision.fps.max(1) as u64),
                        );
                        self.backend.set_live_jpeg_quality(decision.jpeg_quality);
                        self.backend
                            .set_live_partial_area_pct(decision.partial_area_pct);
                        log_line(format!(
                            "[adaptive] fps={} jpeg_q={} partial_pct={} reason={}",
                            decision.fps,
                            decision.jpeg_quality,
                            decision.partial_area_pct,
                            decision.reason
                        ));
                    }
                }
            }

            // Periodic trace snapshot rotation if configured
            if self.trace_flush_secs > 0 && crate::trace::enabled() {
                let now = std::time::Instant::now();
                if let Some(last) = self.last_trace_flush {
                    if now.duration_since(last).as_secs() >= self.trace_flush_secs {
                        let default_path = crate::trace::writer::default_trace_file_path();
                        let base_path = self.trace_file.as_deref().unwrap_or(&default_path);
                        let _ = crate::trace::writer::dump_snapshot(base_path);
                        self.last_trace_flush = Some(now);
                    }
                } else {
                    self.last_trace_flush = Some(now);
                }
            }
        }

        // Join encode/write threads and restore the terminal before printing profile summaries
        // so background writes never race with `RawModeGuard` restoration (INV-5).
        self.backend.shutdown();
        drop(_guard);

        if self.profile_enabled {
            let adaptive_json = self.adaptive.as_ref().map(|c| c.history_json());
            self.metrics.report_and_dump(
                &self.backend,
                self.state.start_time,
                adaptive_json.as_deref(),
            );
        } else if crate::trace::enabled() {
            let default_path = crate::trace::writer::default_trace_file_path();
            let trace_path = self.trace_file.as_deref().unwrap_or(&default_path);
            let _ = crate::trace::writer::dump_to_file(trace_path);
        }

        Ok(())
    }

    fn apply_terminal_size(&mut self, new_size: TerminalSize) {
        let Some(new_size) = next_frame_size(
            &self.backend,
            (self.term_cols, self.term_rows),
            (self.state.physical_width, self.state.physical_height),
            new_size,
        ) else {
            return;
        };
        let phys_w = new_size.width_px as u32;
        let phys_h = new_size.height_px as u32;

        self.term_cols = new_size.cols;
        self.term_rows = new_size.rows;
        self.state.physical_width = phys_w;
        self.state.physical_height = phys_h;
        let new_vp_w = ((phys_w as f64 / self.state.scale).round() as u32).max(1);
        let new_vp_h = ((phys_h as f64 / self.state.scale).round() as u32).max(1);
        self.state.viewport_width = new_vp_w;
        self.state.viewport_height = new_vp_h;

        let _ = self.renderer.resize(phys_w, phys_h);
        self.damage_tracker.resize(phys_w, phys_h);
        self.backend.resize(new_size);

        let refresh_mhz =
            (1_000_000_000u64 / self.target_frame_duration.as_nanos().max(1) as u64 * 1000) as i32;
        if let Some((vw, vh)) = self.state.configured_virtual_size {
            self.state.set_virtual_size(vw, vh);
        } else {
            self.state.width = new_vp_w;
            self.state.height = new_vp_h;
            self.state.viewport_x = 0;
            self.state.viewport_y = 0;
            let new_mode = smithay::output::Mode {
                size: (phys_w as i32, phys_h as i32).into(),
                refresh: refresh_mhz,
            };
            self.state
                .output
                .change_current_state(Some(new_mode), None, None, None);
            self.state.output.set_preferred(new_mode);
        }

        if self.state.enable_wm {
            self.state
                .wm
                .update_layout_for_resize(self.state.width, self.state.height);
        } else {
            for m_win in &mut self.state.wm.windows {
                if let WindowSurface::Wayland(ref window) = m_win.surface {
                    window.with_pending_state(|state| {
                        state.states.set(xdg_toplevel::State::Activated);
                        state.states.set(xdg_toplevel::State::Maximized);
                        state.size =
                            Some((self.state.width as i32, self.state.height as i32).into());
                    });
                    window.send_configure();
                }
                m_win.loc = (0, 0).into();
                m_win.size = (self.state.width as i32, self.state.height as i32).into();
            }
            for xwin in &self.state.x11_windows {
                let rect = smithay::utils::Rectangle::new(
                    (0, 0).into(),
                    (self.state.width as i32, self.state.height as i32).into(),
                );
                let _ = xwin.configure(rect);
            }
        }

        crate::trace::instant(
            crate::trace::ThreadRole::Main,
            crate::trace::EventId::ResizeApplied,
            crate::trace::now_us(),
            0,
            phys_w,
            phys_h,
            0,
        );

        self.state.dirty = true;
    }

    fn process_terminal_input(&mut self) {
        while !self.input_buffer.is_empty() {
            // 0. Try parsing bracketed paste (\x1b[200~ ... \x1b[201~)
            if let Ok(input_str) = std::str::from_utf8(&self.input_buffer) {
                if let Some(start) = input_str.find("\x1b[200~") {
                    if let Some(end_offset) = input_str[start..].find("\x1b[201~") {
                        let pasted_text = input_str[start + 6..start + end_offset].to_string();
                        let total_consumed = start + end_offset + 6;
                        self.input_buffer.drain(..total_consumed);
                        self.handle_bracketed_paste(pasted_text);
                        continue;
                    } else {
                        if self.input_buffer.len() > MAX_PASTE_BUFFER_BYTES {
                            log_line(format!(
                                "[termway] Warning: Bracketed paste exceeded {} bytes without terminator, draining buffer.",
                                MAX_PASTE_BUFFER_BYTES
                            ));
                            self.input_buffer.drain(..start + 6);
                            continue;
                        }
                        // Incomplete bracketed paste; wait for remainder to arrive
                        break;
                    }
                }
            }

            // 1. Strictly parse terminal cell/window size responses (\x1b[6;h;wt / \x1b[4;h;wt)
            //    only while a query awaits its reply: the startup window takes both, the
            //    re-query sent after a SIGWINCH only the cell size.
            let size_replies = self.cell_query.accepted_replies(std::time::Instant::now());
            if size_replies != SizeReplies::None {
                if let Some((resp, start, end)) =
                    crate::terminal::find_terminal_size_response(&self.input_buffer)
                {
                    match resp {
                        crate::terminal::TerminalSizeResponse::CellSize {
                            width_px: w,
                            height_px: h,
                        } => {
                            log_line(format!(
                                "[termway] Terminal reported cell size: {}x{}px",
                                w, h
                            ));
                            if self.cell_query.on_cell_reply() {
                                // apply_terminal_size clamps the pixel size to the display limits.
                                self.apply_terminal_size(self.backend.term_size().with_cell(w, h));
                            }
                        }
                        crate::terminal::TerminalSizeResponse::WindowSize {
                            width_px: w,
                            height_px: h,
                        } => {
                            log_line(format!(
                                "[termway] Terminal reported window size: {}x{}px",
                                w, h
                            ));
                            if size_replies == SizeReplies::CellAndWindow
                                && !self.cell_query.cell_known()
                            {
                                let mut new_size = self.backend.term_size();
                                if let Some(res) = w.checked_div(new_size.cols) {
                                    new_size.cell_width_px = res.clamp(
                                        crate::terminal::winsize::MIN_CELL_SIZE_PX,
                                        crate::terminal::winsize::MAX_CELL_SIZE_PX,
                                    );
                                }
                                if let Some(res) = h.checked_div(new_size.rows) {
                                    new_size.cell_height_px = res.clamp(
                                        crate::terminal::winsize::MIN_CELL_SIZE_PX,
                                        crate::terminal::winsize::MAX_CELL_SIZE_PX,
                                    );
                                }
                                new_size.width_px = new_size
                                    .cols
                                    .saturating_mul(new_size.cell_width_px)
                                    .min(MAX_DISPLAY_WIDTH as u16);
                                new_size.height_px = new_size
                                    .rows
                                    .saturating_mul(new_size.cell_height_px)
                                    .min(MAX_DISPLAY_HEIGHT as u16);
                                self.apply_terminal_size(new_size);
                            }
                        }
                    }
                    self.input_buffer.drain(start..end);
                    continue;
                }
            }

            // 3. Try parsing SGR mouse sequence
            if let Ok(input_str) = std::str::from_utf8(&self.input_buffer) {
                if let Some((mouse_ev, consumed)) = SgrMouseParser::parse(input_str) {
                    self.dispatch_mouse_event(&mouse_ev);
                    self.input_buffer.drain(..consumed);
                    continue;
                }
            }

            // 4. Try parsing keyboard sequence
            if let Some((key_ev, consumed)) = KeyboardParser::parse(&self.input_buffer) {
                if !key_ev.is_press {
                    self.input_buffer.drain(..consumed);
                    continue;
                }
                if key_ev.code == KeyCode::Ctrl('q') {
                    self.state.running = false;
                    return;
                }
                if key_ev.code == KeyCode::F12 {
                    screenshot::save_screenshot(&mut self.renderer, &self.state);
                    self.input_buffer.drain(..consumed);
                    continue;
                }
                if let KeyCode::Char(first_ch) = key_ev.code {
                    if !first_ch.is_ascii() {
                        let mut utf8_batch = String::new();
                        utf8_batch.push(first_ch);
                        self.input_buffer.drain(..consumed);
                        while let Some((next_ev, next_consumed)) =
                            KeyboardParser::parse(&self.input_buffer)
                        {
                            if let KeyCode::Char(next_ch) = next_ev.code {
                                if !next_ch.is_ascii() {
                                    utf8_batch.push(next_ch);
                                    self.input_buffer.drain(..next_consumed);
                                    continue;
                                }
                            }
                            break;
                        }
                        self::input::dispatch_utf8_text(&mut self.state, &utf8_batch);
                        continue;
                    }
                }
                self.dispatch_key_event(key_ev.code);
                self.input_buffer.drain(..consumed);
                continue;
            }

            if let Some(pos) = self.input_buffer.windows(6).position(|w| w == b"\x1b[200~") {
                if self.input_buffer.len() > MAX_PASTE_BUFFER_BYTES {
                    log_line(format!(
                        "[termway] Warning: Incomplete bracketed paste exceeded {} bytes, draining buffer.",
                        MAX_PASTE_BUFFER_BYTES
                    ));
                    self.input_buffer.drain(..pos + 6);
                    continue;
                }
                break;
            }

            if self.input_buffer.len() > 32 {
                self.input_buffer.remove(0);
            } else {
                break;
            }
        }
    }

    fn handle_bracketed_paste(&mut self, text: String) {
        log_line(format!(
            "[termway] Bracketed paste received ({} bytes)",
            text.len()
        ));
        let bytes = text.into_bytes();
        self.state.clipboard_text = bytes.clone();
        self.state.primary_selection_text = bytes.clone();
        smithay::wayland::selection::data_device::set_data_device_selection(
            &self.state.dh,
            &self.state.seat,
            vec![
                "text/plain;charset=utf-8".to_string(),
                "text/plain".to_string(),
                "UTF8_STRING".to_string(),
                "STRING".to_string(),
            ],
            bytes.clone(),
        );
        smithay::wayland::selection::primary_selection::set_primary_selection(
            &self.state.dh,
            &self.state.seat,
            vec![
                "text/plain;charset=utf-8".to_string(),
                "text/plain".to_string(),
                "UTF8_STRING".to_string(),
                "STRING".to_string(),
            ],
            bytes,
        );
        if let Some(ref mut xwm) = self.state.xwm {
            let _ = xwm.new_selection(
                smithay::wayland::selection::SelectionTarget::Clipboard,
                Some(vec![
                    "text/plain;charset=utf-8".to_string(),
                    "text/plain".to_string(),
                    "UTF8_STRING".to_string(),
                    "TEXT".to_string(),
                    "STRING".to_string(),
                ]),
            );
            let _ = xwm.new_selection(
                smithay::wayland::selection::SelectionTarget::Primary,
                Some(vec![
                    "text/plain;charset=utf-8".to_string(),
                    "text/plain".to_string(),
                    "UTF8_STRING".to_string(),
                    "TEXT".to_string(),
                    "STRING".to_string(),
                ]),
            );
            let _ = xwm.get_randr_primary_output();
        }
        self.dispatch_key_event(KeyCode::Ctrl('v'));
    }

    fn dispatch_mouse_event(&mut self, ev: &crate::protocol::MouseEvent) {
        let avail_rows = self.backend.image_rows(self.term_rows);
        let cell_w = self.renderer.width() as f64 / self.term_cols.max(1) as f64;

        let (taskbar_col, is_bottom_row) = if self.state.pixel_mouse {
            let px = ev.col.saturating_sub(1) as f64;
            let py = ev.row.saturating_sub(1) as f64;
            let col = (px / cell_w.max(1.0)).floor() as u16 + 1;
            let is_bottom = py >= self.renderer.height() as f64;
            (col, is_bottom)
        } else {
            (ev.col, ev.row == self.term_rows)
        };

        // Check taskbar click on the bottom row
        if ev.action == crate::protocol::MouseAction::Press
            && matches!(ev.button, crate::protocol::MouseButton::Left)
            && is_bottom_row
        {
            if let Some(pan_action) = self.taskbar.find_pan_action_at_col(taskbar_col) {
                let step_x = (self.state.viewport_width as i32 / 4).max(32);
                let step_y = (self.state.viewport_height as i32 / 4).max(32);
                match pan_action {
                    TaskbarPanAction::Left => {
                        self.state.pan_viewport_by(-step_x, 0);
                    }
                    TaskbarPanAction::Right => {
                        self.state.pan_viewport_by(step_x, 0);
                    }
                    TaskbarPanAction::Up => {
                        self.state.pan_viewport_by(0, -step_y);
                    }
                    TaskbarPanAction::Down => {
                        self.state.pan_viewport_by(0, step_y);
                    }
                    TaskbarPanAction::Reset => {
                        self.state.set_viewport(0, 0);
                    }
                }
                self.state.dirty = true;
                return;
            }
            if let Some(chip_id) = self.taskbar.find_chip_at_col(taskbar_col) {
                if let Some(win) = self.state.wm.windows.iter().find(|w| w.id == chip_id) {
                    if win.is_minimized {
                        self.state.restore_window(chip_id);
                    } else if win.active {
                        self.state.minimize_window(chip_id);
                    } else {
                        self.state.raise_window(chip_id);
                    }
                }
                self.state.pan_viewport_to_window(chip_id);
                self.state.dirty = true;
                return;
            }
        }

        self::input::dispatch_mouse_event(
            &mut self.state,
            self.renderer.width(),
            self.renderer.height(),
            self.term_cols,
            avail_rows,
            ev,
            &mut self.client_child,
        );
    }

    fn dispatch_key_event(&mut self, code: KeyCode) {
        self::input::dispatch_key_event(&mut self.state, code);
    }

    /// Ensures that `XDG_RUNTIME_DIR` is set to an existing, writable directory with 0700 permissions.
    pub fn ensure_xdg_runtime_dir() {
        env::ensure_xdg_runtime_dir();
    }

    /// Returns candidate X11 display numbers in `10..=64` that have neither a lock file
    /// nor an existing socket.
    pub fn free_x11_display_candidates() -> Vec<u32> {
        env::free_x11_display_candidates()
    }
}

impl Drop for TermwayCompositor {
    fn drop(&mut self) {
        if let Some(mut child) = self.client_child.take() {
            if matches!(child.try_wait(), Ok(None)) {
                if let Ok(pid) = i32::try_from(child.id()) {
                    let _ = nix::sys::signal::kill(
                        nix::unistd::Pid::from_raw(pid),
                        nix::sys::signal::Signal::SIGTERM,
                    );
                }
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
                while std::time::Instant::now() < deadline {
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                    }
                }
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        self.state.x11_shape_conn.take();
        self.state.xwm.take();
        self.xwayland_source.take();
        self._xwayland_client.take();

        if let Some(ref disp_str) = self.x11_display {
            if let Some(num_str) = disp_str.strip_prefix(':') {
                if let Ok(d) = num_str.parse::<u32>() {
                    if d >= 10 {
                        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{}", d));
                        let _ = std::fs::remove_file(format!("/tmp/.X{}-lock", d));
                    }
                }
            }
        }

        if self.socket_name != "wayland-0" && !self.runtime_dir.as_os_str().is_empty() {
            let sock_path = self.runtime_dir.join(&self.socket_name);
            let lock_path = self.runtime_dir.join(format!("{}.lock", self.socket_name));
            let _ = std::fs::remove_file(sock_path);
            let _ = std::fs::remove_file(lock_path);
        }

        // TempDir is automatically deleted on drop
        self.wrap_dir.take();
    }
}

fn connect_x11_with_cookie(
    display_number: u32,
    cookie: Option<[u8; 16]>,
) -> std::result::Result<x11rb::rust_connection::RustConnection, x11rb::errors::ConnectError> {
    let sock_path = format!("/tmp/.X11-unix/X{}", display_number);
    let unix = std::os::unix::net::UnixStream::connect(sock_path)?;
    let (stream, _) = x11rb::rust_connection::DefaultStream::from_unix_stream(unix)?;
    let (auth_name, auth_data) = match cookie {
        Some(c) => (b"MIT-MAGIC-COOKIE-1".to_vec(), c.to_vec()),
        None => (Vec::new(), Vec::new()),
    };
    x11rb::rust_connection::RustConnection::connect_to_stream_with_auth_info(
        stream, 0, auth_name, auth_data,
    )
}
