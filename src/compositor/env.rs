use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

pub static CAPTURE_REQUESTED: AtomicBool = AtomicBool::new(false);
pub static STATE_DUMP_REQUESTED: AtomicBool = AtomicBool::new(false);
pub static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn setup_signals() {
    unsafe {
        libc::signal(libc::SIGUSR1, handle_sigusr1 as *const () as usize);
        libc::signal(libc::SIGUSR2, handle_sigusr2 as *const () as usize);
        libc::signal(libc::SIGINT, handle_sigexit as *const () as usize);
        libc::signal(libc::SIGTERM, handle_sigexit as *const () as usize);
        libc::signal(libc::SIGHUP, handle_sigexit as *const () as usize);
    }
}

extern "C" fn handle_sigusr1(_: libc::c_int) {
    CAPTURE_REQUESTED.store(true, Ordering::Relaxed);
}

extern "C" fn handle_sigusr2(_: libc::c_int) {
    STATE_DUMP_REQUESTED.store(true, Ordering::Relaxed);
}

extern "C" fn handle_sigexit(_: libc::c_int) {
    EXIT_REQUESTED.store(true, Ordering::Relaxed);
}

/// Helper to find Xwayland binary in a given `PATH` string, skipping nested termway wrappers.
pub fn find_xwayland_in_path(path_var: &str) -> Option<std::path::PathBuf> {
    for dir in path_var.split(':') {
        // A termway started inside another termway inherits the parent's Xwayland wrapper in PATH;
        // using it would connect our Xwayland to the parent's WAYLAND_DISPLAY and leave it orphaned.
        let is_termway_wrapper = std::path::Path::new(dir)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("termway_wrap_"));
        if is_termway_wrapper {
            continue;
        }
        let candidate = std::path::Path::new(dir).join("Xwayland");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Helper to find Xwayland binary safely without invoking `which`
pub fn find_xwayland_binary() -> Option<std::path::PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        if let Some(found) = find_xwayland_in_path(&path_var) {
            return Some(found);
        }
    }
    for default_path in &[
        "/usr/bin/Xwayland",
        "/usr/local/bin/Xwayland",
        "/usr/lib/xorg/Xwayland",
    ] {
        let p = std::path::Path::new(default_path);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    None
}

/// Opens `path` for writing with mode `0o600` without following symlinks (`O_NOFOLLOW`),
/// tightening permissions on existing regular files owned by the current user.
pub fn open_private_write(path: &std::path::Path, append: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to write to non-regular file",
        ));
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// Atomically opens `path` with `0o600` / `O_NOFOLLOW` and writes all bytes.
pub fn write_private_file(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let mut file = open_private_write(path, false)?;
    file.write_all(data)
}

/// Returns a default output path inside a validated `XDG_RUNTIME_DIR` (preferred),
/// falling back to `std::env::temp_dir()`.
pub fn default_runtime_output_path(filename: &str) -> String {
    let uid = nix::unistd::getuid().as_raw();
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let path = std::path::Path::new(&dir);
        if validate_runtime_dir(path, uid) {
            return path.join(filename).to_string_lossy().into_owned();
        }
    }
    std::env::temp_dir()
        .join(filename)
        .to_string_lossy()
        .into_owned()
}

/// Race-free validation of a runtime directory using `O_DIRECTORY | O_NOFOLLOW` + `fstat`.
/// Requires owner == `expected_uid`, no group/other permissions (`mode & 0o077 == 0`), and writability.
pub fn validate_runtime_dir(path: &std::path::Path, expected_uid: u32) -> bool {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let Ok(dir_file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
    else {
        return false;
    };
    let Ok(meta) = dir_file.metadata() else {
        return false;
    };
    if !meta.is_dir() || meta.uid() != expected_uid || (meta.mode() & 0o077) != 0 {
        return false;
    }
    tempfile::Builder::new()
        .prefix(".termway_rt_")
        .tempfile_in(path)
        .is_ok()
}

/// Selects or atomically creates a secure `0o700` runtime directory under `base_tmp`.
/// Rejects symlinks, foreign ownership, and group/world-accessible directories without TOCTOU races.
pub fn ensure_secure_runtime_dir_in(
    base_tmp: &std::path::Path,
    existing: Option<&str>,
) -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    let uid = nix::unistd::getuid().as_raw();
    if let Some(dir) = existing {
        let p = std::path::Path::new(dir);
        if validate_runtime_dir(p, uid) {
            return Ok(p.to_path_buf());
        }
    }

    let fallback = base_tmp.join(format!("termway-runtime-{}", uid));
    let created = match std::fs::DirBuilder::new().mode(0o700).create(&fallback) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(_) => false,
    };
    if created {
        let _ = std::fs::set_permissions(&fallback, std::fs::Permissions::from_mode(0o700));
    }
    if validate_runtime_dir(&fallback, uid) {
        return Ok(fallback);
    }

    // Pre-planted unsafe path (e.g. symlink / wrong owner / permissive mode): use randomized 0o700 dir.
    let tmp_dir = tempfile::Builder::new()
        .prefix(&format!("termway-runtime-{}-", uid))
        .tempdir_in(base_tmp)?;
    let safe_path = tmp_dir.keep();
    std::fs::set_permissions(&safe_path, std::fs::Permissions::from_mode(0o700))?;
    Ok(safe_path)
}

static LOG_PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();

/// Caches the debug log path once while single-threaded so worker threads never call `getenv`.
pub fn init_log_path(runtime_dir: &std::path::Path) {
    let resolved = if let Ok(path) = std::env::var("TERMWAY_DEBUG_LOG") {
        Some(std::path::PathBuf::from(path))
    } else if !runtime_dir.as_os_str().is_empty() {
        Some(runtime_dir.join("termway_debug.log"))
    } else {
        None
    };
    let _ = LOG_PATH.set(resolved);
}

/// In raw mode, `\n` alone does not return to line beginning, so log with CRLF.
pub fn log_line(msg: impl AsRef<str>) {
    let owned_fallback;
    let log_path = if let Some(cached) = LOG_PATH.get() {
        cached.as_deref()
    } else {
        owned_fallback = if let Ok(path) = std::env::var("TERMWAY_DEBUG_LOG") {
            Some(std::path::PathBuf::from(path))
        } else if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
            Some(std::path::Path::new(&runtime_dir).join("termway_debug.log"))
        } else {
            None
        };
        owned_fallback.as_deref()
    };

    if let Some(path) = log_path {
        if let Ok(mut file) = open_private_write(path, true) {
            let _ = writeln!(file, "{}", msg.as_ref());
        }
    }
}

/// Ensures that `XDG_RUNTIME_DIR` is set to an existing, writable directory with 0700 permissions.
/// When running under `sudo` or minimal container environments, `XDG_RUNTIME_DIR` is often unset or invalid.
pub fn ensure_xdg_runtime_dir() {
    let existing = std::env::var("XDG_RUNTIME_DIR").ok();
    if let Ok(safe_path) =
        ensure_secure_runtime_dir_in(std::path::Path::new("/tmp"), existing.as_deref())
    {
        let path_str = safe_path.to_string_lossy().to_string();
        if existing.as_deref() != Some(path_str.as_str()) {
            std::env::set_var("XDG_RUNTIME_DIR", &path_str);
            log_line(format!(
                "[termway] Using secure fallback XDG_RUNTIME_DIR={}",
                path_str
            ));
        }
    }

    // On WSL2 with systemd enabled, pam_systemd mounts a new tmpfs on /run/user/<uid>,
    // which hides WSLg's /mnt/wslg/runtime-dir/wayland-0 socket. Ensure the symlink
    // exists so native WSLg Wayland apps continue working outside termway.
    #[cfg(unix)]
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let wslg_wayland = std::path::Path::new("/mnt/wslg/runtime-dir/wayland-0");
        if wslg_wayland.exists() {
            let target_wayland = std::path::Path::new(&dir).join("wayland-0");
            if std::fs::symlink_metadata(&target_wayland).is_err() {
                let _ = std::os::unix::fs::symlink(wslg_wayland, &target_wayland);
            }
            let wslg_lock = std::path::Path::new("/mnt/wslg/runtime-dir/wayland-0.lock");
            let target_lock = std::path::Path::new(&dir).join("wayland-0.lock");
            if wslg_lock.exists() && std::fs::symlink_metadata(&target_lock).is_err() {
                let _ = std::os::unix::fs::symlink(wslg_lock, &target_lock);
            }
        }
    }
}

/// Generates a cryptographically random 128-bit `MIT-MAGIC-COOKIE-1` token from `/dev/urandom`.
pub fn generate_xauth_cookie() -> std::io::Result<[u8; 16]> {
    use std::io::Read;
    let mut cookie = [0u8; 16];
    let mut f = std::fs::File::open("/dev/urandom")?;
    f.read_exact(&mut cookie)?;
    Ok(cookie)
}

/// Encodes `MIT-MAGIC-COOKIE-1` Xauthority records (big-endian Xau wire format) for
/// `FamilyLocal` (`256`, matching `hostname`) and `FamilyWild` (`65535`, container/hostname safe).
pub fn encode_xauthority_entries(hostname: &[u8], display_num: u32, cookie: &[u8; 16]) -> Vec<u8> {
    fn push_entry(out: &mut Vec<u8>, family: u16, addr: &[u8], disp: &[u8], cookie: &[u8; 16]) {
        const AUTH_NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";
        out.extend_from_slice(&family.to_be_bytes());
        out.extend_from_slice(&(addr.len() as u16).to_be_bytes());
        out.extend_from_slice(addr);
        out.extend_from_slice(&(disp.len() as u16).to_be_bytes());
        out.extend_from_slice(disp);
        out.extend_from_slice(&(AUTH_NAME.len() as u16).to_be_bytes());
        out.extend_from_slice(AUTH_NAME);
        out.extend_from_slice(&(cookie.len() as u16).to_be_bytes());
        out.extend_from_slice(cookie);
    }

    let disp_str = display_num.to_string();
    let disp_bytes = disp_str.as_bytes();
    let mut out = Vec::with_capacity(128);
    if !hostname.is_empty() {
        push_entry(&mut out, 256, hostname, disp_bytes, cookie); // FamilyLocal
    }
    push_entry(&mut out, 65535, b"", disp_bytes, cookie); // FamilyWild
    out
}

/// Writes an `Xauthority` file with mode `0o600` without following symlinks (`O_NOFOLLOW`).
pub fn write_xauthority_file(
    path: &std::path::Path,
    display_num: u32,
    cookie: &[u8; 16],
) -> std::io::Result<()> {
    let mut host_buf = [0u8; 256];
    let hostname = if unsafe {
        libc::gethostname(
            host_buf.as_mut_ptr() as *mut std::ffi::c_char,
            host_buf.len(),
        )
    } == 0
    {
        let end = host_buf
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(host_buf.len());
        if end > 0 {
            &host_buf[..end]
        } else {
            b"localhost"
        }
    } else {
        b"localhost"
    };
    let data = encode_xauthority_entries(hostname, display_num, cookie);
    write_private_file(path, &data)
}

/// Returns candidate X11 display numbers in `10..=64` that have neither a lock file
/// (`/tmp/.X{d}-lock`) nor an existing socket (`/tmp/.X11-unix/X{d}` or `/mnt/wslg/.X11-unix/X{d}`).
///
/// Never returns `0..=9` so host/WSLg X11 displays (such as `:0`) are never touched or unlinked,
/// even when the host X server's lock file lives in a different container namespace (e.g. WSLg).
pub fn free_x11_display_candidates() -> Vec<u32> {
    (10..=64)
        .filter(|&d| {
            let lock_path = format!("/tmp/.X{}-lock", d);
            let sock_path = format!("/tmp/.X11-unix/X{}", d);
            let wslg_sock_path = format!("/mnt/wslg/.X11-unix/X{}", d);
            std::fs::symlink_metadata(&lock_path).is_err()
                && std::fs::symlink_metadata(&sock_path).is_err()
                && std::fs::symlink_metadata(&wslg_sock_path).is_err()
        })
        .collect()
}
