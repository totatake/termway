use std::env;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::sync::OnceLock;

use crate::protocol::TINY_1X1_JPEG_BASE64;

static CACHED_XTVERSION: OnceLock<String> = OnceLock::new();

/// RAII guard for temporary raw-mode terminal probing; drains late bytes and
/// restores the original `termios` even if a panic unwinds mid-probe.
struct ProbeTermGuard {
    stdin_fd: std::os::unix::io::RawFd,
    orig_termios: libc::termios,
}

impl ProbeTermGuard {
    fn enter() -> Option<Self> {
        let stdin_fd = io::stdin().as_raw_fd();
        if !nix::unistd::isatty(stdin_fd).unwrap_or(false) {
            return None;
        }

        let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
        if unsafe { libc::tcgetattr(stdin_fd, termios.as_mut_ptr()) } != 0 {
            return None;
        }
        let orig_termios = unsafe { termios.assume_init() };
        let mut raw = orig_termios;
        unsafe { libc::cfmakeraw(&mut raw) };
        unsafe { libc::tcsetattr(stdin_fd, libc::TCSANOW, &raw) };

        Some(Self {
            stdin_fd,
            orig_termios,
        })
    }

    fn fd(&self) -> std::os::unix::io::RawFd {
        self.stdin_fd
    }

    fn drain_stdin(&self) {
        loop {
            let mut poll_drain = [nix::poll::PollFd::new(
                unsafe { std::os::fd::BorrowedFd::borrow_raw(self.stdin_fd) },
                nix::poll::PollFlags::POLLIN,
            )];
            if let Ok(1) = nix::poll::poll(
                &mut poll_drain,
                nix::poll::PollTimeout::try_from(0).unwrap_or(nix::poll::PollTimeout::NONE),
            ) {
                let mut drain_buf = [0u8; 256];
                let n = unsafe {
                    libc::read(
                        self.stdin_fd,
                        drain_buf.as_mut_ptr() as *mut libc::c_void,
                        drain_buf.len(),
                    )
                };
                if n <= 0 {
                    break;
                }
            } else {
                break;
            }
        }
    }
}

impl Drop for ProbeTermGuard {
    fn drop(&mut self) {
        self.drain_stdin();
        unsafe { libc::tcsetattr(self.stdin_fd, libc::TCSANOW, &self.orig_termios) };
    }
}

struct ProbeShmGuard(std::ffi::CString);

impl Drop for ProbeShmGuard {
    fn drop(&mut self) {
        unsafe {
            libc::shm_unlink(self.0.as_ptr());
        }
    }
}

fn env_kitty_trusted() -> bool {
    let term_program = env::var("TERM_PROGRAM").unwrap_or_default().to_lowercase();
    let term = env::var("TERM").unwrap_or_default().to_lowercase();
    term_program.contains("kitty")
        || term_program.contains("wezterm")
        || term_program.contains("ghostty")
        || term.contains("kitty")
        || term.contains("wezterm")
        || term.contains("ghostty")
        || env::var("KITTY_WINDOW_ID").is_ok()
        || env::var("KITTY_PID").is_ok()
        || env::var("WEZTERM_PANE").is_ok()
        || env::var("GHOSTTY_RESOURCES_DIR").is_ok()
}

fn extract_complete_xtversion(reply: &str) -> Option<&str> {
    let start = reply.find("\x1bP>|")?;
    let rest = &reply[start + 4..];
    let end_rel = rest
        .find("\x1b\\")
        .map(|p| p + 2)
        .or_else(|| rest.find('\x07').map(|p| p + 1))?;
    Some(&reply[start..start + 4 + end_rel])
}

/// Extracts the terminal name payload from an XTVERSION reply (`DCS > | name ST`).
pub fn extract_xtversion_name(reply: &str) -> Option<&str> {
    let start = reply.find("\x1bP>|")?;
    let rest = &reply[start + 4..];
    let end = rest
        .find("\x1b\\")
        .or_else(|| rest.find('\x07'))
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// Returns `true` when an XTVERSION reply identifies a terminal with verified full Kitty
/// Graphics Protocol rendering (including over SSH when env vars are absent).
pub fn xtversion_is_trusted_kitty(reply: &str) -> bool {
    extract_xtversion_name(reply).is_some_and(|name| {
        let lower = name.trim().to_ascii_lowercase();
        lower.starts_with("kitty")
            || lower.starts_with("wezterm")
            || lower.starts_with("ghostty")
            || lower.starts_with("noctty")
    })
}

/// Selects the graphics protocol from DA1/Kitty probe signals plus env and XTVERSION trust.
pub fn resolve_da_graphics_protocol(
    found_kitty: bool,
    has_sixel: bool,
    env_trusted: bool,
    xtversion_reply: Option<&str>,
) -> GraphicsProtocol {
    let kitty_trusted = env_trusted || xtversion_reply.is_some_and(xtversion_is_trusted_kitty);
    if found_kitty && kitty_trusted {
        GraphicsProtocol::Kitty
    } else if has_sixel {
        // Untrusted Kitty ACK (e.g. xterm.js/VS Code) or non-Kitty environment with DA1 Sixel
        GraphicsProtocol::Sixel
    } else if found_kitty {
        // Fall back to Kitty only when Sixel is completely absent
        GraphicsProtocol::Kitty
    } else {
        GraphicsProtocol::None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsProtocol {
    Kitty,
    Sixel,
    None,
}

pub fn query_graphics_protocol() -> GraphicsProtocol {
    // 0. Explicit environment variable override
    if let Ok(v) = env::var("TERMWAY_FORCE_PROTOCOL") {
        let v = v.trim().to_lowercase();
        if v == "kitty" {
            return GraphicsProtocol::Kitty;
        } else if v == "sixel" {
            return GraphicsProtocol::Sixel;
        }
    }

    // 1. Fast path: Environment variables
    if let Ok(term) = env::var("TERM") {
        let term_lower = term.to_lowercase();
        if term_lower.contains("kitty")
            || term_lower.contains("wezterm")
            || term_lower.contains("ghostty")
        {
            return GraphicsProtocol::Kitty;
        }
        if term_lower.contains("foot") || term_lower.contains("mlterm") {
            return GraphicsProtocol::Sixel;
        }
    }
    if let Ok(tp) = env::var("TERM_PROGRAM") {
        let tp = tp.to_lowercase();
        if tp.contains("wezterm") || tp.contains("ghostty") || tp.contains("kitty") {
            return GraphicsProtocol::Kitty;
        }
        if tp.contains("iterm.app") || tp.contains("mintty") {
            return GraphicsProtocol::Sixel;
        }
        // VS Code integrated terminal (xterm.js) responds OK to Kitty a=q queries,
        // but its Kitty graphics rendering is incomplete or unsupported, leaving the screen blank.
        // However, it correctly declares Sixel support in DA1 (?62;4;...c), which works properly.
        if tp.contains("vscode") {
            return GraphicsProtocol::Sixel;
        }
    }
    // VS Code Remote / Server / shell integration environment variables
    if env::var("VSCODE_SHELL_INTEGRATION").is_ok()
        || env::var("VSCODE_IPC_HOOK_CLI").is_ok()
        || env::var("VSCODE_GIT_ASKPASS_MAIN").is_ok()
    {
        return GraphicsProtocol::Sixel;
    }
    if env::var("KITTY_WINDOW_ID").is_ok()
        || env::var("KITTY_PID").is_ok()
        || env::var("WEZTERM_PANE").is_ok()
        || env::var("GHOSTTY_RESOURCES_DIR").is_ok()
    {
        return GraphicsProtocol::Kitty;
    }
    // WT_SESSION is set by Windows Terminal, FOOT_SERVER_SOCKET by foot
    if env::var("WT_SESSION").is_ok() || env::var("FOOT_SERVER_SOCKET").is_ok() {
        return GraphicsProtocol::Sixel;
    }

    query_graphics_protocol_via_da()
}

/// Returns whether termway is running inside a Zellij pane.
///
/// Zellij passes its own environment (including the outer terminal's
/// `GHOSTTY_RESOURCES_DIR` / `TERM_PROGRAM`) to pane processes, but Zellij
/// 0.46 only implements SGR 1006 cell mouse reporting, not DECSET 1016
/// SGR-Pixels. Capability checks must not mistake the inherited variables
/// for direct terminal support.
pub fn in_zellij() -> bool {
    env::var_os("ZELLIJ").is_some() || env::var_os("ZELLIJ_SESSION_NAME").is_some()
}

/// Applies Zellij compatibility defaults before the renderer starts.
///
/// Zellij remaps each transmitted Kitty image id to a new host image/placement
/// on retransmit. Partial overlays retransmit several persistent image ids per
/// frame, which Zellij turns into delete/recreate sequences that flicker while
/// scrolling; full-canvas updates avoid that churn. An explicit
/// `TERMWAY_KITTY_PARTIAL` setting still wins.
pub fn apply_zellij_compat_defaults() {
    if in_zellij() && env::var_os("TERMWAY_KITTY_PARTIAL").is_none() {
        env::set_var("TERMWAY_KITTY_PARTIAL", "0");
    }
}

/// Returns whether the host terminal emulator is known to support SGR-Pixels mouse mode (DECSET 1016).
/// Supported by Kitty, WezTerm, Foot, Ghostty, and xterm (#359+), but not by Zellij panes.
pub fn query_pixel_mouse_support() -> bool {
    // 1. Explicit environment variable override
    if let Ok(v) = env::var("TERMWAY_PIXEL_MOUSE") {
        let v = v.trim().to_lowercase();
        if v == "1" || v == "true" || v == "yes" {
            return true;
        }
        if v == "0" || v == "false" || v == "no" {
            return false;
        }
        // "auto" or other values fall through to detection
    }

    // 2. Multiplexer with no DECSET 1016 support in its pane PTY.
    if in_zellij() {
        return false;
    }

    // 3. Known terminal environment variables
    if env::var("KITTY_WINDOW_ID").is_ok()
        || env::var("KITTY_PID").is_ok()
        || env::var("WEZTERM_PANE").is_ok()
        || env::var("FOOT_SERVER_SOCKET").is_ok()
        || env::var("GHOSTTY_RESOURCES_DIR").is_ok()
    {
        return true;
    }

    if let Ok(tp) = env::var("TERM_PROGRAM") {
        let tp = tp.to_lowercase();
        if tp.contains("kitty")
            || tp.contains("wezterm")
            || tp.contains("ghostty")
            || tp.contains("foot")
        {
            return true;
        }
    }

    if let Ok(term) = env::var("TERM") {
        let term_lower = term.to_lowercase();
        if term_lower.contains("kitty")
            || term_lower.contains("wezterm")
            || term_lower.contains("ghostty")
            || term_lower.contains("foot")
        {
            return true;
        }
    }

    false
}

fn query_graphics_protocol_via_da() -> GraphicsProtocol {
    // 2. Terminal querying via escape sequence (Kitty a=q + XTVERSION + Primary DA barrier)
    let Some(term_guard) = ProbeTermGuard::enter() else {
        return GraphicsProtocol::None; // Not a TTY, can't query
    };
    let stdin_fd = term_guard.fd();
    let env_trusted = env_kitty_trusted();

    // Send Kitty query (a=q), XTVERSION (\x1b[>0q) for SSH trust identification, and Primary DA (\x1b[c)
    let mut stdout = io::stdout();
    let _ = write!(
        stdout,
        "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[>0q\x1b[c"
    );
    let _ = stdout.flush();

    let mut buffer = Vec::new();
    let mut chunk = [0u8; 256];
    let mut found_kitty = false;
    let mut found_da = false;
    let mut has_sixel = false;

    let start_time = std::time::Instant::now();
    let max_timeout_ms = 250;
    let mut da_received_time: Option<std::time::Instant> = None;

    while start_time.elapsed().as_millis() < max_timeout_ms {
        let mut poll_fds = [nix::poll::PollFd::new(
            unsafe { std::os::fd::BorrowedFd::borrow_raw(stdin_fd) },
            nix::poll::PollFlags::POLLIN,
        )];

        if let Ok(poll_res) = nix::poll::poll(
            &mut poll_fds,
            nix::poll::PollTimeout::try_from(40).unwrap_or(nix::poll::PollTimeout::NONE),
        ) {
            if poll_res > 0 {
                if let Some(revents) = poll_fds[0].revents() {
                    if revents.contains(nix::poll::PollFlags::POLLIN) {
                        let n = unsafe {
                            libc::read(
                                stdin_fd,
                                chunk.as_mut_ptr() as *mut libc::c_void,
                                chunk.len(),
                            )
                        };
                        if n > 0 {
                            buffer.extend_from_slice(&chunk[..n as usize]);
                            let resp = String::from_utf8_lossy(&buffer);

                            if resp.contains("\x1b_Gi=31;OK\x1b\\") {
                                found_kitty = true;
                            }

                            if let Some(start) = resp.find("\x1b[?") {
                                if let Some(end) = resp[start..].find('c') {
                                    found_da = true;
                                    if da_received_time.is_none() {
                                        da_received_time = Some(std::time::Instant::now());
                                    }
                                    let da_inner = &resp[start + 3..start + end];
                                    has_sixel = da_inner.split(';').any(|p| p == "4");
                                }
                            }

                            let xtversion_pending = resp.contains("\x1bP>|")
                                && extract_complete_xtversion(&resp).is_none();
                            if found_kitty && found_da && !xtversion_pending {
                                break;
                            }
                        }
                    }
                }
            }
        }

        let resp_so_far = String::from_utf8_lossy(&buffer);
        let xtversion_pending =
            resp_so_far.contains("\x1bP>|") && extract_complete_xtversion(&resp_so_far).is_none();

        if found_kitty && !xtversion_pending {
            if let Some(da_time) = da_received_time {
                if da_time.elapsed().as_millis() > 20 {
                    break;
                }
            } else if start_time.elapsed().as_millis() > 120 {
                break;
            }
        }

        if let Some(da_time) = da_received_time {
            if !xtversion_pending && da_time.elapsed().as_millis() >= 50 {
                break;
            }
        }
    }

    let resp = String::from_utf8_lossy(&buffer).into_owned();
    if let Some(xtver) = extract_complete_xtversion(&resp) {
        let _ = CACHED_XTVERSION.set(xtver.to_string());
    }
    drop(term_guard);

    resolve_da_graphics_protocol(found_kitty, has_sixel, env_trusted, Some(&resp))
}

/// Probes terminal for Kitty Graphics Protocol JPEG extension (f=101) support.
///
/// Priority:
/// 1. `TERMWAY_KITTY_JPEG` environment variable:
///    - "1" / "true" -> force true
///    - "0" / "false" -> force false
///    - "auto" / unset -> probe via terminal escape sequence query (`a=q,f=101`)
/// 2. If stdin is not a TTY (pipe, daemon, test), safely returns false (fallback to zlib).
/// 3. Emits `\x1b_Gi=32,s=1,v=1,a=q,t=d,f=101;<1x1_JPEG>\x1b\\\x1b[c` and checks for `\x1b_Gi=32;OK\x1b\`.
pub fn query_kitty_jpeg_support() -> bool {
    if let Ok(v) = env::var("TERMWAY_KITTY_JPEG") {
        let v = v.trim();
        if v == "1" || v.eq_ignore_ascii_case("true") {
            return true;
        }
        if v == "0" || v.eq_ignore_ascii_case("false") {
            return false;
        }
    }

    let Some(term_guard) = ProbeTermGuard::enter() else {
        return false;
    };
    let stdin_fd = term_guard.fd();

    let mut stdout = io::stdout();
    let _ = write!(
        stdout,
        "\x1b_Gi=32,s=1,v=1,a=q,t=d,f=101;{}\x1b\\\x1b[c",
        TINY_1X1_JPEG_BASE64
    );
    let _ = stdout.flush();

    let mut buffer = Vec::new();
    let mut chunk = [0u8; 256];
    let mut supported = false;

    let start_time = std::time::Instant::now();
    let max_timeout_ms = 80;

    while start_time.elapsed().as_millis() < max_timeout_ms {
        let mut poll_fds = [nix::poll::PollFd::new(
            unsafe { std::os::fd::BorrowedFd::borrow_raw(stdin_fd) },
            nix::poll::PollFlags::POLLIN,
        )];

        if let Ok(poll_res) = nix::poll::poll(
            &mut poll_fds,
            nix::poll::PollTimeout::try_from(30).unwrap_or(nix::poll::PollTimeout::NONE),
        ) {
            if poll_res > 0 {
                if let Some(revents) = poll_fds[0].revents() {
                    if revents.contains(nix::poll::PollFlags::POLLIN) {
                        let n = unsafe {
                            libc::read(
                                stdin_fd,
                                chunk.as_mut_ptr() as *mut libc::c_void,
                                chunk.len(),
                            )
                        };
                        if n > 0 {
                            buffer.extend_from_slice(&chunk[..n as usize]);
                            let resp = String::from_utf8_lossy(&buffer);

                            if resp.contains("\x1b_Gi=32;OK\x1b\\") {
                                supported = true;
                                break;
                            }
                            if resp.contains("\x1b_Gi=32;") || resp.contains("\x1b[?") {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    drop(term_guard);
    supported
}

/// Returns `true` when running inside an SSH session where POSIX shared memory
/// between `termway` and the local terminal emulator is not shared.
pub fn is_ssh_session() -> bool {
    env::var_os("SSH_CONNECTION").is_some()
        || env::var_os("SSH_CLIENT").is_some()
        || env::var_os("SSH_TTY").is_some()
}

/// Probes local terminal support for Kitty Graphics Protocol POSIX shared memory (`t=s`).
///
/// Priority:
/// 1. `TERMWAY_KITTY_SHM`: `"1"`/`"true"` -> true, `"0"`/`"false"` -> false.
/// 2. SSH sessions (`SSH_CONNECTION`/`SSH_CLIENT`/`SSH_TTY`) -> false.
/// 3. Non-TTY stdin -> false.
/// 4. Creates a 4-byte probe SHM object and queries `a=q,t=s,f=32,S=4`, checking for `OK`.
pub fn query_kitty_shm_support() -> bool {
    if let Ok(v) = env::var("TERMWAY_KITTY_SHM") {
        let v = v.trim();
        if v == "1" || v.eq_ignore_ascii_case("true") {
            return true;
        }
        if v == "0" || v.eq_ignore_ascii_case("false") {
            return false;
        }
    }

    if is_ssh_session() {
        return false;
    }

    if !nix::unistd::isatty(io::stdin().as_raw_fd()).unwrap_or(false) {
        return false;
    }

    let probe_name = format!("/termway-probe-{}", std::process::id());
    let Ok(c_name) = std::ffi::CString::new(probe_name.as_str()) else {
        return false;
    };
    let shm_fd = unsafe {
        libc::shm_open(
            c_name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
            0o600,
        )
    };
    if shm_fd < 0 {
        return false;
    }
    let _shm_guard = ProbeShmGuard(c_name);
    if unsafe { libc::ftruncate(shm_fd, 4) } != 0 {
        unsafe {
            libc::close(shm_fd);
        }
        return false;
    }
    unsafe {
        libc::close(shm_fd);
    }

    let Some(term_guard) = ProbeTermGuard::enter() else {
        return false;
    };
    let stdin_fd = term_guard.fd();

    use base64::Engine as _;
    let b64_name = base64::engine::general_purpose::STANDARD.encode(probe_name.as_bytes());
    let mut stdout = io::stdout();
    let _ = write!(
        stdout,
        "\x1b_Gi=33,s=1,v=1,a=q,t=s,f=32,S=4;{}\x1b\\\x1b[c",
        b64_name
    );
    let _ = stdout.flush();

    let mut buffer = Vec::new();
    let mut chunk = [0u8; 256];
    let mut supported = false;
    let start_time = std::time::Instant::now();

    while start_time.elapsed().as_millis() < 80 {
        let mut poll_fds = [nix::poll::PollFd::new(
            unsafe { std::os::fd::BorrowedFd::borrow_raw(stdin_fd) },
            nix::poll::PollFlags::POLLIN,
        )];
        if let Ok(poll_res) = nix::poll::poll(
            &mut poll_fds,
            nix::poll::PollTimeout::try_from(30).unwrap_or(nix::poll::PollTimeout::NONE),
        ) {
            if poll_res > 0 {
                if let Some(revents) = poll_fds[0].revents() {
                    if revents.contains(nix::poll::PollFlags::POLLIN) {
                        let n = unsafe {
                            libc::read(
                                stdin_fd,
                                chunk.as_mut_ptr() as *mut libc::c_void,
                                chunk.len(),
                            )
                        };
                        if n > 0 {
                            buffer.extend_from_slice(&chunk[..n as usize]);
                            let resp = String::from_utf8_lossy(&buffer);
                            if resp.contains("\x1b_Gi=33;OK\x1b\\") {
                                supported = true;
                                break;
                            }
                            if resp.contains("\x1b_Gi=33;") || resp.contains("\x1b[?") {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    drop(term_guard);
    supported
}

/// Decides whether Kitty placements carry an explicit placement id (`p=1`).
///
/// WezTerm duplicates every image with a placement id that sits under a new placement, so the
/// placement id is omitted there (see `KittyStreamEncoder::set_placement_id`).
///
/// Priority:
/// 1. `TERMWAY_KITTY_PLACEMENT_ID`: `"1"`/`"true"` -> true, `"0"`/`"false"` -> false.
/// 2. XTVERSION (`CSI > 0 q`), when the terminal answers it: false only for WezTerm. It names
///    the terminal actually drawing, also through SSH, where the client's environment variables
///    do not reach the remote host, and unlike the environment it is not inherited by another
///    terminal started from a WezTerm shell.
/// 3. No XTVERSION answer: WezTerm environment (`WEZTERM_PANE`, `TERM_PROGRAM`, `TERM`) -> false.
/// 4. Otherwise -> true.
pub fn query_kitty_placement_id() -> bool {
    if let Ok(v) = env::var("TERMWAY_KITTY_PLACEMENT_ID") {
        let v = v.trim();
        if v == "1" || v.eq_ignore_ascii_case("true") {
            return true;
        }
        if v == "0" || v.eq_ignore_ascii_case("false") {
            return false;
        }
    }
    match query_xtversion() {
        Some(reply) if reply.contains("\x1bP>|") => !xtversion_is_wezterm(&reply),
        _ => {
            let term_program = env::var("TERM_PROGRAM").unwrap_or_default().to_lowercase();
            let term = env::var("TERM").unwrap_or_default().to_lowercase();
            env::var_os("WEZTERM_PANE").is_none()
                && !term_program.contains("wezterm")
                && !term.contains("wezterm")
        }
    }
}

/// Returns `true` when an XTVERSION reply (`DCS > | name ST`) names WezTerm.
pub fn xtversion_is_wezterm(reply: &str) -> bool {
    extract_xtversion_name(reply)
        .is_some_and(|name| name.to_ascii_lowercase().starts_with("wezterm"))
}

/// Returns `true` once `reply` holds a Secondary DA reply (`CSI > Pp ; Pv ; Pc c`).
pub fn da2_reply_seen(reply: &str) -> bool {
    reply.match_indices("\x1b[>").any(|(start, _)| {
        let rest = &reply[start + 3..];
        let params = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == ';')
                .len();
        rest[params..].starts_with('c')
    })
}

/// Sends XTVERSION (`CSI > 0 q`) followed by Secondary DA as a barrier and returns the raw reply,
/// or `None` when stdin is not a TTY.
///
/// The barrier is Secondary DA, not the Primary DA (`CSI c`) of the other probes: over a slow SSH
/// link their Primary DA replies can still be in flight, and taking one of them as this probe's
/// barrier would stop it before the XTVERSION reply arrives.
fn query_xtversion() -> Option<String> {
    if let Some(cached) = CACHED_XTVERSION.get() {
        return Some(cached.clone());
    }
    let term_guard = ProbeTermGuard::enter()?;
    let stdin_fd = term_guard.fd();

    let mut stdout = io::stdout();
    let _ = write!(stdout, "\x1b[>0q\x1b[>c");
    let _ = stdout.flush();

    // Over SSH the reply takes a round trip: wait longer than the local-only probes.
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 256];
    let start_time = std::time::Instant::now();
    while start_time.elapsed().as_millis() < 300 {
        let mut poll_fds = [nix::poll::PollFd::new(
            unsafe { std::os::fd::BorrowedFd::borrow_raw(stdin_fd) },
            nix::poll::PollFlags::POLLIN,
        )];
        let ready = nix::poll::poll(
            &mut poll_fds,
            nix::poll::PollTimeout::try_from(30).unwrap_or(nix::poll::PollTimeout::NONE),
        )
        .is_ok_and(|n| n > 0);
        if !ready {
            continue;
        }
        let n = unsafe {
            libc::read(
                stdin_fd,
                chunk.as_mut_ptr() as *mut libc::c_void,
                chunk.len(),
            )
        };
        if n <= 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..n as usize]);
        // The DA2 reply comes after the XTVERSION reply: once it is in, nothing else is pending.
        if da2_reply_seen(&String::from_utf8_lossy(&buffer)) {
            break;
        }
    }

    drop(term_guard);
    let reply = String::from_utf8_lossy(&buffer).into_owned();
    if let Some(xtver) = extract_complete_xtversion(&reply) {
        let _ = CACHED_XTVERSION.set(xtver.to_string());
    }
    Some(reply)
}
