# termway: The Ultimate Terminal GUI Bridge

[English](README.md) | [日本語](README.ja.md)

**termway** is a high-performance terminal GUI bridge that embeds and renders Wayland and X11 GUI applications directly inside your terminal emulator. It features an integrated headless Wayland compositor powered by [Smithay](https://github.com/Smithay/smithay) and XWayland support.

![termway demo](docs/assets/demo.gif)

---

### Key Features

- **In-Terminal GUI Execution**:
  - High-definition inline rendering using **Kitty Graphics Protocol** and **Sixel Graphics Protocol**. Works with terminals on Linux, macOS (iTerm2, Ghostty, Kitty), and Windows Terminal!
  - Run full graphical tools over a single standard SSH connection (single PTY), even in bastion hosts, air-gapped environments, or cloud VMs where port forwarding (`AllowTcpForwarding no`) is blocked.
- **Full Mouse & Keyboard Interaction (Hover, Resize, Cursor Shape & 1px Precision Tracking)**:
  - Supports **xterm SGR 1006 mouse protocol (Any-event 1003h)** and **SGR-Pixels (DECSET 1016h)**: Automatically enables 1-pixel precision mouse tracking on supported terminals (Kitty, WezTerm, Foot, Ghostty) for sub-millimeter control over tiny UI elements like YouTube seek bars and sliders; falls back to SGR 1006 cell mouse inside Zellij, which does not implement `1016h`. Detects left/middle/right clicks, dragging, scrolling, and cursor hover motion.
  - Automatically queries **SGR 14t (Report text area size in pixels)** on startup to calculate exact font cell dimensions, achieving 1:1 pixel-perfect cursor tracking and aspect ratio with zero coordinate drift.
  - **OSC 22 Mouse Cursor Shape Synchronization**: Dynamically synchronizes terminal mouse cursor shapes (`\x1b]22;<name>\x07`) to reflect window borders, resize handles (`nwse-resize`), titlebar drag (`grab`), and buttons (`pointer`).
  - **Kitty Keyboard Protocol**: Supports progressive keyboard enhancement (`\x1b[>1u`), providing unambiguous modifier combinations and special escape sequences without breaking standard terminals.
  - Native Wayland pointer and keyboard events dispatched via Smithay `Seat` to Wayland and XWayland clients.
  - Non-blocking keyboard input forwarding for arrow keys, Ctrl shortcuts (e.g. `Ctrl-U`, `Ctrl-W`), Enter, Tab, and Backspace.
- **Event-Driven Tile Damage Tracking**:
  - Renders only modified regions on `wl_surface.commit` and damage events, drastically minimizing CPU usage and latency.
- **Hybrid D-Bus Session & Snap Support (Firefox, gnome-terminal & gparted ready)**:
  - **Dual D-Bus Architecture**: Automatically spawns an isolated D-Bus session bus for single-instance applications (e.g. `gnome-terminal`) to guarantee dedicated server instances on Termway's display, while transparently routing the host's ambient `systemd --user` session bus to strictly confined Snap applications (e.g. Ubuntu's Snap-packaged `firefox`) and URL openers (`xdg-open`) for cgroup scope creation. (See [ADR-0001](docs/adr/0001-hybrid-dbus-session-routing.md) for detailed architecture decisions and trade-offs).
  - **Integrated Polkit Authentication Agent**: Automatically discovers and runs background authentication agents (`policykit-1-gnome` or `lxpolkit`). Elevation prompts for privileged tools like `gparted` or `pkexec` pop up seamlessly inside your terminal window.
- **Built-in Floating Window Manager (Openbox / Fluxbox Style)**:
  - Self-contained window management without requiring external window managers.
  - Minimalist, distraction-free decorations: 22px title bar, 1px border, window control buttons (Close `[×]`, Maximize/Restore `[□]`, Minimize `[-]`), bottom-right resize handle, and 8x8 bitmap font window titles.
  - Full support for window **Maximization** (via `[□]` button or titlebar double-click) and **Minimization** (via `[-]` button into the bottom row taskbar).
  - Integrated bottom taskbar with interactive clickable chips (`[1: AppName]` / `[1: AppName _]`) allowing instant un-minimizing, raising, and toggling of active windows.
  - Screen boundary clamping mechanism prevents windows and Sixel graphics from being clipped at the right or bottom terminal edges.
- **Bidirectional Host Clipboard Synchronization & Primary Selection (`Ctrl-C` / `Ctrl-V` / Middle Click)**:
  - Full support for OSC 52 and Bracketed Paste protocols. Seamless bidirectional copy-and-paste between in-terminal GUI apps and the host OS (Windows, macOS, Linux), including full multibyte / UTF-8 text support.
  - Full support for **Wayland Primary Selection** (`zwp_primary_selection_v1` / `gtk_primary_selection`): copy on text highlight and paste via middle mouse click.
- **Terminal Window & Tab Title Synchronization (OSC 2)**:
  - Automatically synchronizes the active GUI window title to the host terminal's window and tab title bar (`\x1b]2;termway: <Title>\x07`), and cleanly restores the previous title upon exit.
- **One-Key Screenshot (`F12`) & Clean Exit (`Ctrl-Q`)**:
  - Instant PNG capture via `F12`. Safe terminal state restoration and clean teardown via `Ctrl-Q`.

---

## Architecture

```mermaid
flowchart LR
    subgraph ClientTerminal["Client Terminal (Kitty, WezTerm, WinTerminal, etc.)"]
        TermIn["stdin (SGR Mouse / Keys / 14t/16t)"]
        TermOut["stdout (Kitty or Sixel Protocol)"]
    end

    subgraph termway["termway (Smithay Wayland Compositor)"]
        subgraph SessionLayer["Session Management Layer"]
            Dbus["Hybrid D-Bus Manager (Isolated + Ambient)"]
            Polkit["Polkit Agent (gnome / lxpolkit)"]
        end

        subgraph TerminalLayer["Terminal Layer"]
            RawGuard["RawModeGuard (RAII)"]
            WinSize["TIOCGWINSZ / SGR 14t Parser"]
            Query["Capability Query"]
        end

        subgraph BackendLayer["Terminal Output Backend"]
            TermBackend["TerminalBackend (Non-blocking I/O)"]
            Encoder["Kitty / Sixel Encoder"]
        end

        subgraph CompositorCore["Smithay Core Engine"]
            Seat["Smithay Seat (Pointer & Keyboard)"]
            Renderer["TermwayRenderer (Pixman Headless)"]
            Damage["Damage Tracker / Compositing"]
        end

        subgraph XWaylandBridge["XWayland Integration"]
            XWayland["XWayland Server (:DISPLAY)"]
            Xwm["Internal XWM"]
        end
    end

    subgraph AppLayer["Client Applications"]
        WaylandApp["Wayland Native Apps (GTK, Qt, Firefox, etc.)"]
        X11App["Legacy X11 Apps (xeyes, Tkinter, etc.)"]
        PrivApp["Privileged Apps (gparted, pkexec, etc.)"]
    end

    %% Session & IPC
    Dbus -.->|"Isolated Bus (gnome-terminal) / Ambient Bus (Snap Firefox)"| AppLayer
    Polkit <-->|"Authentication Agent"| PrivApp

    %% Inputs
    TermIn --> TermBackend
    TermBackend --> WinSize
    WinSize --> Seat
    Seat -->|"Wayland Pointer / Key Events"| WaylandApp
    Seat -->|"Forward via XWM"| XWayland
    XWayland <-->|"X11 Protocol"| X11App

    %% Outputs & Rendering
    WaylandApp -->|"wl_surface.commit"| CompositorCore
    X11App -->|"X11 Render"| XWayland
    XWayland -->|"wl_surface"| CompositorCore
    CompositorCore --> Renderer
    Renderer --> Damage
    Damage --> Encoder
    Encoder --> TermBackend
    TermBackend -->|"\\e_Ga=T... or \\eP7;1;q..."| TermOut
```

---

## Prerequisites

### Supported Terminal Emulators

termway supports both high-speed inline graphics protocols (**Kitty** & **Sixel**), automatically detecting or enabling them based on terminal capabilities:

| Protocol | Terminal Emulator | Supported OS | Notes |
| :--- | :--- | :--- | :--- |
| **Kitty Graphics** | **Kitty** | Linux, macOS | Native reference implementation |
| | **Ghostty** | Linux, macOS | Full support with GPU acceleration |
| | **WezTerm** | Windows, Linux, macOS | Full Kitty graphics support |
| | **Foot** | Linux (Wayland) | High performance Wayland terminal |
| **Sixel Graphics** | **Windows Terminal** | Windows | Supported via `--sixel` |
| | **VS Code Integrated Terminal** | Windows, Linux, macOS | Auto-detected via Sixel (xterm.js) |
| | **WezTerm** | Windows, Linux, macOS | Supports both Kitty & Sixel |
| | **Foot** | Linux (Wayland) | Supports both Kitty & Sixel |
| | **iTerm2** | macOS | Full Sixel & 24-bit TrueColor support |
| | **mlterm** | Linux, Windows, macOS | Native Sixel reference terminal |
| | **RLogin** | Windows | Popular Windows SSH client with Sixel support |
| | **Alacritty** (with sixel patch) / **xterm** | Linux, macOS | `xterm -ti vt340` |

> See **[Terminal Compatibility Matrix (`docs/guides/terminal-matrix.md`)](docs/guides/terminal-matrix.md)** for full details on Kitty `t=s` SHM, `f=101` JPEG, SGR-Pixels `1016h`, OSC 22/52/2, CSI u, and recommended `config.toml` presets per terminal.

### Host / Server Environment
- Linux (x86_64, aarch64 / ARM64)
- Rust toolchain (1.70 or later)
- System libraries:

```bash
# Ubuntu / Debian (Native x86_64 or aarch64)
sudo apt-get install -y build-essential pkg-config libpixman-1-dev libxkbcommon-dev libwayland-dev xwayland dbus-daemon

# Recommended for running privileged tools (e.g. gparted) with password prompts (choose one)
sudo apt-get install -y policykit-1-gnome   # Official GNOME authentication dialog (Recommended)
# or
sudo apt-get install -y lxpolkit           # Lightweight authentication dialog
```

---

## Installation & Build

### Native Build (x86_64 or aarch64)

```bash
# Clone repository
git clone https://github.com/totatake/termway.git
cd termway

# Build release binary (SIMD-accelerated zlib-ng engine enabled by default)
cargo build --release
```

The compiled binary will be placed at `target/release/termway`.

> **Build Features**:
> - `zlib-ng` (enabled by default): Uses the SIMD-accelerated zlib engine (`flate2`/`zlib-rs`) tuned at Level 2 (dynamic Huffman + AVX-512/AVX2/NEON vectorization). Outperforms standard miniz_oxide in both compression ratio and throughput (2,300+ MB/s) with full compatibility across terminal emulators (Noctty, Ghostty, WezTerm, Kitty, Foot, Windows Terminal).
> - To build with minimal dependencies using pure Rust `miniz_oxide`, build with `--no-default-features`:
>   ```bash
>   cargo build --release --no-default-features
>   ```

### Cross-Compiling for aarch64 (on Ubuntu x86_64)

To build an ARM64 binary with NEON SIMD optimizations from an Ubuntu x86_64 host:

```bash
# Install aarch64 cross-toolchain and multiarch dependencies
sudo ./scripts/setup_cross_aarch64.sh

# Add Rust aarch64 target
rustup target add aarch64-unknown-linux-gnu

# Build release binary
PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_PATH=/usr/lib/aarch64-linux-gnu/pkgconfig \
  cargo build --release --target aarch64-unknown-linux-gnu
```

The compiled binary will be placed at `target/aarch64-unknown-linux-gnu/release/termway`.

### Distribution Packages & musl Static Build

- **Static `x86_64-unknown-linux-musl` Binary**: Build a self-contained musl binary with Alpine `pixman-static` + `libxkbcommon-static` via `./scripts/build_musl_static.sh` (see [`packaging/musl/Dockerfile`](packaging/musl/Dockerfile)).
- **Debian / Ubuntu (`.deb`)**: Generate `.deb` packages via `./scripts/package_deb.sh target/release/termway v0.32.1 amd64 dist/` (also published in GitHub Releases).
- **Fedora / RHEL (`.rpm`) & Arch Linux (AUR)**: RPM spec and Arch `PKGBUILD` live in [`packaging/rpm/termway.spec`](packaging/rpm/termway.spec) and [`packaging/aur/PKGBUILD`](packaging/aur/PKGBUILD) (see [`packaging/README.md`](packaging/README.md)).

---

## Usage

The examples below use the compiled binary `./target/release/termway` (or `termway` if added to your `PATH`).

### 1. Launch Built-in Demo GUI
```bash
./target/release/termway --demo
```
To force Sixel graphics mode:
```bash
./target/release/termway --sixel --demo
```

### 2. Run Any GUI Application
Specify the target command and arguments after `--`:

```bash
# Run GUI application (Wayland compositor + auto-detected graphics protocol + built-in WM)
./target/release/termway -- gvim

# Run web browser (supports Ubuntu Snap-packaged Firefox out-of-the-box)
./target/release/termway -- firefox

# Run gnome-terminal (isolated D-Bus session ensures window opens inside termway)
./target/release/termway -- gnome-terminal

# Run privileged administrative tools (Polkit password dialog prompts inside termway)
./target/release/termway -- gparted

# Run X11 applications seamlessly via built-in XWayland
./target/release/termway -- xclock
```

> **Note**:
> - GUI applications that automatically fork into the background (such as `gvim` or `gedit`) can be launched without `-f`. `termway` tracks the window lifecycle and automatically terminates when all application windows are closed.
> - Modern web browsers like `firefox` (including default Ubuntu Snap packages) work out-of-the-box thanks to automatic ambient systemd session bus routing.
> - Browsers opened *by* a running app (e.g. the GitHub sign-in page launched from VS Code via `xdg-open`) also open inside Termway: Snap launchers and URL openers reached through `PATH` are shimmed to use the ambient bus.
> - Apps that keep credentials in the OS keyring through libsecret (e.g. VS Code, Chromium) can use the host keyring: Termway relays `org.freedesktop.secrets` from the host session bus into its isolated bus. If the host keyring is locked, the unlock prompt appears on the host display.
> - Single-instance daemon applications like `gnome-terminal` work seamlessly inside `termway` thanks to the automated isolated D-Bus session.
> - Privileged GUI tools like `gparted` or `pkexec` will display their authentication dialog within the terminal when `policykit-1-gnome` or `lxpolkit` is installed.
> - Running legacy X11 applications requires write permissions to `/tmp/.X11-unix`. If `/tmp/.X11-unix` is read-only (such as on WSL2 or restricted container environments), `termway` proactively detects this and terminates with a descriptive error (on WSL2, see [FAQ](#frequently-asked-questions-faq) to remount as writable via `sudo mount -o remount,rw /tmp/.X11-unix`).
> - **Clipboard Support**: Bidirectional clipboard synchronization is fully supported across Wayland and XWayland applications. Copying inside applications via `Ctrl-C` (or mouse selection) synchronizes to the host clipboard via OSC 52, and pasting from the host via `Ctrl-V` (or terminal paste `Ctrl+Shift+V` / right-click) seamlessly pastes into the application via Bracketed Paste with full UTF-8 / multibyte character support.
> - **Shortcuts**: Press `Ctrl-Q` at any time to safely exit. Press `F12` to instantly save the current GUI display to a PNG image file (one-key screenshot).

### 3. Graphics Protocol Auto-Detection & Explicit Selection (`--kitty`, `--sixel`)
`termway` automatically detects terminal graphics protocol capabilities on startup:
- **Kitty-capable terminals** (Noctty, Kitty, Ghostty, WezTerm, etc.): Automatically uses Kitty Graphics Protocol.
- **Sixel-capable terminals** (Windows Terminal, VS Code integrated terminal, iTerm2, Foot, mlterm, RLogin, etc.): Automatically uses Sixel Graphics Protocol.
- **VTE-based terminals** (GNOME Terminal, xterm, etc.): Automatically falls back to Sixel protocol.

You can explicitly override the protocol using `--kitty` or `--sixel`, or via the `TERMWAY_FORCE_PROTOCOL` environment variable (`TERMWAY_FORCE_PROTOCOL=sixel|kitty`):

```bash
# Force Sixel protocol
./target/release/termway --sixel -- gvim

# Force Kitty protocol
./target/release/termway --kitty -- gvim

# Or via environment variable (useful in scripts or remote sessions)
TERMWAY_FORCE_PROTOCOL=sixel ./target/release/termway -- gvim
```

#### Kitty Graphics Protocol `f=101` (JPEG) Extension & Dynamic Fallback
For compatible terminals such as specially extended Noctty (an experimental fork not yet merged into upstream), `termway` supports Kitty Graphics Protocol extension format `f=101` (Baseline JPEG) powered by a pure Rust zero-allocation JPEG encoder. This reduces PTY transmission bandwidth for video frames and high-entropy scenes by ~80% compared to standard zlib. On non-supporting terminals (official upstream Noctty, Kitty, Ghostty, WezTerm, etc.), `termway` dynamically detects capabilities on startup and safely falls back to standard `f=32,o=z` (zlib).

> [!IMPORTANT]
> **Terminal Requirements & Stability Notes (Noctty / Ghostty)**
> 1. **Kitty JPEG Mode (`f=101`) Requirement**:
>    To utilize `f=101` JPEG streaming, a **specially extended build of Noctty (an experimental branch/fork not yet merged upstream) is required**. Official releases of Noctty, Ghostty, and Kitty do not support `f=101`; on these terminals, `termway` automatically falls back to standard `f=32,o=z` (zlib compression).
> 2. **Video Playback Stability on Noctty / Ghostty**:
>    In earlier versions of Noctty and Ghostty, receiving continuous high-frequency graphic streams (such as YouTube video playback) could trigger terminal crashes (SIGSEGV/aborts) due to internal GPU texture management and multi-threaded rendering queue pressure. **This issue has been resolved in Noctty 1.3.136**, enabling sustained high-FPS video streaming to run stably. Updating to Noctty 1.3.136 or later is recommended (on unpatched terminals such as Ghostty, continuous heavy graphic streams may still cause instability).

- CLI Options:
  - `--jpeg`: Force-enable Kitty `f=101` JPEG extension (auto-probing is recommended for non-supporting terminals)
  - `--no-jpeg`: Force-disable JPEG extension (use standard zlib `f=32,o=z`)
  - `--jpeg-quality <1-100>`: Set JPEG compression quality (default: `75`)
- Environment Variables:
  - `TERMWAY_KITTY_JPEG=1` / `true` (force enabled), `0` / `false` (force disabled), unset / `auto` (auto-detect)
  - `TERMWAY_JPEG_QUALITY=1..=100` (quality setting)
  - `TERMWAY_JPEG_SIMD=0` (force-disable AVX2/NEON SIMD and use pure scalar fallback)
  - `TERMWAY_PIPELINE=serial` (force-disable double-buffering and use serial execution)
  - `TERMWAY_RENDER=full` (redraw and scan the whole screen at every frame instead of only the changed area)

```bash
# Run with JPEG extension explicitly enabled
./target/release/termway --jpeg -- firefox
```

### 4. Font Cell Size Optimization (`--cell-size`, `TERMWAY_CELL_SIZE`)
For pixel-perfect mouse tracking, `termway` automatically sends `\x1b[16t` and `\x1b[14t` on startup. If your terminal emulator does not answer these queries, you can manually specify the font cell dimensions:

```bash
# CLI option: width x height
./target/release/termway --cell-size 10x22 -- gvim

# Or via environment variable
export TERMWAY_CELL_SIZE=10x22
./target/release/termway -- gvim
```

### 5. Performance Profiling & JSON Reporting (`--profile`, `TERMWAY_PROFILE_FILE`)

You can measure and profile latency and data throughput across every pipeline stage (Pixman rendering, damage tracking, Kitty/Sixel encoding, and terminal PTY writing):

- **CLI Option**: `--profile`
- **Environment Variables**:
  - `TERMWAY_PROFILE=1`: Enable profiler (equivalent to `--profile`)
  - `TERMWAY_PROFILE_FILE=<PATH>`: Automatically export the performance report to a JSON file on session exit (e.g. `TERMWAY_PROFILE_FILE=/tmp/profile.json`)

On exit (`Ctrl-Q`), a formatted summary is printed to `stderr`. If `TERMWAY_PROFILE_FILE` is set, the structured JSON report is written to that path:

```bash
# Profile with JSON report export
TERMWAY_PROFILE_FILE=/tmp/profile.json ./target/release/termway --profile -- firefox
```

Example JSON schema:
```json
{
  "duration_sec": 12.345,
  "render_frames": 136,
  "clean_skips": 12,
  "jobs_submitted": 136,
  "jobs_rendered": 136,
  "partial_frames": 45,
  "frames_dropped": 0,
  "avg_render_ms": 1.250,
  "max_render_ms": 3.400,
  "avg_damage_us": 45.200,
  "max_damage_us": 120.000,
  "avg_encode_ms": 2.100,
  "max_encode_ms": 4.500,
  "avg_write_ms": 0.850,
  "max_write_ms": 2.100,
  "total_bytes": 1258291,
  "kb_per_sec": 99.55,
  "trace_file": "/tmp/termway_trace.json"
}
```

### 6. Timeline Tracing & Perfetto Visualization (`--trace`, `TERMWAY_TRACE_FILE`)

Termway features an ultra-low-overhead, zero-allocation timeline tracer designed for nanosecond-to-microsecond pipeline diagnostics. Events are recorded into thread-local, fixed-size ring buffers (32 bytes per event) without heap allocation on the hot path, and exported upon exit or signal as standard Chrome Trace Event JSON (compatible with [ui.perfetto.dev](https://ui.perfetto.dev)).

- **CLI Options**:
  - `--trace`: Enable timeline tracing (Chrome Trace Event format).
  - `--trace-file <PATH>`: Destination path (supports `.gz` automatic gzip compression; defaults to `/tmp/termway_trace.json`).
  - `--trace-buffer <N>`: Per-thread ring capacity (e.g. `64k`, `256k`, `1m`; default `65536`).
  - `--trace-flush-secs <N>`: Periodically rotate and dump numbered snapshots every N seconds (e.g. `/tmp/termway_trace.1.json`).
  - `--trace-no-input`: Suppress mouse and key event tracing to protect against buffer overflow under high-frequency pointer movement.
- **Environment Variables**:
  - `TERMWAY_TRACE=1`: Enable timeline tracer (equivalent to `--trace`).
  - `TERMWAY_TRACE_FILE=<PATH>`: Output trace path (also implicitly enables tracing).
  - `TERMWAY_TRACE_BUFFER=64k`: Set ring capacity.
  - `TERMWAY_TRACE_FLUSH_SECS=10`: Periodic snapshot flush interval in seconds.
  - `TERMWAY_TRACE_NO_INPUT=1`: Disable input event tracing.

```bash
# Capture combined summary metrics and full timeline trace simultaneously
TERMWAY_PROFILE_FILE=/tmp/profile.json \
TERMWAY_TRACE_FILE=/tmp/termway_trace.json.gz \
  ./target/release/termway --profile --trace -- firefox

# Open https://ui.perfetto.dev in your browser and drag & drop /tmp/termway_trace.json.gz
# - Trace frame_id arrows across Render -> EnqueueSubmit -> BackendEncode -> BackendWrite
# - Inspect per-window state counter tracks (win_{id}_state: 0=minimized, 1=floating, 2=maximized)
# - View PTY write buffer congestion (TIOCOUTQ) and in-place coalesced pointer motions
```

**Real-Time & Post-Mortem Snapshots**:
- Sending `SIGUSR1` or `SIGUSR2` (`kill -USR1 $(pgrep termway)`) automatically writes a numbered trace snapshot (e.g. `/tmp/termway_trace.1.json`).
- If an unexpected panic occurs, Termway's emergency hook cleanly restores the terminal first, then safely flushes the trace buffer to disk for post-mortem analysis.
- When `--hud` and `--trace` are active simultaneously, the HUD overlay displays `Ovf` (dropped event count).

### 7. Shortcuts & Built-in Features

| Shortcut | Action | Description |
| :--- | :--- | :--- |
| `Ctrl-Q` | Safe Exit | Terminates the application and cleanly restores terminal raw mode and screen buffer |
| `F12` | One-Key Screenshot | Instantly saves the current GUI frame as a high-resolution PNG image (configurable via `TERMWAY_SCREENSHOT_DIR`, defaults to current directory) |
| `Ctrl-C` / Mouse Selection | Copy to Clipboard | Synchronizes the selected text to the host OS clipboard (Windows / macOS / Linux) via OSC 52 |
| `Ctrl-V` / Terminal Paste | Paste from Clipboard | Pastes text from the host clipboard directly into the application via Bracketed Paste with full UTF-8 / multibyte support |
| Middle Mouse Click | Paste Primary Selection | Pastes highlighted text via Wayland Primary Selection protocol (`zwp_primary_selection_v1`) |

### 8. Command Line Options

| Option | Argument | Description | Default |
| :--- | :--- | :--- | :--- |
| `--config` | `<PATH>` | Load TOML configuration file (also `TERMWAY_CONFIG`; precedence: CLI > Env > File) | `~/.config/termway/config.toml` |
| `--kitty` | - | Force Kitty Graphics Protocol | Auto-detected |
| `--sixel` | - | Force Sixel Graphics Protocol | Auto-detected |
| `--jpeg` | - | Force-enable Kitty Graphics Protocol JPEG extension (`f=101`) | Auto-probed |
| `--no-jpeg` | - | Force-disable JPEG extension (use standard zlib `f=32,o=z`) | Auto-probed |
| `--jpeg-quality` | `<1-100>` | Set JPEG compression quality (1..=100) | `75` |
| `--jpeg-subsampling` | `<MODE>` | Set JPEG subsampling (`4:4:4`, `4:2:2`, `4:2:0`, or `auto`; also `TERMWAY_JPEG_SUBSAMPLING`) | `4:2:0` |
| `--sixel-palette` | `<MODE>` | Set Sixel palette mode (`rgb332` or `adaptive`; also `TERMWAY_SIXEL_PALETTE`) | `rgb332` |
| `--shm` / `--no-shm` | - | Force-enable or disable Kitty local POSIX shared memory transfer (`t=s`; also `TERMWAY_KITTY_SHM`) | Auto-probed local / disabled over SSH |
| `--no-compress` | - | Transmit uncompressed raw RGBA (`f=32`) over Kitty PTY (also `TERMWAY_NO_COMPRESS=1`) | Disabled |
| `--pixel-mouse` | - | Force-enable SGR-Pixels (DEC 1016h) 1px precision mouse tracking | Auto-detected |
| `--no-pixel-mouse` | - | Force-disable SGR-Pixels (use standard cell mode) | Auto-detected |
| `--no-host-keyring` | - | Disable forwarding of host `org.freedesktop.secrets` keyring and host ambient D-Bus / Snap launcher shim routing into the isolated D-Bus session (also `TERMWAY_NO_HOST_KEYRING=1`) | Enabled (allow-listed) |
| `--no-osc52` | - | Disable OSC 52 host clipboard synchronization (also `TERMWAY_NO_OSC52=1`) | Enabled |
| `--no-wm` | - | Disable built-in window manager (no decorations or taskbar; maximizes clients cleanly for nested compositors such as `sway`, and uses full terminal rows in Kitty mode) | Enabled |
| `--transparent` / `--no-transparent` | - | Pass window alpha through to Kitty so the terminal background shows where windows are transparent (e.g. GTK themes with `background-color: rgba(...)`). Kitty only: disables partial overlays and JPEG; over the PTY only the 16x4-cell tiles a change touches are resent, while SHM transfers and frames not aligned to the cell grid resend the full frame; ignored with Sixel | Disabled |
| `--no-polkit` | - | Disable automatic startup of the Polkit authentication agent (also `TERMWAY_NO_POLKIT=1`) | Enabled |
| `--cell-size` | `<WxH>` | Specify font cell dimensions in pixels (e.g. `10x22`) | Auto-detected via SGR 14t |
| `--width` | `<PIXELS>` | Virtual display resolution width (`320..=7680`) | Auto-calculated from terminal |
| `--height` | `<PIXELS>` | Virtual display resolution height (`240..=4320`) | Auto-calculated from terminal |
| `--virtual-size` | `<WxH>` | Oversized virtual desktop size for viewport panning (e.g. `1920x1080`; also `TERMWAY_VIRTUAL_SIZE`) | Auto (matches viewport) |
| `--fps` | `<FPS>` | Target frame rate limit | `30` |
| `--scale` | `<FACTOR>` | Wayland output scale factor for HiDPI / fractional scaling (e.g. `1.25`, `1.5`, `2.0`) | `1.0` |
| `--hud` | - | Show real-time performance HUD overlay (FPS, encode time, bandwidth, damage tiles, and trace buffer overflow `Ovf`) | Disabled |
| `--adaptive` | - | Enable adaptive FPS, JPEG quality, and partial-overlay control loop (also `TERMWAY_ADAPTIVE=1`) | Disabled |
| `--profile` | - | Print stage-by-stage performance profiling report to stderr on exit (also enabled via `TERMWAY_PROFILE=1`; set `TERMWAY_PROFILE_FILE=<PATH>` for JSON output) | Disabled |
| `--gpu` / `--no-gpu` | - | Opt in/out of experimental runtime EGL/GBM + `zwp_linux_dmabuf_v1` GPU readback (`TERMWAY_GPU=1`) | Disabled (CPU Pixman) |
| `--gpu-device` | `<PATH>` | Override DRM render node path for `--gpu` (e.g. `/dev/dri/renderD128`; also `TERMWAY_GPU_DEVICE`) | Auto-detected |
| `--trace` | - | Enable zero-allocation timeline tracing (Chrome Trace Event JSON compatible with Perfetto) | Disabled |
| `--trace-file` | `<PATH>` | Trace output file destination (supports `.gz`; defaults to `/tmp/termway_trace.json`) | `/tmp/termway_trace.json` |
| `--trace-buffer` | `<N>` | Per-thread trace ring capacity (e.g. `64k`, `256k`, `1m`) | `65536` |
| `--trace-flush-secs` | `<N>` | Periodically rotate and dump numbered trace snapshots every N seconds | `0` (Disabled) |
| `--trace-no-input` | - | Suppress mouse/keyboard event tracing to protect buffer against high-frequency input | Disabled |
| `--no-splash` | - | Disable the animated startup splash screen while waiting for the first window | Disabled |
| `--demo` | - | Launch built-in GTK3 Wayland demo application | - |
| `--query` | - | Print diagnostic terminal capability report and exit | - |
| `-V`, `--version` | - | Print version information | - |
| `-h`, `--help` | - | Print help information | - |

---

## Frequently Asked Questions (FAQ)

### Q. Write error on `/tmp/.X11-unix` / X11 applications fail to start on WSL2 (Ubuntu)
**A.** On WSL2 with WSLg enabled, `/tmp/.X11-unix` is often mounted as read-only (`ro`) by default to share the host WSLg X11 socket. To allow `termway`'s internal XWayland server to create its isolated X11 display socket (`:10` and above), remount `/tmp/.X11-unix` as read-write (`rw`):

```bash
sudo mount -o remount,rw /tmp/.X11-unix
```

To automatically remount it on WSL2 startup, add the command to `/etc/wsl.conf`:

```ini
# /etc/wsl.conf
[boot]
command = "mount -o remount,rw /tmp/.X11-unix"
```

---

## Running Tests

`termway` comes with a comprehensive test suite (unit, integration, benchmark, and end-to-end tests: 283 tests total, plus 1 ignored encoder benchmark):

```bash
cargo test --release
```

---

## Background & Use Cases

### Why In-Terminal GUI?
Traditional remote GUI solutions (X11 Forwarding via `ssh -X`, VNC, RDP, or web-based desktops) require dedicated viewer clients, separate listening ports, and firewall exceptions.

`termway` encapsulates **all display output and input interactions directly into standard TTY/PTY input/output streams**:

1. **High-Security & Bastion Jump Hosts**:
   - Works in environments where SSH port forwarding is disabled (`AllowTcpForwarding no`) or external ports are blocked. If a standard SSH shell session connects, GUI applications work out-of-the-box.
2. **Persistent GUI Sessions via `tmux`**:
   - Run `termway` inside a `tmux` session. If your network connection drops, reconnect and run `tmux attach` to restore your working GUI session instantly without losing state.
3. **Portability**:
   - No need to install XQuartz on macOS or VcXsrv on Windows. Works on modern terminal emulators across Linux, macOS, and Windows.

### Comparison

| Feature | termway (In-Terminal GUI) | SSH X11 Forwarding (`ssh -X`) | Remote Desktop (VNC / RDP) |
| :--- | :--- | :--- | :--- |
| **Client Requirement** | **Supported Terminal (Kitty, WinTerm, etc.)** | X Server (XQuartz, VcXsrv, etc.) | Dedicated Viewer (TigerVNC, mstsc) |
| **Network Ports** | **SSH (22) Only** | SSH Port Forwarding required | Dedicated Ports (5900, 3389, etc.) |
| **Firewall / Bastion Resistance** | **Highest (Works wherever PTY works)** | Moderate (Requires port forwarding) | Low (Requires open ports) |
| **Session Persistence (tmux)** | **Fully Supported (Detach & Re-attach)** | Not Supported (Terminates on disconnect) | Supported on server |

---

## Documentation

Full technical documentation lives under [`docs/`](docs/README.md):

- **[Overview & Comparisons (`docs/overview.md`)](docs/overview.md)**: Background, why in-terminal GUI, comparison with SSH X11 / VNC / RDP, and key use cases.
- **[System Architecture & Design (`docs/architecture.md`)](docs/architecture.md)**: Static structure (module layering, class/ownership diagrams) and dynamic structure (startup sequence, async render pipeline, window state machine, hit-test routing).
- **[Requirements (`docs/requirements.md`)](docs/requirements.md) & [Testing (`docs/testing.md`)](docs/testing.md)**: Functional/non-functional requirements, traceability matrix, and suite specs (latest snapshot in [test-results.md](docs/reports/test-results.md)).
- **[User Guide (`docs/guides/usage.md`)](docs/guides/usage.md)**: Terminal compatibility, CLI flags, `TERMWAY_*` environment variables, shortcuts, and troubleshooting.
- **[Terminal Compatibility Matrix (`docs/guides/terminal-matrix.md`)](docs/guides/terminal-matrix.md)**: Primary-source protocol, mouse precision, OSC, and preset matrix across terminals.
- **[Architecture Decision Records (`docs/adr/`)](docs/adr/README.md)**: Key architectural decisions and trade-offs (e.g. [ADR-0001: Hybrid D-Bus Session Routing](docs/adr/0001-hybrid-dbus-session-routing.md), [ADR-0003: Zero-Allocation Timeline Tracer](docs/adr/0003-zero-allocation-time-line-tracer.md)).
- **[Subsystem Design Packs (`docs/design/`)](docs/design/README.md)**: Deep design packs for the [Async Pipeline & SIMD JPEG (`docs/design/pipeline/`)](docs/design/pipeline/README.md) and [Timeline Tracing (`docs/design/trace/`)](docs/design/trace/README.md).
- **[Reports (`docs/reports/`)](docs/reports/README.md)**: Quantitative pipeline benchmarks and test execution snapshots.
- **[Engineering Roadmap (`docs/roadmap.md`)](docs/roadmap.md)**: Completed optimization phases and future milestones.

---

## Contributing & Security

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) for Linux build prerequisites, test commands, and hot-path invariants, [CHANGELOG.md](CHANGELOG.md) for release history, and [SECURITY.md](SECURITY.md) for private vulnerability reporting.

---

## License

This project is licensed under the [MIT License](LICENSE).
