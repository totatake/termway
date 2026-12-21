//! Terminal-profile x use-case performance matrix.
//!
//! Runs the real encoders (and, for the pipeline test, the real `TerminalBackend` writing to a
//! pipe) for typical terminal setups and typical GUI workloads, printing a comparison table.
//! Wall-clock numbers are telemetry only (CI runners are noisy); the assertions are
//! deterministic (byte budgets, protocol shape, bracket balance).
//!
//! Environment:
//! - `TERMWAY_BENCH_RES=WxH`   resolution of the encoder matrix (default `1280x720`)
//! - `TERMWAY_BENCH_ITERS=N`   frames per scenario (default 8)
//! - `TERMWAY_BENCH_JSON=path` also write machine-readable results
//!   (`path` for the encoder matrix, `path.pipeline` for the backend pipeline test)
//!
//! Run: `cargo test --release --test perf_terminal_profiles -- --nocapture`

use std::io::Read;
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use termway::backend::TerminalBackend;
use termway::display::{DamageRect, DamageTracker};
use termway::protocol::{
    JpegSubsampling, KittyStreamEncoder, SixelPaletteMode, SixelStreamEncoder,
};
use termway::terminal::TerminalSize;

// ---------------------------------------------------------------------------
// Terminal profiles
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Profile {
    LocalKittySshm,
    SshKittyZlib,
    SshWezTerm,
    KittyTransparent,
    SshKittyJpeg,
    SixelRgb332,
    SixelAdaptive,
}

const PROFILES: [Profile; 7] = [
    Profile::LocalKittySshm,
    Profile::SshKittyZlib,
    Profile::SshWezTerm,
    Profile::KittyTransparent,
    Profile::SshKittyJpeg,
    Profile::SixelRgb332,
    Profile::SixelAdaptive,
];

impl Profile {
    fn name(self) -> &'static str {
        match self {
            Profile::LocalKittySshm => "Local Kitty SHM",
            Profile::SshKittyZlib => "SSH Kitty zlib",
            Profile::SshWezTerm => "SSH WezTerm (no p=)",
            Profile::KittyTransparent => "Kitty transparent",
            Profile::SshKittyJpeg => "SSH Kitty JPEG",
            Profile::SixelRgb332 => "Sixel rgb332",
            Profile::SixelAdaptive => "Sixel adaptive",
        }
    }

    fn is_sixel(self) -> bool {
        matches!(self, Profile::SixelRgb332 | Profile::SixelAdaptive)
    }

    fn kitty(self) -> KittyStreamEncoder {
        let mut k = KittyStreamEncoder::new();
        k.set_use_jpeg(false);
        k.set_use_shm(false);
        k.set_no_compress(false);
        match self {
            Profile::LocalKittySshm => k.set_use_shm(true),
            Profile::SshKittyZlib => {}
            Profile::SshWezTerm => k.set_placement_id(false),
            Profile::KittyTransparent => {
                k.set_enable_partial(false);
                k.set_tiled(true);
                k.set_no_compress(true);
            }
            Profile::SshKittyJpeg => {
                k.set_use_jpeg(true);
                k.set_jpeg_quality(75);
                k.set_jpeg_subsampling(JpegSubsampling::from_str_opt("auto").unwrap_or_default());
            }
            _ => unreachable!("not a kitty profile"),
        }
        k
    }

    fn sixel(self) -> SixelStreamEncoder {
        let mut s = SixelStreamEncoder::new();
        let mode = if self == Profile::SixelAdaptive {
            "adaptive"
        } else {
            "rgb332"
        };
        s.set_palette_mode(SixelPaletteMode::from_str_opt(mode).unwrap_or_default());
        s
    }
}

// ---------------------------------------------------------------------------
// Workloads (typical GUI-in-terminal use cases)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Workload {
    IdeTyping,
    BrowserScroll,
    VideoWindow,
    Fullscreen,
}

const WORKLOADS: [Workload; 4] = [
    Workload::IdeTyping,
    Workload::BrowserScroll,
    Workload::VideoWindow,
    Workload::Fullscreen,
];

impl Workload {
    fn name(self) -> &'static str {
        match self {
            Workload::IdeTyping => "IDE typing + status bar",
            Workload::BrowserScroll => "Browser scroll (40%)",
            Workload::VideoWindow => "Video in window",
            Workload::Fullscreen => "Fullscreen redraw",
        }
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Static UI: gradient background with text-like horizontal stripes.
fn base_frame(w: u32, h: u32) -> Vec<u8> {
    let mut p = vec![255u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let stripe = (y / 14) % 2 == 0 && (x / 7) % 3 != 0;
            let v = if stripe { 40 } else { 235 };
            p[i] = v;
            p[i + 1] = v.saturating_sub((x % 32) as u8 / 4);
            p[i + 2] = v;
            p[i + 3] = 255;
        }
    }
    p
}

fn fill_rect(
    p: &mut [u8],
    w: u32,
    x0: u32,
    y0: u32,
    rw: u32,
    rh: u32,
    mut f: impl FnMut(u32, u32) -> [u8; 3],
) {
    for y in y0..y0 + rh {
        for x in x0..x0 + rw {
            let i = ((y * w + x) * 4) as usize;
            let c = f(x, y);
            p[i] = c[0];
            p[i + 1] = c[1];
            p[i + 2] = c[2];
            p[i + 3] = 255;
        }
    }
}

fn apply(workload: Workload, p: &mut [u8], w: u32, h: u32, frame: usize) {
    let f = frame as u32;
    match workload {
        Workload::IdeTyping => {
            // Caret in the editor, clock in the status bar, small sidebar badge.
            let v = if frame.is_multiple_of(2) { 255 } else { 20 };
            fill_rect(p, w, w / 4, h / 3, 12, 28, |_, _| [v, v, v]);
            fill_rect(p, w, w - 160, h - 24, 140, 18, |x, y| {
                [((x + f * 7) % 255) as u8, ((y + f) % 255) as u8, 90]
            });
            fill_rect(p, w, 8, h / 2, 24, 24, |_, _| {
                [(f * 11 % 255) as u8, 60, 200]
            });
        }
        Workload::BrowserScroll => {
            let (y0, y1) = (h * 30 / 100, h * 70 / 100);
            fill_rect(p, w, 0, y0, w, y1 - y0, |x, y| {
                let line = ((y + f * 9) / 14).is_multiple_of(2) && (x / 7) % 3 != 0;
                let v = if line { 30 } else { 240 };
                [v, v, v]
            });
        }
        Workload::VideoWindow => {
            // Photo-like content: smooth gradient moving with a little noise.
            let (x0, y0) = (w / 5, h / 6);
            let (rw, rh) = (w * 3 / 5, h * 2 / 3);
            let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ frame as u64);
            fill_rect(p, w, x0, y0, rw, rh, |x, y| {
                let n = (rng.next() % 9) as u32;
                [
                    (((x + f * 3) / 4 + n) % 256) as u8,
                    (((y + f * 2) / 3 + n) % 256) as u8,
                    ((((x + y) / 6) + f + n) % 256) as u8,
                ]
            });
        }
        Workload::Fullscreen => {
            fill_rect(p, w, 0, 0, w, h, |x, y| {
                [
                    ((x + f * 5) % 256) as u8,
                    ((y + f * 3) % 256) as u8,
                    (((x + y) / 2 + f) % 256) as u8,
                ]
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Matrix runner
// ---------------------------------------------------------------------------

struct Row {
    profile: Profile,
    workload: Workload,
    damage_us: f64,
    encode_mean_ms: f64,
    encode_p95_ms: f64,
    encode_p99_ms: f64,
    bytes_per_frame: f64,
}

impl Row {
    fn mbps_at_30fps(&self) -> f64 {
        self.bytes_per_frame * 30.0 * 8.0 / 1e6
    }
    fn max_fps(&self) -> f64 {
        if self.encode_mean_ms > 0.0 {
            1000.0 / self.encode_mean_ms
        } else {
            f64::INFINITY
        }
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 * p / 100.0).ceil() as usize).clamp(1, sorted.len()) - 1;
    sorted[idx]
}

/// Image id and placement keys of every Kitty command in `out` (control data only).
fn kitty_controls(out: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(out);
    text.split("\x1b_G")
        .skip(1)
        .filter_map(|c| c.split([';', '\x1b']).next().map(str::to_string))
        .collect()
}

struct Run {
    row: Row,
    saw_placement_id: bool,
    saw_any_kitty: bool,
}

fn run_case(profile: Profile, workload: Workload, w: u32, h: u32, iters: usize) -> Run {
    let cols = (w / 10) as u16;
    let rows = (h / 20) as u16;
    let base = base_frame(w, h);
    let mut tracker = DamageTracker::new(w, h, 32);
    let _ = tracker.track_damage(&base);

    let mut kitty = (!profile.is_sixel()).then(|| profile.kitty());
    let mut sixel = profile.is_sixel().then(|| profile.sixel());
    let mut out = Vec::with_capacity((w * h) as usize / 2);

    // Warm-up with the initial full frame (not measured).
    if let Some(k) = kitty.as_mut() {
        k.encode_frame_into(&base, w, h, cols, rows, 10, 20, None, false, &mut out);
    }
    if let Some(s) = sixel.as_mut() {
        s.encode_frame_into(&base, w, h, None, &mut out);
    }

    let mut frame = base.clone();
    let (mut dmg_total, mut bytes_total) = (0.0f64, 0usize);
    let mut enc_ms = Vec::with_capacity(iters);
    let (mut saw_p, mut saw_kitty) = (false, false);

    for i in 1..=iters {
        frame.copy_from_slice(&base);
        apply(workload, &mut frame, w, h, i);

        let t = Instant::now();
        let damage: Vec<DamageRect> = tracker.track_damage(&frame);
        dmg_total += t.elapsed().as_secs_f64() * 1e6;

        let t = Instant::now();
        if let Some(k) = kitty.as_mut() {
            k.encode_frame_into(
                &frame,
                w,
                h,
                cols,
                rows,
                10,
                20,
                Some(&damage),
                false,
                &mut out,
            );
        } else if let Some(s) = sixel.as_mut() {
            s.encode_frame_into(&frame, w, h, Some(&damage), &mut out);
        }
        enc_ms.push(t.elapsed().as_secs_f64() * 1e3);
        bytes_total += out.len();

        if kitty.is_some() {
            let ctrls = kitty_controls(&out);
            saw_kitty |= !ctrls.is_empty();
            saw_p |= ctrls
                .iter()
                .any(|c| c.split(',').any(|kv| kv.starts_with("p=")));
        }
    }

    let mean = enc_ms.iter().sum::<f64>() / iters as f64;
    enc_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Run {
        row: Row {
            profile,
            workload,
            damage_us: dmg_total / iters as f64,
            encode_mean_ms: mean,
            encode_p95_ms: percentile(&enc_ms, 95.0),
            encode_p99_ms: percentile(&enc_ms, 99.0),
            bytes_per_frame: bytes_total as f64 / iters as f64,
        },
        saw_placement_id: saw_p,
        saw_any_kitty: saw_kitty,
    }
}

fn env_res() -> (u32, u32) {
    std::env::var("TERMWAY_BENCH_RES")
        .ok()
        .and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .filter(|&(w, h)| w >= 320 && h >= 240 && w % 10 == 0 && h % 20 == 0)
        .unwrap_or((1280, 720))
}

fn env_iters() -> usize {
    std::env::var("TERMWAY_BENCH_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n >= 2)
        .unwrap_or(8)
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[test]
fn benchmark_terminal_profile_matrix() {
    let (w, h) = env_res();
    let iters = env_iters();
    let mut runs: Vec<Run> = Vec::new();

    eprintln!("\n{:=<118}", "");
    eprintln!(
        " TERMWAY TERMINAL PROFILE x USE CASE MATRIX ({}x{}, {} frames/scenario)",
        w, h, iters
    );
    eprintln!("{:=<118}", "");

    for &wl in &WORKLOADS {
        eprintln!("\n[{}]", wl.name());
        eprintln!(
            "{:<22} | {:>9} | {:>9} | {:>9} | {:>9} | {:>10} | {:>10} | {:>8}",
            "Profile",
            "Damage us",
            "Enc mean",
            "Enc p95",
            "Enc p99",
            "KB/frame",
            "Mbps@30fps",
            "Max FPS"
        );
        eprintln!(
            "{:-<22}-+-{:-<9}-+-{:-<9}-+-{:-<9}-+-{:-<9}-+-{:-<10}-+-{:-<10}-+-{:-<8}",
            "", "", "", "", "", "", "", ""
        );
        for &pf in &PROFILES {
            let run = run_case(pf, wl, w, h, iters);
            let r = &run.row;
            eprintln!(
                "{:<22} | {:>9.0} | {:>6.2} ms | {:>6.2} ms | {:>6.2} ms | {:>10.1} | {:>10.2} | {:>8.1}",
                pf.name(),
                r.damage_us,
                r.encode_mean_ms,
                r.encode_p95_ms,
                r.encode_p99_ms,
                r.bytes_per_frame / 1024.0,
                r.mbps_at_30fps(),
                r.max_fps().min(9999.9)
            );
            runs.push(run);
        }
    }
    eprintln!("{:=<118}\n", "");

    // ---- Deterministic assertions ----
    let find = |p: Profile, wl: Workload| -> &Run {
        runs.iter()
            .find(|r| r.row.profile == p && r.row.workload == wl)
            .expect("run present")
    };

    for r in &runs {
        if r.row.workload == Workload::Fullscreen {
            assert!(
                r.row.bytes_per_frame > 0.0,
                "{} must emit data for a fullscreen redraw",
                r.row.profile.name()
            );
        }
        assert!(r.row.encode_mean_ms.is_finite());
    }

    // WezTerm profile never sends a placement id; the default Kitty path does.
    for &wl in &WORKLOADS {
        assert!(
            !find(Profile::SshWezTerm, wl).saw_placement_id,
            "WezTerm profile must omit p= ({})",
            wl.name()
        );
    }
    assert!(find(Profile::SshKittyZlib, Workload::Fullscreen).saw_any_kitty);
    assert!(
        find(Profile::SshKittyZlib, Workload::Fullscreen).saw_placement_id,
        "default Kitty profile keeps p=1"
    );

    // Sparse updates must stay far cheaper than redrawing everything.
    for pf in [Profile::SshKittyZlib, Profile::SshWezTerm] {
        let sparse = find(pf, Workload::IdeTyping).row.bytes_per_frame;
        let full = find(pf, Workload::Fullscreen).row.bytes_per_frame;
        assert!(
            sparse * 4.0 < full,
            "{}: sparse IDE update ({:.0} B) should be well below fullscreen ({:.0} B)",
            pf.name(),
            sparse,
            full
        );
    }

    // SHM only sends a tiny escape sequence per frame.
    assert!(
        find(Profile::LocalKittySshm, Workload::Fullscreen)
            .row
            .bytes_per_frame
            < find(Profile::SshKittyZlib, Workload::Fullscreen)
                .row
                .bytes_per_frame,
        "SHM fullscreen frame must be smaller than zlib"
    );

    // Photo-like video content compresses much better with JPEG than zlib.
    assert!(
        find(Profile::SshKittyJpeg, Workload::VideoWindow)
            .row
            .bytes_per_frame
            < find(Profile::SshKittyZlib, Workload::VideoWindow)
                .row
                .bytes_per_frame,
        "JPEG should beat zlib on photo-like video"
    );

    // Transparent tiles resend only touched tiles for sparse edits.
    assert!(
        find(Profile::KittyTransparent, Workload::IdeTyping)
            .row
            .bytes_per_frame
            < find(Profile::KittyTransparent, Workload::Fullscreen)
                .row
                .bytes_per_frame,
        "transparent tiling must resend fewer bytes for sparse edits"
    );

    // ---- Optional JSON ----
    if let Ok(path) = std::env::var("TERMWAY_BENCH_JSON") {
        let items: Vec<String> = runs
            .iter()
            .map(|r| {
                let r = &r.row;
                format!(
                    "{{\"profile\":\"{}\",\"workload\":\"{}\",\"width\":{},\"height\":{},\"damage_us\":{:.1},\"encode_mean_ms\":{:.3},\"encode_p95_ms\":{:.3},\"encode_p99_ms\":{:.3},\"bytes_per_frame\":{:.0},\"mbps_at_30fps\":{:.3}}}",
                    json_escape(r.profile.name()),
                    json_escape(r.workload.name()),
                    w,
                    h,
                    r.damage_us,
                    r.encode_mean_ms,
                    r.encode_p95_ms,
                    r.encode_p99_ms,
                    r.bytes_per_frame,
                    r.mbps_at_30fps()
                )
            })
            .collect();
        std::fs::write(&path, format!("[{}]\n", items.join(",\n"))).expect("write bench json");
        eprintln!("bench json written to {}", path);
    }
}

// ---------------------------------------------------------------------------
// Real backend pipeline over a (optionally bandwidth-limited) pipe
// ---------------------------------------------------------------------------

fn term_size() -> TerminalSize {
    TerminalSize {
        cols: 80,
        rows: 24,
        width_px: 800,
        height_px: 480,
        cell_width_px: 10,
        cell_height_px: 20,
    }
}

/// Drains a pipe; when `bytes_per_sec` is set, throttles reads to emulate a slow link.
fn spawn_reader(bytes_per_sec: Option<u64>) -> (std::fs::File, std::thread::JoinHandle<Vec<u8>>) {
    let mut fds = [0 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let mut reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    let writer = unsafe { std::fs::File::from_raw_fd(fds[1]) };
    let handle = std::thread::spawn(move || {
        let mut all = Vec::new();
        let mut chunk = vec![0u8; 16 * 1024];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    all.extend_from_slice(&chunk[..n]);
                    if let Some(bps) = bytes_per_sec {
                        std::thread::sleep(Duration::from_secs_f64(n as f64 / bps as f64));
                    }
                }
            }
        }
        all
    });
    (writer, handle)
}

struct PipelineResult {
    name: String,
    link: &'static str,
    frames: u64,
    rendered: u64,
    dropped: u64,
    write_errors: u64,
    enc_p99_ms: f64,
    wr_p99_ms: f64,
    bytes: usize,
    elapsed_s: f64,
}

fn run_pipeline(
    profile: Profile,
    link: &'static str,
    bps: Option<u64>,
    frames: u64,
) -> PipelineResult {
    let (w, h) = (800u32, 460u32); // exactly the 80x23 image cells of `term_size`
    let (writer, reader) = spawn_reader(bps);
    let mut backend = TerminalBackend::with_output_fd(
        term_size(),
        profile.is_sixel(),
        profile == Profile::SshKittyJpeg,
        75,
        writer.as_raw_fd(),
    );
    match profile {
        Profile::LocalKittySshm => backend.set_kitty_shm(true),
        Profile::SshWezTerm => backend.set_kitty_placement_id(false),
        Profile::KittyTransparent => {
            backend.set_kitty_transparent(true);
            backend.set_kitty_no_compress(true);
        }
        Profile::SixelAdaptive => backend
            .set_sixel_palette_mode(SixelPaletteMode::from_str_opt("adaptive").unwrap_or_default()),
        _ => {}
    }

    let base = base_frame(w, h);
    let mut frame = base.clone();
    let start = Instant::now();
    for i in 1..=frames {
        frame.copy_from_slice(&base);
        apply(Workload::VideoWindow, &mut frame, w, h, i as usize);
        let _ = backend.render_pixels_with_damage_and_id(&frame, w, h, None, None, i as u32);
        std::thread::sleep(Duration::from_millis(33)); // ~30 fps producer
    }
    let m = std::sync::Arc::clone(backend.metrics());
    drop(backend); // joins encode + write threads (INV-5)
    drop(writer);
    let out = reader.join().expect("reader join");
    let elapsed_s = start.elapsed().as_secs_f64();

    PipelineResult {
        name: profile.name().to_string(),
        link,
        frames,
        rendered: m.jobs_rendered.load(Ordering::Relaxed),
        dropped: m.frames_dropped.load(Ordering::Relaxed),
        write_errors: m.write_errors.load(Ordering::Relaxed),
        enc_p99_ms: m.percentile_encode(99.0),
        wr_p99_ms: m.percentile_write(99.0),
        bytes: {
            let text = String::from_utf8_lossy(&out);
            let opens = text.matches("\x1b[?2026h").count();
            let closes = text.matches("\x1b[?2026l").count();
            assert_eq!(
                opens,
                closes,
                "{} ({}): synchronized-output brackets must balance (INV-5)",
                profile.name(),
                link
            );
            out.len()
        },
        elapsed_s,
    }
}

#[test]
fn benchmark_backend_pipeline_over_pipe() {
    let frames = 30u64;
    let cases: [(Profile, &'static str, Option<u64>); 5] = [
        (Profile::SshKittyZlib, "unlimited", None),
        (Profile::SshKittyZlib, "50 Mbps", Some(50_000_000 / 8)),
        (Profile::SshKittyJpeg, "20 Mbps", Some(20_000_000 / 8)),
        (Profile::KittyTransparent, "unlimited", None),
        (Profile::SixelRgb332, "20 Mbps", Some(20_000_000 / 8)),
    ];

    eprintln!("\n{:=<112}", "");
    eprintln!(
        " TERMWAY BACKEND PIPELINE (Encode + Write threads, writev to pipe), {} frames @ ~30 fps",
        frames
    );
    eprintln!("{:=<112}", "");
    eprintln!(
        "{:<22} | {:<10} | {:>8} | {:>7} | {:>10} | {:>10} | {:>10} | {:>8}",
        "Profile", "Link", "Rendered", "Dropped", "Enc p99 ms", "Wr p99 ms", "KB total", "Time s"
    );
    eprintln!(
        "{:-<22}-+-{:-<10}-+-{:-<8}-+-{:-<7}-+-{:-<10}-+-{:-<10}-+-{:-<10}-+-{:-<8}",
        "", "", "", "", "", "", "", ""
    );

    let mut results = Vec::new();
    for (pf, link, bps) in cases {
        let r = run_pipeline(pf, link, bps, frames);
        eprintln!(
            "{:<22} | {:<10} | {:>8} | {:>7} | {:>10.1} | {:>10.1} | {:>10.1} | {:>8.2}",
            r.name,
            r.link,
            r.rendered,
            r.dropped,
            r.enc_p99_ms,
            r.wr_p99_ms,
            r.bytes as f64 / 1024.0,
            r.elapsed_s
        );
        assert_eq!(
            r.write_errors, 0,
            "{} ({}): no write errors expected",
            r.name, r.link
        );
        assert!(
            r.rendered >= 1,
            "{} ({}): at least one frame encoded",
            r.name,
            r.link
        );
        assert!(r.bytes > 0, "{} ({}): output expected", r.name, r.link);
        assert_eq!(
            r.rendered + r.dropped,
            r.frames,
            "{} ({}): every submitted frame is either encoded or accounted as dropped",
            r.name,
            r.link
        );
        results.push(r);
    }
    eprintln!("{:=<112}\n", "");

    if let Ok(path) = std::env::var("TERMWAY_BENCH_JSON") {
        let items: Vec<String> = results
            .iter()
            .map(|r| {
                format!(
                    "{{\"profile\":\"{}\",\"link\":\"{}\",\"frames\":{},\"rendered\":{},\"dropped\":{},\"encode_p99_ms\":{:.3},\"write_p99_ms\":{:.3},\"bytes\":{},\"elapsed_s\":{:.3}}}",
                    json_escape(&r.name),
                    json_escape(r.link),
                    r.frames,
                    r.rendered,
                    r.dropped,
                    r.enc_p99_ms,
                    r.wr_p99_ms,
                    r.bytes,
                    r.elapsed_s
                )
            })
            .collect();
        std::fs::write(
            format!("{}.pipeline", path),
            format!("[{}]\n", items.join(",\n")),
        )
        .expect("write pipeline json");
    }
}
