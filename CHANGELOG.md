# Changelog

All notable changes to **termway** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.32.2] - 2026-12-31

### Fixed
- **Modified Arrows, Delete And Page Up/Down Lost With Num Lock Or Caps Lock; Keypad Keys**: With the Kitty keyboard protocol the terminal adds the lock state (Caps Lock 64, Num Lock 128) to the modifiers of the keys that do not produce text, but [`src/protocol/keyboard.rs`](src/protocol/keyboard.rs) compared the parameters as exact strings: with Num Lock on, Shift/Ctrl+arrows, Home and End lost the modifier (`\x1b[1;130B` was a plain Down) and Delete, Page Up and Page Down did nothing (`\x1b[6;129~`). The lock bits are now dropped before the comparison. The keypad Enter, arrows, Home, End, Page Up, Page Down and Delete (`\x1b[57414u`, `\x1b[57417u`-`\x1b[57426u`) were typed into the application as private-use Unicode characters and now behave like the main keys with the same modifiers; keypad Insert is ignored like the main Insert. Covered by [`tests/unit_keyboard.rs`](tests/unit_keyboard.rs).

### Changed
- Bumped version to `0.32.2` and verified all 288 active tests (+ 1 ignored benchmark) across 21 Rust test suites.

## [0.32.1] - 2026-12-29

### Fixed
- **Zellij Pane Mouse Coordinate Fallback**: Inside a Zellij pane (non-empty `ZELLIJ` or `ZELLIJ_SESSION_NAME`), `query_pixel_mouse_support()` in [`src/terminal/query.rs`](src/terminal/query.rs) now falls back to SGR 1006 cell coordinates instead of treating inherited outer-terminal variables such as `GHOSTTY_RESOURCES_DIR` or `TERM_PROGRAM` as direct DECSET 1016 support; Zellij 0.46's pane PTY only reports SGR 1006 cell coordinates, so clicks previously landed at cell numbers interpreted as pixels. Explicit `--pixel-mouse` / `--no-pixel-mouse`, `config.toml`, and `TERMWAY_PIXEL_MOUSE` overrides still take precedence. Covered by [`tests/integration_pipeline.rs`](tests/integration_pipeline.rs).

### Changed
- Bumped version to `0.32.1` and verified all 283 active tests (+ 1 ignored benchmark) across 21 Rust test suites.

## [0.32.0] - 2026-12-25

### Added
- **Terminal-profile performance matrix** ([`tests/perf_terminal_profiles.rs`](tests/perf_terminal_profiles.rs)): benchmarks 7 terminal profiles (Local Kitty SHM, SSH Kitty zlib, SSH WezTerm without `p=`, Kitty transparent tiles, SSH Kitty JPEG, Sixel rgb332/adaptive) against 4 workloads (IDE typing, browser scroll, video in window, fullscreen redraw) and runs the real `TerminalBackend` over an unlimited or bandwidth-limited pipe. Prints Damage/Encode mean/p95/p99, KB/frame and Mbps@30fps; asserts only deterministic properties; `TERMWAY_BENCH_RES`, `TERMWAY_BENCH_ITERS` and `TERMWAY_BENCH_JSON` control resolution, iterations and JSON output.
- [`scripts/bench_terminals.sh`](scripts/bench_terminals.sh): launches each locally installed terminal (kitty, wezterm, ghostty, foot, xterm) or runs in `--here` mode for SSH/headless hosts, running `termway --profile` in the foreground TTY process group (falling back to `./termway-bench/<timestamp>` when run outside the repo) and aggregating the profile JSON into a comparison table.

### Changed
- **No Empty Redraw On Mouse Wheel Events**: Every wheel notch made termway compose and scan the whole screen before the client had answered; no pixel had changed, so the frame was discarded (`clean_skips`), and the client's commit then triggered the real redraw. Wheel events, the start of a `--virtual-size` pan, a click on the close button and the end of a window drag no longer request a redraw in [`src/compositor/input.rs`](src/compositor/input.rs); moving, resizing, maximizing, raising and panning still do. In a scripted Thunar session (60 wheel notches, 60 pointer moves) the discarded frames drop from about 80 to 39. Covered by [`tests/unit_compositor.rs`](tests/unit_compositor.rs).
- **SIMD Alpha Conversion With `--transparent`**: With `--transparent` every frame is converted from premultiplied to straight alpha, one pixel at a time; skipping the fully opaque and fully transparent pixels does not help translucent themes, where most pixels have an intermediate alpha. `unpremultiply_rgba_in_place` in [`src/compositor/renderer.rs`](src/compositor/renderer.rs) now converts 8 pixels at a time with AVX2 + FMA (detected at runtime) and 4 at a time with NEON on aarch64; other CPUs keep the lookup table. The output is byte-identical. On a 2560x1312 Thunar frame with a translucent theme the conversion drops from about 3.2 ms to 1.3 ms (AMD EPYC Genoa; NEON speed not measured on real hardware). Covered by [`tests/unit_compositor.rs`](tests/unit_compositor.rs).
- **Redraw Only The Changed Area**: Every frame cleared the whole screen, drew every window again and hashed every tile, even when a client had changed two rows of a list. `TermwayRenderer` now compares what it draws with the previous frame and clears, draws and converts to straight alpha only the 32x32 tiles touched by a change; `DamageTracker` scans only those tiles. Pixels and damage rectangles are byte-identical to a full redraw. When nothing changed, the frame is skipped but clients still get their frame callbacks, at most one every 16 ms after the first, so a minimized window that keeps animating no longer keeps a core busy. In a scripted Thunar session (2570x1334, `--transparent --scale 1.25`) the average render drops from 14.5 ms to 8.0 ms and the tile scan from 1.2 ms to 0.5 ms. Known limit: a client that changes its pixels without declaring any damage is not redrawn. `TERMWAY_RENDER=full` restores the full redraw ([ADR-0011](docs/adr/0011-partial-redraw-of-the-changed-area.md)); covered by [`tests/unit_compositor.rs`](tests/unit_compositor.rs) and [`tests/unit_damage_tracker.rs`](tests/unit_damage_tracker.rs).
- Bumped version to `0.32.0` and verified all 283 active tests (+ 1 ignored benchmark) across 21 Rust test suites.

### Fixed
- **Closed Popups And Tooltips Left On Screen**: A client that destroyed a popup or tooltip surface without committing any other surface (e.g. a GTK3 tooltip hidden by the wheel) did not request a redraw, so the closed popup stayed on screen until the next unrelated redraw. Destroying a `wl_surface` or an `xdg_popup` now requests one; known limit: destroying only a `wl_subsurface`, with its `wl_surface` kept and no commit, still does not, because Smithay does not report it ([`src/compositor/handlers/compositor.rs`](src/compositor/handlers/compositor.rs), [`src/compositor/handlers/xdg_shell.rs`](src/compositor/handlers/xdg_shell.rs)); covered by [`tests/unit_compositor.rs`](tests/unit_compositor.rs).
- **Profile JSON Key Unit (`max_write_ms`)**: Renamed the `max_write_us` JSON field in [`src/compositor/profile.rs`](src/compositor/profile.rs) to `max_write_ms` to match the millisecond value emitted by `CompositorMetrics::print_summary`.
- **Non-Positive Source Size Guard In Partial Redraw Damage**: Guarded `src.w <= 0.0 || src.h <= 0.0` in `mark_content_damage` ([`src/compositor/renderer.rs`](src/compositor/renderer.rs)) to fall back to marking the surface geometry instead of dividing by zero.

## [0.31.4] - 2026-12-21

### Fixed
- **Mouse Y Offset With `--virtual-size` (Cell Mouse)**: With `--virtual-size` that did not exceed the viewport (or after the terminal grew past it), without `--wm` and using Kitty graphics with cell mouse tracking, the backend reserved the bottom terminal row (`reserve_bottom_row`) but the frame height on resize and the cell mouse conversion reserved it only while `is_virtual_panning()` was true, so the mouse used a shorter cell than the frame and the pointer landed higher than the clicked row, by up to almost a cell near the bottom. Both now use the same image rows as the backend (`TerminalBackend::image_rows`) in [`src/compositor/mod.rs`](src/compositor/mod.rs); covered by [`tests/unit_compositor.rs`](tests/unit_compositor.rs).
- **Cell Size Re-Query After SIGWINCH (Font Changes)**: After a font change in the host terminal (e.g. Ctrl+Shift+= in kitty) termway kept the old cell size, so the frame no longer matched the cell grid and the terminal scaled every `--transparent` tile on its own (seams between tiles, mostly inside Zellij). On SIGWINCH termway now applies the new grid with the current cell; once the SIGWINCHs stop for 150 ms (one query per window drag) it sends `\x1b[16t` again (not `\x1b[14t`, which reports the whole host window inside Zellij) between two frames through the backend's control queue (`TerminalControlSender`, so the main loop never waits on the stdout lock held by a slow frame write), and applies the reported cell to the frame, the damage tracker and the tile grid. One query at a time: while a cell reply is awaited (startup included, up to 5 s) the next re-query waits for the reply or the timeout; after a resize only the cell reply is accepted, and the first one closes the window. A cell forced with `--cell-size`, `TERMWAY_CELL_SIZE` or `config.toml` is never re-queried nor replaced. Known limits: a font change that keeps the same rows and columns sends no SIGWINCH and is applied on the next resize; a reply carries no query id, so a reply that arrives more than 5 s late is taken as the reply to the next query, and the cell stays old until the next SIGWINCH. Covered by [`tests/unit_terminal.rs`](tests/unit_terminal.rs), [`tests/unit_compositor.rs`](tests/unit_compositor.rs) and [`tests/unit_pipeline.rs`](tests/unit_pipeline.rs).

### Changed
- Bumped version to `0.31.4` and verified all 270 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.31.3] - 2026-12-19

### Fixed
- **Polkit Authentication Agent Compatibility & Non-Blocking Startup (`gparted` / `pkexec`)**: Restored `GDK_BACKEND=x11,wayland` in `PolkitAgent::start_with_xauth` ([`src/session/mod.rs`](src/session/mod.rs)) under per-session `0o600` `Xauthority` auth (preventing Ubuntu's `policykit-1-gnome` from immediately cancelling its dialog under Wayland), removed blocking `thread::sleep(200ms)` / `thread::sleep(300ms)` on the compositor thread in favor of a non-blocking 500ms `polkit_started_at` event-loop wait in [`src/compositor/mod.rs`](src/compositor/mod.rs), and matched Wayland Polkit windows by client PID (`get_credentials`) so localized titles are not miscounted as main client windows.

### Changed
- Bumped version to `0.31.3` and verified all 254 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.31.2] - 2026-12-19

### Security
- **`--no-host-keyring` Isolation & `secret_bridge` Hardening**: Omitted capturing `ambient_dbus_address` when `--no-host-keyring` is set in [`src/session/mod.rs`](src/session/mod.rs), disabling both `LauncherShims` generation and `dbus_address_for_client()` ambient fallback. Enforced explicit deny-by-default path and `(interface, member)` allow-list in `is_allowed_secret_call` plus `is_allowed_secret_signal` in [`src/session/secret_bridge.rs`](src/session/secret_bridge.rs), added checked `parse_fixed_header` arithmetic, resilient oversized-message draining (up to 64 MiB) / malformed-message skipping (`Message::read_from_resilient`), and 30s TTL eviction on `PendingReplies`.
- **`--gpu` Linear `dmabuf` `SIGBUS` Prevention, LRU Cache Bound & DRM Node Validation**: Added `open_drm_node_nonblocking` (`O_NONBLOCK`) and `validate_drm_render_node_fd` (`S_IFCHR`, DRM major 226) in [`src/compositor/gpu.rs`](src/compositor/gpu.rs), enforced `validate_dmabuf_params` (fourcc, dimensions, `1..=4` planes, `i32::try_from` offsets/strides, checked span math) across `dmabuf_imported` ([`src/compositor/handlers/compositor.rs`](src/compositor/handlers/compositor.rs)), `readback_dmabuf`, and `readback_linear_dmabuf`. Restricted `mmap` in `readback_linear_dmabuf` to real kernel `dma-buf` fds (with upfront size verification) and routed non-dmabuf backings (`memfd`/files) through `EINTR`-safe `pread` so `ftruncate` returns `Err` instead of raising `SIGBUS`. Bounded `TermwayState::dmabuf_readbacks` ([`src/compositor/state.rs`](src/compositor/state.rs)) with LRU eviction (256 MiB / 64 entries).

### Fixed
- **Non-Blocking OSC Control Queue & `TerminalBackend` Shutdown Safety (`INV-1` / `INV-5`)**: Added bounded `control_queue` and `TerminalControlSender` in [`src/backend/terminal.rs`](src/backend/terminal.rs) to route OSC 2/22 ([`src/compositor/state.rs`](src/compositor/state.rs)) and OSC 52 ([`src/compositor/handlers/seat.rs`](src/compositor/handlers/seat.rs)) through the backend worker thread to `output_fd`, eliminating main-thread `stdout.lock()` stalls during `writev()`. Replaced all `.lock().unwrap()` / `cvar.wait().unwrap()` in `TerminalBackend` with poison-safe recovery, added `WriteExitGuard` and spawn-failure signaling to prevent shutdown deadlocks, avoided overwriting `w_guard.ready` during shutdown (`INV-1`), and called idempotent `TerminalBackend::shutdown()` + `drop(_guard)` before profile summary output in [`src/compositor/mod.rs`](src/compositor/mod.rs).

### Changed
- Bumped version to `0.31.2` and verified all 254 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.31.1] - 2026-12-19

### Security
- **XWayland `Xauthority` Authentication (`-ac` Removal)**: Removed `-ac` from the Xwayland wrapper in [`src/compositor/mod.rs`](src/compositor/mod.rs) and enforced per-session 128-bit `MIT-MAGIC-COOKIE-1` authentication (`FamilyLocal` + `FamilyWild`, written `0o600` with `O_NOFOLLOW`) via `-auth` and `connect_to_stream_with_auth_info` for `x11rb`. Propagated `XAUTHORITY` to spawned clients, Polkit, and D-Bus activation env, restricted `allow_selection_access` to active (focused) X11 windows in [`src/compositor/xwayland.rs`](src/compositor/xwayland.rs), and switched `PolkitAgent` to `GDK_BACKEND=wayland,x11`.
- **`XDG_RUNTIME_DIR` TOCTOU Hardening & Private `0o600` Default Outputs**: Replaced `exists()` + `create_dir_all()` in [`src/compositor/env.rs`](src/compositor/env.rs) with race-free `O_DIRECTORY | O_NOFOLLOW` + `fstat` validation (`validate_runtime_dir`) and atomic `DirBuilder::mode(0o700)` creation with randomized `tempdir` fallback. Routed default trace (`$XDG_RUNTIME_DIR/termway_trace-<pid>.json`), GUI state, profile, screenshot, debug log, and Polkit log outputs through `open_private_write` / `write_private_file` (`0o600` + `O_NOFOLLOW`).
- **Stale Shim Directory Guards**: Required `pid > 0`, non-symlink, and `is_dir()` in `remove_stale_shim_dirs` ([`src/session/mod.rs`](src/session/mod.rs)).

### Fixed
- **Public Safe API UB Fixes**: Added `usize` `checked_mul` / `checked_add` bounds checks and byte-wise tail loads (removing unaligned `*const u32` casts) in [`src/display/framebuffer.rs`](src/display/framebuffer.rs) and [`src/display/damage.rs`](src/display/damage.rs). Added `sanitize_jpeg_backend`, upfront `<= 65535` / buffer-length validation, and moved all three AVX2 MCU paths (4:2:0 / 4:2:2 / 4:4:4) into `#[target_feature(enable = "avx2")]` helper methods in [`src/protocol/jpeg.rs`](src/protocol/jpeg.rs).
- **Multithreaded Env Mutation & `TERMWAY_*=0` Precedence**: Reordered `TermwayCompositor::new` and `SessionManager::with_options` so `ensure_xdg_runtime_dir`, `init_log_path` (`OnceLock`), test-hook snapshotting, `XWayland::spawn` (temporary `PATH` wrapper), and `import_host_current_desktop` finish strictly while single-threaded before spawning relay or encode/write threads. Dropped `set_var("DISPLAY")` and in-loop `remove_var("TERMWAY_TEST_*_NOW")`, retained `runtime_dir` for `Drop`, exposed `pub(crate) parse_env_bool_flag` in [`src/config.rs`](src/config.rs) so `TERMWAY_TRACE=0` / `TERMWAY_PROFILE=0` / `TERMWAY_NO_*=0` evaluate to `false`, and trusted resolved `EngineConfig` fields as the single source of truth.

### Changed
- Updated `rustix` from `1.1.5` to `1.1.6` in `Cargo.lock`.
- Added commit message rationale guidelines (`## 5. Git Commit Message Rules`) to [`AGENTS.md`](AGENTS.md).
- Bumped version to `0.31.1` and verified all 245 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.31.0] - 2026-12-16

### Added
- **Transparent Window Backgrounds (`--transparent` / `--no-transparent`)**: Opt-in mode that clears the desktop to alpha 0 and converts Pixman's premultiplied buffer to straight RGBA in place (no hot-path allocation), so window alpha (e.g. GTK themes with `background-color: rgba(...)`) reaches Kitty and the terminal's own background shows through; server-side decorations, indicators, and the splash stay opaque. Kitty only: partial overlays and JPEG (`f=101`) are disabled. Over the PTY (zlib `o=z` or `--no-compress`) a frame aligned to the cell grid is sent as a fixed grid of 16x4-cell tiles with image ids `16+n`, each one replacing itself, so a change resends only the tiles it touches and no image ever lies over another ([ADR-0010](docs/adr/0010-transparent-mode-cell-aligned-tiles.md)); SHM transfers and frames not aligned to the cell grid resend the full `f=32` frame. Ignored with a warning on stderr under Sixel. Configurable via `--transparent` / `--no-transparent` and `transparent` in `config.toml` (precedence CLI > file > default `false`, reported by `--query`); output without the flag is unchanged ([ADR-0009](docs/adr/0009-transparent-mode-straight-alpha.md)); covered by [`tests/unit_compositor.rs`](tests/unit_compositor.rs), [`tests/unit_config.rs`](tests/unit_config.rs), [`tests/unit_kitty_partial_overlays.rs`](tests/unit_kitty_partial_overlays.rs), and [`tests/unit_pipeline.rs`](tests/unit_pipeline.rs).
- **Phase 42 (`kitty_placement_id` Config Support, G-18)**: Added `kitty_placement_id = "auto" | true | false` under `[protocol]` in [`src/config.rs`](src/config.rs) (precedence `TERMWAY_KITTY_PLACEMENT_ID > config.toml > auto`, wired into `TermwayCompositor` and `--query`), updated [`docs/guides/usage.md`](docs/guides/usage.md), and omitted `TERMWAY_SCALE` per [ADR-0008 §2.4](docs/adr/0008-config-file-precedence.md).

### Fixed
- **Perfetto Thread Track Separation & Damage Pixels**: Changed `ThreadRole::tid()` in [`src/trace/event.rs`](src/trace/event.rs) to 1-based IDs (`Main=1`, `AsyncRender=2`, `AsyncWrite=3`) so Perfetto UI no longer collides `tid=0` tracks with `pid=1`, and recorded actual `damaged_px` totals in `EventId::DamageScan` traces.
- **Phase 42 (Container XWayland Auto-Setup, Snap ELF Fast-Reject, RFC 1952 `.gz` Trace & X11 Fallback)**:
  - **G-15**: [`ensure_x11_unix_dir_at`](src/session/mod.rs) / `check_x11_unix_writability` now automatically creates `/tmp/.X11-unix` with sticky `0o1777` permissions when `/tmp` is writable, enabling XWayland out-of-the-box in bare Docker containers.
  - **G-16**: [`is_snap_command`](src/session/mod.rs) now checks regular files only, skips `\x7fELF` binaries immediately, and bounds wrapper inspection to the first 4 KiB instead of reading entire binaries with `read_to_string`.
  - **G-17**: Added [`compress_gzip_rfc1952`](src/trace/writer.rs) (`miniz_oxide` raw DEFLATE + 10-byte RFC 1952 header + IEEE CRC-32 + ISIZE trailer) so `.gz` trace files written under `--no-default-features` are valid GZIP streams.
  - **G-19**: Documented the out-of-bounds `current_hash = 0` sentinel fallback in [`src/display/damage.rs`](src/display/damage.rs) and tightened [`TermwayState::surface_for_x11`](src/compositor/state.rs) so multi-window X11 sessions do not heuristically cross-bind unassociated Wayland surfaces.

### Changed
- Bumped version to `0.31.0` and verified all 238 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.30.0] - 2026-12-15

### Fixed
- **Phase 40 (PTY Output / Shutdown Hardening & D-Bus Setup Timeout)**:
  - Bounded consecutive `EAGAIN` `poll` stalls in [`src/backend/vectored.rs`](src/backend/vectored.rs) (`writev_all_cancellable`, 5s default no-progress ceiling) with stack `iovec` fast path and cancellation hook wired to `EXIT_REQUESTED` / `TerminalBackend::cancel_writes` so `Drop::join()` cannot hang forever when a PTY is clogged.
  - Added `BackendMetrics::write_errors` accounting and rate-limited error logging in [`src/backend/terminal.rs`](src/backend/terminal.rs), skipping unnecessary `stdout.lock()` when `output_fd != STDOUT_FILENO`.
  - Applied `SO_RCVTIMEO` / `SO_SNDTIMEO` (3s setup ceiling) and call deadlines to blocking D-Bus setup calls in [`src/session/secret_bridge.rs`](src/session/secret_bridge.rs) while clearing timeouts in `into_relay()` so idle relay threads remain unaffected.
- **Phase 41 (Terminal Input/Response Parser Hardening & RAII Probe Integration)**:
  - Updated [`KeyboardParser`](src/protocol/keyboard.rs) to consume invalid UTF-8 bytes and interrupted/malformed CSI prefixes immediately instead of stalling short buffers, and ignored parameterized CSI `'c'` responses so stray DA replies cannot trigger `ShiftRight`.
  - Replaced loose substring scanning in `process_terminal_input` with strict byte-level `find_terminal_size_response` syntax/range validation gated to the 5s startup query window (`\x1b[16t`/`\x1b[14t`).
  - Unified raw-mode terminal probing under RAII `ProbeTermGuard` (and `ProbeShmGuard`) in [`src/terminal/query.rs`](src/terminal/query.rs), and integrated `XTVERSION` (`CSI > 0 q`) into `query_graphics_protocol_via_da` with `CACHED_XTVERSION` reuse so SSH sessions from Kitty/WezTerm/Ghostty/Noctty automatically trust Kitty graphics without falling back to Sixel while preserving VS Code/xterm.js Sixel fallback.

### Changed
- Bumped version to `0.30.0` and verified all 207 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.29.1] - 2026-12-13

### Fixed
- **WezTerm Placement ID Duplication (#1)**: Omitted explicit `p=1` on Kitty placements when running under WezTerm (detected via `XTVERSION` with Secondary DA barrier, falling back to `WEZTERM_PANE` / `TERM_PROGRAM` / `TERM`, overridable via `TERMWAY_KITTY_PLACEMENT_ID=0|1` and reported by `--query`), preventing WezTerm's `VecStorage::set_cell` from doubling underlying canvas placements on partial overlay updates while preserving `p=1` for Noctty and other terminals ([ADR-0002 §8.5](docs/adr/0002-fixed-image-id-partial-placement.md)).

### Added
- Added `TERMWAY_KITTY_PLACEMENT_ID` unit tests in [`tests/unit_kitty_encoder.rs`](tests/unit_kitty_encoder.rs) alongside the `WezCells` model tests in [`tests/unit_kitty_partial_overlays.rs`](tests/unit_kitty_partial_overlays.rs) and updated [`docs/guides/terminal-matrix.md`](docs/guides/terminal-matrix.md), [`docs/testing.md`](docs/testing.md), and test reports.

### Changed
- Bumped version to `0.29.1` and verified all 198 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.29.0] - 2026-12-12

### Added
- **Phase 38 (musl Static Build, Distro Packaging & Terminal Matrix)**:
  - Added primary-source terminal compatibility matrix ([`docs/guides/terminal-matrix.md`](docs/guides/terminal-matrix.md)) covering Kitty, Ghostty, WezTerm, Noctty, Foot, Windows Terminal, VS Code Integrated Terminal, iTerm2, mlterm, RLogin, xterm, and GNOME Terminal/VTE.
  - Added Debian/Ubuntu packaging script ([`scripts/package_deb.sh`](scripts/package_deb.sh)), Fedora/RHEL RPM spec ([`packaging/rpm/termway.spec`](packaging/rpm/termway.spec)), Arch Linux AUR recipe ([`packaging/aur/PKGBUILD`](packaging/aur/PKGBUILD)), and Alpine-based `x86_64-unknown-linux-musl` static build Dockerfile & helper ([`packaging/musl/Dockerfile`](packaging/musl/Dockerfile), [`scripts/build_musl_static.sh`](scripts/build_musl_static.sh)).
  - Updated [`.github/workflows/release.yml`](.github/workflows/release.yml) to emit `.deb` packages (`amd64` / `arm64`) and static `x86_64-unknown-linux-musl` release archives on `v*` tags.
- **Phase 39 (Experimental Opt-In `--gpu` / `zwp_linux_dmabuf_v1` & Runtime EGL/GBM Readback)**:
  - Added [`src/compositor/gpu.rs`](src/compositor/gpu.rs) with zero-new-crate runtime `dlopen`/`dlsym` loader for `libgbm.so.1`, `libEGL.so.1`, and `libGLESv2.so.2`, GPU-to-CPU dmabuf readback into pre-allocated RGBA8888 buffers, and pure-CPU linear dmabuf `mmap`/`sync` fallback (`readback_linear_dmabuf`).
  - Wired opt-in `zwp_linux_dmabuf_v1` (`DmabufState` / `DmabufHandler` / Z-order `TermwayRenderElement` compositing) behind `--gpu` / `--no-gpu` / `--gpu-device <PATH>` (`TERMWAY_GPU`, `TERMWAY_GPU_DEVICE`, and `gpu` / `gpu_device` in `config.toml`), plus `GPU / dmabuf` capability probing in `termway --query`, preserving default GPU-less CPU `PixmanRenderer` behavior for headless SSH hosts.
  - Added [`tests/unit_gpu_dmabuf.rs`](tests/unit_gpu_dmabuf.rs) covering GPU probing, linear `Argb8888`/`Xrgb8888`/`Abgr8888` + `Y_INVERT` dmabuf readback, opt-in dmabuf global gating, fallback behavior, and config precedence.

### Changed
- Bumped version to `0.29.0` and verified all 191 active tests (+ 1 ignored benchmark) across 20 Rust test suites.

## [0.28.0] - 2026-12-12

### Added
- **Phase 35 (`config.toml` & ADR-0008)**: Added zero-dependency TOML configuration parser and layered resolver (`src/config.rs`, `--config <PATH>`, `TERMWAY_CONFIG`, `$XDG_CONFIG_HOME/termway/config.toml` / `$HOME/.config/termway/config.toml`) enforcing strict **CLI > Env > File > Default** precedence, provenance reporting in `termway --query`, and [ADR-0008](docs/adr/0008-config-file-precedence.md).
- **Phase 36 (Virtual Desktop Panning `--virtual-size`)**: Added `--virtual-size <WxH>` (`TERMWAY_VIRTUAL_SIZE` / `virtual_size` in `config.toml`) decoupling the logical Wayland/XWayland desktop from the terminal viewport, with viewport-offset rendering, edge scrollbar indicators, taskbar pan controls (`[<] [>] [^] [v] [Pan:x,y]`), `pan_viewport_to_window` on chip click, and `Shift+Middle` canvas panning.
- **Phase 37 (`zwp_text_input_v3` Preedit HUD & Pointer Capture)**: Added `zwp_text_input_v3` `preedit_string` / `set_cursor_rectangle` tracking with framebuffer preedit/commit-flash HUD and `[IME: ...]` taskbar indicator, plus `zwp_pointer_constraints_v1` (pointer lock/confinement) and `zwp_relative_pointer_v1` (`wl_pointer` relative motion deltas).

### Changed
- Bumped version to `0.28.0` and verified all 186 active tests (+ 1 ignored benchmark) across 19 Rust test suites.

## [0.27.0] - 2026-12-12

### Added
- **Phase 32 (`wp_presentation` & `--adaptive`)**: Registered the `wp_presentation` Wayland global and emitted presentation feedback tied to the compositor's `CLOCK_MONOTONIC` frame pacing; added `--adaptive` / `TERMWAY_ADAPTIVE=1` closed-loop controller (`AdaptiveController` + `TIOCOUTQ` backpressure / p99 write latency telemetry + `adaptive_history` JSON output in `--profile`) dynamically tuning FPS, JPEG quality, and Kitty partial-overlay area threshold (`25..=95%`).
- **Phase 33 (Local Kitty POSIX SHM `t=s` & Uncompressed `f=32`)**: Added automatic local non-SSH POSIX shared memory transfer (`a=T,t=s,f=32`, `--shm` / `--no-shm` / `TERMWAY_KITTY_SHM`, SHM capability probing in `--query`, and bounded ring-buffer `shm_unlink` cleanup on `Drop`), uncompressed raw RGBA `f=32` mode (`--no-compress` / `TERMWAY_NO_COMPRESS`), and `benchmark_kitty_local_transport_comparison` in `tests/perf_pipeline.rs`.
- **Phase 34 (JPEG Subsampling & Sixel Median-Cut Palette)**: Added `--jpeg-subsampling <4:4:4|4:2:2|4:2:0|auto>` (`TERMWAY_JPEG_SUBSAMPLING`) with bit-exact (INV-4) scalar, AVX2, and NEON kernels plus zero-allocation crisp-UI/text vs smooth-image `auto` classification; added `--sixel-palette <rgb332|adaptive>` (`TERMWAY_SIXEL_PALETTE`) with a pre-allocated RGB555 histogram Median-Cut 256-color quantizer gated by hysteresis (`>= 15` frames and `>= 50%` dirty bands) to preserve `SixelStreamEncoder`'s 6px dirty-band cache.

### Changed
- Bumped version to `0.27.0` and verified all 178 active tests (+ 1 ignored benchmark) across 18 Rust test suites.

### Fixed
- Disabled the server-side decoration flag (`has_ssd = false`) under `--no-wm` in `src/compositor/xwayland.rs` and documented SGR 1006 cell-quantization click behavior in `docs/guides/usage.md` FAQ.
- Skipped redundant no-op `wl_pointer.motion` frames on mouse wheel ticks and duplicate `Move`/`Drag` events when pointer focus, surface origin (`TermwayState::last_pointer_surface_origin`), and location are unchanged, preventing Xwayland `xwayland-pointer` ↔ `xwayland-relative-pointer` `XI_DeviceChanged` ping-pong that caused Chromium/Chrome (Ozone/X11) to drop scroll deltas while preserving ADR-0004 frame separation.

## [0.26.2] - 2026-12-12

### Changed
- Bumped version to `0.26.2` and updated release documentation and test report.
- Migrated constant-size `chunks_exact` / `chunks_exact_mut` loops across `src/` and tests to `as_chunks` / `as_chunks_mut` for Rust 1.100 Clippy compliance, and cleaned up `aarch64` Clippy warnings in `framebuffer`, `jpeg`, `jpeg_simd::neon`, `kitty`, and `sixel`.

### Fixed
- Fixed ARM NEON 4:2:0 chroma subsampling in `extract_mcu_neon` (`src/protocol/jpeg_simd/neon.rs`) to retain both low and high 4-pixel halves of even rows instead of doubling the odd row's high half, restoring INV-4 bit-exact parity with scalar JPEG across full images and strided subrectangles.
- Granted `contents: read` and `checks: write` permissions to the `security-audit` job in `.github/workflows/ci.yml` so `rustsec/audit-check@v2` can publish Check Run reports without HTTP 403 errors.

## [0.26.1] - 2026-12-12

### Changed
- Bumped version to `0.26.1` and updated release documentation and test report.

### Fixed
- Synchronized X11 server input focus (`XSetInputFocus` + `WM_TAKE_FOCUS` via `sync_x11_input_focus`) and preserved parent keyboard focus across XWayland override-redirect popups and `unassociated_surfaces` commits (fixing Chrome bookmark folder and `⋮` menu immediate self-dismissal), alongside `XWaylandShellHandler::surface_associated` cleanup/redraw.
- Made the `[×]` titlebar close button send a graceful `WM_DELETE_WINDOW` / `xdg_toplevel.close` request instead of immediately `SIGKILL`ing the client process, and added a `SIGTERM` grace wait (up to 500ms) before falling back to `SIGKILL` in `TermwayCompositor::drop` (fixing Chrome "didn't shut down correctly" warnings on relaunch).

## [0.26.0] - 2026-12-12

### Added
- Standalone `fuzz/` (`cargo-fuzz`) workspace with four parser fuzz targets (`sgr_mouse`, `keyboard_stdin`, `terminal_query`, `dbus_message`).
- Supply-chain policy configuration (`deny.toml`) and CI lint/fmt/audit/fallback/expanded `aarch64` QEMU SIMD verification gates in `.github/workflows/ci.yml`.
- Deterministic Kitty & 1080p JPEG encoded byte-budget assertions in `tests/perf_pipeline.rs`.
- [ADR-0007](docs/adr/0007-trust-boundary-defaults.md) codifying default-enabled + opt-out trust boundaries (`OSC 52`, Secret Service bridge, Polkit).
- Lightweight Wayland interop protocols in `TermwayState`: `wp_cursor_shape_v1` (`CursorShapeManagerState`), `xdg_output_v1` (`OutputManagerState::new_with_xdg_output`), `xdg_activation_v1` (`XdgActivationState` + urgent taskbar highlight cleared on raise/restore), and SHM `ABGR8888`/`XBGR8888` advertisement.

### Changed
- Bumped version to `0.26.0` and verified all 167 active tests (+ 1 ignored benchmark) across 18 Rust test suites.
- Cleaned up workspace-wide `clippy` warnings (`-D warnings`) and `rustfmt` formatting, and removed obsolete `xvfb`/`openbox` CI dependencies.
- Migrated simple `libc` calls (`isatty`, `getuid`, `kill`, `access`) to `std::io::IsTerminal` and safe `nix` wrappers while preserving signal-safe `RawModeGuard` and zero-allocation `writev`/`ioctl` paths.

## [0.25.0] - 2026-12-11

### Added
- Multiple disjoint partial overlays (`i=2..9`, up to 8 overlays) in `KittyStreamEncoder` ([ADR-0006](docs/adr/0006-multiple-disjoint-partial-overlays.md)) to avoid bounding-box blowup on sparse/distant updates, accompanied by `tests/unit_kitty_partial_overlays.rs`.
- `--no-wm` CLI flag to disable built-in window decorations and taskbar for nested compositors (e.g. `sway`), reclaiming the bottom row in Kitty mode via explicit `TerminalBackend::reserve_bottom_row`.
- `Alt` and `Super` modifier forwarding (`KeyCode::ModChar`, `KeyCode::ModKey`) across Kitty `CSI u` (including F11/F12 `57386`/`57387`), `CSI 1;<mods>`, `CSI <num>;<mods> ~`, and legacy `ESC+char` sequences.
- Unit tests covering `Alt`/`Super`/legacy Alt parsing, selection clear cancellation in `pending_selection_reads`, `--no-wm` hover/minimize guards, and `find_xwayland_in_path` nested wrapper skipping (166 active tests + 1 ignored benchmark).

### Changed
- Bumped version to `0.25.0` and verified all 166 active tests (+ 1 ignored benchmark) across 18 Rust test suites.
- Integrated `ichelema-local-patches` with review follow-up hardening; renumbered planned roadmap ADRs in `docs/roadmap.md` and `docs/adr/README.md` to `ADR-0007` (trust boundary defaults) and `ADR-0008` (config precedence) to accommodate accepted `ADR-0006`.
- Reduced unnecessary full-screen terminal clears (`needs_clear`) on WM minimize/restore/maximize/close actions in favor of tile damage tracking.
- **API Change**: `KittyStreamEncoder::encode_subimage_into` now takes `image_id: u32` and appends to `output` instead of clearing it.

### Fixed
- Send Kitty image delete commands with `q=2` so multiplexers such as Zellij do not echo replies as keystrokes.
- Defer OSC 52 clipboard reads until after `display.dispatch_clients()` so newly committed selections are forwarded immediately instead of one selection behind (and cancel pending reads on selection clear).
- Re-send `configure` once for maximized windows that initially commit at a different size (e.g., nested wlroots compositors).
- Skip parent `termway_wrap_*` Xwayland wrappers in `PATH` and restore `PATH` after `XWayland::spawn`.
- Exit cleanly on TTY hangup/EOF instead of spinning at 100% CPU, while keeping non-TTY `stdin` EOF non-fatal.
- Ignore Kitty key release events (`!is_press`), prevent unterminated `>= 16B` CSI sequences from falling back to `Alt + '['`, guard `covered_area > 0` in Kitty partial encoding, and guard `--no-wm` against edge resize cursors and unreachable minimizes.

## [0.24.0] - 2026-11-22

### Changed
- Bumped version to `0.24.0` and verified all 156 tests across 17 Rust test suites.
- Standardized OSS repository structure: added `CHANGELOG.md`, `CONTRIBUTING.md`, `SECURITY.md`, `AGENTS.md`, and `.github/` Issue/PR templates.
- Normalized `docs/` layout to lowercase `kebab-case`: moved `docs/demo.gif` to `docs/assets/demo.gif`, moved `docs/pipeline/` and `docs/trace/` under `docs/design/`, renamed `ARCHITECTURE.md` / `ROADMAP.md` to `architecture.md` / `roadmap.md`, and split `SPECIFICATION.md` into `requirements.md`, `testing.md`, and `reports/test-results.md`.
- Added `docs/README.md`, `docs/overview.md`, `docs/guides/usage.md`, and `docs/reports/README.md`.
- Aligned `docs/architecture.md`, `docs/roadmap.md`, `docs/testing.md`, `docs/reports/`, and README test counts with `v0.24.0`.

## [0.23.0] - 2026-11-14

### Security
- Hardened D-Bus Secret Service bridge, OSC 52 clipboard handling, runtime directory (`XDG_RUNTIME_DIR`) checks, and input size limits.

## [0.22.0] - 2026-11-12

### Changed
- Prevented Kitty false-positives in VS Code integrated terminal and preferred Sixel protocol.
- Removed obsolete `--wayland` CLI option.

## [0.21.0] - 2026-11-11

### Added
- Added 8-direction window resizing and partial off-screen window dragging.

### Fixed
- Resolved pointer mutex self-deadlock in cursor image handling and immediately updated resize arrow cursors on hover.
- Fixed CSD resize hit geometry, SSD titlebar drag, and client grab release.

## [0.20.0] - 2026-11-09

### Added
- Split encode and PTY write into a double-buffered asynchronous pipeline (`writev` scatter-gather output, AVX2 & ARM NEON SIMD baseline JPEG encoder, ADR-0005).

## [0.19.0] - 2026-11-09

### Fixed
- Separated Wayland `wl_pointer.frame` events and added horizontal scroll support (`WheelLeft` / `WheelRight`, ADR-0004).

## [0.18.0] - 2026-11-08

### Added
- Added zero-allocation timeline tracer (`--trace`, Chrome Trace Event JSON for Perfetto, `frame_id` async flows, WM state tracks, snapshot rotation, panic flush, ADR-0003).

## [0.17.0] - 2026-11-07

### Fixed
- Improved multi-batch XKB Unicode keymap rollover tests and popup focus handling.

## [0.16.1] - 2026-11-07

### Changed
- Updated documentation for Windows Terminal Sixel and Noctty `1.3.136`.

## [0.16.0] - 2026-11-03

### Added
- Added signal-safe and panic-safe terminal restoration, `--query` capability diagnostics, and p99 latency profiling.

## [0.1.0] - [0.15.0] - 2026-10-08 to 2026-11-01

### Added
- Built Smithay headless Wayland compositor + XWayland backend (replacing legacy Xvfb engine), Kitty & Sixel graphics encoders with partial placement and dirty-band caching, AVX2/NEON damage tracking, fractional scaling (`--scale`), hybrid D-Bus session routing, Polkit integration, OSC 52 / Primary Selection clipboard sync, OSC 2 title sync, OSC 22 cursor shapes, SGR-Pixels (`1016h`), `zlib-ng` SIMD compression, and Kitty `f=101` JPEG support.
