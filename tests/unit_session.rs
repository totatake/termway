use termway::session::{DbusSession, PolkitAgent, SessionManager};

#[test]
fn test_dbus_session_lifecycle() {
    // Attempt to start isolated D-Bus session if dbus-daemon is present in system
    if let Ok(session) = DbusSession::start() {
        let addr = session.address();
        assert!(!addr.is_empty());
        assert!(addr.starts_with("unix:"));
        assert!(std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok());
    }
}

#[test]
fn test_polkit_agent_lookup_and_lifecycle() {
    // Test creating polkit agent (gracefully handles environments without agent installed)
    let agent = PolkitAgent::start(Some("wayland-99"), Some(":99"), Some("unix:path=/tmp/test"));
    // If an agent binary exists on this machine, it should report running; otherwise None without panicking
    if agent.is_running() {
        assert!(agent.agent_name().is_some());
    }
}

#[test]
fn test_session_manager_integration() {
    let mut manager = SessionManager::new();
    if let Some(addr) = manager.dbus_address() {
        assert!(addr.starts_with("unix:"));
    }
    // Starting polkit should not panic
    assert!(!manager.is_polkit_initialized());
    manager.start_polkit(Some("wayland-1"), Some(":1"));
    assert!(manager.is_polkit_initialized());
}

#[test]
fn test_check_x11_unix_writability() {
    use termway::session::check_x11_unix_writability;
    // Calling writability check in standard environment should succeed or return Err gracefully without panicking
    let _ = check_x11_unix_writability();
}

#[test]
fn test_ensure_x11_unix_dir_creates_sticky_dir_and_rejects_readonly() {
    use std::os::unix::fs::PermissionsExt;
    use termway::error::TermwayError;
    use termway::session::ensure_x11_unix_dir_at;

    let tmp_root = tempfile::tempdir().unwrap();
    let x11_dir = tmp_root.path().join(".X11-unix");
    assert!(!x11_dir.exists());

    // Auto-creates .X11-unix with 0o1777 (ignoring umask)
    ensure_x11_unix_dir_at(tmp_root.path()).unwrap();
    assert!(x11_dir.is_dir());
    let mode = std::fs::metadata(&x11_dir).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o1777);

    // Idempotent when .X11-unix already exists
    ensure_x11_unix_dir_at(tmp_root.path()).unwrap();

    // Non-root: read-only parent without .X11-unix must return X11SocketDirNotWritable
    if unsafe { libc::geteuid() } != 0 {
        let ro_parent = tmp_root.path().join("ro");
        std::fs::create_dir(&ro_parent).unwrap();
        std::fs::set_permissions(&ro_parent, std::fs::Permissions::from_mode(0o555)).unwrap();

        let err = ensure_x11_unix_dir_at(&ro_parent).unwrap_err();
        assert!(matches!(err, TermwayError::X11SocketDirNotWritable(_)));

        // Restore write permission so tempdir cleans up cleanly
        std::fs::set_permissions(&ro_parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn test_snap_command_detection() {
    use termway::session::is_snap_command;
    assert!(is_snap_command("snap"));
    assert!(is_snap_command("/snap/bin/firefox"));
    assert!(is_snap_command("xdg-open"));
    assert!(!is_snap_command("nonexistent_binary_termway_xyz_123"));
}

#[test]
fn test_is_snap_command_skips_elf_and_reads_script_prefix() {
    use termway::session::is_snap_command;

    let tmp_root = tempfile::tempdir().unwrap();

    // 1. Fake ELF binary with "snap run" past 4 KiB -> must be rejected via ELF header fast-path
    let elf_path = tmp_root.path().join("fake_elf_bin");
    let mut elf_bytes = Vec::from(&b"\x7fELF"[..]);
    elf_bytes.resize(8192, 0u8);
    elf_bytes.extend_from_slice(b"snap run foo");
    std::fs::write(&elf_path, &elf_bytes).unwrap();
    assert!(!is_snap_command(elf_path.to_str().unwrap()));

    // 2. Shell wrapper referencing /usr/bin/snap run -> detected
    let wrapper_path = tmp_root.path().join("snap_wrapper");
    std::fs::write(
        &wrapper_path,
        "#!/bin/sh\nexec /usr/bin/snap run demo \"$@\"\n",
    )
    .unwrap();
    assert!(is_snap_command(wrapper_path.to_str().unwrap()));

    // 3. Large script with "snap run" beyond 4 KiB -> bounded read ignores tail
    let big_script = tmp_root.path().join("big_non_snap_script");
    let mut script_bytes = Vec::from(&b"#!/bin/sh\n"[..]);
    script_bytes.resize(5000, b'#');
    script_bytes.extend_from_slice(b"\n# snap run ignored_past_4k\n");
    std::fs::write(&big_script, &script_bytes).unwrap();
    assert!(!is_snap_command(big_script.to_str().unwrap()));

    // 4. Normal script -> false
    let regular_script = tmp_root.path().join("regular_script");
    std::fs::write(&regular_script, "#!/bin/sh\necho hello\n").unwrap();
    assert!(!is_snap_command(regular_script.to_str().unwrap()));
}

#[test]
fn test_find_executable() {
    use termway::session::find_executable;
    // Standard system binary in PATH
    assert!(find_executable("ls").is_some());
    assert!(find_executable("sh").is_some());
    // Direct absolute path
    assert!(find_executable("/bin/sh").is_some());
    // Non-existent command
    assert!(find_executable("nonexistent_binary_xyz_123").is_none());
    assert!(find_executable("/bin/nonexistent_binary_xyz_123").is_none());
    // Empty command
    assert!(find_executable("").is_none());
}

#[test]
fn test_launcher_shims_route_snaps_to_ambient_bus() {
    use std::process::Command;
    use termway::session::LauncherShims;

    let root = std::env::temp_dir().join(format!("termway-shim-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let snap_bin = root.join("snap-bin");
    std::fs::create_dir_all(&snap_bin).unwrap();
    // Fake snap app that reports the bus it was launched with
    let fake = snap_bin.join("fakebrowser");
    std::fs::write(&fake, "#!/bin/sh\necho \"$DBUS_SESSION_BUS_ADDRESS $1\"\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let ambient = "unix:path=/run/user/0/it's-ambient";
    let shims = LauncherShims::create(&root.join("shims"), &snap_bin, ambient).unwrap();
    let out = Command::new(shims.dir().join("fakebrowser"))
        .arg("https://example.com")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/isolated")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("{} https://example.com", ambient)
    );

    // Creating over an existing directory must fail rather than reuse it
    assert!(LauncherShims::create(&root.join("shims"), &snap_bin, ambient).is_err());

    let dir = shims.dir().to_path_buf();
    drop(shims);
    assert!(!dir.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_no_host_keyring_disables_ambient_dbus_and_shims() {
    let manager = SessionManager::with_options(false);
    assert!(manager.ambient_dbus_address().is_none());
    assert!(manager.launcher_shim_dir().is_none());
    assert!(!manager.is_secret_service_bridged());
    assert_eq!(
        manager.dbus_address_for_client("xdg-open"),
        manager.dbus_address()
    );
    assert_eq!(
        manager.dbus_address_for_client("/snap/bin/firefox"),
        manager.dbus_address()
    );
}
