use std::env;
use std::path::PathBuf;
use termway::compositor::TermwayCompositor;
use termway::config::{
    parse_cell_size_str, parse_virtual_size_str, resolve_config, CliOverrides, ProtocolChoice,
    ResolvedConfig,
};
use termway::Result;

fn print_help() {
    println!(
        r#"termway: The Ultimate Terminal GUI Bridge

USAGE:
    termway [OPTIONS] [--] [COMMAND [ARGS...]]

OPTIONS:
    --config <PATH>           Load TOML config file (default: ~/.config/termway/config.toml)
    --width <PIXELS>          Virtual display width (320..=7680, default: auto from terminal)
    --height <PIXELS>         Virtual display height (240..=4320, default: auto from terminal)
    --virtual-size <WxH>      Oversized virtual desktop for viewport panning (e.g. 1920x1080)
    --cell-size <WxH>         Font cell pixel size (e.g. 10x20, default: auto/env/10x20)
    --fps <FPS>               Target frame rate (default: 30)
    --scale <FACTOR>          Wayland output scale factor (e.g. 1.0, 1.25, 1.5, 2.0; default: 1.0)
    --sixel                   Force Sixel graphics protocol
    --kitty                   Force Kitty graphics protocol
    --jpeg                    Enable Kitty Graphics Protocol JPEG extension (f=101)
    --no-jpeg                 Disable Kitty Graphics Protocol JPEG extension (use standard zlib)
    --jpeg-quality <1-100>    Set JPEG compression quality (default: 75)
    --jpeg-subsampling <MODE> Set JPEG subsampling: 4:4:4, 4:2:2, 4:2:0, or auto (default: 4:2:0)
    --sixel-palette <MODE>    Set Sixel palette: rgb332 or adaptive (default: rgb332)
    --shm                     Force Kitty local POSIX shared memory transfer (t=s)
    --no-shm                  Disable Kitty local POSIX shared memory transfer
    --no-compress             Transmit uncompressed raw RGBA (f=32) over Kitty PTY
    --pixel-mouse             Enable SGR-Pixels (DEC 1016h) 1px precision mouse tracking
    --no-pixel-mouse          Disable SGR-Pixels mouse tracking (use standard cell mode)
    --no-host-keyring         Disable forwarding of host Secret Service (keyring) to isolated bus
    --no-osc52                Disable OSC 52 host clipboard synchronization
    --no-wm                   Disable the built-in window manager (no decorations, no taskbar;
                              for a nested compositor such as sway)
    --transparent             Pass window alpha to Kitty so the terminal background shows through
                              (Kitty only; disables partial overlays and JPEG)
    --no-transparent          Disable transparent mode (override transparent = true in config.toml)
    --no-polkit               Disable automatic startup of Polkit authentication agent
    --hud                     Enable real-time performance HUD indicator
    --adaptive                Enable adaptive fps / JPEG quality / partial-overlay control
    --profile                 Enable performance profiling and latency breakdown
    --gpu                     Opt in to experimental EGL/GBM + zwp_linux_dmabuf_v1 support
    --no-gpu                  Disable GPU/dmabuf mode (keep default CPU Pixman renderer)
    --gpu-device <PATH>       Override DRM render node path (e.g. /dev/dri/renderD128)
    --trace                   Enable zero-allocation timeline tracing (Chrome Trace JSON)
    --trace-file <PATH>       Output path for trace JSON (supports .gz; default: $XDG_RUNTIME_DIR/termway_trace-<pid>.json)
    --trace-buffer <N>        Per-thread trace ring capacity (e.g. 64k, 256k, 1m; default: 65536)
    --trace-flush-secs <N>    Rotate trace snapshots every N seconds (default: 0 = disabled)
    --trace-no-input          Disable input event tracing to prevent buffer overflow
    --no-splash               Disable startup splash screen
    --demo                    Run built-in demo GUI application
    --query                   Print diagnostic terminal capability report and exit
    -V, --version             Print version information
    -h, --help                Print this help information

EXAMPLES:
    termway --demo
    termway --scale 1.5 -- gvim
    termway --kitty -- gvim
    termway --cell-size 10x22 -- gvim
    termway -- xclock
"#
    );
}

fn print_capability_report(resolved: &ResolvedConfig) -> Result<()> {
    use termway::terminal::query::{
        is_ssh_session, query_graphics_protocol, query_kitty_jpeg_support,
        query_kitty_placement_id, query_kitty_shm_support, query_pixel_mouse_support,
        GraphicsProtocol,
    };
    use termway::terminal::TerminalSize;

    let term_size = TerminalSize::query().unwrap_or_else(|_| TerminalSize::fallback(80, 24));
    let proto = match resolved.protocol {
        ProtocolChoice::Kitty => GraphicsProtocol::Kitty,
        ProtocolChoice::Sixel => GraphicsProtocol::Sixel,
        ProtocolChoice::Auto => query_graphics_protocol(),
    };
    let proto_str = match proto {
        GraphicsProtocol::Kitty => "Kitty Graphics Protocol",
        GraphicsProtocol::Sixel => "Sixel",
        GraphicsProtocol::None => "None (Unsupported)",
    };

    let jpeg_support = if proto == GraphicsProtocol::Kitty {
        if query_kitty_jpeg_support() {
            "Supported (f=101)"
        } else {
            "Unsupported / Disabled"
        }
    } else {
        "N/A (Sixel)"
    };

    let shm_support = if proto == GraphicsProtocol::Kitty {
        if is_ssh_session() {
            "Disabled (SSH session)"
        } else if query_kitty_shm_support() {
            "Supported (t=s)"
        } else {
            "Unsupported / Disabled"
        }
    } else {
        "N/A (Sixel)"
    };

    let placement_id = if proto == GraphicsProtocol::Kitty {
        match resolved.config.kitty_placement_id {
            Some(true) => "p=1 (forced)",
            Some(false) => "Omitted (forced)",
            None => {
                if query_kitty_placement_id() {
                    "p=1"
                } else {
                    "Omitted (WezTerm)"
                }
            }
        }
    } else {
        "N/A (Sixel)"
    };

    let pixel_mouse = if query_pixel_mouse_support() {
        "Supported (SGR-Pixels DECSET 1016)"
    } else {
        "Fallback (SGR Cell DECSET 1006)"
    };

    let xwayland_info = match termway::compositor::env::find_xwayland_binary() {
        Some(path) => format!("Available ({})", path.display()),
        None => "Not found in PATH (X11 clients disabled)".to_string(),
    };

    let dbus_info = match std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        Ok(addr) if !addr.is_empty() => format!("Connected ({})", addr),
        _ => "Not set in environment".to_string(),
    };

    let polkit_agent =
        match termway::session::find_executable("polkit-gnome-authentication-agent-1")
            .or_else(|| termway::session::find_executable("lxpolkit"))
            .or_else(|| termway::session::find_executable("mate-polkit"))
        {
            Some(p) => format!("Available ({})", p.display()),
            None => "Not found in standard paths".to_string(),
        };

    let gpu_probe =
        termway::compositor::gpu::probe_gpu_capability(resolved.config.gpu_device.as_deref());

    println!("termway diagnostic capability report:");
    println!(
        "  Terminal Size     : {}x{} cells, font cell {}x{} px, total {}x{} px",
        term_size.cols,
        term_size.rows,
        term_size.cell_width_px,
        term_size.cell_height_px,
        term_size.width_px,
        term_size.height_px
    );
    println!("  Graphics Protocol : {}", proto_str);
    println!("  Kitty JPEG Support: {}", jpeg_support);
    println!("  Kitty SHM Support : {}", shm_support);
    println!("  Kitty Placement Id: {}", placement_id);
    println!("  Mouse Tracking    : {}", pixel_mouse);
    println!("  XWayland Server   : {}", xwayland_info);
    println!("  D-Bus Session     : {}", dbus_info);
    println!("  Polkit Agent      : {}", polkit_agent);
    println!("  GPU / dmabuf      : {}", gpu_probe.summary);
    print!("{}", resolved.format_report());

    Ok(())
}

fn main() -> Result<()> {
    TermwayCompositor::ensure_xdg_runtime_dir();
    termway::terminal::query::apply_zellij_compat_defaults();
    termway::terminal::winsize::setup_sigwinch();
    let args: Vec<String> = env::args().collect();
    let mut cli = CliOverrides::default();

    let mut i = 1;
    let mut run_demo = false;
    let mut run_query = false;

    while i < args.len() {
        let arg = &args[i];
        if arg == "-h" || arg == "--help" {
            print_help();
            return Ok(());
        } else if arg == "-V" || arg == "--version" {
            println!("termway {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        } else if arg == "--query" {
            run_query = true;
        } else if arg == "--config" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --config requires a file path argument");
                std::process::exit(1);
            }
            cli.config_path = Some(PathBuf::from(&args[i]));
        } else if arg == "--width" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --width requires a numeric argument >= 320");
                std::process::exit(1);
            }
            match args[i].parse::<u32>() {
                Ok(w) if (320..=termway::compositor::MAX_DISPLAY_WIDTH).contains(&w) => {
                    cli.width = Some(w)
                }
                _ => {
                    eprintln!(
                        "Error: --width must be an integer >= 320 (up to {})",
                        termway::compositor::MAX_DISPLAY_WIDTH
                    );
                    std::process::exit(1);
                }
            }
        } else if arg == "--height" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --height requires a numeric argument >= 240");
                std::process::exit(1);
            }
            match args[i].parse::<u32>() {
                Ok(h) if (240..=termway::compositor::MAX_DISPLAY_HEIGHT).contains(&h) => {
                    cli.height = Some(h)
                }
                _ => {
                    eprintln!(
                        "Error: --height must be an integer >= 240 (up to {})",
                        termway::compositor::MAX_DISPLAY_HEIGHT
                    );
                    std::process::exit(1);
                }
            }
        } else if arg == "--virtual-size" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --virtual-size requires a WxH argument (e.g. 1920x1080)");
                std::process::exit(1);
            }
            match parse_virtual_size_str(&args[i]) {
                Some(dim) => cli.virtual_size = Some(dim),
                None => {
                    eprintln!(
                        "Error: --virtual-size must be WxH within 320..={} x 240..={}",
                        termway::compositor::MAX_DISPLAY_WIDTH,
                        termway::compositor::MAX_DISPLAY_HEIGHT
                    );
                    std::process::exit(1);
                }
            }
        } else if arg == "--cell-size" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --cell-size requires a WxH argument (e.g. 10x20)");
                std::process::exit(1);
            }
            let val = &args[i];
            let parts: Vec<&str> = val.split(['x', 'X']).collect();
            if parts.len() == 2 {
                if let (Ok(w), Ok(h)) = (parts[0].parse::<u16>(), parts[1].parse::<u16>()) {
                    if let Some(dim) = (w > 0 && h > 0)
                        .then_some((w, h))
                        .or_else(|| parse_cell_size_str(val))
                    {
                        cli.cell_size = Some(dim);
                    } else {
                        eprintln!("Error: --cell-size dimensions must be greater than zero");
                        std::process::exit(1);
                    }
                } else {
                    eprintln!("Error: --cell-size format must be WxH (e.g. 10x20)");
                    std::process::exit(1);
                }
            } else {
                eprintln!("Error: --cell-size format must be WxH (e.g. 10x20)");
                std::process::exit(1);
            }
        } else if arg == "--fps" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --fps requires a numeric argument between 1 and 240");
                std::process::exit(1);
            }
            match args[i].parse::<u32>() {
                Ok(fps) if (1..=240).contains(&fps) => cli.fps = Some(fps),
                _ => {
                    eprintln!("Error: --fps must be an integer between 1 and 240");
                    std::process::exit(1);
                }
            }
        } else if arg == "--scale" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --scale requires a numeric float argument (e.g. 1.25, 1.5, 2.0)");
                std::process::exit(1);
            }
            match args[i].parse::<f64>() {
                Ok(s) if (0.25..=4.0).contains(&s) => cli.scale = Some(s),
                _ => {
                    eprintln!(
                        "Error: --scale must be a float between 0.25 and 4.0 (e.g. 1.25, 1.5, 2.0)"
                    );
                    std::process::exit(1);
                }
            }
        } else if arg == "--sixel" {
            cli.protocol = Some(ProtocolChoice::Sixel);
        } else if arg == "--kitty" {
            cli.protocol = Some(ProtocolChoice::Kitty);
        } else if arg == "--jpeg" {
            cli.use_jpeg = Some(true);
        } else if arg == "--no-jpeg" {
            cli.use_jpeg = Some(false);
        } else if arg == "--shm" {
            cli.use_shm = Some(true);
        } else if arg == "--no-shm" {
            cli.use_shm = Some(false);
        } else if arg == "--no-compress" {
            cli.no_compress = Some(true);
        } else if arg == "--jpeg-quality" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --jpeg-quality requires a numeric argument between 1 and 100");
                std::process::exit(1);
            }
            match args[i].parse::<u8>() {
                Ok(q) if (1..=100).contains(&q) => cli.jpeg_quality = Some(q),
                _ => {
                    eprintln!("Error: --jpeg-quality must be an integer between 1 and 100");
                    std::process::exit(1);
                }
            }
        } else if arg == "--jpeg-subsampling" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --jpeg-subsampling requires 4:4:4, 4:2:2, 4:2:0, or auto");
                std::process::exit(1);
            }
            match termway::protocol::JpegSubsampling::from_str_opt(&args[i]) {
                Some(sub) => cli.jpeg_subsampling = Some(sub),
                None => {
                    eprintln!(
                        "Error: --jpeg-subsampling must be one of: 4:4:4, 4:2:2, 4:2:0, auto"
                    );
                    std::process::exit(1);
                }
            }
        } else if arg == "--sixel-palette" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --sixel-palette requires rgb332 or adaptive");
                std::process::exit(1);
            }
            match termway::protocol::SixelPaletteMode::from_str_opt(&args[i]) {
                Some(pal) => cli.sixel_palette = Some(pal),
                None => {
                    eprintln!("Error: --sixel-palette must be one of: rgb332, adaptive");
                    std::process::exit(1);
                }
            }
        } else if arg == "--pixel-mouse" {
            cli.pixel_mouse = Some(true);
        } else if arg == "--no-pixel-mouse" {
            cli.pixel_mouse = Some(false);
        } else if arg == "--hud" {
            cli.hud = Some(true);
        } else if arg == "--adaptive" {
            cli.adaptive = Some(true);
        } else if arg == "--profile" {
            cli.profile = Some(true);
        } else if arg == "--gpu" {
            cli.gpu = Some(true);
        } else if arg == "--no-gpu" {
            cli.gpu = Some(false);
        } else if arg == "--gpu-device" {
            i += 1;
            if i >= args.len() || args[i].trim().is_empty() {
                eprintln!("Error: --gpu-device requires a DRM render node path (e.g. /dev/dri/renderD128)");
                std::process::exit(1);
            }
            cli.gpu_device = Some(args[i].clone());
        } else if arg == "--trace" {
            cli.trace = Some(true);
        } else if arg == "--trace-file" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --trace-file requires a path argument");
                std::process::exit(1);
            }
            cli.trace = Some(true);
            cli.trace_file = Some(args[i].clone());
        } else if arg == "--trace-buffer" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --trace-buffer requires a capacity argument (e.g. 64k)");
                std::process::exit(1);
            }
            match termway::trace::parse_buffer_capacity(&args[i]) {
                Some(cap) if cap > 0 => cli.trace_buffer = Some(cap),
                _ => {
                    eprintln!(
                        "Error: --trace-buffer must be a valid capacity (e.g. 4k, 64k, 256k, 1m)"
                    );
                    std::process::exit(1);
                }
            }
        } else if arg == "--trace-flush-secs" {
            i += 1;
            if i >= args.len() {
                eprintln!("Error: --trace-flush-secs requires a numeric argument");
                std::process::exit(1);
            }
            match args[i].parse::<u64>() {
                Ok(s) => cli.trace_flush_secs = Some(s),
                Err(_) => {
                    eprintln!("Error: --trace-flush-secs must be an integer");
                    std::process::exit(1);
                }
            }
        } else if arg == "--trace-no-input" {
            cli.trace_no_input = Some(true);
        } else if arg == "--no-host-keyring" {
            cli.no_host_keyring = Some(true);
        } else if arg == "--no-osc52" {
            cli.no_osc52 = Some(true);
        } else if arg == "--no-wm" {
            cli.enable_wm = Some(false);
        } else if arg == "--transparent" {
            cli.transparent = Some(true);
        } else if arg == "--no-transparent" {
            cli.transparent = Some(false);
        } else if arg == "--no-polkit" {
            cli.no_polkit = Some(true);
        } else if arg == "--no-splash" {
            cli.no_splash = Some(true);
        } else if arg == "--demo" {
            run_demo = true;
        } else if arg == "--" {
            i += 1;
            cli.command = args[i..].to_vec();
            break;
        } else if arg.starts_with('-') {
            eprintln!(
                "Error: unrecognized option '{}'. Run 'termway --help' for usage.",
                arg
            );
            std::process::exit(1);
        } else {
            // Non-option argument, treat as start of command
            cli.command = args[i..].to_vec();
            break;
        }
        i += 1;
    }

    let resolved = match resolve_config(&cli) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    };

    if run_query {
        let has_trace_arg = args.iter().any(|a| {
            a == "--trace"
                || a == "--trace-file"
                || a == "--trace-buffer"
                || a == "--trace-flush-secs"
                || a == "--trace-no-input"
        });
        if has_trace_arg {
            eprintln!("Warning: --trace options are ignored with --query diagnostic mode.");
        }
        print_capability_report(&resolved)?;
        return Ok(());
    }

    let mut config = resolved.config;

    // グラフィックスプロトコルの決定:
    // 1. CLI / Env / File で kitty / sixel が指定された場合
    // 2. Auto の場合 -> query_graphics_protocol() で環境変数および実機プローブ判定
    match resolved.protocol {
        ProtocolChoice::Sixel => {
            config.use_sixel = true;
            if config.use_jpeg == Some(true) || config.jpeg_quality.is_some() {
                eprintln!("Warning: --jpeg / --jpeg-quality is only applicable to Kitty graphics protocol and is ignored with --sixel.");
            }
        }
        ProtocolChoice::Kitty => {
            config.use_sixel = false;
        }
        ProtocolChoice::Auto => {
            use std::io::IsTerminal;
            use termway::terminal::query::{query_graphics_protocol, GraphicsProtocol};
            let is_atty = std::io::stdin().is_terminal();
            match query_graphics_protocol() {
                GraphicsProtocol::Kitty => {
                    config.use_sixel = false;
                }
                GraphicsProtocol::Sixel => {
                    config.use_sixel = true;
                }
                GraphicsProtocol::None => {
                    if is_atty {
                        eprintln!(
                            r#"Error: No supported graphics protocol detected in current terminal.
termway requires inline graphics support (Kitty Graphics Protocol or Sixel).

Supported terminals:
  - Ghostty (macOS / Linux)
  - WezTerm (Windows / macOS / Linux)
  - Kitty (macOS / Linux)
  - Windows Terminal (Windows)
  - foot (Linux Wayland)
  - iTerm2 (macOS)
  - xterm (with Sixel support: -ti vt340)

Note: Standard GNOME Terminal, standard Alacritty, and standard Apple Terminal do not support Sixel/Kitty graphics.
If your terminal supports Sixel or Kitty but auto-detection failed, you can explicitly force the protocol:
  termway --sixel [COMMAND...]
  termway --kitty [COMMAND...]"#
                        );
                        std::process::exit(1);
                    } else {
                        // Non-TTY (e.g. piped tests/automated capture), default to Sixel
                        config.use_sixel = true;
                    }
                }
            }
        }
    }

    // After the protocol choice, so auto-detected Sixel is covered too.
    if config.transparent {
        if config.use_sixel {
            eprintln!("Warning: --transparent requires the Kitty graphics protocol and is ignored with Sixel (no alpha channel).");
        } else if config.use_jpeg == Some(true) {
            eprintln!(
                "Warning: --jpeg is disabled with --transparent (JPEG has no alpha channel)."
            );
        }
    }

    if run_demo || config.command.is_empty() {
        if termway::session::find_executable("python3").is_none() {
            eprintln!("Error: The built-in demo requires 'python3' with PyGObject (python3-gi) and GTK 3.0.");
            eprintln!("Please install python3-gi (e.g. 'sudo apt install python3-gi gir1.2-gtk-3.0') or specify a command to run (e.g. 'termway -- xclock').");
            std::process::exit(127);
        }
        config.command = vec![
            "python3".to_string(),
            "-c".to_string(),
            r#"
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk

win = Gtk.Window(title="termway Wayland Demo")
win.set_default_size(400, 300)
win.connect("destroy", Gtk.main_quit)

box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=15)
win.add(box)

lbl = Gtk.Label(label="Smithay Native Wayland Compositor Demo")
box.pack_start(lbl, True, True, 10)

count = 0
btn = Gtk.Button(label="Click Me!")
def on_click(b):
    global count
    count += 1
    b.set_label(f"Clicked: {count} times!")
btn.connect("clicked", on_click)
box.pack_start(btn, True, True, 10)

entry = Gtk.Entry()
entry.set_text("Type here...")
box.pack_start(entry, True, True, 10)

win.show_all()
entry.grab_focus()
entry.set_position(-1)
Gtk.main()
"#
            .to_string(),
        ];
    }

    if !run_demo && !config.command.is_empty() {
        let cmd_name = &config.command[0];
        if termway::session::find_executable(cmd_name).is_none() {
            eprintln!("Error: Command '{}' not found in PATH.", cmd_name);
            std::process::exit(127);
        }
    }

    let mut compositor = match TermwayCompositor::new(config) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    };
    if let Err(e) = compositor.run() {
        eprintln!("Error: {}", e);
        drop(compositor);
        std::process::exit(1);
    }

    Ok(())
}
