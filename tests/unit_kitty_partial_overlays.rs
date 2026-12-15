//! Partial-update overlays of the Kitty encoder: anti-ghosting reconstruction tests and an offline
//! byte benchmark.
//!
//! `KittyScreen` is a minimal model of a Kitty-protocol terminal: it replays the escape stream
//! produced by `KittyStreamEncoder::encode_frame_into` (a=T/t transmissions with i, cell placement
//! c/r at the cursor, z, deletes d=i/d=a, zlib or raw RGBA/RGB payloads, m=1 chunking) and composes
//! the visible picture, which after every frame must match the (RGB565-quantized) source pixels.
//!
//! Tiled mode (`set_tiled`, used for frames with real alpha) is checked the same way, with the
//! picture blended over several terminal backgrounds.
//!
//! Benchmark: `cargo test --release --test unit_kitty_partial_overlays -- --ignored --nocapture`

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use termway::display::{DamageRect, DamageTracker};
use termway::protocol::kitty::{IMAGE_ID_CANVAS, IMAGE_ID_TILE_BASE};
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
    /// `ESC[2J` also deletes every image and placement (kitty, Zellij, WezTerm); see
    /// `deleting_images_on_ed2`.
    ed2_deletes_images: bool,
}

/// Terminal backgrounds the picture is blended over: transparent (the alpha itself shows), a dark
/// grey and a light non-neutral colour.
const BACKGROUNDS: [[u8; 4]; 3] = [[0, 0, 0, 0], [24, 24, 24, 255], [250, 220, 160, 255]];

/// Straight-alpha "over" in integer arithmetic, rounded to nearest. An opaque source replaces the
/// destination and a fully transparent one leaves it untouched: the two early returns are the
/// values of the formula at alpha 255 and 0 (where a transparent destination would divide by
/// zero), and keep opaque frames cheap.
fn over(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let (sa, da) = (src[3] as u32, dst[3] as u32);
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    // Scaled by 255: the weight of the destination colour and the resulting alpha.
    let dw = da * (255 - sa);
    let oa = sa * 255 + dw;
    let ch = |i: usize| ((src[i] as u32 * sa * 255 + dst[i] as u32 * dw + oa / 2) / oa) as u8;
    [ch(0), ch(1), ch(2), ((oa + 127) / 255) as u8]
}

/// Nearest-neighbour scaling, as `KittyScreen::render` fits an image to its cells.
fn stretch(src: &[u8], w: u32, h: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((dw * dh * 4) as usize);
    for dy in 0..dh {
        let sy = (dy as u64 * h as u64 / dh as u64) as u32;
        for dx in 0..dw {
            let sx = (dx as u64 * w as u64 / dw as u64) as u32;
            let s = ((sy * w + sx) * 4) as usize;
            out.extend_from_slice(&src[s..s + 4]);
        }
    }
    out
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
            ed2_deletes_images: false,
        }
    }

    /// Models a terminal where `ESC[2J` deletes every image and placement, instead of the default
    /// one where it leaves them alone.
    fn deleting_images_on_ed2(mut self) -> Self {
        self.ed2_deletes_images = true;
        self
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

    /// Cells covered by a visible overlay: neither the base nor a tile, which has no stale image
    /// under it and may legitimately turn fully transparent or leave a smaller grid.
    fn overlay_cells(&self) -> Vec<bool> {
        let mut cells = vec![false; (self.cols * self.rows) as usize];
        for (id, p) in &self.placements {
            if *id == 1 || *id >= IMAGE_ID_TILE_BASE || !self.images[id].visible {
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
                    } else if out[j] == b'J' && params == "2" && self.ed2_deletes_images {
                        self.images.clear();
                        self.placements.clear();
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

    /// Composes the visible image over the background `bg`, blending in `(z, id)` order;
    /// placements with the same z must not overlap (the encoder keeps its overlays and its tiles
    /// disjoint, so their relative order never matters).
    fn render(&self, bg: [u8; 4]) -> Vec<u8> {
        let cw = self.cols * self.cw;
        let chh = self.rows * self.ch;
        let mut canvas = bg.repeat((cw * chh) as usize);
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
                    let d = ((y * cw + x) * 4) as usize;
                    let src: [u8; 4] = img.rgba[s..s + 4].try_into().unwrap();
                    let dst: [u8; 4] = canvas[d..d + 4].try_into().unwrap();
                    canvas[d..d + 4].copy_from_slice(&over(src, dst));
                }
            }
        }
        canvas
    }

    fn assert_matches(&self, src: &[u8], width: u32, height: u32, ctx: &str) {
        self.assert_matches_on(src, width, height, false, BACKGROUNDS[0], ctx);
    }

    /// The top-left `width x height` of the picture must be `src` blended over `bg`; `src` is
    /// RGB565-quantized first unless `raw` (`--no-compress`).
    fn assert_matches_on(
        &self,
        src: &[u8],
        width: u32,
        height: u32,
        raw: bool,
        bg: [u8; 4],
        ctx: &str,
    ) {
        let mut expected = src.to_vec();
        if !raw {
            KittyStreamEncoder::quantize_rgb565_in_place(&mut expected);
        }
        for px in expected.as_chunks_mut::<4>().0 {
            *px = over(*px, bg);
        }
        let canvas = self.render(bg);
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
                    "{ctx}: visible pixel ({x},{y}) differs from source (ghosting or lost update) \
                     on background {bg:?}"
                );
            }
        }
    }

    /// No visible placement may reach outside the top-left `cols x rows` cells (`assert_matches`
    /// only looks inside the frame); the transparent dummies do not count.
    fn assert_nothing_visible_outside(&self, cols: u16, rows: u16, ctx: &str) {
        for (id, p) in &self.placements {
            let inside = p.col - 1 + p.cols <= cols as u32 && p.row - 1 + p.rows <= rows as u32;
            assert!(
                inside || !self.images[id].visible,
                "{ctx}: image {id} is visible outside the {cols}x{rows} frame"
            );
        }
    }
}

/// One kitty command of an encoder stream, with the cursor position it is placed at. The
/// continuation chunks of a transmission are skipped.
struct Cmd {
    row: u32,
    col: u32,
    control: String,
    keys: HashMap<String, String>,
    /// Payload of the first chunk.
    payload: String,
}

impl Cmd {
    fn id(&self) -> u32 {
        key_u32(&self.keys, "i").unwrap_or_else(|| panic!("no image id in {}", self.control))
    }

    /// The 1x1 transparent image that neutralizes an id without deleting it.
    fn is_dummy(&self) -> bool {
        self.payload == "AAAAAA==" && key_u32(&self.keys, "s") == Some(1)
    }
}

fn commands(out: &[u8]) -> Vec<Cmd> {
    let mut cmds = Vec::new();
    let (mut row, mut col) = (1, 1);
    let mut rest = std::str::from_utf8(out).expect("ASCII stream");
    while let Some(tail) = rest.strip_prefix('\x1b') {
        if let Some(csi) = tail.strip_prefix('[') {
            let end = csi
                .find(|c: char| ('\x40'..='\x7e').contains(&c))
                .expect("unterminated CSI");
            if csi.as_bytes()[end] == b'H' {
                let mut it = csi[..end].split(';').map(|p| p.parse().unwrap_or(1));
                row = it.next().unwrap_or(1);
                col = it.next().unwrap_or(1);
            }
            rest = &csi[end + 1..];
        } else {
            let apc = tail.strip_prefix("_G").expect("only kitty APCs expected");
            let end = apc.find("\x1b\\").expect("unterminated APC");
            let (control, payload) = apc[..end].split_once(';').unwrap_or((&apc[..end], ""));
            let keys = parse_keys(control);
            if keys.contains_key("a") {
                cmds.push(Cmd {
                    row,
                    col,
                    control: control.to_string(),
                    keys,
                    payload: payload.to_string(),
                });
            }
            rest = &apc[end + 2..];
        }
    }
    assert!(rest.is_empty(), "byte outside an escape sequence");
    cmds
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

    // Tiled mode against the opaque overlays and the whole frame, on the alpha variant of the
    // scenarios. `after_full` is the tiled encode time once a whole frame has grown the buffers.
    const TILE_SIZES: [(u16, u16); 4] = [(16, 4), (8, 4), (16, 2), (8, 2)];
    println!(
        "BENCH_TILES {:<25} {:>5} {:>12} {:>10} {:>11} {:>7} {:>7} {:>10} {:>8} {:>9} {:>11}",
        "scenario",
        "tile",
        "overlay_b/fr",
        "full_b/fr",
        "tiles_b/fr",
        "ratio",
        "partial",
        "overlay_us",
        "full_us",
        "tiles_us",
        "after_full"
    );
    let tiles = TILE_SIZES.map(|(c, r)| Mode::Tiles(c, r));
    let mut modes = vec![Mode::Overlays, Mode::FullFrame];
    modes.extend(tiles);
    let us_per_frame = |d: Duration| d.as_secs_f64() * 1e6 / FRAMES as f64;
    for s in SCENARIOS {
        let first = measure_modes(s, FRAMES, &modes, false);
        let mut best: Vec<Duration> = first[2..].iter().map(|st| st.encode).collect();
        let mut best_after = vec![Duration::MAX; tiles.len()];
        for run in 0..RUNS {
            let after = measure_modes(s, FRAMES, &tiles, true);
            for (k, st) in after.iter().enumerate() {
                assert_eq!(st.bytes, first[2 + k].bytes, "same frames, same bytes");
                best_after[k] = best_after[k].min(st.encode);
            }
            if run > 0 {
                for (k, st) in measure_modes(s, FRAMES, &tiles, false).iter().enumerate() {
                    best[k] = best[k].min(st.encode);
                }
            }
        }
        let (overlay, full) = (&first[0], &first[1]);
        for (k, (c, r)) in TILE_SIZES.iter().enumerate() {
            let st = &first[2 + k];
            println!(
                "BENCH_TILES {:<25} {:>5} {:>12} {:>10} {:>11} {:>7.2} {:>7} {:>10.1} {:>8.1} {:>9.1} {:>11.1}",
                s.name(),
                format!("{c}x{r}"),
                overlay.bytes / FRAMES,
                full.bytes / FRAMES,
                st.bytes / FRAMES,
                st.bytes as f64 / overlay.bytes as f64,
                st.partial,
                us_per_frame(overlay.encode),
                us_per_frame(full.encode),
                us_per_frame(best[k]),
                us_per_frame(best_after[k])
            );
        }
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

// ---------------------------------------------------------------------------------------------
// Tiled mode
// ---------------------------------------------------------------------------------------------

#[test]
fn test_kitty_screen_blends_straight_alpha_over_the_background() {
    let (opaque, half, clear) = ([200, 100, 50, 255], [200, 100, 50, 128], [200, 100, 50, 0]);
    for bg in BACKGROUNDS {
        assert_eq!(over(opaque, bg), opaque);
        assert_eq!(over(clear, bg), bg);
    }
    assert_eq!(over(half, BACKGROUNDS[0]), half);
    assert_eq!(
        over([255, 255, 255, 128], [0, 0, 0, 255]),
        [128, 128, 128, 255]
    );
    assert_eq!(over([255, 0, 0, 102], [0, 0, 255, 102]), [159, 0, 96, 163]);
}

/// Alpha variant of a desktop frame: the surfaces (desktop, window and panel backgrounds) turn
/// translucent and the desktop is fully transparent, colour kept, on half of a 64 px checkerboard;
/// text, title bars and the pointer stay opaque. Applied to every frame before the damage tracker,
/// so damage and pixels agree.
fn with_alpha(px: &[u8], w: u32, out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(px);
    for (i, p) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        p[3] = match [p[0], p[1], p[2]] {
            [40, 44, 52] if (x / 64 + y / 64).is_multiple_of(2) => 0,
            [40, 44, 52] | [250, 250, 250] | [30, 30, 30] | [20, 20, 25] => 102,
            _ => 255,
        };
    }
}

/// The alpha variant of a scenario, frame by frame.
struct AlphaScenario {
    s: Scenario,
    d: Desktop,
    tracker: DamageTracker,
    save_under: Vec<u8>,
    f: usize,
    /// The current frame.
    px: Vec<u8>,
}

impl AlphaScenario {
    fn new(s: Scenario) -> Self {
        let d = Desktop::initial(W, H);
        let mut px = Vec::new();
        with_alpha(&d.px, W, &mut px);
        let mut tracker = DamageTracker::new(W, H, 32);
        let _ = tracker.track_damage(&px);
        Self {
            s,
            d,
            tracker,
            save_under: Vec::new(),
            f: 0,
            px,
        }
    }

    /// Advances one frame and returns the damage `DamageTracker` reports for it.
    fn step(&mut self) -> Vec<DamageRect> {
        self.s.step(&mut self.d, self.f, &mut self.save_under);
        self.f += 1;
        with_alpha(&self.d.px, W, &mut self.px);
        self.tracker.track_damage(&self.px)
    }
}

/// A tiled encoder with every option `KittyStreamEncoder::new` reads from the environment set
/// explicitly.
fn tiled_encoder(no_compress: bool) -> KittyStreamEncoder {
    let mut enc = KittyStreamEncoder::new();
    enc.set_use_jpeg(false);
    enc.set_use_shm(false);
    enc.set_no_compress(no_compress);
    enc.set_enable_partial(false);
    enc.set_placement_id(true);
    enc.set_tiled(true);
    enc
}

fn assert_tile_keys(c: &Cmd, ctx: &str) {
    for (k, v) in [
        ("a", "T"),
        ("q", "2"),
        ("C", "1"),
        ("f", "32"),
        ("z", "-2147483648"),
    ] {
        assert_eq!(
            c.keys.get(k).map(String::as_str),
            Some(v),
            "{ctx}: key {k} of {}",
            c.control
        );
    }
}

/// Splits the commands of a frame into the ids of the images sent and the ids neutralized with a
/// transparent dummy, both in stream order. The encoder never deletes images nor edits frames, and
/// a dummy only goes after the images that replace what it hides.
fn images_and_dummies(cmds: &[Cmd], placement_id: bool, ctx: &str) -> (Vec<u32>, Vec<u32>) {
    let p = if placement_id { ",p=1" } else { "" };
    let (mut images, mut dummies) = (Vec::new(), Vec::new());
    for c in cmds {
        let id = c.id();
        assert_eq!(c.keys["a"], "T", "{ctx}: {}", c.control);
        if c.is_dummy() {
            assert_eq!((c.row, c.col), (1, 1), "{ctx}: dummy {id} position");
            assert_eq!(
                c.control,
                format!("a=T,q=2,i={id}{p},C=1,f=32,s=1,v=1,c=1,r=1"),
                "{ctx}"
            );
            dummies.push(id);
        } else {
            assert!(dummies.is_empty(), "{ctx}: image {id} sent after a dummy");
            if id >= IMAGE_ID_TILE_BASE {
                assert_tile_keys(c, ctx);
            }
            images.push(id);
        }
    }
    (images, dummies)
}

/// 24 frames per scenario instead of the 200 of the overlay test: a tile only ever replaces
/// itself, so there is no state that builds up over many frames, while every frame is composed and
/// compared on three backgrounds.
const TILED_FRAMES: usize = 24;
const TILES_X: usize = (COLS as usize).div_ceil(16);
const TILES_Y: usize = (ROWS as usize).div_ceil(4);

/// Runs the alpha variant of a scenario in tiled mode, replaying every frame and checking the
/// composed picture on every background. Returns the number of frames sent as part of the tiles.
fn run_tiled_scenario(s: Scenario, raw: bool) -> usize {
    let mut sc = AlphaScenario::new(s);
    let mut enc = tiled_encoder(raw);
    let mut scr = KittyScreen::new(COLS, ROWS, CW, CH);
    let mut out = Vec::new();
    let mut partial_frames = 0;
    for f in 0..=TILED_FRAMES {
        let damage = (f > 0).then(|| sc.step());
        let ctx = format!("{} tiled frame {f}", s.name());
        let partial = enc.encode_frame_into(
            &sc.px,
            W,
            H,
            COLS,
            ROWS,
            CW as u16,
            CH as u16,
            damage.as_deref(),
            false,
            &mut out,
        );
        let cmds = commands(&out);
        for c in &cmds {
            assert!(
                c.id() >= IMAGE_ID_TILE_BASE && !c.is_dummy(),
                "{ctx}: not a tile: {}",
                c.control
            );
            assert_tile_keys(c, &ctx);
        }
        if f == 0 {
            assert!(!partial, "{ctx}");
            assert_eq!(cmds.len(), TILES_X * TILES_Y, "{ctx}");
        } else {
            assert_eq!(partial, !cmds.is_empty(), "{ctx}");
            assert!(cmds.len() < TILES_X * TILES_Y, "{ctx}");
        }
        partial_frames += partial as usize;
        scr.feed_frame(&out);
        for bg in BACKGROUNDS {
            scr.assert_matches_on(&sc.px, W, H, raw, bg, &ctx);
        }
    }
    partial_frames
}

fn tiled_scenarios_reconstruct(raw: bool) {
    let px = AlphaScenario::new(SCENARIOS[0]).px;
    let share = |alpha: u8| {
        let n = px
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == alpha)
            .count();
        n * 100 / (px.len() / 4)
    };
    assert!((60..=75).contains(&share(102)), "{}%", share(102));
    assert!(share(0) >= 10 && share(255) >= 5);

    for s in SCENARIOS {
        let partial = run_tiled_scenario(s, raw);
        assert!(partial > 0, "{}: no partial frame at all", s.name());
    }
}

#[test]
fn test_kitty_tiled_scenarios_reconstruct_exactly() {
    tiled_scenarios_reconstruct(false);
}

#[test]
fn test_kitty_tiled_scenarios_reconstruct_exactly_without_compression() {
    tiled_scenarios_reconstruct(true);
}

#[derive(Clone, Copy)]
struct Grid {
    cols: u16,
    rows: u16,
    cw: u16,
    ch: u16,
}

impl Grid {
    fn px(self) -> (u32, u32) {
        (
            self.cols as u32 * self.cw as u32,
            self.rows as u32 * self.ch as u32,
        )
    }
}

/// 160x40 px: with the default 16x4-cell tiles, a 3x3 grid (ids 16..25) whose last column and
/// last row are narrower.
const SMALL: Grid = Grid {
    cols: 40,
    rows: 10,
    cw: 4,
    ch: 4,
};

fn rect(x: u32, y: u32, width: u32, height: u32) -> DamageRect {
    DamageRect {
        x,
        y,
        width,
        height,
    }
}

fn tile_ids(n: std::ops::Range<u32>) -> Vec<u32> {
    n.map(|n| IMAGE_ID_TILE_BASE + n).collect()
}

/// Paints pseudo-random pixels (opaque, translucent and fully transparent) in the part of `r`
/// inside the `w x h` frame.
fn paint(px: &mut [u8], w: u32, h: u32, r: DamageRect, seed: u64) {
    let mut g = Lcg::new(seed);
    for y in r.y.min(h)..r.y.saturating_add(r.height).min(h) {
        for x in r.x.min(w)..r.x.saturating_add(r.width).min(w) {
            let v = g.next();
            let alpha = match v % 8 {
                0 => 0,
                1..=4 => 102,
                _ => 255,
            };
            let i = ((y * w + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[
                (v >> 8) as u8,
                (v >> 16) as u8,
                (v >> 23) as u8,
                alpha,
            ]);
        }
    }
}

fn noise(w: u32, h: u32, seed: u64) -> Vec<u8> {
    let mut px = vec![0; (w * h * 4) as usize];
    paint(&mut px, w, h, rect(0, 0, w, h), seed);
    px
}

/// What one frame put on the wire; see `images_and_dummies`.
struct Sent {
    partial: bool,
    images: Vec<u32>,
    dummies: Vec<u32>,
    cmds: Vec<Cmd>,
}

/// A tiled encoder and the two terminal models (`ESC[2J` keeping or deleting the images), fed in
/// lockstep and checked after every frame.
struct TiledRig {
    enc: KittyStreamEncoder,
    screens: [KittyScreen; 2],
    raw: bool,
    out: Vec<u8>,
}

impl TiledRig {
    /// `largest` is the terminal: it stays that many cells when a frame uses a smaller grid, so
    /// what a smaller frame leaves behind shows.
    fn new(largest: Grid, raw: bool) -> Self {
        let screen = || {
            KittyScreen::new(
                largest.cols,
                largest.rows,
                largest.cw as u32,
                largest.ch as u32,
            )
        };
        Self {
            enc: tiled_encoder(raw),
            screens: [screen(), screen().deleting_images_on_ed2()],
            raw,
            out: Vec::new(),
        }
    }

    /// Encodes a `w x h` frame for `grid` and replays it on both terminals, after the backend's
    /// `ESC[2J ESC[H` when `needs_clear`. The picture must then be the frame, scaled to the grid
    /// when it does not fit it exactly, on every background.
    #[allow(clippy::too_many_arguments)]
    fn frame(
        &mut self,
        px: &[u8],
        w: u32,
        h: u32,
        grid: Grid,
        damage: Option<&[DamageRect]>,
        needs_clear: bool,
        ctx: &str,
    ) -> Sent {
        let ctx = &format!("{ctx} (raw {})", self.raw);
        let partial = self.enc.encode_frame_into(
            px,
            w,
            h,
            grid.cols,
            grid.rows,
            grid.cw,
            grid.ch,
            damage,
            needs_clear,
            &mut self.out,
        );
        let cmds = commands(&self.out);
        let (images, dummies) = images_and_dummies(&cmds, self.enc.placement_id(), ctx);

        let (gw, gh) = grid.px();
        let scaled;
        let shown = if (w, h) == (gw, gh) {
            px
        } else {
            scaled = stretch(px, w, h, gw, gh);
            scaled.as_slice()
        };
        for scr in &mut self.screens {
            (scr.cw, scr.ch) = (grid.cw as u32, grid.ch as u32);
            if needs_clear {
                scr.feed(b"\x1b[2J\x1b[H");
            }
            scr.feed_frame(&self.out);
            for bg in BACKGROUNDS {
                scr.assert_matches_on(shown, gw, gh, self.raw, bg, ctx);
            }
            scr.assert_nothing_visible_outside(grid.cols, grid.rows, ctx);
        }
        Sent {
            partial,
            images,
            dummies,
            cmds,
        }
    }

    /// A frame that fills `grid` exactly.
    fn aligned(
        &mut self,
        px: &[u8],
        grid: Grid,
        damage: Option<&[DamageRect]>,
        needs_clear: bool,
        ctx: &str,
    ) -> Sent {
        let (w, h) = grid.px();
        self.frame(px, w, h, grid, damage, needs_clear, ctx)
    }
}

#[test]
fn test_kitty_tiled_first_frame_ids_and_geometry() {
    // (row, col, columns, rows) of the tiles 16..25, in id order.
    const TILES: [(u32, u32, u32, u32); 9] = [
        (1, 1, 16, 4),
        (1, 17, 16, 4),
        (1, 33, 8, 4),
        (5, 1, 16, 4),
        (5, 17, 16, 4),
        (5, 33, 8, 4),
        (9, 1, 16, 2),
        (9, 17, 16, 2),
        (9, 33, 8, 2),
    ];
    assert_eq!(IMAGE_ID_TILE_BASE, 16);
    assert!(!KittyStreamEncoder::new().tiled(), "tiled mode is opt-in");
    for raw in [false, true] {
        let mut rig = TiledRig::new(SMALL, raw);
        assert!(rig.enc.tiled());
        let sent = rig.aligned(&noise(160, 40, 1), SMALL, None, false, "first frame");
        assert!(!sent.partial);
        assert_eq!(sent.images, tile_ids(0..9));
        assert!(sent.dummies.is_empty());
        let codec = if raw { "" } else { ",o=z" };
        for (cmd, (n, (row, col, c, r))) in sent.cmds.iter().zip(TILES.iter().enumerate()) {
            assert_eq!((cmd.row, cmd.col), (*row, *col), "tile {n} position");
            let control = format!(
                "a=T,q=2,i={},p=1,C=1,f=32{codec},z=-2147483648,s={},v={},c={c},r={r},m=",
                IMAGE_ID_TILE_BASE + n as u32,
                c * 4,
                r * 4
            );
            assert!(
                cmd.control.starts_with(&control),
                "tile {n}: {} is not {control}",
                cmd.control
            );
        }
    }
}

#[test]
fn test_kitty_tiled_damage_sends_only_touched_tiles() {
    // Tiles are 64x16 px; the last column is 32 px wide and the last row 8 px high.
    let cases: [(&str, &[DamageRect], &[u32]); 10] = [
        ("inside one tile", &[rect(70, 20, 10, 5)], &[20]),
        ("a whole tile", &[rect(0, 0, 64, 16)], &[16]),
        ("first pixel of a tile", &[rect(64, 16, 1, 1)], &[20]),
        (
            "across four tiles",
            &[rect(60, 14, 10, 6)],
            &[16, 17, 19, 20],
        ),
        (
            "reaching out of the frame",
            &[rect(150, 36, u32::MAX, 100)],
            &[24],
        ),
        ("empty", &[rect(70, 20, 0, 5), rect(70, 20, 5, 0)], &[]),
        (
            "out of the frame",
            &[
                rect(160, 0, 10, 10),
                rect(0, 40, 10, 10),
                rect(5000, 5000, 1, 1),
            ],
            &[],
        ),
        (
            "empty, out of the frame and inside",
            &[rect(0, 0, 0, 0), rect(200, 10, 4, 4), rect(130, 2, 3, 3)],
            &[18],
        ),
        // The damage of a raw frame dropped before encoding is joined to the next one (INV-1).
        (
            "two frames joined",
            &[rect(5, 5, 10, 5), rect(140, 34, 10, 4)],
            &[16, 24],
        ),
        (
            "two frames joined on one tile",
            &[rect(70, 20, 4, 4), rect(100, 24, 4, 4)],
            &[20],
        ),
    ];
    for raw in [false, true] {
        let mut rig = TiledRig::new(SMALL, raw);
        let mut px = noise(160, 40, 1);
        rig.aligned(&px, SMALL, None, false, "first frame");
        for (k, (name, damage, tiles)) in cases.iter().enumerate() {
            for (j, r) in damage.iter().enumerate() {
                paint(&mut px, 160, 40, *r, (k * 10 + j + 2) as u64);
            }
            let sent = rig.aligned(&px, SMALL, Some(damage), false, name);
            let tiles: Vec<u32> = tiles.to_vec();
            assert_eq!(sent.images, tiles, "{name}");
            assert!(sent.dummies.is_empty(), "{name}");
            assert_eq!(sent.partial, !tiles.is_empty(), "{name}");
            assert_eq!(rig.out.is_empty(), tiles.is_empty(), "{name}");
        }
        let sent = rig.aligned(&px, SMALL, Some(&[]), false, "no damage");
        assert!(rig.out.is_empty() && !sent.partial);
    }
}

/// A damage that touches every tile sends them all: a full update, not a partial one.
#[test]
fn test_kitty_tiled_damage_over_every_tile_is_not_partial() {
    let mut rig = TiledRig::new(SMALL, false);
    rig.aligned(&noise(160, 40, 1), SMALL, None, false, "first frame");
    let damage = [rect(0, 0, 160, 40)];
    let sent = rig.aligned(
        &noise(160, 40, 2),
        SMALL,
        Some(&damage),
        false,
        "whole frame",
    );
    assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![]));
    assert!(!sent.partial, "every tile was sent");
}

#[test]
fn test_kitty_tiled_full_resend_triggers() {
    let small_damage = [rect(70, 20, 10, 5)];
    for raw in [false, true] {
        let mut rig = TiledRig::new(SMALL, raw);
        let mut px = noise(160, 40, 1);
        let mut seed = 1;
        // Changes the whole frame whatever damage is reported: only a frame that re-sends every
        // tile shows all of it.
        let mut step = |rig: &mut TiledRig, needs_clear: bool, damage: Option<&[DamageRect]>| {
            seed += 1;
            px = noise(160, 40, seed);
            let sent = rig.aligned(&px, SMALL, damage, needs_clear, "full resend");
            assert!(!sent.partial);
            sent
        };

        let sent = step(&mut rig, false, None);
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![]));
        let sent = step(&mut rig, false, None);
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![]));

        let sent = step(&mut rig, true, Some(&small_damage));
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![]));
        let sent = step(&mut rig, true, Some(&[]));
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![]));
        let sent = step(&mut rig, true, None);
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![]));

        rig.enc.reset();
        let sent = step(&mut rig, false, Some(&small_damage));
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![]));

        // 8x2-cell tiles: a 5x5 grid.
        rig.enc.set_tile_cells(8, 2);
        let sent = step(&mut rig, false, Some(&small_damage));
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..25), vec![]));
        let control = &sent.cmds[24].control;
        assert!(control.contains(",s=32,v=8,c=8,r=2,"), "{control}");

        rig.enc.set_tile_cells(16, 4);
        let sent = step(&mut rig, false, Some(&small_damage));
        assert_eq!(
            (sent.images, sent.dummies),
            (tile_ids(0..9), tile_ids(9..25))
        );
    }
}

#[test]
fn test_kitty_tiled_resize_resends_and_neutralizes_tiles_out_of_the_grid() {
    let grid = |cols, rows, cw, ch| Grid { cols, rows, cw, ch };
    // (from, to, tiles of `to`): smaller grid, larger grid, cell size only, and the same pixel
    // size split into other cells.
    let cases = [
        (SMALL, grid(24, 6, 4, 4), 4),
        (grid(24, 6, 4, 4), SMALL, 9),
        (SMALL, grid(40, 10, 5, 6), 9),
        (SMALL, grid(32, 8, 5, 5), 4),
    ];
    let largest = grid(40, 10, 5, 6);
    for raw in [false, true] {
        for (k, (from, to, tiles)) in cases.into_iter().enumerate() {
            // The backend sets `needs_clear` on a resize; the encoder alone must cope without.
            for needs_clear in [true, false] {
                let ctx = &format!("resize {k}, needs_clear {needs_clear}");
                let mut rig = TiledRig::new(largest, raw);
                let (w, h) = from.px();
                let placed = rig.aligned(&noise(w, h, 1), from, None, false, ctx);
                let placed = placed.images.len() as u32;

                let (w, h) = to.px();
                let mut px = noise(w, h, 2);
                let damage = [rect(1, 1, 2, 2)];
                let damage = (!needs_clear).then_some(damage.as_slice());
                let sent = rig.aligned(&px, to, damage, needs_clear, ctx);
                assert!(!sent.partial, "{ctx}");
                assert_eq!(sent.images, tile_ids(0..tiles), "{ctx}");
                assert_eq!(sent.dummies, tile_ids(tiles..placed.max(tiles)), "{ctx}");

                paint(&mut px, w, h, rect(1, 1, 2, 2), 3);
                let sent = rig.aligned(&px, to, Some(&[rect(1, 1, 2, 2)]), false, ctx);
                assert!(sent.partial, "{ctx}");
                assert_eq!(
                    (sent.images, sent.dummies),
                    (tile_ids(0..1), vec![]),
                    "{ctx}"
                );
            }
        }

        let mut rig = TiledRig::new(largest, raw);
        let to = grid(40, 10, 5, 6);
        rig.aligned(&noise(160, 40, 1), SMALL, None, false, "cell size");
        let sent = rig.aligned(&noise(200, 60, 2), to, None, true, "cell size");
        let last = &sent.cmds[8];
        assert_eq!((last.row, last.col), (9, 33));
        assert!(
            last.control.contains(",s=40,v=12,c=8,r=2,"),
            "{}",
            last.control
        );
    }
}

/// SHM and JPEG frames are not tiled: the frame stays the whole image `i=1` (for SHM, whether the
/// segment is created or the encoder falls back to the PTY).
#[test]
fn test_kitty_tiled_shm_and_jpeg_frames_stay_full_frames() {
    type Toggle = fn(&mut KittyStreamEncoder, bool);
    let toggles: [(&str, Toggle); 2] = [
        ("shm", |enc, on| enc.set_use_shm(on)),
        ("jpeg", |enc, on| enc.set_use_jpeg(on)),
    ];
    for (name, toggle) in toggles {
        let mut enc = tiled_encoder(false);
        toggle(&mut enc, true);
        let mut px = noise(160, 40, 1);
        let mut out = Vec::new();
        let mut frame = |enc: &mut KittyStreamEncoder, px: &[u8], damage| {
            let partial = enc.encode_frame_into(px, 160, 40, 40, 10, 4, 4, damage, false, &mut out);
            assert!(!partial, "{name}");
            images_and_dummies(&commands(&out), true, name)
        };
        assert_eq!(frame(&mut enc, &px, None), (vec![1], vec![]), "{name}");
        let damage = [rect(70, 20, 10, 5)];
        let damage = Some(damage.as_slice());
        paint(&mut px, 160, 40, rect(70, 20, 10, 5), 2);
        assert_eq!(frame(&mut enc, &px, damage), (vec![1], vec![]), "{name}");

        // Turning it off and on switches between the tiles and the whole image.
        toggle(&mut enc, false);
        assert_eq!(
            frame(&mut enc, &px, damage),
            (tile_ids(0..9), vec![1]),
            "{name}"
        );
        toggle(&mut enc, true);
        assert_eq!(
            frame(&mut enc, &px, damage),
            (vec![1], tile_ids(0..9)),
            "{name}"
        );
        assert_eq!(frame(&mut enc, &px, damage), (vec![1], vec![]), "{name}");
    }
}

#[test]
fn test_kitty_tiled_unaligned_frames_stay_full_frames() {
    // Narrower, shorter and wider than the 160x40 px of the grid.
    for (w, h) in [(158, 40), (160, 38), (164, 40)] {
        for raw in [false, true] {
            let ctx = &format!("{w}x{h}");
            let mut rig = TiledRig::new(SMALL, raw);
            let mut px = noise(w, h, 1);
            let sent = rig.frame(&px, w, h, SMALL, None, false, ctx);
            assert_eq!((sent.images, sent.dummies), (vec![1], vec![]), "{ctx}");
            let damage = [rect(70, 20, 10, 5)];
            paint(&mut px, w, h, damage[0], 2);
            let sent = rig.frame(&px, w, h, SMALL, Some(&damage), false, ctx);
            assert!(!sent.partial, "{ctx}");
            assert_eq!((sent.images, sent.dummies), (vec![1], vec![]), "{ctx}");
        }
    }
}

#[test]
fn test_kitty_tiled_more_than_1024_tiles_stay_full_frames() {
    // With 1x1-cell tiles, 32x32 cells are exactly 1024 tiles and 33x32 are too many.
    let grid = |cols, rows| Grid {
        cols,
        rows,
        cw: 2,
        ch: 2,
    };
    let (fits, too_many) = (grid(32, 32), grid(33, 32));
    for raw in [false, true] {
        let mut rig = TiledRig::new(too_many, raw);
        rig.enc.set_tile_cells(1, 1);
        let mut px = noise(64, 64, 1);
        let sent = rig.aligned(&px, fits, None, false, "1024 tiles");
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..1024), vec![]));
        let damage = [rect(63, 63, 1, 1)];
        paint(&mut px, 64, 64, damage[0], 2);
        let sent = rig.aligned(&px, fits, Some(&damage), false, "last of 1024 tiles");
        assert!(sent.partial);
        assert_eq!((sent.images, sent.dummies), (tile_ids(1023..1024), vec![]));

        let mut px = noise(66, 64, 3);
        let sent = rig.aligned(&px, too_many, Some(&damage), false, "1056 tiles");
        assert!(!sent.partial);
        assert_eq!((sent.images, sent.dummies), (vec![1], tile_ids(0..1024)));
        paint(&mut px, 66, 64, damage[0], 4);
        let sent = rig.aligned(&px, too_many, Some(&damage), false, "1056 tiles again");
        assert_eq!((sent.images, sent.dummies), (vec![1], vec![]));

        let mut rig = TiledRig::new(grid(40, 30), raw);
        rig.enc.set_tile_cells(1, 1);
        let sent = rig.aligned(&noise(80, 60, 5), grid(40, 30), None, false, "1200 tiles");
        assert_eq!((sent.images, sent.dummies), (vec![1], vec![]));
    }
}

/// Tiles, then frames that do not fit the grid (whole image `i=1`), then tiles again: each switch
/// neutralizes what the other mode left, once.
#[test]
fn test_kitty_tiled_switches_to_unaligned_frames_and_back() {
    let damage = [rect(70, 20, 10, 5)];
    for raw in [false, true] {
        let mut rig = TiledRig::new(SMALL, raw);
        let mut px = noise(160, 40, 1);
        rig.aligned(&px, SMALL, None, false, "tiles");
        paint(&mut px, 160, 40, damage[0], 2);
        let sent = rig.aligned(&px, SMALL, Some(&damage), false, "tiles, damage");
        assert_eq!((sent.images, sent.dummies), (vec![20], vec![]));

        let mut unaligned = noise(158, 38, 3);
        let sent = rig.frame(
            &unaligned,
            158,
            38,
            SMALL,
            Some(&damage),
            false,
            "unaligned",
        );
        assert!(!sent.partial);
        assert_eq!((sent.images, sent.dummies), (vec![1], tile_ids(0..9)));
        paint(&mut unaligned, 158, 38, damage[0], 4);
        let sent = rig.frame(
            &unaligned,
            158,
            38,
            SMALL,
            Some(&damage),
            false,
            "unaligned",
        );
        assert_eq!((sent.images, sent.dummies), (vec![1], vec![]));

        let mut px = noise(160, 40, 5);
        let sent = rig.aligned(&px, SMALL, Some(&damage), false, "tiles again");
        assert!(!sent.partial);
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![1]));
        paint(&mut px, 160, 40, damage[0], 6);
        let sent = rig.aligned(&px, SMALL, Some(&damage), false, "tiles again, damage");
        assert!(sent.partial);
        assert_eq!((sent.images, sent.dummies), (vec![20], vec![]));
    }
}

/// From the whole image to tiles in a frame that also clears the screen, as after a resize.
#[test]
fn test_kitty_full_frame_to_tiles_with_needs_clear() {
    let damage = [rect(70, 20, 10, 5)];
    for raw in [false, true] {
        let mut rig = TiledRig::new(SMALL, raw);
        let sent = rig.frame(&noise(158, 38, 1), 158, 38, SMALL, None, false, "unaligned");
        assert_eq!((sent.images, sent.dummies), (vec![1], vec![]));

        let mut px = noise(160, 40, 2);
        let sent = rig.aligned(&px, SMALL, None, true, "tiles with needs_clear");
        assert!(!sent.partial);
        assert_eq!((sent.images, sent.dummies), (tile_ids(0..9), vec![1]));
        paint(&mut px, 160, 40, damage[0], 3);
        let sent = rig.aligned(&px, SMALL, Some(&damage), false, "tiles, damage");
        assert!(sent.partial);
        assert_eq!((sent.images, sent.dummies), (vec![20], vec![]));
    }
}

/// Turning tiled mode on over a base image with an overlay, and off again.
#[test]
fn test_kitty_tiled_replaces_base_image_and_overlays() {
    let damage = [rect(70, 20, 10, 5)];
    for raw in [false, true] {
        for needs_clear in [false, true] {
            let ctx = &format!("needs_clear {needs_clear}");
            let mut rig = TiledRig::new(SMALL, raw);
            rig.enc.set_tiled(false);
            rig.enc.set_enable_partial(true);
            // Overlays are only exact on opaque frames: a translucent one blends with the stale
            // base under it, which is what tiled mode is for.
            let mut px = noise(160, 40, 1);
            px.as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p[3] = 255);
            let sent = rig.aligned(&px, SMALL, None, false, ctx);
            assert_eq!((sent.images, sent.dummies), (vec![1], vec![]), "{ctx}");
            for y in 20..25 {
                for x in 70..80 {
                    px[(y * 160 + x) * 4] ^= 0x80;
                }
            }
            let sent = rig.aligned(&px, SMALL, Some(&damage), false, ctx);
            assert!(sent.partial, "{ctx}");
            assert_eq!((sent.images, sent.dummies), (vec![2], vec![]), "{ctx}");

            rig.enc.set_tiled(true);
            let mut px = noise(160, 40, 2);
            let tiled_damage = (!needs_clear).then_some(damage.as_slice());
            let sent = rig.aligned(&px, SMALL, tiled_damage, needs_clear, ctx);
            assert!(!sent.partial, "{ctx}");
            assert_eq!(
                (sent.images, sent.dummies),
                (tile_ids(0..9), vec![1, 2]),
                "{ctx}"
            );
            paint(&mut px, 160, 40, damage[0], 3);
            let sent = rig.aligned(&px, SMALL, Some(&damage), false, ctx);
            assert!(sent.partial, "{ctx}");
            assert_eq!((sent.images, sent.dummies), (vec![20], vec![]), "{ctx}");

            rig.enc.set_tiled(false);
            px.as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p[3] = 255);
            let sent = rig.aligned(&px, SMALL, Some(&damage), false, ctx);
            assert!(!sent.partial, "{ctx}");
            assert_eq!(
                (sent.images, sent.dummies),
                (vec![1], tile_ids(0..9)),
                "{ctx}"
            );
        }
    }
}

#[test]
fn test_kitty_tiled_without_placement_id() {
    let damage = [rect(70, 20, 10, 5)];
    let narrow = Grid {
        cols: 24,
        rows: 6,
        cw: 4,
        ch: 4,
    };
    let mut rig = TiledRig::new(SMALL, false);
    rig.enc.set_placement_id(false);
    let mut dummies = Vec::new();
    let mut check = |rig: &TiledRig, sent: Sent| {
        assert_no_placement_id(&rig.out, "tiled");
        dummies.extend(sent.dummies);
    };

    let mut px = noise(160, 40, 1);
    let sent = rig.aligned(&px, SMALL, None, false, "tiles");
    check(&rig, sent);
    paint(&mut px, 160, 40, damage[0], 2);
    let sent = rig.aligned(&px, SMALL, Some(&damage), false, "tiles, damage");
    check(&rig, sent);
    let sent = rig.aligned(&noise(96, 24, 3), narrow, None, true, "smaller grid");
    check(&rig, sent);
    let sent = rig.frame(&noise(94, 24, 4), 94, 24, narrow, None, false, "unaligned");
    check(&rig, sent);
    let sent = rig.aligned(&noise(96, 24, 5), narrow, None, false, "tiles again");
    check(&rig, sent);
    // Tiles out of the smaller grid, tiles under the whole image, and the whole image.
    let mut expected = tile_ids(4..9);
    expected.extend(tile_ids(0..4));
    expected.push(1);
    assert_eq!(dummies, expected);
}

/// A tile whose pixels are all transparent is as valid as any other.
#[test]
fn test_kitty_tiled_tile_may_turn_fully_transparent() {
    for raw in [false, true] {
        let mut rig = TiledRig::new(SMALL, raw);
        let mut px = noise(160, 40, 1);
        rig.aligned(&px, SMALL, None, false, "first frame");
        // Tile 20: cells 16..32 x 4..8.
        let tile = [rect(64, 16, 64, 16)];
        for y in 16..32 {
            for x in 64..128 {
                px[(y * 160 + x) * 4 + 3] = 0;
            }
        }
        let sent = rig.aligned(&px, SMALL, Some(&tile), false, "transparent tile");
        assert_eq!((sent.images, sent.dummies), (vec![20], vec![]));
        assert!(rig.screens.iter().all(|scr| !scr.images[&20].visible));

        let damage = [rect(70, 20, 10, 5)];
        paint(&mut px, 160, 40, damage[0], 2);
        let sent = rig.aligned(&px, SMALL, Some(&damage), false, "visible again");
        assert_eq!((sent.images, sent.dummies), (vec![20], vec![]));
    }
}

/// The base image sent with the public full-frame call is tracked like the one `encode_frame_into`
/// sends: the tiles that follow neutralize it, and it neutralizes the tiles it covers.
#[test]
fn test_kitty_tiled_tracks_base_image_of_fullscreen_call() {
    let mut enc = tiled_encoder(false);
    let px = noise(160, 40, 1);
    let mut out = Vec::new();
    let sent = |out: &[u8], ctx| images_and_dummies(&commands(out), true, ctx);

    enc.encode_fullscreen_frame_into(&px, 160, 40, 40, 10, IMAGE_ID_CANVAS, &mut out);
    assert_eq!(sent(&out, "base"), (vec![1], vec![]));
    enc.encode_frame_into(&px, 160, 40, 40, 10, 4, 4, None, false, &mut out);
    assert_eq!(sent(&out, "tiles over the base"), (tile_ids(0..9), vec![1]));

    enc.encode_fullscreen_frame_into(&px, 160, 40, 40, 10, IMAGE_ID_CANVAS, &mut out);
    assert_eq!(sent(&out, "base over the tiles"), (vec![1], tile_ids(0..9)));
    enc.encode_fullscreen_frame_into(&px, 160, 40, 40, 10, IMAGE_ID_CANVAS, &mut out);
    assert_eq!(sent(&out, "base again"), (vec![1], vec![]));

    // Another image id is not the base: it leaves the base and the tiles alone.
    enc.encode_frame_into(&px, 160, 40, 40, 10, 4, 4, None, false, &mut out);
    assert_eq!(sent(&out, "tiles again"), (tile_ids(0..9), vec![1]));
    enc.encode_fullscreen_frame_into(&px, 160, 40, 40, 10, 5, &mut out);
    assert_eq!(sent(&out, "another image"), (vec![5], vec![]));
    let damage = [rect(70, 20, 10, 5)];
    enc.encode_frame_into(&px, 160, 40, 40, 10, 4, 4, Some(&damage), false, &mut out);
    assert_eq!(sent(&out, "tiles, damage"), (vec![20], vec![]));
}

/// Tiles never lie over another image: re-placed frame after frame without the placement id, each
/// cell of WezTerm keeps the one image of its tile.
#[test]
fn test_wezterm_tiles_without_placement_id_keep_one_image_per_cell() {
    let mut enc = tiled_encoder(false);
    enc.set_placement_id(false);
    let mut wez = WezCells::new(SMALL.cols, SMALL.rows);
    let mut px = noise(160, 40, 1);
    let mut out = Vec::new();
    let mut g = Lcg::new(77);
    for f in 0..40 {
        let mut damage = Vec::new();
        for _ in 0..(f > 0) as u32 * (1 + g.next() % 3) {
            let r = rect(
                g.next() % 160,
                g.next() % 40,
                1 + g.next() % 40,
                1 + g.next() % 12,
            );
            paint(&mut px, 160, 40, r, g.next() as u64);
            damage.push(r);
        }
        let damage = (f > 0).then_some(damage.as_slice());
        enc.encode_frame_into(&px, 160, 40, 40, 10, 4, 4, damage, false, &mut out);
        assert_no_placement_id(&out, &format!("tiled frame {f}"));
        wez.feed(&out);
        assert!(
            wez.cells.iter().all(|cell| cell.len() == 1),
            "tiled frame {f}: {} images in one cell",
            wez.cells.iter().map(Vec::len).max().unwrap()
        );
    }
}

/// How a frame goes on the wire in `measure_modes`.
#[derive(Clone, Copy)]
enum Mode {
    /// Partial overlays over the base image: the opaque mode.
    Overlays,
    /// The whole image every frame: the transparent mode without tiles.
    FullFrame,
    /// Tiles of this many columns and rows of cells.
    Tiles(u16, u16),
}

/// Runs `frames` frames of the alpha variant of a scenario through one encoder per mode, all on
/// the same frames, after an initial full update that is not counted. With `after_full_frame`
/// every encoder first sends a frame that does not fit the grid: a whole image, which grows its
/// buffers to the frame size.
fn measure_modes(s: Scenario, frames: usize, modes: &[Mode], after_full_frame: bool) -> Vec<Stats> {
    let mut sc = AlphaScenario::new(s);
    let mut runs: Vec<(KittyStreamEncoder, Vec<u8>, Stats)> = modes
        .iter()
        .map(|mode| {
            let mut enc = tiled_encoder(false);
            match *mode {
                Mode::Overlays => {
                    enc.set_tiled(false);
                    enc.set_enable_partial(true);
                }
                Mode::FullFrame => enc.set_tiled(false),
                Mode::Tiles(cols, rows) => enc.set_tile_cells(cols, rows),
            }
            (enc, Vec::new(), Stats::default())
        })
        .collect();
    let (cw, ch) = (CW as u16, CH as u16);
    for (enc, out, _) in &mut runs {
        if after_full_frame {
            enc.encode_frame_into(&sc.px, W, H, COLS + 1, ROWS, cw, ch, None, false, out);
        }
        enc.encode_frame_into(&sc.px, W, H, COLS, ROWS, cw, ch, None, false, out);
    }
    for _ in 0..frames {
        let damage = sc.step();
        for (enc, out, st) in &mut runs {
            let t = Instant::now();
            let partial =
                enc.encode_frame_into(&sc.px, W, H, COLS, ROWS, cw, ch, Some(&damage), false, out);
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
        }
    }
    runs.into_iter().map(|(_, _, st)| st).collect()
}

/// Tiles must cost about what the opaque overlays cost on the same frames. A change the size of
/// the cursor re-sends whole tiles, so it gets a wider ratio and a bound on the bytes it adds.
#[test]
fn test_kitty_tiled_bandwidth_stays_close_to_opaque_overlays() {
    const FRAMES: usize = 60;
    let limits: [(Scenario, usize, Option<usize>); 4] = [
        (Scenario::CursorAndClock, 250, Some(1500)),
        (Scenario::Typing, 150, None),
        (Scenario::MovingPointer, 150, None),
        (Scenario::Scroll, 115, None),
    ];
    for (s, max_pct, max_extra) in limits {
        let st = measure_modes(s, FRAMES, &[Mode::Overlays, Mode::Tiles(16, 4)], false);
        let (overlays, tiles) = (st[0].bytes, st[1].bytes);
        assert!(
            overlays > 0,
            "{}: the opaque control sent nothing",
            s.name()
        );
        assert!(
            tiles * 100 <= overlays * max_pct,
            "{}: tiles {tiles} B, overlays {overlays} B over {FRAMES} frames, limit {max_pct}%",
            s.name()
        );
        if let Some(max_extra) = max_extra {
            assert!(
                tiles <= overlays + max_extra * FRAMES,
                "{}: tiles add more than {max_extra} B per frame ({tiles} B vs {overlays} B)",
                s.name()
            );
        }
    }
}
