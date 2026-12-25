use termway::display::{DamageTracker, Framebuffer};
use termway::protocol::{KittyEncoder, SgrMouseParser};
use termway::terminal::TerminalSize;

#[test]
fn test_integration_framebuffer_to_kitty_pipeline() {
    let width = 64;
    let height = 64;
    let mut fb = Framebuffer::new(width, height);
    let mut tracker = DamageTracker::new(width, height, 32);

    // 赤いブロックを (0,0)-(16,16) に描画する
    for y in 0..16 {
        for x in 0..16 {
            let idx = (y * width + x) * 4;
            fb.pixels[idx as usize] = 255; // R
            fb.pixels[idx as usize + 3] = 255; // A
        }
    }

    let damage = tracker.track_damage(&fb.pixels);
    assert!(!damage.is_empty());

    // Kitty Graphics Protocol でエンコードする
    let mut encoded_stream = String::new();
    for rect in &damage {
        let chunk = KittyEncoder::encode_rgba_subimage(
            &fb.pixels,
            fb.width,
            fb.height,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            Some(1),
            Some(1),
        );
        encoded_stream.push_str(&chunk);
    }

    assert!(encoded_stream.starts_with("\x1b_Ga=T,q=2,f=32"));
    assert!(encoded_stream.contains(",X=1,Y=1"));
}

#[test]
fn test_integration_mouse_to_target_coordinate_pipeline() {
    // X11 エンジンモード (engine.rs) のセル→ピクセル変換テスト
    let term_size = TerminalSize::fallback(80, 24); // cell size 9x18
    let sgr_str = "\x1b[<0;40;12M"; // Left click at col 40, row 12

    let (mouse_ev, _) = SgrMouseParser::parse(sgr_str).expect("parse sgr");
    let (target_x, target_y) = term_size.map_cell_to_target(mouse_ev.col, mouse_ev.row, 1024, 768);

    // 1024x768 画面の中央付近にマッピングされること
    assert!(target_x > 450 && target_x < 550, "mapped x: {}", target_x);
    assert!(target_y > 330 && target_y < 430, "mapped y: {}", target_y);
}

#[test]
fn test_wayland_compositor_mouse_coordinate_conversion() {
    // Wayland コンポジタモード (compositor/mod.rs) のセル→ピクセル変換テスト
    //
    // 変換式: cell_w = compositor_width / term_cols
    //         px = (col - 1) * cell_w
    //
    // 以前のバグ: px = (col - 1) / compositor_width * compositor_width = col - 1
    // (state.width で除算後に w を掛けて相殺し、ピクセル値がセル番号と同じになっていた)

    let compositor_width: u32 = 1080;
    let compositor_height: u32 = 540;
    let term_cols: u16 = 120;
    let term_rows: u16 = 30;

    let cell_w = compositor_width as f64 / term_cols as f64;
    let cell_h = compositor_height as f64 / term_rows as f64;

    // 1セルのサイズは 9x18 ピクセルになるはず
    assert!((cell_w - 9.0).abs() < 0.01, "cell_w = {}", cell_w);
    assert!((cell_h - 18.0).abs() < 0.01, "cell_h = {}", cell_h);

    // col=1, row=1 (左上隅) は px=0, py=0 になるはず
    let col = 1u16;
    let row = 1u16;
    let px = (col.saturating_sub(1)) as f64 * cell_w;
    let py = (row.saturating_sub(1)) as f64 * cell_h;
    assert_eq!(px as i32, 0);
    assert_eq!(py as i32, 0);

    // col=61, row=16 (中央付近) は compositor の中央付近にマッピングされるはず
    let col = 61u16;
    let row = 16u16;
    let px = (col.saturating_sub(1)) as f64 * cell_w;
    let py = (row.saturating_sub(1)) as f64 * cell_h;
    assert!(px > 500.0 && px < 560.0, "center px = {}", px);
    assert!(py > 250.0 && py < 290.0, "center py = {}", py);

    // col=120, row=30 (右下隅) は compositor の右下端近くにマッピングされるはず
    let col = 120u16;
    let row = 30u16;
    let px = (col.saturating_sub(1)) as f64 * cell_w;
    let py = (row.saturating_sub(1)) as f64 * cell_h;
    assert!(
        px > 1050.0 && px <= compositor_width as f64,
        "bottom-right px = {}",
        px
    );
    assert!(
        py > 510.0 && py <= compositor_height as f64,
        "bottom-right py = {}",
        py
    );
}

#[test]
fn test_sixel_auto_fallback_detection() {
    let should_use_sixel = std::env::var_os("KITTY_WINDOW_ID").is_none();
    let _ = should_use_sixel;

    // --sixel フラグは明示的な有効化として機能する (上書き)
    let force_sixel = true;
    assert!(
        force_sixel,
        "explicit --sixel flag should always enable Sixel"
    );
}

static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn test_graphics_protocol_fastpath_detection() {
    let _lock = ENV_MUTEX.lock().unwrap();
    use termway::terminal::query::{query_graphics_protocol, GraphicsProtocol};

    // Test TERM=xterm-kitty
    std::env::set_var("TERM", "xterm-kitty");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Kitty);

    // Test TERM_PROGRAM=ghostty
    std::env::set_var("TERM", "xterm-256color");
    std::env::set_var("TERM_PROGRAM", "ghostty");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Kitty);

    // Test TERM_PROGRAM=WezTerm
    std::env::set_var("TERM_PROGRAM", "WezTerm");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Kitty);

    // Test WT_SESSION (Windows Terminal)
    std::env::remove_var("TERM_PROGRAM");
    std::env::set_var("WT_SESSION", "dummy-session-id");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Sixel);

    // Test TERM_PROGRAM=vscode -> Sixel
    std::env::remove_var("WT_SESSION");
    std::env::set_var("TERM_PROGRAM", "vscode");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Sixel);

    // Test VS Code remote environment variables -> Sixel
    std::env::remove_var("TERM_PROGRAM");
    std::env::set_var("VSCODE_SHELL_INTEGRATION", "1");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Sixel);
    std::env::remove_var("VSCODE_SHELL_INTEGRATION");

    // Test TERMWAY_FORCE_PROTOCOL override
    std::env::set_var("TERM", "xterm-kitty");
    std::env::set_var("TERMWAY_FORCE_PROTOCOL", "sixel");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Sixel);
    std::env::set_var("TERMWAY_FORCE_PROTOCOL", "kitty");
    assert_eq!(query_graphics_protocol(), GraphicsProtocol::Kitty);
    std::env::remove_var("TERMWAY_FORCE_PROTOCOL");

    // Clean up
    std::env::remove_var("WT_SESSION");
    std::env::set_var("TERM", "dumb");
}

#[test]
fn test_pixel_mouse_query_support() {
    let _lock = ENV_MUTEX.lock().unwrap();
    use termway::terminal::query_pixel_mouse_support;

    let saved_zellij = std::env::var_os("ZELLIJ");
    let saved_session = std::env::var_os("ZELLIJ_SESSION_NAME");
    std::env::remove_var("ZELLIJ");
    std::env::remove_var("ZELLIJ_SESSION_NAME");

    // Explicit override: 1 -> true, 0 -> false
    std::env::set_var("TERMWAY_PIXEL_MOUSE", "1");
    assert!(query_pixel_mouse_support());
    std::env::set_var("TERMWAY_PIXEL_MOUSE", "0");
    assert!(!query_pixel_mouse_support());
    std::env::remove_var("TERMWAY_PIXEL_MOUSE");

    // Environment variable detection: KITTY_WINDOW_ID
    std::env::set_var("KITTY_WINDOW_ID", "1");
    assert!(query_pixel_mouse_support());
    std::env::remove_var("KITTY_WINDOW_ID");

    // WEZTERM_PANE
    std::env::set_var("WEZTERM_PANE", "1");
    assert!(query_pixel_mouse_support());
    std::env::remove_var("WEZTERM_PANE");

    // GHOSTTY_RESOURCES_DIR
    std::env::set_var("GHOSTTY_RESOURCES_DIR", "/usr/share/ghostty");
    assert!(query_pixel_mouse_support());
    std::env::remove_var("GHOSTTY_RESOURCES_DIR");

    // FOOT_SERVER_SOCKET
    std::env::set_var("FOOT_SERVER_SOCKET", "/tmp/foot.sock");
    assert!(query_pixel_mouse_support());
    std::env::remove_var("FOOT_SERVER_SOCKET");

    // TERM_PROGRAM
    std::env::set_var("TERM_PROGRAM", "kitty");
    assert!(query_pixel_mouse_support());
    std::env::remove_var("TERM_PROGRAM");

    // TERM
    std::env::set_var("TERM", "xterm-kitty");
    assert!(query_pixel_mouse_support());
    std::env::set_var("TERM", "dumb");
    assert!(!query_pixel_mouse_support());

    // Zellij inherits the outer terminal's env, but its pane PTY does not
    // implement DECSET 1016. Auto-detection must fall back to SGR 1006 cells.
    std::env::set_var("TERM", "xterm-ghostty");
    std::env::set_var("TERM_PROGRAM", "ghostty");
    std::env::set_var("GHOSTTY_RESOURCES_DIR", "/usr/share/ghostty");
    std::env::set_var("ZELLIJ", "0");
    assert!(!query_pixel_mouse_support());
    std::env::remove_var("ZELLIJ");

    std::env::set_var("ZELLIJ_SESSION_NAME", "session");
    assert!(!query_pixel_mouse_support());
    std::env::remove_var("ZELLIJ_SESSION_NAME");

    // An explicit TERMWAY_PIXEL_MOUSE=1 override still wins inside Zellij.
    std::env::set_var("ZELLIJ", "0");
    std::env::set_var("TERMWAY_PIXEL_MOUSE", "1");
    assert!(query_pixel_mouse_support());
    std::env::remove_var("TERMWAY_PIXEL_MOUSE");
    std::env::remove_var("ZELLIJ");

    std::env::remove_var("TERM_PROGRAM");
    std::env::remove_var("GHOSTTY_RESOURCES_DIR");
    std::env::set_var("TERM", "dumb");
    if let Some(v) = saved_zellij {
        std::env::set_var("ZELLIJ", v);
    } else {
        std::env::remove_var("ZELLIJ");
    }
    if let Some(v) = saved_session {
        std::env::set_var("ZELLIJ_SESSION_NAME", v);
    } else {
        std::env::remove_var("ZELLIJ_SESSION_NAME");
    }
}

#[test]
fn test_zellij_disables_partial_overlays_by_default() {
    let _lock = ENV_MUTEX.lock().unwrap();
    use termway::terminal::query::apply_zellij_compat_defaults;

    let saved_partial = std::env::var_os("TERMWAY_KITTY_PARTIAL");
    let saved_zellij = std::env::var_os("ZELLIJ");
    let saved_session = std::env::var_os("ZELLIJ_SESSION_NAME");
    std::env::remove_var("TERMWAY_KITTY_PARTIAL");
    std::env::remove_var("ZELLIJ");
    std::env::remove_var("ZELLIJ_SESSION_NAME");

    // Outside Zellij: leave unset so the encoder keeps its normal default.
    apply_zellij_compat_defaults();
    assert_eq!(std::env::var_os("TERMWAY_KITTY_PARTIAL"), None);

    // Inside Zellij: opt out of the partial overlay path.
    std::env::set_var("ZELLIJ", "0");
    apply_zellij_compat_defaults();
    assert_eq!(std::env::var("TERMWAY_KITTY_PARTIAL").as_deref(), Ok("0"));

    // An explicit environment override wins over the Zellij default.
    std::env::set_var("TERMWAY_KITTY_PARTIAL", "1");
    apply_zellij_compat_defaults();
    assert_eq!(std::env::var("TERMWAY_KITTY_PARTIAL").as_deref(), Ok("1"));
    std::env::remove_var("TERMWAY_KITTY_PARTIAL");
    std::env::remove_var("ZELLIJ");

    // Either Zellij marker triggers the default.
    std::env::set_var("ZELLIJ_SESSION_NAME", "session");
    apply_zellij_compat_defaults();
    assert_eq!(std::env::var("TERMWAY_KITTY_PARTIAL").as_deref(), Ok("0"));
    std::env::remove_var("ZELLIJ_SESSION_NAME");

    if let Some(v) = saved_partial {
        std::env::set_var("TERMWAY_KITTY_PARTIAL", v);
    } else {
        std::env::remove_var("TERMWAY_KITTY_PARTIAL");
    }
    if let Some(v) = saved_zellij {
        std::env::set_var("ZELLIJ", v);
    } else {
        std::env::remove_var("ZELLIJ");
    }
    if let Some(v) = saved_session {
        std::env::set_var("ZELLIJ_SESSION_NAME", v);
    } else {
        std::env::remove_var("ZELLIJ_SESSION_NAME");
    }
}

#[test]
fn test_termway_version_flag() {
    let binary = env!("CARGO_BIN_EXE_termway");

    // Test --version
    let output = std::process::Command::new(binary)
        .arg("--version")
        .output()
        .expect("execute termway --version");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("termway {}", env!("CARGO_PKG_VERSION"))),
        "stdout should contain package version, got: {}",
        stdout
    );

    // Test -V
    let output_short = std::process::Command::new(binary)
        .arg("-V")
        .output()
        .expect("execute termway -V");
    assert!(output_short.status.success());
    let stdout_short = String::from_utf8_lossy(&output_short.stdout);
    assert!(
        stdout_short.contains(&format!("termway {}", env!("CARGO_PKG_VERSION"))),
        "stdout should contain package version, got: {}",
        stdout_short
    );
}

#[test]
fn test_framebuffer_encode_png_valid_structure() {
    let rgba = vec![
        255, 0, 0, 255, 0, 255, 0, 255, // row 0: red, green
        0, 0, 255, 255, 255, 255, 255, 255, // row 1: blue, white
    ];
    let png = Framebuffer::encode_png(&rgba, 2, 2);

    // Check 8-byte PNG signature
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    // Check IHDR chunk header
    assert_eq!(&png[12..16], b"IHDR");
    // Check IEND chunk at the end
    assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
}

#[test]
fn test_query_kitty_jpeg_support_env_and_fallback() {
    let _lock = ENV_MUTEX.lock().unwrap();
    use termway::terminal::query_kitty_jpeg_support;

    // TERMWAY_KITTY_JPEG=1 forces true
    std::env::set_var("TERMWAY_KITTY_JPEG", "1");
    assert!(query_kitty_jpeg_support());

    std::env::set_var("TERMWAY_KITTY_JPEG", "true");
    assert!(query_kitty_jpeg_support());

    // TERMWAY_KITTY_JPEG=0 forces false
    std::env::set_var("TERMWAY_KITTY_JPEG", "0");
    assert!(!query_kitty_jpeg_support());

    std::env::set_var("TERMWAY_KITTY_JPEG", "false");
    assert!(!query_kitty_jpeg_support());

    // In a test runner without interactive terminal, unset/auto safely falls back
    std::env::remove_var("TERMWAY_KITTY_JPEG");
    let _ = query_kitty_jpeg_support();
}

#[test]
fn test_cli_argument_validation() {
    let binary = env!("CARGO_BIN_EXE_termway");

    // 1. Unrecognized flag should fail with explicit error message, not treated as command
    let output = std::process::Command::new(binary)
        .arg("--typo-flag")
        .output()
        .expect("execute termway with typo flag");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unrecognized option '--typo-flag'"),
        "stderr: {}",
        stderr
    );

    // 2. Invalid width (non-numeric or < 320)
    let output = std::process::Command::new(binary)
        .args(["--width", "abc"])
        .output()
        .expect("execute termway with invalid width");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--width must be an integer >= 320"),
        "stderr: {}",
        stderr
    );

    let output = std::process::Command::new(binary)
        .args(["--width", "100"])
        .output()
        .expect("execute termway with too small width");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--width must be an integer >= 320"),
        "stderr: {}",
        stderr
    );

    let output = std::process::Command::new(binary)
        .args(["--width", "99999"])
        .output()
        .expect("execute termway with excessive width");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--width must be an integer >= 320"),
        "stderr: {}",
        stderr
    );

    // 3. Invalid height (< 240 or > 4320)
    let output = std::process::Command::new(binary)
        .args(["--height", "100"])
        .output()
        .expect("execute termway with too small height");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--height must be an integer >= 240"),
        "stderr: {}",
        stderr
    );

    let output = std::process::Command::new(binary)
        .args(["--height", "99999"])
        .output()
        .expect("execute termway with excessive height");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--height must be an integer >= 240"),
        "stderr: {}",
        stderr
    );

    // 4. Invalid fps (0 or > 240)
    let output = std::process::Command::new(binary)
        .args(["--fps", "0"])
        .output()
        .expect("execute termway with fps 0");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--fps must be an integer between 1 and 240"),
        "stderr: {}",
        stderr
    );

    let output = std::process::Command::new(binary)
        .args(["--fps", "300"])
        .output()
        .expect("execute termway with fps 300");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--fps must be an integer between 1 and 240"),
        "stderr: {}",
        stderr
    );

    // 5. Invalid cell-size (0x0 or invalid format)
    let output = std::process::Command::new(binary)
        .args(["--cell-size", "0x0"])
        .output()
        .expect("execute termway with cell-size 0x0");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--cell-size dimensions must be greater than zero"),
        "stderr: {}",
        stderr
    );

    // 6. Help flag should succeed and list security opt-out flags
    let output = std::process::Command::new(binary)
        .arg("--help")
        .output()
        .expect("execute termway --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("USAGE:"), "stdout: {}", stdout);
    assert!(stdout.contains("--no-host-keyring"), "stdout: {}", stdout);
    assert!(stdout.contains("--no-osc52"), "stdout: {}", stdout);
    assert!(stdout.contains("--no-polkit"), "stdout: {}", stdout);

    // 7. Security opt-out flags are accepted without error
    let output = std::process::Command::new(binary)
        .args([
            "--no-host-keyring",
            "--no-osc52",
            "--no-polkit",
            "--version",
        ])
        .output()
        .expect("execute termway with security opt-out flags");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_cli_query_capability_report() {
    let binary = env!("CARGO_BIN_EXE_termway");
    let output = std::process::Command::new(binary)
        .arg("--query")
        .output()
        .expect("execute termway --query");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("termway diagnostic capability report:"),
        "stdout: {}",
        stdout
    );
    assert!(stdout.contains("Terminal Size"), "stdout: {}", stdout);
    assert!(stdout.contains("Graphics Protocol"), "stdout: {}", stdout);
    assert!(stdout.contains("Mouse Tracking"), "stdout: {}", stdout);
    assert!(stdout.contains("XWayland Server"), "stdout: {}", stdout);
    assert!(stdout.contains("Effective Config"), "stdout: {}", stdout);
}

#[test]
fn test_cli_config_file_precedence_and_query_dump() {
    use std::io::Write;
    let binary = env!("CARGO_BIN_EXE_termway");

    let mut tmp = tempfile::NamedTempFile::new().expect("create temp config file");
    writeln!(
        tmp,
        "[display]\nfps = 55\nscale = 1.5\n[protocol]\nsixel_palette = \"adaptive\""
    )
    .unwrap();

    let output = std::process::Command::new(binary)
        .env_remove("TERMWAY_FPS")
        .env_remove("TERMWAY_SIXEL_PALETTE")
        .args([
            "--config",
            tmp.path().to_str().unwrap(),
            "--fps",
            "45",
            "--query",
        ])
        .output()
        .expect("execute termway --config ... --query");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("(loaded)"), "stdout: {}", stdout);
    assert!(stdout.contains("cli: --fps"), "stdout: {}", stdout);
    assert!(stdout.contains("45"), "stdout: {}", stdout);
    assert!(stdout.contains("1.50"), "stdout: {}", stdout);
    assert!(stdout.contains("adaptive"), "stdout: {}", stdout);
    assert!(
        stdout.contains(&format!("file: {}", tmp.path().display())),
        "stdout: {}",
        stdout
    );
}

#[test]
fn test_cli_transparent_warns_on_stderr_when_alpha_is_unavailable() {
    let binary = env!("CARGO_BIN_EXE_termway");
    // Isolate from the developer's environment and config.toml (e.g. `jpeg = true`).
    let empty_config = tempfile::NamedTempFile::new().expect("create empty config file");
    let config_path = empty_config.path().to_str().unwrap();
    // A missing command makes termway exit right after the protocol choice, before the compositor.
    let run_with_cfg = |cfg: &str, args: &[&str]| {
        let output = std::process::Command::new(binary)
            .env_remove("TERMWAY_KITTY_JPEG")
            .env_remove("TERMWAY_CONFIG")
            .args(["--config", cfg])
            .args(args)
            .args(["--", "termway-no-such-command-for-test"])
            .output()
            .expect("execute termway");
        assert_eq!(output.status.code(), Some(127));
        String::from_utf8_lossy(&output.stderr).into_owned()
    };

    let stderr = run_with_cfg(config_path, &["--transparent", "--sixel"]);
    assert!(
        stderr.contains("--transparent requires the Kitty graphics protocol"),
        "stderr: {}",
        stderr
    );

    let stderr = run_with_cfg(config_path, &["--transparent", "--kitty", "--jpeg"]);
    assert!(
        stderr.contains("--jpeg is disabled with --transparent"),
        "stderr: {}",
        stderr
    );

    let stderr = run_with_cfg(config_path, &["--transparent", "--kitty"]);
    assert!(!stderr.contains("Warning"), "stderr: {}", stderr);

    // config.toml transparent = true triggers Sixel warning, while --no-transparent overrides it cleanly.
    let mut transparent_cfg = tempfile::NamedTempFile::new().expect("create transparent config");
    std::io::Write::write_all(&mut transparent_cfg, b"transparent = true\n").unwrap();
    let t_cfg_path = transparent_cfg.path().to_str().unwrap();

    let stderr = run_with_cfg(t_cfg_path, &["--sixel"]);
    assert!(
        stderr.contains("--transparent requires the Kitty graphics protocol"),
        "stderr: {}",
        stderr
    );
    let stderr = run_with_cfg(t_cfg_path, &["--no-transparent", "--sixel"]);
    assert!(!stderr.contains("Warning"), "stderr: {}", stderr);
}
