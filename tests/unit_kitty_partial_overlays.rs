//! Partial-update overlays of the Kitty encoder: anti-ghosting reconstruction tests and an offline
//! byte benchmark.
//!
//! `KittyScreen` is a minimal model of a Kitty-protocol terminal: it replays the escape stream
//! produced by `KittyStreamEncoder::encode_frame_into` (a=T/t transmissions with i, cell placement
//! c/r at the cursor, z, deletes d=i/d=a, zlib or raw RGBA/RGB payloads, m=1 chunking) and composes
//! the visible picture, which after every frame must match the (RGB565-quantized) source pixels.
//!
//! Benchmark: `cargo test --release --test unit_kitty_partial_overlays -- --ignored --nocapture`

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use termway::display::{DamageRect, DamageTracker};
use termway::protocol::KittyStreamEncoder;

// Real geometry of the user's terminal: 257x58 cells of 10x23 px.
const W: u32 = 2570;
const H: u32 = 1334;
const COLS: u16 = 257;
const ROWS: u16 = 58;
const CW: u32 = 10;
const CH: u32 = 23;

// ---------------------------------------------------------------------------------------------
// Mini Kitty decoder
// ---------------------------------------------------------------------------------------------

struct Image {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    /// At least one non-transparent pixel (the 1x1 transparent dummy is not visible).
    visible: bool,
}

struct Placement {
    col: u32,
    row: u32,
    cols: u32,
    rows: u32,
    z: i64,
}

struct KittyScreen {
    cols: u32,
    rows: u32,
    cw: u32,
    ch: u32,
    cur_row: u32,
    cur_col: u32,
    images: HashMap<u32, Image>,
    placements: HashMap<u32, Placement>,
    pending: Option<(HashMap<String, String>, Vec<u8>)>,
    /// a=d is accepted only in the backend's needs_clear prefix injected by the tests.
    allow_delete: bool,
    /// Number of base (i=1) transmissions so far.
    base_serial: u64,
    /// Mid-stream guard of `feed_frame`: cells covered by overlays at frame start and the base
    /// serial at frame start.
    guard: Option<(Vec<bool>, u64)>,
}

fn parse_keys(control: &str) -> HashMap<String, String> {
    control
        .split(',')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv
                .split_once('=')
                .unwrap_or_else(|| panic!("bad key {kv:?}"));
            (k.to_string(), v.to_string())
        })
        .collect()
}

fn key_u32(keys: &HashMap<String, String>, k: &str) -> Option<u32> {
    keys.get(k)
        .map(|v| v.parse().unwrap_or_else(|_| panic!("bad {k}={v}")))
}

impl KittyScreen {
    fn new(cols: u16, rows: u16, cw: u32, ch: u32) -> Self {
        Self {
            cols: cols as u32,
            rows: rows as u32,
            cw,
            ch,
            cur_row: 1,
            cur_col: 1,
            images: HashMap::new(),
            placements: HashMap::new(),
            pending: None,
            allow_delete: false,
            base_serial: 0,
            guard: None,
        }
    }

    /// Feeds one encoder frame, checking after every kitty command that no cell covered by an
    /// overlay at frame start shows the stale base (unless the base itself was re-sent).
    fn feed_frame(&mut self, out: &[u8]) {
        self.guard = Some((self.overlay_cells(), self.base_serial));
        self.feed(out);
        self.guard = None;
    }

    fn feed_prefix_with_delete(&mut self, out: &[u8]) {
        self.allow_delete = true;
        self.feed(out);
        self.allow_delete = false;
    }

    /// Cells covered by a visible placement other than the base.
    fn overlay_cells(&self) -> Vec<bool> {
        let mut cells = vec![false; (self.cols * self.rows) as usize];
        for (id, p) in &self.placements {
            if *id == 1 || !self.images[id].visible {
                continue;
            }
            for r in p.row - 1..(p.row - 1 + p.rows).min(self.rows) {
                for c in p.col - 1..(p.col - 1 + p.cols).min(self.cols) {
                    cells[(r * self.cols + c) as usize] = true;
                }
            }
        }
        cells
    }

    fn check_guard(&self) {
        let Some((before, serial)) = &self.guard else {
            return;
        };
        if *serial != self.base_serial {
            return;
        }
        let now = self.overlay_cells();
        if let Some(i) = before.iter().zip(&now).position(|(b, n)| *b && !*n) {
            let (r, c) = (i as u32 / self.cols, i as u32 % self.cols);
            panic!(
                "mid-stream: cell (col {c}, row {r}) covered at frame start shows the stale base"
            );
        }
    }

    fn feed(&mut self, out: &[u8]) {
        let mut i = 0;
        while i < out.len() {
            assert_eq!(out[i], 0x1b, "unexpected non-escape byte at offset {i}");
            match out[i + 1] {
                b'[' => {
                    let mut j = i + 2;
                    while !(0x40..=0x7e).contains(&out[j]) {
                        j += 1;
                    }
                    let params = std::str::from_utf8(&out[i + 2..j]).unwrap();
                    if out[j] == b'H' {
                        let mut it = params.split(';');
                        let r = it
                            .next()
                            .filter(|s| !s.is_empty())
                            .map_or(1, |s| s.parse().unwrap());
                        let c = it
                            .next()
                            .filter(|s| !s.is_empty())
                            .map_or(1, |s| s.parse().unwrap());
                        self.cur_row = r;
                        self.cur_col = c;
                    }
                    i = j + 1;
                }
                b'_' => {
                    assert_eq!(out[i + 2], b'G', "only kitty APCs expected");
                    let end = out[i + 3..]
                        .windows(2)
                        .position(|w| w == b"\x1b\\")
                        .expect("unterminated APC")
                        + i
                        + 3;
                    let body = std::str::from_utf8(&out[i + 3..end]).unwrap().to_string();
                    self.apc(&body);
                    self.check_guard();
                    i = end + 2;
                }
                other => panic!("unexpected escape introducer {other:#x} at offset {i}"),
            }
        }
        assert!(
            self.pending.is_none(),
            "chunked transmission left open at end of frame"
        );
    }

    fn apc(&mut self, body: &str) {
        let (control, payload) = body.split_once(';').unwrap_or((body, ""));
        let keys = parse_keys(control);
        let data = BASE64.decode(payload).expect("valid base64 chunk");
        let more = keys.get("m").is_some_and(|m| m == "1");

        if let Some((_, buf)) = self.pending.as_mut() {
            buf.extend_from_slice(&data);
            if !more {
                let (k, d) = self.pending.take().unwrap();
                self.finish(k, d);
            }
            return;
        }

        if keys.contains_key("i") {
            assert_eq!(
                keys.get("q").map(String::as_str),
                Some("2"),
                "command with image id needs q=2: {control}"
            );
        }
        let action = keys.get("a").map_or("t", String::as_str);
        if action == "d" {
            assert!(
                self.allow_delete,
                "the encoder must never delete images: {control}"
            );
            match keys.get("d").map_or("a", String::as_str) {
                "a" | "A" => self.placements.clear(),
                "i" | "I" => {
                    let id = key_u32(&keys, "i").expect("d=i needs i");
                    self.placements.remove(&id);
                    if keys["d"] == "I" {
                        self.images.remove(&id);
                    }
                }
                other => panic!("unsupported delete d={other}"),
            }
            return;
        }
        if more {
            self.pending = Some((keys, data));
        } else {
            self.finish(keys, data);
        }
    }

    fn finish(&mut self, keys: HashMap<String, String>, data: Vec<u8>) {
        let action = keys.get("a").map_or("t", String::as_str).to_string();
        assert!(
            action == "T" || action == "t",
            "unsupported action a={action}"
        );
        let raw = if keys.get("o").is_some_and(|o| o == "z") {
            miniz_oxide::inflate::decompress_to_vec_zlib(&data).expect("valid zlib")
        } else {
            data
        };
        let w = key_u32(&keys, "s").expect("s");
        let h = key_u32(&keys, "v").expect("v");
        let rgba = match key_u32(&keys, "f").unwrap_or(32) {
            32 => raw,
            24 => raw
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            f => panic!("unsupported format f={f}"),
        };
        assert_eq!(rgba.len(), (w * h * 4) as usize, "payload size mismatch");
        let id = key_u32(&keys, "i").expect("transmission without image id");
        if id == 1 {
            self.base_serial += 1;
        }
        let visible = rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        self.images.insert(
            id,
            Image {
                w,
                h,
                rgba,
                visible,
            },
        );
        // Re-transmitting an id replaces the image and drops its old placements.
        self.placements.remove(&id);
        if action == "T" {
            let cols = key_u32(&keys, "c").unwrap_or(w.div_ceil(self.cw));
            let rows = key_u32(&keys, "r").unwrap_or(h.div_ceil(self.ch));
            let z = keys.get("z").map_or(0, |z| z.parse().unwrap());
            self.placements.insert(
                id,
                Placement {
                    col: self.cur_col,
                    row: self.cur_row,
                    cols,
                    rows,
                    z,
                },
            );
        }
    }

    /// Composes the visible image; placements with the same z must not overlap (the encoder keeps
    /// its overlays disjoint, so their relative order never matters).
    fn render(&self) -> Vec<u8> {
        let cw = self.cols * self.cw;
        let chh = self.rows * self.ch;
        let mut canvas = vec![0u8; (cw * chh * 4) as usize];
        let mut order: Vec<(&u32, &Placement)> = self
            .placements
            .iter()
            .filter(|(id, _)| self.images[id].visible)
            .collect();
        order.sort_by_key(|(id, p)| (p.z, **id));
        for a in 0..order.len() {
            for b in a + 1..order.len() {
                let (ia, pa) = order[a];
                let (ib, pb) = order[b];
                if pa.z == pb.z {
                    let overlap = pa.col < pb.col + pb.cols
                        && pb.col < pa.col + pa.cols
                        && pa.row < pb.row + pb.rows
                        && pb.row < pa.row + pa.rows;
                    assert!(!overlap, "placements {ia} and {ib} overlap at the same z");
                }
            }
        }
        for (id, p) in order {
            let img = &self.images[id];
            let x0 = (p.col - 1) * self.cw;
            let y0 = (p.row - 1) * self.ch;
            let dw = p.cols * self.cw;
            let dh = p.rows * self.ch;
            for dy in 0..dh {
                let y = y0 + dy;
                if y >= chh {
                    break;
                }
                let sy = (dy as u64 * img.h as u64 / dh as u64) as u32;
                for dx in 0..dw {
                    let x = x0 + dx;
                    if x >= cw {
                        break;
                    }
                    let sx = (dx as u64 * img.w as u64 / dw as u64) as u32;
                    let s = ((sy * img.w + sx) * 4) as usize;
                    if img.rgba[s + 3] == 0 {
                        continue;
                    }
                    let d = ((y * cw + x) * 4) as usize;
                    canvas[d..d + 4].copy_from_slice(&img.rgba[s..s + 4]);
                }
            }
        }
        canvas
    }

    fn assert_matches(&self, src: &[u8], width: u32, height: u32, ctx: &str) {
        let mut expected = vec![0u8; src.len()];
        KittyStreamEncoder::quantize_rgb565(src, &mut expected);
        let canvas = self.render();
        let cw = self.cols * self.cw;
        for y in 0..height {
            let got = &canvas[((y * cw) * 4) as usize..((y * cw + width) * 4) as usize];
            let want = &expected[((y * width) * 4) as usize..(((y + 1) * width) * 4) as usize];
            if got != want {
                let x = got
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(want.as_chunks::<4>().0.iter())
                    .position(|(a, b)| a != b)
                    .unwrap();
                panic!(
                    "{ctx}: visible pixel ({x},{y}) differs from source (ghosting or lost update)"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// WezTerm cell model
// ---------------------------------------------------------------------------------------------

/// Model of how WezTerm attaches Kitty images to cells (wezterm main:
/// `term/src/terminalstate/kitty.rs` `kitty_img_place` / `kitty_remove_placement`,
/// `term/src/terminalstate/image.rs` `assign_image_to_cells`,
/// `wezterm-surface/src/line/vecstorage.rs` `VecStorage::set_cell`).
///
/// A placement first removes the previous placement with the same `(i, p)` (every `p` of `i` when
/// `p` is absent), then for each covered cell clones the cell, attaches the new image and stores it
/// with `set_cell`, which re-attaches every image of the old cell that has a placement id. Images
/// with a placement id under a new placement are therefore duplicated: the GPU quads double at each
/// placement until WezTerm panics.
struct WezCells {
    cols: u32,
    rows: u32,
    cur_row: u32,
    cur_col: u32,
    /// Images attached to each cell, as (image id, placement id).
    cells: Vec<Vec<(u32, Option<u32>)>>,
    /// (image id, placement id) -> (first row, rows), 0-based.
    placements: HashMap<(u32, Option<u32>), (u32, u32)>,
}

impl WezCells {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols as u32,
            rows: rows as u32,
            cur_row: 1,
            cur_col: 1,
            cells: vec![Vec::new(); cols as usize * rows as usize],
            placements: HashMap::new(),
        }
    }

    /// Replays the cursor moves, erases and kitty commands of `out` (continuation chunks carry no
    /// action and are skipped: the cursor does not move between the chunks of one transmission).
    fn feed(&mut self, out: &[u8]) {
        let mut i = 0;
        while i < out.len() {
            match out[i + 1] {
                b'[' => {
                    let mut j = i + 2;
                    while !(0x40..=0x7e).contains(&out[j]) {
                        j += 1;
                    }
                    let params = std::str::from_utf8(&out[i + 2..j]).unwrap();
                    match out[j] {
                        b'H' => {
                            let mut it = params.split(';').map(|s| s.parse().unwrap_or(1));
                            self.cur_row = it.next().unwrap_or(1);
                            self.cur_col = it.next().unwrap_or(1);
                        }
                        // ED 2 blanks every cell, dropping its images.
                        b'J' if params == "2" => self.cells.iter_mut().for_each(Vec::clear),
                        _ => {}
                    }
                    i = j + 1;
                }
                b'_' => {
                    let end = out[i + 3..]
                        .windows(2)
                        .position(|w| w == b"\x1b\\")
                        .unwrap()
                        + i
                        + 3;
                    let body = std::str::from_utf8(&out[i + 3..end]).unwrap();
                    let keys = parse_keys(body.split_once(';').map_or(body, |(c, _)| c));
                    let id = key_u32(&keys, "i");
                    let p = key_u32(&keys, "p");
                    match (keys.get("a").map(String::as_str), id) {
                        (Some("T"), Some(id)) => self.place(
                            id,
                            p,
                            key_u32(&keys, "c").expect("c"),
                            key_u32(&keys, "r").expect("r"),
                        ),
                        (Some("d"), Some(id)) => self.remove_placement(id, p),
                        (Some("d"), None) => {
                            self.placements.clear();
                            self.cells.iter_mut().for_each(Vec::clear);
                        }
                        _ => {}
                    }
                    i = end + 2;
                }
                other => panic!("unexpected escape introducer {other:#x} at offset {i}"),
            }
        }
    }

    fn place(&mut self, id: u32, p: Option<u32>, cols: u32, rows: u32) {
        self.remove_placement(id, p);
        let (row0, col0) = (self.cur_row - 1, self.cur_col - 1);
        // C=1: the image is clipped at the bottom instead of scrolling.
        let rows = rows.min(self.rows - row0);
        let cols = cols.min(self.cols - col0);
        for r in row0..row0 + rows {
            for c in col0..col0 + cols {
                let idx = (r * self.cols + c) as usize;
                let old = std::mem::take(&mut self.cells[idx]);
                let mut cell = old.clone();
                cell.push((id, p));
                cell.extend(old.iter().filter(|im| im.1.is_some()).copied());
                self.cells[idx] = cell;
            }
        }
        self.placements.insert((id, p), (row0, rows));
    }

    fn remove_placement(&mut self, id: u32, p: Option<u32>) {
        let keys: Vec<_> = if p.is_some() {
            vec![(id, p)]
        } else {
            self.placements
                .keys()
                .filter(|k| k.0 == id)
                .copied()
                .collect()
        };
        for key in keys {
            if let Some((row0, rows)) = self.placements.remove(&key) {
                for r in row0..row0 + rows {
                    for c in 0..self.cols {
                        self.cells[(r * self.cols + c) as usize].retain(|im| *im != key);
                    }
                }
            }
        }
    }

    /// Largest number of copies of one image in a single cell.
    fn max_copies(&self) -> usize {
        self.cells
            .iter()
            .flat_map(|cell| {
                cell.iter()
                    .map(|im| cell.iter().filter(|o| o.0 == im.0).count())
            })
            .max()
            .unwrap_or(0)
    }
}

// ---------------------------------------------------------------------------------------------
// Synthetic desktop and scenarios
// ---------------------------------------------------------------------------------------------

struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1))
    }
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
}

struct Desktop {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

impl Desktop {
    fn put(&mut self, x: u32, y: u32, c: [u8; 3]) {
        if x < self.w && y < self.h {
            let i = ((y * self.w + x) * 4) as usize;
            self.px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }

    fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.put(xx, yy, c);
            }
        }
    }

    /// A 10x23 "character cell" whose glyph is a pseudo-random bit pattern derived from `seed`.
    fn glyph(&mut self, x: u32, y: u32, seed: u64, fg: [u8; 3], bg: [u8; 3]) {
        self.fill(x, y, CW, CH, bg);
        let mut r = Lcg::new(seed);
        for gy in 4..19 {
            for gx in 1..9 {
                if r.next().is_multiple_of(3) {
                    self.put(x + gx, y + gy, fg);
                }
            }
        }
    }

    fn text_line(&mut self, x: u32, y: u32, ncols: u32, seed: u64, fg: [u8; 3], bg: [u8; 3]) {
        let mut r = Lcg::new(seed);
        for c in 0..ncols {
            if r.next().is_multiple_of(5) {
                self.fill(x + c * CW, y, CW, CH, bg);
            } else {
                self.glyph(x + c * CW, y, seed * 1000 + c as u64, fg, bg);
            }
        }
    }

    fn initial(w: u32, h: u32) -> Self {
        let mut d = Desktop {
            w,
            h,
            px: vec![0; (w * h * 4) as usize],
        };
        d.fill(0, 0, w, h, [40, 44, 52]);
        // Window A: light editor
        d.fill(100, 100, 1100, 23, [60, 60, 70]);
        d.fill(100, 123, 1100, 677, [250, 250, 250]);
        for l in 0..28 {
            d.text_line(
                110,
                130 + l * CH,
                100,
                10 + l as u64,
                [20, 20, 20],
                [250, 250, 250],
            );
        }
        // Window B: dark terminal
        d.fill(1300, 150, 1150, 23, [60, 60, 70]);
        d.fill(1300, 173, 1150, 877, [30, 30, 30]);
        for l in 0..37 {
            d.text_line(
                1310,
                180 + l * CH,
                113,
                500 + l as u64,
                [200, 200, 200],
                [30, 30, 30],
            );
        }
        // Panel
        d.fill(0, h - 30, w, 30, [20, 20, 25]);
        d
    }
}

#[derive(Clone, Copy, Debug)]
enum Scenario {
    CursorAndClock,
    Typing,
    TwoWindows,
    Scroll,
    SmallSameSpot,
    MovingPointer,
    TextLineAndScrollbar,
    SparseRegions,
}

const SCENARIOS: [Scenario; 8] = [
    Scenario::CursorAndClock,
    Scenario::Typing,
    Scenario::TwoWindows,
    Scenario::Scroll,
    Scenario::SmallSameSpot,
    Scenario::MovingPointer,
    Scenario::TextLineAndScrollbar,
    Scenario::SparseRegions,
];

/// Damage that is sparse by itself and repeats every frame: it must never be judged inflated.
const REPEATED_SPARSE: [(Scenario, bool); 5] = [
    (Scenario::TextLineAndScrollbar, false),
    (Scenario::SparseRegions, false),
    (Scenario::TwoWindows, true),
    (Scenario::TextLineAndScrollbar, true),
    (Scenario::SparseRegions, true),
];

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::CursorAndClock => "a_cursore_orologio",
            Scenario::Typing => "b_digitazione",
            Scenario::TwoWindows => "c_due_finestre_lontane",
            Scenario::Scroll => "d_scroll_regione_grande",
            Scenario::SmallSameSpot => "e_piccolo_stesso_punto",
            Scenario::MovingPointer => "f_puntatore_in_movimento",
            Scenario::TextLineAndScrollbar => "g_riga_e_scrollbar_a_L",
            Scenario::SparseRegions => "h_16_regioni_sparse",
        }
    }

    fn step(self, d: &mut Desktop, f: usize, save_under: &mut Vec<u8>) {
        let f64_ = f as u64;
        match self {
            Scenario::CursorAndClock => {
                if f.is_multiple_of(2) {
                    let on = (f / 2).is_multiple_of(2);
                    let c = if on { [20, 20, 20] } else { [250, 250, 250] };
                    d.fill(110 + 3 * CW, 130, 2, CH, c);
                } else {
                    let (x, y) = (d.w - 12 * CW, d.h - 27);
                    for k in 0..8 {
                        d.glyph(
                            x + k * CW,
                            y,
                            70_000 + f64_ * 8 + k as u64,
                            [230, 230, 230],
                            [20, 20, 25],
                        );
                    }
                }
            }
            Scenario::Typing => {
                let col = (f % 90) as u32;
                let line = (f / 90) as u32;
                d.glyph(
                    110 + col * CW,
                    130 + (20 + line) * CH,
                    90_000 + f64_,
                    [20, 20, 20],
                    [250, 250, 250],
                );
            }
            Scenario::TwoWindows => {
                let mut r = Lcg::new(f64_ + 7);
                for _ in 0..6 {
                    let c = r.next() % 20;
                    let l = r.next() % 5;
                    d.glyph(
                        150 + c * CW,
                        200 + l * CH,
                        r.next() as u64,
                        [20, 20, 20],
                        [250, 250, 250],
                    );
                }
                for _ in 0..6 {
                    let c = r.next() % 15;
                    let l = r.next() % 4;
                    d.glyph(
                        2200 + c * CW,
                        900 + l * CH,
                        r.next() as u64,
                        [200, 200, 200],
                        [30, 30, 30],
                    );
                }
            }
            Scenario::Scroll => {
                let (x0, x1, y0, y1) = (1310u32, 1310 + 113 * CW, 180u32, 180 + 37 * CH);
                let stride = (d.w * 4) as usize;
                for y in y0..y1 - CH {
                    let dst = y as usize * stride + (x0 * 4) as usize;
                    let src = dst + CH as usize * stride;
                    let len = ((x1 - x0) * 4) as usize;
                    d.px.copy_within(src..src + len, dst);
                }
                d.text_line(
                    x0,
                    y1 - CH,
                    113,
                    3_000 + f64_,
                    [200, 200, 200],
                    [30, 30, 30],
                );
            }
            Scenario::SmallSameSpot => {
                for k in 0..4 {
                    d.glyph(
                        1200 + k * CW,
                        600,
                        40_000 + f64_ * 4 + k as u64,
                        [20, 20, 20],
                        [250, 250, 250],
                    );
                }
            }
            Scenario::MovingPointer => {
                const PW: u32 = 12;
                const PH: u32 = 19;
                let pos = |f: usize| (150 + (f as u32 * 11) % 2200, 120 + (f as u32 * 6) % 1100);
                if f > 0 {
                    let (ox, oy) = pos(f - 1);
                    for y in 0..PH {
                        for x in 0..PW {
                            let s = ((y * PW + x) * 4) as usize;
                            let i = (((oy + y) * d.w + ox + x) * 4) as usize;
                            d.px[i..i + 4].copy_from_slice(&save_under[s..s + 4]);
                        }
                    }
                }
                let (nx, ny) = pos(f);
                save_under.clear();
                for y in 0..PH {
                    for x in 0..PW {
                        let i = (((ny + y) * d.w + nx + x) * 4) as usize;
                        save_under.extend_from_slice(&d.px[i..i + 4]);
                    }
                }
                for y in 0..PH {
                    for x in 0..=(y.min(PW - 1)) {
                        let c = if x == 0 || x == y.min(PW - 1) || y == PH - 1 {
                            [0, 0, 0]
                        } else {
                            [255, 255, 255]
                        };
                        d.put(nx + x, ny + y, c);
                    }
                }
            }
            Scenario::TextLineAndScrollbar => {
                // Last line of window B plus its full-height scrollbar column: an L that
                // DamageTracker reports as separate rects.
                d.text_line(
                    1310,
                    180 + 36 * CH,
                    112,
                    5_000 + f64_,
                    [200, 200, 200],
                    [30, 30, 30],
                );
                for y in 173..1050 {
                    let v = 40 + ((y + f as u32 * 7) % 64) as u8 * 2;
                    d.fill(2438, y, 10, 1, [v, v, v]);
                }
            }
            Scenario::SparseRegions => {
                for j in 0..4 {
                    for i in 0..4 {
                        for k in 0..2 {
                            let seed = 20_000 + f64_ * 32 + (j * 8 + i * 2 + k) as u64;
                            d.glyph(
                                150 + i * 620 + k * CW,
                                120 + j * 300,
                                seed,
                                [20, 20, 20],
                                [250, 250, 250],
                            );
                        }
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct Stats {
    frames: usize,
    bytes: usize,
    partial: usize,
    rebase: usize,
    skipped: usize,
    encode: Duration,
}

fn new_encoder(jpeg: bool) -> KittyStreamEncoder {
    let mut enc = KittyStreamEncoder::new();
    enc.set_enable_partial(true);
    enc.set_use_jpeg(jpeg);
    enc.set_jpeg_quality(75);
    enc
}

/// The encoder must never delete images (Ghostty use-after-free) nor edit frames (Zellij).
fn assert_no_delete_or_frame_edit(out: &[u8], ctx: &str) {
    for bad in [b"a=d", b"a=f"] {
        assert!(
            !out.windows(3).any(|w| w == bad),
            "{ctx}: encoder emitted {}",
            String::from_utf8_lossy(bad)
        );
    }
}

fn scenario_name(s: Scenario, jpeg: bool) -> String {
    if jpeg {
        format!("{}_jpeg", s.name())
    } else {
        s.name().to_string()
    }
}

/// Runs `frames` frames of a scenario after an initial full frame (not counted in the stats).
/// With `screen`, replays every frame's output and checks the composed picture.
fn run_scenario(
    s: Scenario,
    jpeg: bool,
    frames: usize,
    mut screen: Option<&mut KittyScreen>,
) -> Stats {
    let mut d = Desktop::initial(W, H);
    let mut tracker = DamageTracker::new(W, H, 32);
    let _ = tracker.track_damage(&d.px);
    let mut enc = new_encoder(jpeg);
    let mut out = Vec::new();
    enc.encode_frame_into(
        &d.px, W, H, COLS, ROWS, CW as u16, CH as u16, None, false, &mut out,
    );
    if let Some(scr) = screen.as_deref_mut() {
        scr.feed(&out);
        scr.assert_matches(&d.px, W, H, &format!("{} frame iniziale", s.name()));
    }
    let mut st = Stats::default();
    let mut save_under = Vec::new();
    for f in 0..frames {
        s.step(&mut d, f, &mut save_under);
        let damage = tracker.track_damage(&d.px);
        let t = Instant::now();
        let partial = enc.encode_frame_into(
            &d.px,
            W,
            H,
            COLS,
            ROWS,
            CW as u16,
            CH as u16,
            Some(&damage),
            false,
            &mut out,
        );
        st.encode += t.elapsed();
        st.frames += 1;
        st.bytes += out.len();
        if out.is_empty() {
            st.skipped += 1;
        } else if partial {
            st.partial += 1;
        } else {
            st.rebase += 1;
        }
        assert_no_delete_or_frame_edit(&out, &format!("{} frame {f}", s.name()));
        if let Some(scr) = screen.as_deref_mut() {
            scr.feed_frame(&out);
            scr.assert_matches(&d.px, W, H, &format!("{} frame {f}", s.name()));
        }
    }
    st
}

#[test]
fn test_kitty_partial_scenarios_reconstruct_exactly() {
    for s in SCENARIOS {
        let mut scr = KittyScreen::new(COLS, ROWS, CW, CH);
        let st = run_scenario(s, false, 200, Some(&mut scr));
        assert!(st.partial > 0, "{}: no partial frame at all", s.name());
    }
}

/// A damage that is sparse by itself (an L of separate rects, more regions than overlays, or
/// several regions in single-overlay JPEG mode), repeated every frame, must not be judged inflated
/// and alternate partial frames with rebases.
#[test]
fn test_kitty_partial_repeated_sparse_damage_never_rebases() {
    for (s, jpeg) in REPEATED_SPARSE {
        let st = run_scenario(s, jpeg, 40, None);
        assert_eq!(
            st.rebase,
            0,
            "{}: {} rebases in 40 frames",
            scenario_name(s, jpeg),
            st.rebase
        );
    }
}

/// Paints changing pixels in a rect and returns it as damage.
fn scribble(d: &mut Desktop, x: u32, y: u32, w: u32, h: u32, seed: u64) -> DamageRect {
    let mut g = Lcg::new(seed);
    for yy in y..y + h {
        for xx in x..x + w {
            let v = g.next() as u8;
            d.put(xx, yy, [v, 255 - v, v / 2]);
        }
    }
    DamageRect {
        x,
        y,
        width: w,
        height: h,
    }
}

/// An overlay absorbed into one with a higher slot frees its slot; a new overlay in the same frame
/// must not take that id (re-placing it elsewhere) before the absorbing overlay covers its cells.
#[test]
fn test_kitty_absorbed_overlay_slot_is_not_reused_mid_frame() {
    let (cols, rows) = (80u16, 30u16);
    let (w, h) = (cols as u32 * CW, rows as u32 * CH);
    let mut d = Desktop {
        w,
        h,
        px: vec![0; (w * h * 4) as usize],
    };
    d.fill(0, 0, w, h, [40, 44, 52]);
    let mut enc = new_encoder(false);
    let mut scr = KittyScreen::new(cols, rows, CW, CH);
    let mut out = Vec::new();
    enc.encode_frame_into(
        &d.px, w, h, cols, rows, CW as u16, CH as u16, None, false, &mut out,
    );
    scr.feed(&out);
    // A: cells 0..2 x 0..1 (slot 0); B: cells 2..4 x 1..3 (slot 1), touching A only at a corner.
    // Then a rect touching B whose union with B touches A (absorbed into slot 1) plus a far rect.
    let frames: [&[(u32, u32, u32, u32)]; 3] = [
        &[(0, 0, 20, 23)],
        &[(20, 23, 20, 46)],
        &[(30, 0, 10, 23), (500, 400, 10, 10)],
    ];
    for (f, rects) in frames.iter().enumerate() {
        let damage: Vec<DamageRect> = rects
            .iter()
            .enumerate()
            .map(|(k, &(x, y, rw, rh))| scribble(&mut d, x, y, rw, rh, (f * 10 + k) as u64))
            .collect();
        let partial = enc.encode_frame_into(
            &d.px,
            w,
            h,
            cols,
            rows,
            CW as u16,
            CH as u16,
            Some(&damage),
            false,
            &mut out,
        );
        assert!(partial, "frame {f} must be partial");
        assert_no_delete_or_frame_edit(&out, &format!("frame {f}"));
        scr.feed_frame(&out);
        scr.assert_matches(&d.px, w, h, &format!("frame {f}"));
    }
}

/// Random damage of random size and position, with exact (non tile-aligned) damage rects, a small
/// cell grid and periodic `needs_clear`: stresses overlay merging, the overlay limit and rebases.
#[test]
fn test_kitty_partial_random_damage_reconstructs_exactly() {
    run_random_damage(true, None);
}

/// Without the placement id (WezTerm mode) the stream carries no `p=`, still reconstructs exactly
/// every frame, and WezTerm never holds two copies of one image in a cell.
#[test]
fn test_kitty_random_damage_without_placement_id_never_duplicates_in_wezterm() {
    let mut wez = WezCells::new(80, 30);
    run_random_damage(false, Some(&mut wez));
}

/// Fails when no kitty command of `out` lacks the placement id key `p`.
fn assert_no_placement_id(out: &[u8], ctx: &str) {
    let s = String::from_utf8_lossy(out);
    for apc in s.split("\x1b_G").skip(1) {
        let control = apc.split([';', '\x1b']).next().unwrap();
        assert!(
            !parse_keys(control).contains_key("p"),
            "{ctx}: placement id in {control}"
        );
    }
}

/// A full-width strip re-placed on the same cells, like a status bar refreshing every few seconds.
fn strip_frames(placement_id: bool, frames: u64, mut check: impl FnMut(&[u8], &WezCells, u64)) {
    let (cols, rows) = (80u16, 30u16);
    let (w, h) = (cols as u32 * CW, rows as u32 * CH);
    let mut d = Desktop {
        w,
        h,
        px: vec![0; (w * h * 4) as usize],
    };
    d.fill(0, 0, w, h, [40, 44, 52]);
    let mut enc = new_encoder(false);
    enc.set_placement_id(placement_id);
    let mut wez = WezCells::new(cols, rows);
    let mut out = Vec::new();
    enc.encode_frame_into(
        &d.px, w, h, cols, rows, CW as u16, CH as u16, None, false, &mut out,
    );
    wez.feed(&out);
    for f in 0..frames {
        let damage = [scribble(&mut d, 0, 0, w, 2 * CH, f)];
        let partial = enc.encode_frame_into(
            &d.px,
            w,
            h,
            cols,
            rows,
            CW as u16,
            CH as u16,
            Some(&damage),
            false,
            &mut out,
        );
        assert!(partial, "strip frame {f} must be partial");
        wez.feed(&out);
        check(&out, &wez, f);
    }
}

/// The WezTerm model reproduces the bug: with `p=1` the base under a re-placed strip doubles at
/// every placement.
#[test]
fn test_wezterm_model_doubles_images_with_placement_id() {
    strip_frames(true, 4, |_, wez, f| {
        assert_eq!(wez.max_copies(), 2 << f, "strip frame {f}");
    });
}

/// Without the placement id the same strip never duplicates the base in WezTerm.
#[test]
fn test_wezterm_strip_without_placement_id_keeps_one_copy() {
    strip_frames(false, 8, |out, wez, f| {
        assert_no_placement_id(out, &format!("strip frame {f}"));
        assert_eq!(wez.max_copies(), 1, "strip frame {f}");
    });
}

fn run_random_damage(placement_id: bool, mut wez: Option<&mut WezCells>) {
    let (cols, rows) = (80u16, 30u16);
    let (w, h) = (cols as u32 * CW, rows as u32 * CH);
    let mut d = Desktop {
        w,
        h,
        px: vec![0; (w * h * 4) as usize],
    };
    d.fill(0, 0, w, h, [40, 44, 52]);
    let mut enc = new_encoder(false);
    enc.set_placement_id(placement_id);
    let mut scr = KittyScreen::new(cols, rows, CW, CH);
    let mut out = Vec::new();
    let mut r = Lcg::new(12345);
    let mut partial = 0;
    enc.encode_frame_into(
        &d.px, w, h, cols, rows, CW as u16, CH as u16, None, false, &mut out,
    );
    scr.feed(&out);
    if let Some(wez) = wez.as_deref_mut() {
        wez.feed(&out);
    }
    for f in 0..600 {
        let mut damage = Vec::new();
        for _ in 0..1 + r.next() % 4 {
            let rw = 1 + r.next() % if r.next().is_multiple_of(4) { 300 } else { 40 };
            let rh = 1 + r.next() % if r.next().is_multiple_of(4) { 200 } else { 30 };
            let x = r.next() % (w - rw);
            let y = r.next() % (h - rh);
            let c = [r.next() as u8, r.next() as u8, r.next() as u8];
            let mut g = Lcg::new(r.next() as u64);
            for yy in y..y + rh {
                for xx in x..x + rw {
                    let v = if g.next().is_multiple_of(3) {
                        [255 - c[0], c[1], 255 - c[2]]
                    } else {
                        c
                    };
                    d.put(xx, yy, v);
                }
            }
            damage.push(DamageRect {
                x,
                y,
                width: rw,
                height: rh,
            });
        }
        let needs_clear = f % 97 == 96;
        if needs_clear {
            // What the backend prepends on needs_clear (src/backend/terminal.rs).
            let prefix = b"\x1b[2J\x1b[H\x1b_Ga=d,d=i,i=2,q=2\x1b\\";
            scr.feed_prefix_with_delete(prefix);
            if let Some(wez) = wez.as_deref_mut() {
                wez.feed(prefix);
            }
        }
        let dmg = if needs_clear {
            None
        } else {
            Some(damage.as_slice())
        };
        if enc.encode_frame_into(
            &d.px,
            w,
            h,
            cols,
            rows,
            CW as u16,
            CH as u16,
            dmg,
            needs_clear,
            &mut out,
        ) {
            partial += 1;
        }
        assert_no_delete_or_frame_edit(&out, &format!("random frame {f}"));
        scr.feed_frame(&out);
        scr.assert_matches(&d.px, w, h, &format!("random frame {f}"));
        if let Some(wez) = wez.as_deref_mut() {
            assert_no_placement_id(&out, &format!("random frame {f}"));
            wez.feed(&out);
            assert_eq!(
                wez.max_copies(),
                1,
                "random frame {f}: duplicated image in WezTerm"
            );
        }
    }
    assert!(partial > 100, "too few partial frames: {partial}");
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn bench_kitty_partial_scenarios() {
    const FRAMES: usize = 200;
    const RUNS: usize = 3;
    println!(
        "BENCH {:<29} {:>6} {:>12} {:>10} {:>7} {:>6} {:>5} {:>11} {:>10}",
        "scenario",
        "frames",
        "bytes_tot",
        "bytes/fr",
        "partial",
        "rebase",
        "skip",
        "enc_ms_tot",
        "enc_us/fr"
    );
    let jpeg_runs = REPEATED_SPARSE.iter().filter(|(_, jpeg)| *jpeg).copied();
    for (s, jpeg) in SCENARIOS.iter().map(|&s| (s, false)).chain(jpeg_runs) {
        let first = run_scenario(s, jpeg, FRAMES, None);
        let mut best = first.encode;
        for _ in 1..RUNS {
            best = best.min(run_scenario(s, jpeg, FRAMES, None).encode);
        }
        println!(
            "BENCH {:<29} {:>6} {:>12} {:>10} {:>7} {:>6} {:>5} {:>11.2} {:>10.1}",
            scenario_name(s, jpeg),
            first.frames,
            first.bytes,
            first.bytes / first.frames,
            first.partial,
            first.rebase,
            first.skipped,
            best.as_secs_f64() * 1e3,
            best.as_secs_f64() * 1e6 / first.frames as f64
        );
    }
}

#[test]
fn test_kitty_jpeg_partial_keeps_single_cumulative_overlay() {
    let (cols, rows) = (16u16, 10u16);
    let (w, h) = (cols as u32 * CW, rows as u32 * CH);
    let rgba = vec![90u8; (w * h * 4) as usize];
    let mut enc = KittyStreamEncoder::new();
    enc.set_enable_partial(true);
    enc.set_use_jpeg(true);
    let mut out = Vec::new();
    enc.encode_frame_into(
        &rgba, w, h, cols, rows, CW as u16, CH as u16, None, false, &mut out,
    );
    let d1 = [DamageRect {
        x: 20,
        y: 30,
        width: 20,
        height: 10,
    }];
    assert!(enc.encode_frame_into(
        &rgba,
        w,
        h,
        cols,
        rows,
        CW as u16,
        CH as u16,
        Some(&d1),
        false,
        &mut out
    ));
    // Disjoint damage: grows the one overlay (cols 2..7) instead of opening i=3
    let d2 = [DamageRect {
        x: 60,
        y: 30,
        width: 10,
        height: 10,
    }];
    assert!(enc.encode_frame_into(
        &rgba,
        w,
        h,
        cols,
        rows,
        CW as u16,
        CH as u16,
        Some(&d2),
        false,
        &mut out
    ));
    let s = String::from_utf8(out).unwrap();
    assert!(
        s.starts_with("\x1b[2;3H\x1b_Ga=T,q=2,i=2,p=1,C=1,f=101,"),
        "{}",
        &s[..60]
    );
    assert!(s.contains("s=50,v=23,c=5,r=1"));
    assert!(!s.contains("i=3"));
}
