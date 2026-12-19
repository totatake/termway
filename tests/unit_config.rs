use std::collections::HashMap;
use std::path::{Path, PathBuf};

use termway::config::{
    default_config_path_with_env, parse_config_str, resolve_config_with, CliOverrides,
    ConfigSource, ProtocolChoice,
};
use termway::protocol::{JpegSubsampling, SixelPaletteMode};

#[test]
fn test_parse_flat_and_sectioned_toml_with_comments_and_escapes() {
    let sample = r#"
# Top-level flat setting
fps = 60 # inline comment
trace_file = "/tmp/my #1 \"trace\".json"
cell_size = '10x22'

[display]
width = 1920
height = 1080
scale = 1.5
enable_wm = false

[protocol]
protocol = "kitty"
jpeg = "auto"
jpeg_quality = 88
jpeg_subsampling = "4:4:4"
sixel_palette = "adaptive"
shm = true
no_compress = false
pixel_mouse = true

[performance]
hud = true
adaptive = true
profile = true
no_splash = true

[security]
no_host_keyring = true
no_osc52 = false
no_polkit = true

[trace]
trace = true
trace_buffer = "128k"
trace_flush_secs = 5
trace_no_input = true
"#;

    let path = Path::new("/tmp/test-config.toml");
    let parsed = parse_config_str(sample, path).expect("valid config should parse");

    assert_eq!(parsed.fps, Some(60));
    assert_eq!(
        parsed.trace_file.as_deref(),
        Some("/tmp/my #1 \"trace\".json")
    );
    assert_eq!(parsed.cell_size, Some((10, 22)));
    assert_eq!(parsed.width, Some(1920));
    assert_eq!(parsed.height, Some(1080));
    assert_eq!(parsed.scale, Some(1.5));
    assert_eq!(parsed.enable_wm, Some(false));
    assert_eq!(parsed.protocol, Some(ProtocolChoice::Kitty));
    assert_eq!(parsed.jpeg, Some(None));
    assert_eq!(parsed.jpeg_quality, Some(88));
    assert_eq!(parsed.jpeg_subsampling, Some(JpegSubsampling::Yuv444));
    assert_eq!(parsed.sixel_palette, Some(SixelPaletteMode::Adaptive));
    assert_eq!(parsed.shm, Some(Some(true)));
    assert_eq!(parsed.no_compress, Some(false));
    assert_eq!(parsed.pixel_mouse, Some(Some(true)));
    assert_eq!(parsed.hud, Some(true));
    assert_eq!(parsed.adaptive, Some(true));
    assert_eq!(parsed.profile, Some(true));
    assert_eq!(parsed.no_splash, Some(true));
    assert_eq!(parsed.no_host_keyring, Some(true));
    assert_eq!(parsed.no_osc52, Some(false));
    assert_eq!(parsed.no_polkit, Some(true));
    assert_eq!(parsed.trace, Some(true));
    assert_eq!(parsed.trace_buffer, Some(128 * 1024));
    assert_eq!(parsed.trace_flush_secs, Some(5));
    assert_eq!(parsed.trace_no_input, Some(true));
}

#[test]
fn test_config_strict_validation_errors() {
    let p = Path::new("/etc/termway/config.toml");

    let cases = [
        ("unknown_key = 1", "unknown config key"),
        ("[badsection]\nfps = 30", "unknown section"),
        ("fps = 0", "out of allowed range"),
        ("fps = 300", "out of allowed range"),
        ("width = 100", "out of allowed range"),
        ("scale = 9.5", "between 0.25 and 4.0"),
        ("jpeg_quality = 101", "out of allowed range"),
        ("fps = \"fast\"", "must be an integer"),
        ("hud = 123", "must be a boolean"),
        ("unclosed = \"abc", "unterminated"),
        ("no_equals_here", "expected 'key = value'"),
    ];

    for (input, expected_substr) in cases {
        let err = parse_config_str(input, p).unwrap_err().to_string();
        assert!(
            err.contains(expected_substr),
            "input {:?} produced error {:?}, expected {:?}",
            input,
            err,
            expected_substr
        );
        assert!(
            err.contains("/etc/termway/config.toml:"),
            "error should include path & line: {}",
            err
        );
    }

    // Missing explicit --config path returns an error
    let cli = CliOverrides {
        config_path: Some(PathBuf::from("/nonexistent/termway_missing_cfg.toml")),
        ..Default::default()
    };
    let err = resolve_config_with(&cli, |_| None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Failed to read config file"));
}

#[test]
fn test_precedence_cli_over_env_over_file_over_default() {
    let file_path = PathBuf::from("/home/user/.config/termway/config.toml");
    let toml_text = r#"
fps = 40
jpeg_quality = 60
jpeg_subsampling = "4:2:2"
sixel_palette = "adaptive"
adaptive = true
hud = true
enable_wm = false
no_osc52 = true
"#;

    let mut env_map: HashMap<&str, &str> = HashMap::new();
    // Env overrides File for fps, jpeg_subsampling, no_osc52
    env_map.insert("TERMWAY_FPS", "75");
    env_map.insert("TERMWAY_JPEG_SUBSAMPLING", "4:4:4");
    env_map.insert("TERMWAY_NO_OSC52", "0");
    // CLI will override TERMWAY_FPS and jpeg_quality
    let cli = CliOverrides {
        fps: Some(120),
        jpeg_quality: Some(95),
        enable_wm: Some(true), // overrides file's false
        ..Default::default()
    };

    let resolved = resolve_config_with(
        &cli,
        |k| env_map.get(k).map(|s| (*s).to_string()),
        Some((file_path.clone(), toml_text)),
    )
    .expect("precedence resolution should succeed");

    // CLI > Env > File
    assert_eq!(resolved.config.fps, 120);
    assert_eq!(resolved.config.jpeg_quality, Some(95));
    assert!(resolved.config.enable_wm);
    // Env > File
    assert_eq!(resolved.config.jpeg_subsampling, JpegSubsampling::Yuv444);
    assert!(!resolved.config.no_osc52);
    // File > Default
    assert_eq!(resolved.config.sixel_palette, SixelPaletteMode::Adaptive);
    assert!(resolved.config.adaptive);
    assert!(resolved.config.hud);
    // Default
    assert_eq!(resolved.config.scale, 1.0);
    assert!(!resolved.config.profile);

    let find_src = |key: &str| {
        resolved
            .entries
            .iter()
            .find(|e| e.key == key)
            .map(|e| e.source.clone())
            .expect("entry should exist")
    };
    assert_eq!(find_src("fps"), ConfigSource::Cli("--fps"));
    assert_eq!(
        find_src("jpeg_subsampling"),
        ConfigSource::Env("TERMWAY_JPEG_SUBSAMPLING")
    );
    assert_eq!(find_src("sixel_palette"), ConfigSource::File(file_path));
    assert_eq!(find_src("scale"), ConfigSource::Default);

    let report = resolved.format_report();
    assert!(report.contains("cli: --fps"));
    assert!(report.contains("env: TERMWAY_JPEG_SUBSAMPLING"));
    assert!(report.contains("file:"));
    assert!(report.contains("default"));
}

#[test]
fn test_transparent_precedence_cli_file_default() {
    let file_path = PathBuf::from("/tmp/termway-transparent.toml");
    let no_env = |_: &str| None;
    let source_of = |r: &termway::config::ResolvedConfig| {
        r.entries
            .iter()
            .find(|e| e.key == "transparent")
            .map(|e| e.source.clone())
            .expect("transparent entry should exist")
    };

    // Default: off
    let r = resolve_config_with(&CliOverrides::default(), no_env, None).unwrap();
    assert!(!r.config.transparent);
    assert_eq!(source_of(&r), ConfigSource::Default);

    // File > Default
    let r = resolve_config_with(
        &CliOverrides::default(),
        no_env,
        Some((file_path.clone(), "transparent = true\n")),
    )
    .unwrap();
    assert!(r.config.transparent);
    assert_eq!(source_of(&r), ConfigSource::File(file_path.clone()));

    // CLI --transparent > File
    let cli = CliOverrides {
        transparent: Some(true),
        ..Default::default()
    };
    let r = resolve_config_with(
        &cli,
        no_env,
        Some((file_path.clone(), "transparent = false\n")),
    )
    .unwrap();
    assert!(r.config.transparent);
    assert_eq!(source_of(&r), ConfigSource::Cli("--transparent"));

    // CLI --no-transparent > File
    let cli_off = CliOverrides {
        transparent: Some(false),
        ..Default::default()
    };
    let r = resolve_config_with(
        &cli_off,
        no_env,
        Some((file_path.clone(), "transparent = true\n")),
    )
    .unwrap();
    assert!(!r.config.transparent);
    assert_eq!(source_of(&r), ConfigSource::Cli("--no-transparent"));

    let err = parse_config_str("transparent = 1", &file_path)
        .unwrap_err()
        .to_string();
    assert!(err.contains("transparent"));
}

#[test]
fn test_default_config_path_selection() {
    let mut env1 = HashMap::new();
    env1.insert("XDG_CONFIG_HOME", "/tmp/custom_xdg");
    env1.insert("HOME", "/home/alice");
    let p1 = default_config_path_with_env(&|k| env1.get(k).map(|s| (*s).to_string())).unwrap();
    assert_eq!(p1, PathBuf::from("/tmp/custom_xdg/termway/config.toml"));

    let mut env2 = HashMap::new();
    env2.insert("HOME", "/home/alice");
    let p2 = default_config_path_with_env(&|k| env2.get(k).map(|s| (*s).to_string())).unwrap();
    assert_eq!(p2, PathBuf::from("/home/alice/.config/termway/config.toml"));
}

#[test]
fn test_virtual_size_config_parsing_and_precedence() {
    let mut env_map = HashMap::new();
    env_map.insert("TERMWAY_VIRTUAL_SIZE", "2560x1440");

    let file_path = PathBuf::from("/tmp/vsize.toml");
    let toml_text = r#"
[display]
virtual_size = "1920x1080"
"#;

    // Env overrides File
    let cli_none = CliOverrides::default();
    let r1 = resolve_config_with(
        &cli_none,
        |k| env_map.get(k).map(|s| (*s).to_string()),
        Some((file_path.clone(), toml_text)),
    )
    .unwrap();
    assert_eq!(r1.config.virtual_size, Some((2560, 1440)));

    // CLI overrides Env
    let cli_override = CliOverrides {
        virtual_size: Some((3840, 2160)),
        ..Default::default()
    };
    let r2 = resolve_config_with(
        &cli_override,
        |k| env_map.get(k).map(|s| (*s).to_string()),
        Some((file_path, toml_text)),
    )
    .unwrap();
    assert_eq!(r2.config.virtual_size, Some((3840, 2160)));

    // Invalid virtual_size in TOML is rejected
    let err = parse_config_str("virtual_size = \"100x100\"", Path::new("/tmp/bad.toml"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("virtual_size"));
}

#[test]
fn test_kitty_placement_id_config_and_env_precedence() {
    let file_path = PathBuf::from("/tmp/termway-pid.toml");
    let no_env = |_: &str| None;
    let entry_of = |r: &termway::config::ResolvedConfig| {
        r.entries
            .iter()
            .find(|e| e.key == "kitty_placement_id")
            .cloned()
            .expect("kitty_placement_id entry should exist")
    };

    // 1. Default -> None ("auto")
    let r = resolve_config_with(&CliOverrides::default(), no_env, None).unwrap();
    assert_eq!(r.config.kitty_placement_id, None);
    let e = entry_of(&r);
    assert_eq!(e.value, "auto");
    assert_eq!(e.source, ConfigSource::Default);

    // 2. File overrides Default (false / true / "auto")
    let r_false = resolve_config_with(
        &CliOverrides::default(),
        no_env,
        Some((
            file_path.clone(),
            "[protocol]\nkitty_placement_id = false\n",
        )),
    )
    .unwrap();
    assert_eq!(r_false.config.kitty_placement_id, Some(false));
    assert_eq!(
        entry_of(&r_false).source,
        ConfigSource::File(file_path.clone())
    );

    let r_auto = resolve_config_with(
        &CliOverrides::default(),
        no_env,
        Some((
            file_path.clone(),
            "[protocol]\nkitty_placement_id = \"auto\"\n",
        )),
    )
    .unwrap();
    assert_eq!(r_auto.config.kitty_placement_id, None);
    assert_eq!(
        entry_of(&r_auto).source,
        ConfigSource::File(file_path.clone())
    );

    // 3. Env TERMWAY_KITTY_PLACEMENT_ID overrides config.toml
    let mut env_force_on = HashMap::new();
    env_force_on.insert("TERMWAY_KITTY_PLACEMENT_ID", "1");
    let r_env_on = resolve_config_with(
        &CliOverrides::default(),
        |k| env_force_on.get(k).map(|s| (*s).to_string()),
        Some((
            file_path.clone(),
            "[protocol]\nkitty_placement_id = false\n",
        )),
    )
    .unwrap();
    assert_eq!(r_env_on.config.kitty_placement_id, Some(true));
    assert_eq!(
        entry_of(&r_env_on).source,
        ConfigSource::Env("TERMWAY_KITTY_PLACEMENT_ID")
    );

    let mut env_force_off = HashMap::new();
    env_force_off.insert("TERMWAY_KITTY_PLACEMENT_ID", "0");
    let r_env_off = resolve_config_with(
        &CliOverrides::default(),
        |k| env_force_off.get(k).map(|s| (*s).to_string()),
        Some((file_path.clone(), "[protocol]\nkitty_placement_id = true\n")),
    )
    .unwrap();
    assert_eq!(r_env_off.config.kitty_placement_id, Some(false));

    // 4. Invalid TOML value is rejected
    let err = parse_config_str("kitty_placement_id = \"bogus\"", &file_path)
        .unwrap_err()
        .to_string();
    assert!(err.contains("kitty_placement_id"));
}

#[test]
fn test_env_zero_flags_do_not_enable_trace_profile_or_optouts() {
    let mut env_map = HashMap::new();
    env_map.insert("TERMWAY_TRACE", "0");
    env_map.insert("TERMWAY_PROFILE", "0");
    env_map.insert("TERMWAY_TRACE_NO_INPUT", "0");
    env_map.insert("TERMWAY_NO_HOST_KEYRING", "0");
    env_map.insert("TERMWAY_NO_OSC52", "0");
    env_map.insert("TERMWAY_NO_POLKIT", "0");

    let resolved = resolve_config_with(
        &CliOverrides::default(),
        |k| env_map.get(k).map(|s| (*s).to_string()),
        None,
    )
    .unwrap();

    assert!(!resolved.config.trace);
    assert!(!resolved.config.profile);
    assert!(!resolved.config.trace_no_input);
    assert!(!resolved.config.no_host_keyring);
    assert!(!resolved.config.no_osc52);
    assert!(!resolved.config.no_polkit);
}
