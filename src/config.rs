//! Pure-Rust configuration file (`config.toml`) parser and layered resolver.
//!
//! Enforces strict precedence (**CLI > Environment Variable > Config File > Default**,
//! see [ADR-0008](../../docs/adr/0008-config-file-precedence.md)) without external TOML
//! crate dependencies so offline `--locked` builds remain self-contained.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::compositor::{EngineConfig, MAX_DISPLAY_HEIGHT, MAX_DISPLAY_WIDTH};
use crate::error::{Result, TermwayError};
use crate::protocol::{JpegSubsampling, SixelPaletteMode};

/// Selected graphics protocol mode before auto-probing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProtocolChoice {
    #[default]
    Auto,
    Kitty,
    Sixel,
}

impl ProtocolChoice {
    /// Parses `"auto"`, `"kitty"`, or `"sixel"` (case-insensitive).
    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "kitty" => Some(Self::Kitty),
            "sixel" => Some(Self::Sixel),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Kitty => "kitty",
            Self::Sixel => "sixel",
        }
    }
}

/// Origin of an effective configuration setting after layered resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    Default,
    File(PathBuf),
    Env(&'static str),
    Cli(&'static str),
}

impl fmt::Display for ConfigSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => write!(f, "default"),
            Self::File(path) => write!(f, "file: {}", path.display()),
            Self::Env(var) => write!(f, "env: {}", var),
            Self::Cli(flag) => write!(f, "cli: {}", flag),
        }
    }
}

/// A single resolved setting recorded for diagnostic `--query` inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEntry {
    pub key: &'static str,
    pub value: String,
    pub source: ConfigSource,
}

/// CLI flag overrides collected prior to layered configuration resolution.
#[derive(Debug, Clone, Default)]
pub struct CliOverrides {
    pub config_path: Option<PathBuf>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub virtual_size: Option<(u32, u32)>,
    pub cell_size: Option<(u16, u16)>,
    pub fps: Option<u32>,
    pub scale: Option<f64>,
    pub protocol: Option<ProtocolChoice>,
    pub use_jpeg: Option<bool>,
    pub jpeg_quality: Option<u8>,
    pub jpeg_subsampling: Option<JpegSubsampling>,
    pub sixel_palette: Option<SixelPaletteMode>,
    pub use_shm: Option<bool>,
    pub no_compress: Option<bool>,
    pub pixel_mouse: Option<bool>,
    pub enable_wm: Option<bool>,
    pub transparent: Option<bool>,
    pub hud: Option<bool>,
    pub adaptive: Option<bool>,
    pub profile: Option<bool>,
    pub gpu: Option<bool>,
    pub gpu_device: Option<String>,
    pub no_splash: Option<bool>,
    pub no_host_keyring: Option<bool>,
    pub no_osc52: Option<bool>,
    pub no_polkit: Option<bool>,
    pub trace: Option<bool>,
    pub trace_file: Option<String>,
    pub trace_buffer: Option<usize>,
    pub trace_flush_secs: Option<u64>,
    pub trace_no_input: Option<bool>,
    pub command: Vec<String>,
}

/// Parsed values from `config.toml` before layering.
#[derive(Debug, Clone, Default)]
pub struct FileConfig {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub virtual_size: Option<(u32, u32)>,
    pub cell_size: Option<(u16, u16)>,
    pub fps: Option<u32>,
    pub scale: Option<f64>,
    pub protocol: Option<ProtocolChoice>,
    /// `Some(Some(true/false))` or `Some(None)` (`"auto"`).
    pub jpeg: Option<Option<bool>>,
    pub jpeg_quality: Option<u8>,
    pub jpeg_subsampling: Option<JpegSubsampling>,
    pub sixel_palette: Option<SixelPaletteMode>,
    /// `Some(Some(true/false))` or `Some(None)` (`"auto"`).
    pub shm: Option<Option<bool>>,
    /// `Some(Some(true/false))` or `Some(None)` (`"auto"`).
    pub kitty_placement_id: Option<Option<bool>>,
    pub no_compress: Option<bool>,
    /// `Some(Some(true/false))` or `Some(None)` (`"auto"`).
    pub pixel_mouse: Option<Option<bool>>,
    pub enable_wm: Option<bool>,
    pub transparent: Option<bool>,
    pub hud: Option<bool>,
    pub adaptive: Option<bool>,
    pub profile: Option<bool>,
    pub gpu: Option<bool>,
    pub gpu_device: Option<String>,
    pub no_splash: Option<bool>,
    pub no_host_keyring: Option<bool>,
    pub no_osc52: Option<bool>,
    pub no_polkit: Option<bool>,
    pub trace: Option<bool>,
    pub trace_file: Option<String>,
    pub trace_buffer: Option<usize>,
    pub trace_flush_secs: Option<u64>,
    pub trace_no_input: Option<bool>,
}

/// Fully resolved compositor configuration and provenance metadata.
#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    pub config: EngineConfig,
    pub protocol: ProtocolChoice,
    pub config_path: Option<PathBuf>,
    pub config_loaded: bool,
    pub entries: Vec<ResolvedEntry>,
}

impl ResolvedConfig {
    /// Formats a human-readable dump of effective settings and their sources for `--query`.
    pub fn format_report(&self) -> String {
        let mut out = String::new();
        let path_desc = match (&self.config_path, self.config_loaded) {
            (Some(p), true) => format!("{} (loaded)", p.display()),
            (Some(p), false) => format!("{} (not found, using defaults)", p.display()),
            (None, _) => "none".to_string(),
        };
        out.push_str(&format!("  Config File       : {}\n", path_desc));
        out.push_str("  Effective Config  : (CLI > Env > File > Default)\n");
        for entry in &self.entries {
            out.push_str(&format!(
                "    {:18} = {:<18} [{}]\n",
                entry.key, entry.value, entry.source
            ));
        }
        out
    }
}

/// Parses `"WxH"` pixel geometry (e.g. `"10x20"`, case-insensitive `'x'`).
pub fn parse_cell_size_str(val: &str) -> Option<(u16, u16)> {
    let parts: Vec<&str> = val.trim().split(['x', 'X']).collect();
    if parts.len() != 2 {
        return None;
    }
    let w = parts[0].trim().parse::<u16>().ok()?;
    let h = parts[1].trim().parse::<u16>().ok()?;
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        None
    }
}

/// Parses `"WxH"` virtual desktop dimensions (`320..=7680` x `240..=4320`).
pub fn parse_virtual_size_str(val: &str) -> Option<(u32, u32)> {
    let parts: Vec<&str> = val.trim().split(['x', 'X']).collect();
    if parts.len() != 2 {
        return None;
    }
    let w = parts[0].trim().parse::<u32>().ok()?;
    let h = parts[1].trim().parse::<u32>().ok()?;
    if (320..=MAX_DISPLAY_WIDTH).contains(&w) && (240..=MAX_DISPLAY_HEIGHT).contains(&h) {
        Some((w, h))
    } else {
        None
    }
}

/// Resolves the default user configuration path (`$XDG_CONFIG_HOME/termway/config.toml` or
/// `$HOME/.config/termway/config.toml`).
pub fn default_config_path_with_env<F>(env_get: &F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(xdg) = env_get("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("termway").join("config.toml"));
        }
    }
    if let Some(home) = env_get("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Some(
                PathBuf::from(trimmed)
                    .join(".config")
                    .join("termway")
                    .join("config.toml"),
            );
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
enum TomlValue {
    Str(String),
    Bool(bool),
    Int(i64),
    Float(f64),
}

fn config_err(path: &Path, line_no: usize, msg: impl fmt::Display) -> TermwayError {
    TermwayError::ClientFailed(format!(
        "Config error in {}:{}: {}",
        path.display(),
        line_no,
        msg
    ))
}

fn strip_toml_comment(line: &str) -> std::result::Result<&str, &'static str> {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return Ok(&line[..idx]),
                _ => {}
            }
        }
    }
    if in_double || in_single {
        return Err("unterminated string literal");
    }
    Ok(line)
}

fn parse_toml_value(raw: &str) -> std::result::Result<TomlValue, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("missing value".to_string());
    }
    if let Some(rest) = s.strip_prefix('"') {
        let Some(inner) = rest.strip_suffix('"') else {
            return Err("unterminated double-quoted string".to_string());
        };
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some(other) => {
                        return Err(format!("unsupported escape sequence '\\{}'", other))
                    }
                    None => return Err("dangling escape at end of string".to_string()),
                }
            } else {
                out.push(c);
            }
        }
        return Ok(TomlValue::Str(out));
    }
    if let Some(rest) = s.strip_prefix('\'') {
        let Some(inner) = rest.strip_suffix('\'') else {
            return Err("unterminated single-quoted string".to_string());
        };
        return Ok(TomlValue::Str(inner.to_string()));
    }
    if s == "true" {
        return Ok(TomlValue::Bool(true));
    }
    if s == "false" {
        return Ok(TomlValue::Bool(false));
    }
    let compact: String = s.chars().filter(|&c| c != '_').collect();
    if let Ok(i) = compact.parse::<i64>() {
        return Ok(TomlValue::Int(i));
    }
    if let Ok(f) = compact.parse::<f64>() {
        if f.is_finite() {
            return Ok(TomlValue::Float(f));
        }
    }
    Err(format!("invalid TOML value '{}'", s))
}

fn is_valid_section(sec: &str) -> bool {
    matches!(
        sec,
        "display" | "protocol" | "performance" | "security" | "trace"
    )
}

fn as_bool(val: &TomlValue, key: &str) -> std::result::Result<bool, String> {
    match val {
        TomlValue::Bool(b) => Ok(*b),
        _ => Err(format!("'{}' must be a boolean (true or false)", key)),
    }
}

fn as_tri_bool(val: &TomlValue, key: &str) -> std::result::Result<Option<bool>, String> {
    match val {
        TomlValue::Bool(b) => Ok(Some(*b)),
        TomlValue::Str(s) if s.trim().eq_ignore_ascii_case("auto") => Ok(None),
        _ => Err(format!("'{}' must be true, false, or \"auto\"", key)),
    }
}

fn as_str<'a>(val: &'a TomlValue, key: &str) -> std::result::Result<&'a str, String> {
    match val {
        TomlValue::Str(s) => Ok(s.as_str()),
        _ => Err(format!("'{}' must be a string", key)),
    }
}

fn as_int_range(
    val: &TomlValue,
    key: &str,
    min: i64,
    max: i64,
) -> std::result::Result<i64, String> {
    match val {
        TomlValue::Int(v) if (min..=max).contains(v) => Ok(*v),
        TomlValue::Int(v) => Err(format!(
            "'{}' value {} out of allowed range {}..={}",
            key, v, min, max
        )),
        _ => Err(format!("'{}' must be an integer ({}..={})", key, min, max)),
    }
}

/// Parses and validates a `config.toml` document with explicit path context.
pub fn parse_config_str(content: &str, path: &Path) -> Result<FileConfig> {
    let mut cfg = FileConfig::default();
    let mut current_section: Option<String> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let clean = strip_toml_comment(raw_line).map_err(|e| config_err(path, line_no, e))?;
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix('[') {
            let Some(sec) = rest.strip_suffix(']') else {
                return Err(config_err(path, line_no, "malformed section header"));
            };
            let sec_name = sec.trim();
            if !is_valid_section(sec_name) {
                return Err(config_err(
                    path,
                    line_no,
                    format!(
                        "unknown section '[{}]' (expected display, protocol, performance, security, or trace)",
                        sec_name
                    ),
                ));
            }
            current_section = Some(sec_name.to_string());
            continue;
        }

        let Some((raw_key, raw_val)) = trimmed.split_once('=') else {
            return Err(config_err(path, line_no, "expected 'key = value'"));
        };
        let key = raw_key.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(config_err(
                path,
                line_no,
                format!("invalid key name '{}'", key),
            ));
        }
        let val = parse_toml_value(raw_val).map_err(|e| config_err(path, line_no, e))?;
        let canonical = key.replace('-', "_");
        let _ = &current_section;

        let apply_res: std::result::Result<(), String> = match canonical.as_str() {
            "width" => as_int_range(&val, "width", 320, MAX_DISPLAY_WIDTH as i64)
                .map(|v| cfg.width = Some(v as u32)),
            "height" => as_int_range(&val, "height", 240, MAX_DISPLAY_HEIGHT as i64)
                .map(|v| cfg.height = Some(v as u32)),
            "virtual_size" => as_str(&val, "virtual_size").and_then(|s| {
                parse_virtual_size_str(s)
                    .map(|dim| cfg.virtual_size = Some(dim))
                    .ok_or_else(|| {
                        format!(
                            "'virtual_size' must be \"WxH\" within 320..={} x 240..={}",
                            MAX_DISPLAY_WIDTH, MAX_DISPLAY_HEIGHT
                        )
                    })
            }),
            "cell_size" => as_str(&val, "cell_size").and_then(|s| {
                parse_cell_size_str(s)
                    .map(|dim| cfg.cell_size = Some(dim))
                    .ok_or_else(|| "'cell_size' must be \"WxH\" with non-zero dimensions".into())
            }),
            "fps" => as_int_range(&val, "fps", 1, 240).map(|v| cfg.fps = Some(v as u32)),
            "scale" => match val {
                TomlValue::Float(f) if (0.25..=4.0).contains(&f) => {
                    cfg.scale = Some(f);
                    Ok(())
                }
                TomlValue::Int(i) if (0.25..=4.0).contains(&(i as f64)) => {
                    cfg.scale = Some(i as f64);
                    Ok(())
                }
                _ => Err("'scale' must be a number between 0.25 and 4.0".into()),
            },
            "protocol" => as_str(&val, "protocol").and_then(|s| {
                ProtocolChoice::from_str_opt(s)
                    .map(|p| cfg.protocol = Some(p))
                    .ok_or_else(|| "'protocol' must be \"auto\", \"kitty\", or \"sixel\"".into())
            }),
            "jpeg" => as_tri_bool(&val, "jpeg").map(|v| cfg.jpeg = Some(v)),
            "jpeg_quality" => {
                as_int_range(&val, "jpeg_quality", 1, 100).map(|v| cfg.jpeg_quality = Some(v as u8))
            }
            "jpeg_subsampling" => as_str(&val, "jpeg_subsampling").and_then(|s| {
                JpegSubsampling::from_str_opt(s)
                    .map(|m| cfg.jpeg_subsampling = Some(m))
                    .ok_or_else(|| {
                        "'jpeg_subsampling' must be \"4:4:4\", \"4:2:2\", \"4:2:0\", or \"auto\""
                            .into()
                    })
            }),
            "sixel_palette" => as_str(&val, "sixel_palette").and_then(|s| {
                SixelPaletteMode::from_str_opt(s)
                    .map(|m| cfg.sixel_palette = Some(m))
                    .ok_or_else(|| "'sixel_palette' must be \"rgb332\" or \"adaptive\"".into())
            }),
            "shm" => as_tri_bool(&val, "shm").map(|v| cfg.shm = Some(v)),
            "kitty_placement_id" => {
                as_tri_bool(&val, "kitty_placement_id").map(|v| cfg.kitty_placement_id = Some(v))
            }
            "no_compress" => as_bool(&val, "no_compress").map(|b| cfg.no_compress = Some(b)),
            "pixel_mouse" => as_tri_bool(&val, "pixel_mouse").map(|v| cfg.pixel_mouse = Some(v)),
            "enable_wm" => as_bool(&val, "enable_wm").map(|b| cfg.enable_wm = Some(b)),
            "transparent" => as_bool(&val, "transparent").map(|b| cfg.transparent = Some(b)),
            "hud" => as_bool(&val, "hud").map(|b| cfg.hud = Some(b)),
            "adaptive" => as_bool(&val, "adaptive").map(|b| cfg.adaptive = Some(b)),
            "profile" => as_bool(&val, "profile").map(|b| cfg.profile = Some(b)),
            "gpu" => as_bool(&val, "gpu").map(|b| cfg.gpu = Some(b)),
            "gpu_device" => as_str(&val, "gpu_device").and_then(|s| {
                let t = s.trim();
                if t.is_empty() {
                    Err("'gpu_device' must not be empty".into())
                } else {
                    cfg.gpu_device = Some(t.to_string());
                    Ok(())
                }
            }),
            "no_splash" => as_bool(&val, "no_splash").map(|b| cfg.no_splash = Some(b)),
            "no_host_keyring" => {
                as_bool(&val, "no_host_keyring").map(|b| cfg.no_host_keyring = Some(b))
            }
            "no_osc52" => as_bool(&val, "no_osc52").map(|b| cfg.no_osc52 = Some(b)),
            "no_polkit" => as_bool(&val, "no_polkit").map(|b| cfg.no_polkit = Some(b)),
            "trace" => as_bool(&val, "trace").map(|b| cfg.trace = Some(b)),
            "trace_file" => {
                as_str(&val, "trace_file").map(|s| cfg.trace_file = Some(s.to_string()))
            }
            "trace_buffer" => match &val {
                TomlValue::Str(s) => crate::trace::parse_buffer_capacity(s)
                    .filter(|&c| c > 0)
                    .map(|c| cfg.trace_buffer = Some(c))
                    .ok_or_else(|| {
                        "'trace_buffer' must be a valid capacity (e.g. \"64k\", \"1m\")".into()
                    }),
                TomlValue::Int(i) if *i > 0 => {
                    cfg.trace_buffer = Some(*i as usize);
                    Ok(())
                }
                _ => Err("'trace_buffer' must be a positive integer or capacity string".into()),
            },
            "trace_flush_secs" => as_int_range(&val, "trace_flush_secs", 0, i64::MAX)
                .map(|v| cfg.trace_flush_secs = Some(v as u64)),
            "trace_no_input" => {
                as_bool(&val, "trace_no_input").map(|b| cfg.trace_no_input = Some(b))
            }
            other => Err(format!("unknown config key '{}'", other)),
        };

        apply_res.map_err(|msg| config_err(path, line_no, msg))?;
    }

    Ok(cfg)
}

pub(crate) fn parse_env_bool_flag(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    trimmed == "1" || trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("yes")
}

fn parse_env_tri_bool(raw: &str) -> Option<Option<bool>> {
    let t = raw.trim();
    if t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes") {
        Some(Some(true))
    } else if t == "0" || t.eq_ignore_ascii_case("false") || t.eq_ignore_ascii_case("no") {
        Some(Some(false))
    } else if t.eq_ignore_ascii_case("auto") {
        Some(None)
    } else {
        None
    }
}

fn fmt_opt_u32(v: Option<u32>) -> String {
    v.map_or_else(|| "auto".into(), |n| n.to_string())
}

fn fmt_opt_bool(v: Option<bool>) -> String {
    match v {
        Some(true) => "true".into(),
        Some(false) => "false".into(),
        None => "auto".into(),
    }
}

/// Resolves layered configuration using process environment variables and filesystem.
pub fn resolve_config(cli: &CliOverrides) -> Result<ResolvedConfig> {
    resolve_config_with(cli, |k| std::env::var(k).ok(), None)
}

/// Pure, deterministic configuration resolver for testing and diagnostics.
///
/// Layer precedence: **CLI > Environment Variable > `config.toml` > Default**.
pub fn resolve_config_with<F>(
    cli: &CliOverrides,
    env_get: F,
    file_override: Option<(PathBuf, &str)>,
) -> Result<ResolvedConfig>
where
    F: Fn(&str) -> Option<String>,
{
    let explicit_cli_path = cli.config_path.clone();
    let explicit_env_path = env_get("TERMWAY_CONFIG").and_then(|s| {
        let t = s.trim();
        (!t.is_empty()).then(|| PathBuf::from(t))
    });

    let (target_path, required, path_source): (Option<PathBuf>, bool, ConfigSource) =
        if let Some(p) = explicit_cli_path {
            (Some(p), true, ConfigSource::Cli("--config"))
        } else if let Some(p) = explicit_env_path {
            (Some(p), true, ConfigSource::Env("TERMWAY_CONFIG"))
        } else {
            (
                default_config_path_with_env(&env_get),
                false,
                ConfigSource::Default,
            )
        };
    let _ = &path_source;

    let (file_cfg, loaded_path, config_loaded) = match file_override {
        Some((p, contents)) => {
            let parsed = parse_config_str(contents, &p)?;
            (parsed, Some(p), true)
        }
        None => match target_path {
            Some(ref p) => match std::fs::read_to_string(p) {
                Ok(contents) => {
                    let parsed = parse_config_str(&contents, p)?;
                    (parsed, Some(p.clone()), true)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !required => {
                    (FileConfig::default(), Some(p.clone()), false)
                }
                Err(e) => {
                    return Err(TermwayError::ClientFailed(format!(
                        "Failed to read config file '{}': {}",
                        p.display(),
                        e
                    )));
                }
            },
            None => (FileConfig::default(), None, false),
        },
    };

    let file_src = |p: &Option<PathBuf>| -> ConfigSource {
        match p {
            Some(path) => ConfigSource::File(path.clone()),
            None => ConfigSource::Default,
        }
    };

    let mut entries = Vec::with_capacity(28);

    // 1. width
    let (width, width_src) = if let Some(w) = cli.width {
        (Some(w), ConfigSource::Cli("--width"))
    } else if let Some(w) = file_cfg.width {
        (Some(w), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "width",
        value: fmt_opt_u32(width),
        source: width_src,
    });

    // 2. height
    let (height, height_src) = if let Some(h) = cli.height {
        (Some(h), ConfigSource::Cli("--height"))
    } else if let Some(h) = file_cfg.height {
        (Some(h), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "height",
        value: fmt_opt_u32(height),
        source: height_src,
    });

    // 2.5. virtual_size
    let env_vsize = env_get("TERMWAY_VIRTUAL_SIZE").and_then(|s| parse_virtual_size_str(&s));
    let (virtual_size, vs_src) = if let Some(vs) = cli.virtual_size {
        (Some(vs), ConfigSource::Cli("--virtual-size"))
    } else if let Some(vs) = env_vsize {
        (Some(vs), ConfigSource::Env("TERMWAY_VIRTUAL_SIZE"))
    } else if let Some(vs) = file_cfg.virtual_size {
        (Some(vs), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "virtual_size",
        value: virtual_size.map_or_else(|| "auto".into(), |(w, h)| format!("{}x{}", w, h)),
        source: vs_src,
    });

    // 3. cell_size
    let env_cell_size = env_get("TERMWAY_CELL_SIZE").and_then(|s| parse_cell_size_str(&s));
    let (cell_size, cell_src) = if let Some(cs) = cli.cell_size {
        (Some(cs), ConfigSource::Cli("--cell-size"))
    } else if let Some(cs) = env_cell_size {
        (Some(cs), ConfigSource::Env("TERMWAY_CELL_SIZE"))
    } else if let Some(cs) = file_cfg.cell_size {
        (Some(cs), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "cell_size",
        value: cell_size.map_or_else(|| "auto".into(), |(w, h)| format!("{}x{}", w, h)),
        source: cell_src,
    });

    // 4. fps
    let env_fps = env_get("TERMWAY_FPS")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&f| (1..=240).contains(&f));
    let (fps, fps_src) = if let Some(f) = cli.fps {
        (f, ConfigSource::Cli("--fps"))
    } else if let Some(f) = env_fps {
        (f, ConfigSource::Env("TERMWAY_FPS"))
    } else if let Some(f) = file_cfg.fps {
        (f, file_src(&loaded_path))
    } else {
        (30, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "fps",
        value: fps.to_string(),
        source: fps_src,
    });

    // 5. scale
    let (scale, scale_src) = if let Some(s) = cli.scale {
        (s, ConfigSource::Cli("--scale"))
    } else if let Some(s) = file_cfg.scale {
        (s, file_src(&loaded_path))
    } else {
        (1.0, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "scale",
        value: format!("{:.2}", scale),
        source: scale_src,
    });

    // 6. protocol
    let env_proto = env_get("TERMWAY_FORCE_PROTOCOL")
        .and_then(|v| ProtocolChoice::from_str_opt(&v))
        .filter(|&p| p != ProtocolChoice::Auto);
    let (protocol, proto_src) = if let Some(p) = cli.protocol {
        let flag = match p {
            ProtocolChoice::Kitty => "--kitty",
            ProtocolChoice::Sixel => "--sixel",
            ProtocolChoice::Auto => "--protocol",
        };
        (p, ConfigSource::Cli(flag))
    } else if let Some(p) = env_proto {
        (p, ConfigSource::Env("TERMWAY_FORCE_PROTOCOL"))
    } else if let Some(p) = file_cfg.protocol {
        (p, file_src(&loaded_path))
    } else {
        (ProtocolChoice::Auto, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "protocol",
        value: protocol.as_str().to_string(),
        source: proto_src,
    });

    // 7. jpeg
    let env_jpeg = env_get("TERMWAY_KITTY_JPEG").and_then(|v| parse_env_tri_bool(&v));
    let (use_jpeg, jpeg_src) = if let Some(j) = cli.use_jpeg {
        (
            Some(j),
            ConfigSource::Cli(if j { "--jpeg" } else { "--no-jpeg" }),
        )
    } else if let Some(j) = env_jpeg {
        (j, ConfigSource::Env("TERMWAY_KITTY_JPEG"))
    } else if let Some(j) = file_cfg.jpeg {
        (j, file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "jpeg",
        value: fmt_opt_bool(use_jpeg),
        source: jpeg_src,
    });

    // 8. jpeg_quality
    let env_jq = env_get("TERMWAY_JPEG_QUALITY")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .filter(|&q| (1..=100).contains(&q));
    let (jpeg_quality, jq_src) = if let Some(q) = cli.jpeg_quality {
        (Some(q), ConfigSource::Cli("--jpeg-quality"))
    } else if let Some(q) = env_jq {
        (Some(q), ConfigSource::Env("TERMWAY_JPEG_QUALITY"))
    } else if let Some(q) = file_cfg.jpeg_quality {
        (Some(q), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "jpeg_quality",
        value: jpeg_quality.map_or_else(|| "75".into(), |q| q.to_string()),
        source: jq_src,
    });

    // 9. jpeg_subsampling
    let env_jsub =
        env_get("TERMWAY_JPEG_SUBSAMPLING").and_then(|v| JpegSubsampling::from_str_opt(&v));
    let (jpeg_subsampling, jsub_src) = if let Some(sub) = cli.jpeg_subsampling {
        (sub, ConfigSource::Cli("--jpeg-subsampling"))
    } else if let Some(sub) = env_jsub {
        (sub, ConfigSource::Env("TERMWAY_JPEG_SUBSAMPLING"))
    } else if let Some(sub) = file_cfg.jpeg_subsampling {
        (sub, file_src(&loaded_path))
    } else {
        (JpegSubsampling::default(), ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "jpeg_subsampling",
        value: jpeg_subsampling.as_str().to_string(),
        source: jsub_src,
    });

    // 10. sixel_palette
    let env_pal = env_get("TERMWAY_SIXEL_PALETTE").and_then(|v| SixelPaletteMode::from_str_opt(&v));
    let (sixel_palette, pal_src) = if let Some(pal) = cli.sixel_palette {
        (pal, ConfigSource::Cli("--sixel-palette"))
    } else if let Some(pal) = env_pal {
        (pal, ConfigSource::Env("TERMWAY_SIXEL_PALETTE"))
    } else if let Some(pal) = file_cfg.sixel_palette {
        (pal, file_src(&loaded_path))
    } else {
        (SixelPaletteMode::default(), ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "sixel_palette",
        value: sixel_palette.as_str().to_string(),
        source: pal_src,
    });

    // 11. shm
    let env_shm = env_get("TERMWAY_KITTY_SHM").and_then(|v| parse_env_tri_bool(&v));
    let (use_shm, shm_src) = if let Some(s) = cli.use_shm {
        (
            Some(s),
            ConfigSource::Cli(if s { "--shm" } else { "--no-shm" }),
        )
    } else if let Some(s) = env_shm {
        (s, ConfigSource::Env("TERMWAY_KITTY_SHM"))
    } else if let Some(s) = file_cfg.shm {
        (s, file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "shm",
        value: fmt_opt_bool(use_shm),
        source: shm_src,
    });

    // 11b. kitty_placement_id (Env > File > Default; no CLI flag per design)
    let env_pid = env_get("TERMWAY_KITTY_PLACEMENT_ID").and_then(|v| parse_env_tri_bool(&v));
    let (kitty_placement_id, pid_src) = if let Some(pid) = env_pid {
        (pid, ConfigSource::Env("TERMWAY_KITTY_PLACEMENT_ID"))
    } else if let Some(pid) = file_cfg.kitty_placement_id {
        (pid, file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "kitty_placement_id",
        value: fmt_opt_bool(kitty_placement_id),
        source: pid_src,
    });

    // 12. no_compress
    let env_nc = env_get("TERMWAY_NO_COMPRESS").map(|v| parse_env_bool_flag(&v));
    let (no_compress, nc_src) = if let Some(nc) = cli.no_compress {
        (nc, ConfigSource::Cli("--no-compress"))
    } else if let Some(nc) = env_nc {
        (nc, ConfigSource::Env("TERMWAY_NO_COMPRESS"))
    } else if let Some(nc) = file_cfg.no_compress {
        (nc, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "no_compress",
        value: no_compress.to_string(),
        source: nc_src,
    });

    // 13. pixel_mouse
    let env_pm = env_get("TERMWAY_PIXEL_MOUSE").and_then(|v| parse_env_tri_bool(&v));
    let (pixel_mouse, pm_src) = if let Some(pm) = cli.pixel_mouse {
        (
            Some(pm),
            ConfigSource::Cli(if pm {
                "--pixel-mouse"
            } else {
                "--no-pixel-mouse"
            }),
        )
    } else if let Some(pm) = env_pm {
        (pm, ConfigSource::Env("TERMWAY_PIXEL_MOUSE"))
    } else if let Some(pm) = file_cfg.pixel_mouse {
        (pm, file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "pixel_mouse",
        value: fmt_opt_bool(pixel_mouse),
        source: pm_src,
    });

    // 14. enable_wm
    let (enable_wm, wm_src) = if let Some(wm) = cli.enable_wm {
        (wm, ConfigSource::Cli("--no-wm"))
    } else if let Some(wm) = file_cfg.enable_wm {
        (wm, file_src(&loaded_path))
    } else {
        (true, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "enable_wm",
        value: enable_wm.to_string(),
        source: wm_src,
    });

    // 14b. transparent
    let (transparent, transparent_src) = if let Some(t) = cli.transparent {
        (
            t,
            ConfigSource::Cli(if t {
                "--transparent"
            } else {
                "--no-transparent"
            }),
        )
    } else if let Some(t) = file_cfg.transparent {
        (t, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "transparent",
        value: transparent.to_string(),
        source: transparent_src,
    });

    // 15. hud
    let (hud, hud_src) = if let Some(h) = cli.hud {
        (h, ConfigSource::Cli("--hud"))
    } else if let Some(h) = file_cfg.hud {
        (h, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "hud",
        value: hud.to_string(),
        source: hud_src,
    });

    // 16. adaptive
    let env_adaptive = env_get("TERMWAY_ADAPTIVE").map(|v| parse_env_bool_flag(&v));
    let (adaptive, adaptive_src) = if let Some(a) = cli.adaptive {
        (a, ConfigSource::Cli("--adaptive"))
    } else if let Some(a) = env_adaptive {
        (a, ConfigSource::Env("TERMWAY_ADAPTIVE"))
    } else if let Some(a) = file_cfg.adaptive {
        (a, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "adaptive",
        value: adaptive.to_string(),
        source: adaptive_src,
    });

    // 17. profile
    let env_prof = env_get("TERMWAY_PROFILE").map(|v| parse_env_bool_flag(&v));
    let (profile, prof_src) = if let Some(p) = cli.profile {
        (p, ConfigSource::Cli("--profile"))
    } else if let Some(p) = env_prof {
        (p, ConfigSource::Env("TERMWAY_PROFILE"))
    } else if let Some(p) = file_cfg.profile {
        (p, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "profile",
        value: profile.to_string(),
        source: prof_src,
    });

    // 18. no_splash
    let (no_splash, splash_src) = if let Some(s) = cli.no_splash {
        (s, ConfigSource::Cli("--no-splash"))
    } else if let Some(s) = file_cfg.no_splash {
        (s, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "no_splash",
        value: no_splash.to_string(),
        source: splash_src,
    });

    // 19. no_host_keyring
    let env_keyring = env_get("TERMWAY_NO_HOST_KEYRING").map(|v| parse_env_bool_flag(&v));
    let (no_host_keyring, kr_src) = if let Some(k) = cli.no_host_keyring {
        (k, ConfigSource::Cli("--no-host-keyring"))
    } else if let Some(k) = env_keyring {
        (k, ConfigSource::Env("TERMWAY_NO_HOST_KEYRING"))
    } else if let Some(k) = file_cfg.no_host_keyring {
        (k, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "no_host_keyring",
        value: no_host_keyring.to_string(),
        source: kr_src,
    });

    // 20. no_osc52
    let env_osc52 = env_get("TERMWAY_NO_OSC52").map(|v| parse_env_bool_flag(&v));
    let (no_osc52, osc52_src) = if let Some(v) = cli.no_osc52 {
        (v, ConfigSource::Cli("--no-osc52"))
    } else if let Some(v) = env_osc52 {
        (v, ConfigSource::Env("TERMWAY_NO_OSC52"))
    } else if let Some(v) = file_cfg.no_osc52 {
        (v, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "no_osc52",
        value: no_osc52.to_string(),
        source: osc52_src,
    });

    // 21. no_polkit
    let env_polkit = env_get("TERMWAY_NO_POLKIT").map(|v| parse_env_bool_flag(&v));
    let (no_polkit, polkit_src) = if let Some(v) = cli.no_polkit {
        (v, ConfigSource::Cli("--no-polkit"))
    } else if let Some(v) = env_polkit {
        (v, ConfigSource::Env("TERMWAY_NO_POLKIT"))
    } else if let Some(v) = file_cfg.no_polkit {
        (v, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "no_polkit",
        value: no_polkit.to_string(),
        source: polkit_src,
    });

    // 22. trace_file
    let env_trace_file = env_get("TERMWAY_TRACE_FILE").filter(|s| !s.trim().is_empty());
    let (trace_file, tf_src) = if let Some(ref tf) = cli.trace_file {
        (Some(tf.clone()), ConfigSource::Cli("--trace-file"))
    } else if let Some(tf) = env_trace_file {
        (Some(tf), ConfigSource::Env("TERMWAY_TRACE_FILE"))
    } else if let Some(ref tf) = file_cfg.trace_file {
        (Some(tf.clone()), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "trace_file",
        value: trace_file.as_deref().unwrap_or("none").to_string(),
        source: tf_src,
    });

    // 23. trace
    let env_trace = env_get("TERMWAY_TRACE").map(|v| parse_env_bool_flag(&v));
    let (trace, trace_src) = if let Some(t) = cli.trace {
        (t, ConfigSource::Cli("--trace"))
    } else if let Some(t) = env_trace {
        (t, ConfigSource::Env("TERMWAY_TRACE"))
    } else if let Some(t) = file_cfg.trace {
        (t, file_src(&loaded_path))
    } else {
        (trace_file.is_some(), ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "trace",
        value: trace.to_string(),
        source: trace_src,
    });

    // 24. trace_buffer
    let env_tbuf =
        env_get("TERMWAY_TRACE_BUFFER").and_then(|s| crate::trace::parse_buffer_capacity(&s));
    let (trace_buffer, tb_src) = if let Some(tb) = cli.trace_buffer {
        (Some(tb), ConfigSource::Cli("--trace-buffer"))
    } else if let Some(tb) = env_tbuf {
        (Some(tb), ConfigSource::Env("TERMWAY_TRACE_BUFFER"))
    } else if let Some(tb) = file_cfg.trace_buffer {
        (Some(tb), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "trace_buffer",
        value: trace_buffer.map_or_else(|| "65536".into(), |c| c.to_string()),
        source: tb_src,
    });

    // 25. trace_flush_secs
    let env_tflush = env_get("TERMWAY_TRACE_FLUSH_SECS").and_then(|s| s.trim().parse::<u64>().ok());
    let (trace_flush_secs, tfl_src) = if let Some(tf) = cli.trace_flush_secs {
        (Some(tf), ConfigSource::Cli("--trace-flush-secs"))
    } else if let Some(tf) = env_tflush {
        (Some(tf), ConfigSource::Env("TERMWAY_TRACE_FLUSH_SECS"))
    } else if let Some(tf) = file_cfg.trace_flush_secs {
        (Some(tf), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "trace_flush_secs",
        value: trace_flush_secs.map_or_else(|| "0".into(), |s| s.to_string()),
        source: tfl_src,
    });

    // 26. trace_no_input
    let env_tni = env_get("TERMWAY_TRACE_NO_INPUT").map(|v| parse_env_bool_flag(&v));
    let (trace_no_input, tni_src) = if let Some(v) = cli.trace_no_input {
        (v, ConfigSource::Cli("--trace-no-input"))
    } else if let Some(v) = env_tni {
        (v, ConfigSource::Env("TERMWAY_TRACE_NO_INPUT"))
    } else if let Some(v) = file_cfg.trace_no_input {
        (v, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "trace_no_input",
        value: trace_no_input.to_string(),
        source: tni_src,
    });

    // 27. gpu
    let env_gpu = env_get("TERMWAY_GPU").map(|v| parse_env_bool_flag(&v));
    let (gpu, gpu_src) = if let Some(g) = cli.gpu {
        (g, ConfigSource::Cli(if g { "--gpu" } else { "--no-gpu" }))
    } else if let Some(g) = env_gpu {
        (g, ConfigSource::Env("TERMWAY_GPU"))
    } else if let Some(g) = file_cfg.gpu {
        (g, file_src(&loaded_path))
    } else {
        (false, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "gpu",
        value: gpu.to_string(),
        source: gpu_src,
    });

    // 28. gpu_device
    let env_gpu_dev = env_get("TERMWAY_GPU_DEVICE").and_then(|s| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    });
    let (gpu_device, gpu_dev_src) = if let Some(ref d) = cli.gpu_device {
        (Some(d.clone()), ConfigSource::Cli("--gpu-device"))
    } else if let Some(d) = env_gpu_dev {
        (Some(d), ConfigSource::Env("TERMWAY_GPU_DEVICE"))
    } else if let Some(ref d) = file_cfg.gpu_device {
        (Some(d.clone()), file_src(&loaded_path))
    } else {
        (None, ConfigSource::Default)
    };
    entries.push(ResolvedEntry {
        key: "gpu_device",
        value: gpu_device.as_deref().unwrap_or("auto").to_string(),
        source: gpu_dev_src,
    });

    let config = EngineConfig {
        width,
        height,
        virtual_size,
        cell_size,
        fps,
        scale,
        enable_wm,
        transparent,
        use_sixel: protocol == ProtocolChoice::Sixel,
        use_jpeg,
        jpeg_quality,
        jpeg_subsampling,
        sixel_palette,
        use_shm,
        kitty_placement_id,
        no_compress,
        hud,
        adaptive,
        profile,
        gpu,
        gpu_device,
        no_splash,
        no_host_keyring,
        no_osc52,
        no_polkit,
        pixel_mouse,
        trace,
        trace_file,
        trace_buffer,
        trace_flush_secs,
        trace_no_input,
        command: cli.command.clone(),
    };

    Ok(ResolvedConfig {
        config,
        protocol,
        config_path: loaded_path,
        config_loaded,
        entries,
    })
}
