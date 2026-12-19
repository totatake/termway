use std::ffi::CStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;

use smithay::backend::allocator::{
    dmabuf::{Dmabuf, DmabufFlags},
    Fourcc, Modifier,
};
use smithay::reexports::wayland_server::Display;

use termway::compositor::gpu::{
    linear_dmabuf_formats, probe_gpu_capability, prune_dmabuf_readback_map, readback_linear_dmabuf,
    validate_dmabuf_params, DmabufReadbackFrame, GpuBackend, LINEAR_DMABUF_FOURCCS,
};
use termway::compositor::renderer::TermwayRenderer;
use termway::compositor::state::TermwayState;
use termway::config::{resolve_config_with, CliOverrides};

fn create_test_dmabuf(
    width: i32,
    height: i32,
    fourcc: Fourcc,
    stride: u32,
    flags: DmabufFlags,
    pixels: &[u8],
) -> Dmabuf {
    let memfd_name: &CStr = c"termway-dmabuf-test";
    let fd = unsafe { libc::memfd_create(memfd_name.as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create failed");
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };

    let total_size = (stride as usize) * (height as usize);
    assert!(pixels.len() <= total_size);
    let mut backing = vec![0xAAu8; total_size];
    backing[..pixels.len()].copy_from_slice(pixels);

    let mut written = 0usize;
    while written < backing.len() {
        let rc = unsafe {
            libc::write(
                owned.as_raw_fd(),
                backing[written..].as_ptr() as *const libc::c_void,
                backing.len() - written,
            )
        };
        assert!(rc > 0, "write to memfd failed");
        written += rc as usize;
    }

    let mut builder = Dmabuf::builder((width, height), fourcc, Modifier::Linear, flags);
    assert!(builder.add_plane(owned, 0, 0, stride));
    builder.build().expect("Dmabuf::builder failed")
}

#[test]
fn test_gpu_probe_never_panics() {
    let missing = probe_gpu_capability(Some("/dev/dri/nonexistent_renderD999"));
    assert!(!missing.available);
    assert!(missing.device_path.is_none());
    assert!(missing.summary.contains("Unavailable"));

    // Probing default node must never panic regardless of host hardware/sandbox permissions.
    let host_probe = probe_gpu_capability(None);
    assert!(!host_probe.summary.is_empty());

    // Opening a missing device directly returns a descriptive Err, never panics.
    assert!(GpuBackend::open(Some("/dev/dri/nonexistent_renderD999")).is_err());
}

#[test]
fn test_linear_dmabuf_readback_argb_xrgb_abgr_and_y_invert() {
    // 2x2 image with custom stride 16 bytes (> 2 * 4 = 8 bytes) to exercise stride handling.
    let stride = 16u32;
    let mut raw = vec![0u8; (stride * 2) as usize];

    // Row 0 in Argb8888 / Xrgb8888 (LE: [B, G, R, A]):
    // pixel(0,0): B=10, G=20, R=30, A=40
    raw[0..4].copy_from_slice(&[10, 20, 30, 40]);
    // pixel(1,0): B=50, G=60, R=70, A=80
    raw[4..8].copy_from_slice(&[50, 60, 70, 80]);
    // Row 1 (at offset 16):
    // pixel(0,1): B=1, G=2, R=3, A=0
    raw[16..20].copy_from_slice(&[1, 2, 3, 0]);
    // pixel(1,1): B=11, G=22, R=33, A=255
    raw[20..24].copy_from_slice(&[11, 22, 33, 255]);

    // 1. Argb8888 -> [R, G, B, A]
    let dmabuf_argb =
        create_test_dmabuf(2, 2, Fourcc::Argb8888, stride, DmabufFlags::empty(), &raw);
    let mut rgba = Vec::new();
    let (w, h) = readback_linear_dmabuf(&dmabuf_argb, &mut rgba).expect("argb readback failed");
    assert_eq!((w, h), (2, 2));
    assert_eq!(
        rgba,
        vec![
            30, 20, 10, 40, // (0,0)
            70, 60, 50, 80, // (1,0)
            3, 2, 1, 0, // (0,1)
            33, 22, 11, 255, // (1,1)
        ]
    );
    let initial_cap = rgba.capacity();

    // 2. Xrgb8888 -> [R, G, B, 0xFF] and capacity reuse
    let dmabuf_xrgb =
        create_test_dmabuf(2, 2, Fourcc::Xrgb8888, stride, DmabufFlags::empty(), &raw);
    readback_linear_dmabuf(&dmabuf_xrgb, &mut rgba).expect("xrgb readback failed");
    assert_eq!(rgba.capacity(), initial_cap);
    assert_eq!(
        rgba,
        vec![
            30, 20, 10, 255, //
            70, 60, 50, 255, //
            3, 2, 1, 255, //
            33, 22, 11, 255, //
        ]
    );

    // 3. Abgr8888 + Y_INVERT -> direct byte order with row 0 <-> row 1 swapped
    let dmabuf_abgr_y =
        create_test_dmabuf(2, 2, Fourcc::Abgr8888, stride, DmabufFlags::Y_INVERT, &raw);
    readback_linear_dmabuf(&dmabuf_abgr_y, &mut rgba).expect("abgr y-invert readback failed");
    assert_eq!(
        rgba,
        vec![
            1, 2, 3, 0, // former row 1 -> now row 0
            11, 22, 33, 255, //
            10, 20, 30, 40, // former row 0 -> now row 1
            50, 60, 70, 80, //
        ]
    );
}

#[test]
fn test_dmabuf_global_opt_in_gating_and_fallback() {
    let display = Display::<TermwayState>::new().expect("display");
    let dh = display.handle();

    // Default CPU mode must never enable dmabuf or allocate GPU state.
    let mut state = TermwayState::new(&dh, 640, 480, true);
    assert!(!state.gpu_enabled);
    assert!(state.dmabuf_global.is_none());
    assert!(state.gpu_backend.is_none());
    assert!(state.dmabuf_readbacks.is_empty());

    // Requesting GPU with nonexistent device falls back cleanly to linear dmabuf v3.
    let status = state.enable_gpu(Some("/dev/dri/nonexistent_renderD999"));
    assert!(state.gpu_enabled);
    assert!(state.dmabuf_global.is_some());
    assert!(state.gpu_backend.is_none());
    assert!(status.contains("linear-only"));

    // Separate state: explicit linear-only helper works deterministically without touching /dev/dri.
    let display2 = Display::<TermwayState>::new().expect("display2");
    let dh2 = display2.handle();
    let mut state2 = TermwayState::new(&dh2, 320, 240, false);
    state2.enable_dmabuf_linear_only();
    assert!(state2.gpu_enabled);
    assert!(state2.dmabuf_global.is_some());

    // Baseline render still works seamlessly after opt-in dmabuf global registration.
    let mut renderer = TermwayRenderer::new(320, 240).expect("renderer");
    let pixels = renderer.render(&state2).expect("render");
    assert_eq!(pixels.len(), 320 * 240 * 4);
}

#[test]
fn test_linear_dmabuf_format_table_and_readback_frame_struct() {
    let fmts = linear_dmabuf_formats();
    assert_eq!(fmts.len(), LINEAR_DMABUF_FOURCCS.len());
    for (fmt, expected) in fmts.iter().zip(LINEAR_DMABUF_FOURCCS.iter()) {
        assert_eq!(fmt.code, *expected);
        assert_eq!(fmt.modifier, Modifier::Linear);
    }

    let frame = DmabufReadbackFrame {
        width: 4,
        height: 4,
        rgba: vec![255; 4 * 4 * 4],
    };
    assert_eq!(frame.rgba.len(), 64);
}

#[test]
fn test_config_gpu_precedence() {
    let path = PathBuf::from("/tmp/test-gpu-config.toml");
    let toml_body = r#"
[display]
gpu = true
gpu_device = "/dev/dri/renderD129"
"#;

    // 1. Default (empty config, no env, no CLI)
    let def = resolve_config_with(&CliOverrides::default(), |_| None, None).unwrap();
    assert!(!def.config.gpu);
    assert!(def.config.gpu_device.is_none());

    // 2. Config file applies when env/CLI absent
    let from_file = resolve_config_with(
        &CliOverrides::default(),
        |_| None,
        Some((path.clone(), toml_body)),
    )
    .unwrap();
    assert!(from_file.config.gpu);
    assert_eq!(
        from_file.config.gpu_device.as_deref(),
        Some("/dev/dri/renderD129")
    );

    // 3. Env overrides config file
    let from_env = resolve_config_with(
        &CliOverrides::default(),
        |k| match k {
            "TERMWAY_GPU" => Some("0".to_string()),
            "TERMWAY_GPU_DEVICE" => Some("/dev/dri/renderD130".to_string()),
            _ => None,
        },
        Some((path.clone(), toml_body)),
    )
    .unwrap();
    assert!(!from_env.config.gpu);
    assert_eq!(
        from_env.config.gpu_device.as_deref(),
        Some("/dev/dri/renderD130")
    );

    // 4. CLI overrides both env and config file
    let cli = CliOverrides {
        gpu: Some(true),
        gpu_device: Some("/dev/dri/renderD128".to_string()),
        ..Default::default()
    };
    let from_cli = resolve_config_with(
        &cli,
        |k| match k {
            "TERMWAY_GPU" => Some("0".to_string()),
            "TERMWAY_GPU_DEVICE" => Some("/dev/dri/renderD130".to_string()),
            _ => None,
        },
        Some((path, toml_body)),
    )
    .unwrap();
    assert!(from_cli.config.gpu);
    assert_eq!(
        from_cli.config.gpu_device.as_deref(),
        Some("/dev/dri/renderD128")
    );
}

#[test]
fn test_linear_dmabuf_truncated_memfd_returns_err_without_sigbus() {
    let make_memfd_dmabuf = |backing_len: usize, width: i32, height: i32, stride: u32| -> Dmabuf {
        let fd = unsafe { libc::memfd_create(c"termway-dmabuf-trunc".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0);
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let rc = unsafe { libc::ftruncate(owned.as_raw_fd(), backing_len as libc::off_t) };
        assert_eq!(rc, 0);
        let mut builder = Dmabuf::builder(
            (width, height),
            Fourcc::Abgr8888,
            Modifier::Linear,
            DmabufFlags::empty(),
        );
        assert!(builder.add_plane(owned, 0, 0, stride));
        builder.build().expect("Dmabuf::builder failed")
    };

    let mut rgba = Vec::new();
    // 0-byte backing fd must return Err without SIGBUS.
    let empty_buf = make_memfd_dmabuf(0, 4, 4, 16);
    assert!(readback_linear_dmabuf(&empty_buf, &mut rgba).is_err());

    // Mid-row truncated backing fd (only 10 bytes for a 16-byte row) must return Err.
    let partial_buf = make_memfd_dmabuf(10, 4, 4, 16);
    assert!(readback_linear_dmabuf(&partial_buf, &mut rgba).is_err());
}

#[test]
fn test_gpu_open_rejects_non_drm_regular_file_and_fifo() {
    use std::ffi::CString;

    let tmp = tempfile::tempdir().unwrap();
    let regular_path = tmp.path().join("not-a-drm-node");
    std::fs::write(&regular_path, b"hello").unwrap();
    let err = GpuBackend::open(Some(regular_path.to_str().unwrap()))
        .expect_err("regular file must be rejected");
    assert!(err.to_string().contains("not a character device"));

    let fifo_path = tmp.path().join("not-a-drm-fifo");
    let c_fifo = CString::new(fifo_path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    let err_fifo = GpuBackend::open(Some(fifo_path.to_str().unwrap()))
        .expect_err("FIFO must be rejected without blocking");
    assert!(err_fifo.to_string().contains("not a character device"));
}

#[test]
fn test_validate_dmabuf_params_rejects_overflow_and_negative_i32_cast() {
    let make_dmabuf = |w: i32, h: i32, offset: u32, stride: u32| -> Dmabuf {
        let fd = unsafe { libc::memfd_create(c"termway-dmabuf-val".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0);
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut builder = Dmabuf::builder(
            (w, h),
            Fourcc::Abgr8888,
            Modifier::Linear,
            DmabufFlags::empty(),
        );
        assert!(builder.add_plane(owned, 0, offset, stride));
        builder.build().expect("Dmabuf::builder failed")
    };

    let bad_stride_i32 = make_dmabuf(4, 4, 0, (i32::MAX as u32) + 1);
    assert!(validate_dmabuf_params(&bad_stride_i32, true).is_err());

    let bad_offset_i32 = make_dmabuf(4, 4, (i32::MAX as u32) + 1, 16);
    assert!(validate_dmabuf_params(&bad_offset_i32, true).is_err());

    let short_stride = make_dmabuf(8, 4, 0, 16);
    assert!(validate_dmabuf_params(&short_stride, false).is_err());

    let valid = make_dmabuf(4, 4, 0, 16);
    assert!(validate_dmabuf_params(&valid, false).is_ok());
}

#[test]
fn test_dmabuf_readback_cache_lru_eviction() {
    use std::collections::{HashMap, VecDeque};

    let mut map = HashMap::new();
    let mut order = VecDeque::new();
    let frame = |len: usize| DmabufReadbackFrame {
        width: 1,
        height: 1,
        rgba: vec![0u8; len],
    };

    // Enforce max_entries = 2 in LRU order.
    map.insert(1u32, frame(10));
    prune_dmabuf_readback_map(&mut map, &mut order, Some(&1), 100, 2);
    map.insert(2u32, frame(10));
    prune_dmabuf_readback_map(&mut map, &mut order, Some(&2), 100, 2);
    // Touch 1 so 2 becomes oldest.
    prune_dmabuf_readback_map(&mut map, &mut order, Some(&1), 100, 2);
    map.insert(3u32, frame(10));
    prune_dmabuf_readback_map(&mut map, &mut order, Some(&3), 100, 2);
    assert!(!map.contains_key(&2), "LRU entry 2 should be evicted");
    assert!(map.contains_key(&1));
    assert!(map.contains_key(&3));

    // Enforce max_bytes = 50: inserting 40 bytes evicts oldest entry 1.
    map.insert(4u32, frame(40));
    prune_dmabuf_readback_map(&mut map, &mut order, Some(&4), 50, 10);
    assert!(!map.contains_key(&1), "entry 1 should be evicted for bytes");
    assert!(map.contains_key(&3));
    assert!(map.contains_key(&4));
}
