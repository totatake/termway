use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;

/// Kitty Graphics Protocol escape sequence generator.
pub struct KittyEncoder;

#[cfg(feature = "zlib-ng")]
use flate2::{Compress, Compression, FlushCompress, Status};
use std::io::Write;

#[cfg(not(feature = "zlib-ng"))]
use miniz_oxide::deflate::core::{
    compress, create_comp_flags_from_zip_params, CompressionStrategy, CompressorOxide, TDEFLFlush,
    TDEFLStatus,
};

use crate::display::DamageRect;
use crate::protocol::jpeg::JpegEncoder;

pub const IMAGE_ID_CANVAS: u32 = 1;
pub const IMAGE_ID_SUBIMAGE: u32 = 2;
/// Partial-update overlays are disjoint images with ids
/// `IMAGE_ID_SUBIMAGE..IMAGE_ID_SUBIMAGE + MAX_OVERLAYS`.
const MAX_OVERLAYS: usize = 8;
const _: () = assert!(
    MAX_OVERLAYS <= 8,
    "overlay slots are tracked in u8 bitmasks"
);

/// Tiled mode sends the frame as a fixed grid of images with ids
/// `IMAGE_ID_TILE_BASE..IMAGE_ID_TILE_BASE + MAX_TILES`, each one replacing itself.
pub const IMAGE_ID_TILE_BASE: u32 = 16;
const TILE_COLS: u16 = 16;
const TILE_ROWS: u16 = 4;
const MAX_TILES: usize = 1024;
const TILE_WORDS: usize = MAX_TILES / 64;
const Z_CANVAS: i32 = -2147483648;
const Z_OVERLAY: i32 = -2147483647;

/// What a tiled frame depends on: any difference re-sends every tile.
#[derive(Clone, Copy, PartialEq, Eq)]
struct TileGeometry {
    width: u32,
    height: u32,
    term_cols: u16,
    term_rows: u16,
    cw: u16,
    ch: u16,
    tile_cols: u16,
    tile_rows: u16,
}

impl TileGeometry {
    fn tiles_x(&self) -> usize {
        self.term_cols.div_ceil(self.tile_cols) as usize
    }

    fn count(&self) -> usize {
        self.tiles_x() * self.term_rows.div_ceil(self.tile_rows) as usize
    }
}

/// Overlay area in terminal cells: columns `c0..c1`, rows `r0..r1` (0-based, exclusive ends).
#[derive(Clone, Copy)]
struct CellRect {
    c0: u16,
    r0: u16,
    c1: u16,
    r1: u16,
}

impl CellRect {
    /// Snaps a pixel rect outward to the cell grid, clamped to the terminal (at least one cell).
    fn snap(r: &DamageRect, cw: u32, ch: u32, term_cols: u16, term_rows: u16) -> Self {
        let c0 = (r.x / cw).min(term_cols.max(1) as u32 - 1) as u16;
        let r0 = (r.y / ch).min(term_rows.max(1) as u32 - 1) as u16;
        let c1 = (((r.x + r.width).div_ceil(cw)).min(term_cols as u32) as u16).max(c0 + 1);
        let r1 = (((r.y + r.height).div_ceil(ch)).min(term_rows as u32) as u16).max(r0 + 1);
        Self { c0, r0, c1, r1 }
    }

    /// Overlapping or sharing an edge; a shared corner alone does not count.
    fn touches(&self, o: &Self) -> bool {
        let x_touch = self.c0 <= o.c1 && o.c0 <= self.c1;
        let y_touch = self.r0 <= o.r1 && o.r0 <= self.r1;
        let x_overlap = self.c0 < o.c1 && o.c0 < self.c1;
        let y_overlap = self.r0 < o.r1 && o.r0 < self.r1;
        (x_touch && y_overlap) || (x_overlap && y_touch)
    }

    fn union(&self, o: &Self) -> Self {
        Self {
            c0: self.c0.min(o.c0),
            r0: self.r0.min(o.r0),
            c1: self.c1.max(o.c1),
            r1: self.r1.max(o.r1),
        }
    }

    fn cells(&self) -> u32 {
        (self.c1 - self.c0) as u32 * (self.r1 - self.r0) as u32
    }

    /// Pixel rect `(x, y, w, h)` covered by the cells, clipped to the frame.
    fn px(&self, cw: u32, ch: u32, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let x = (self.c0 as u32 * cw).min(width);
        let y = (self.r0 as u32 * ch).min(height);
        let w = ((self.c1 - self.c0) as u32 * cw).min(width - x);
        let h = ((self.r1 - self.r0) as u32 * ch).min(height - y);
        (x, y, w, h)
    }
}

/// Bit `k` set for every occupied overlay slot.
fn slot_mask(overlays: &[Option<CellRect>; MAX_OVERLAYS]) -> u8 {
    overlays.iter().enumerate().fold(
        0u8,
        |mask, (k, o)| if o.is_some() { mask | (1 << k) } else { mask },
    )
}

/// Merges a frame's damage into `overlays` (slot `k` is image id `IMAGE_ID_SUBIMAGE + k`) and
/// returns the mask of the overlays to (re-)send.
///
/// Each damage rect absorbs (bbox of the union) every overlay it overlaps or borders, repeatedly,
/// so the overlays stay pairwise disjoint and every cell an overlay covered stays covered.
/// A new overlay only takes a slot that was free at frame start: re-placing the id of an absorbed
/// overlay elsewhere before its absorber is sent would uncover the stale base mid-stream. With no
/// such slot among the first `max_overlays`, the rect merges with the overlay whose union wastes
/// the fewest cells.
fn merge_damage(
    overlays: &mut [Option<CellRect>; MAX_OVERLAYS],
    rects: &[DamageRect],
    max_overlays: usize,
    cw: u32,
    ch: u32,
    term_cols: u16,
    term_rows: u16,
) -> u8 {
    let placed = slot_mask(overlays);
    let mut dirty = 0u8;
    for r in rects {
        let mut u = CellRect::snap(r, cw, ch, term_cols, term_rows);
        let mut slot = None;
        loop {
            let mut grew = false;
            for (k, o) in overlays.iter_mut().enumerate() {
                if let Some(prev) = *o {
                    if prev.touches(&u) {
                        u = u.union(&prev);
                        *o = None;
                        dirty &= !(1 << k);
                        slot.get_or_insert(k);
                        grew = true;
                    }
                }
            }
            if grew {
                continue;
            }
            if slot.is_none() {
                slot = (0..max_overlays).find(|&k| overlays[k].is_none() && placed & (1 << k) == 0);
            }
            if slot.is_some() {
                break;
            }
            let (k, nearest) = overlays
                .iter()
                .enumerate()
                .filter_map(|(k, o)| o.map(|o| (k, o)))
                .min_by_key(|(_, o)| o.union(&u).cells() - o.cells() - u.cells())
                .unwrap();
            u = u.union(&nearest);
            overlays[k] = None;
            slot = Some(k);
        }
        let k = slot.unwrap();
        overlays[k] = Some(u);
        dirty |= 1 << k;
    }
    dirty
}

/// Transfer encoding mode for [`KittyStreamEncoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KittyTransferMode {
    /// RFC 1950 zlib-compressed RGBA with RGB565 quantization (`f=32,o=z,t=d`).
    Zlib,
    /// Baseline YCbCr JPEG (`f=101,t=d`).
    Jpeg,
    /// Uncompressed raw RGBA over PTY (`f=32,t=d`).
    Uncompressed,
    /// Local POSIX shared memory zero-PTY-pixel transfer (`f=32,t=s`).
    Shm,
}

const SHM_RING_CAP: usize = 16;
static SHM_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// High-performance stateful Kitty protocol encoder reusing zlib compression state and buffers.
pub struct KittyStreamEncoder {
    #[cfg(feature = "zlib-ng")]
    compressor: Compress,
    #[cfg(not(feature = "zlib-ng"))]
    compressor: CompressorOxide,
    compressed_buf: Vec<u8>,
    sub_image_buf: Vec<u8>,
    quantized_buf: Vec<u8>,
    partial_frames_count: u32,
    has_full_frame: bool,
    enable_partial: bool,
    partial_area_pct: u8,
    /// Overlays currently placed on the terminal; slot `k` is image id `IMAGE_ID_SUBIMAGE + k`.
    overlays: [Option<CellRect>; MAX_OVERLAYS],
    last_width: u32,
    last_height: u32,
    use_jpeg: bool,
    use_shm: bool,
    no_compress: bool,
    /// Whether placements carry an explicit placement id (`p=1`); see `set_placement_id`.
    placement_id: bool,
    /// Tiled mode requested; see `set_tiled`.
    tiled: bool,
    tile_cols: u16,
    tile_rows: u16,
    /// Tile ids `IMAGE_ID_TILE_BASE..IMAGE_ID_TILE_BASE + tiles_placed` are on the terminal.
    tiles_placed: usize,
    /// Geometry of the tiles on the terminal; `None` re-sends every tile.
    tile_geometry: Option<TileGeometry>,
    /// The base image `IMAGE_ID_CANVAS` is on the terminal. Unlike `has_full_frame`, `reset`
    /// keeps it.
    canvas_placed: bool,
    shm_names: std::collections::VecDeque<String>,
    jpeg_encoder: JpegEncoder,
}

impl Default for KittyStreamEncoder {
    fn default() -> Self {
        #[cfg(feature = "zlib-ng")]
        let compressor = Compress::new(Compression::new(2), true);
        #[cfg(not(feature = "zlib-ng"))]
        let compressor = {
            let flags =
                create_comp_flags_from_zip_params(1, 1, CompressionStrategy::Default as i32);
            CompressorOxide::new(flags)
        };
        let enable_partial = std::env::var("TERMWAY_KITTY_PARTIAL")
            .map(|v| {
                let v = v.trim();
                v != "0" && !v.is_empty() && !v.eq_ignore_ascii_case("false")
            })
            .unwrap_or(true);
        let use_jpeg = std::env::var("TERMWAY_KITTY_JPEG")
            .map(|v| {
                let v = v.trim();
                v == "1" || v.eq_ignore_ascii_case("true")
            })
            .unwrap_or(false);
        let jpeg_quality = std::env::var("TERMWAY_JPEG_QUALITY")
            .ok()
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(75);
        let jpeg_subsampling = std::env::var("TERMWAY_JPEG_SUBSAMPLING")
            .ok()
            .and_then(|v| crate::protocol::JpegSubsampling::from_str_opt(&v))
            .unwrap_or_default();
        let use_shm = std::env::var("TERMWAY_KITTY_SHM")
            .map(|v| {
                let v = v.trim();
                v == "1" || v.eq_ignore_ascii_case("true")
            })
            .unwrap_or(false);
        let no_compress = std::env::var("TERMWAY_NO_COMPRESS")
            .map(|v| {
                let v = v.trim();
                v == "1" || v.eq_ignore_ascii_case("true")
            })
            .unwrap_or(false);
        Self {
            compressor,
            compressed_buf: Vec::with_capacity(256 * 1024),
            sub_image_buf: Vec::with_capacity(64 * 1024),
            quantized_buf: Vec::with_capacity(1024 * 1024 * 4),
            partial_frames_count: 0,
            has_full_frame: false,
            enable_partial,
            partial_area_pct: 75,
            overlays: [None; MAX_OVERLAYS],
            last_width: 0,
            last_height: 0,
            use_jpeg,
            use_shm,
            no_compress,
            placement_id: true,
            tiled: false,
            tile_cols: TILE_COLS,
            tile_rows: TILE_ROWS,
            tiles_placed: 0,
            tile_geometry: None,
            canvas_placed: false,
            shm_names: std::collections::VecDeque::with_capacity(SHM_RING_CAP),
            jpeg_encoder: JpegEncoder::with_subsampling(jpeg_quality, jpeg_subsampling),
        }
    }
}

impl KittyStreamEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Compresses input bytes into `compressed_buf` with RFC 1950 zlib wrapping.
    #[inline]
    fn compress_raw(
        #[cfg(feature = "zlib-ng")] compressor: &mut Compress,
        #[cfg(not(feature = "zlib-ng"))] compressor: &mut CompressorOxide,
        compressed_buf: &mut Vec<u8>,
        input: &[u8],
    ) {
        compressor.reset();
        compressed_buf.clear();
        // Not the whole capacity: after a full frame it is megabytes, zeroed again for every tile.
        compressed_buf.resize((input.len() / 2).max(1024), 0);

        #[cfg(feature = "zlib-ng")]
        {
            let mut out_pos = 0;
            let mut in_pos = 0;
            loop {
                let before_in = compressor.total_in();
                let before_out = compressor.total_out();
                let status = compressor.compress(
                    &input[in_pos..],
                    &mut compressed_buf[out_pos..],
                    FlushCompress::Finish,
                );
                let bytes_in = (compressor.total_in() - before_in) as usize;
                let bytes_out = (compressor.total_out() - before_out) as usize;
                in_pos += bytes_in;
                out_pos += bytes_out;

                match status {
                    Ok(Status::StreamEnd) => {
                        compressed_buf.truncate(out_pos);
                        break;
                    }
                    Ok(Status::Ok) | Ok(Status::BufError) => {
                        if compressed_buf.len().saturating_sub(out_pos) < 8192 {
                            let new_len = (compressed_buf.len() * 2).max(16384);
                            compressed_buf.resize(new_len, 0);
                        }
                    }
                    Err(e) => panic!("zlib-ng compress failed: {:?}", e),
                }
            }
        }

        #[cfg(not(feature = "zlib-ng"))]
        {
            let mut out_pos = 0;
            let mut in_slice = input;
            loop {
                let (status, bytes_in, bytes_out) = compress(
                    compressor,
                    in_slice,
                    &mut compressed_buf[out_pos..],
                    TDEFLFlush::Finish,
                );
                out_pos += bytes_out;

                match status {
                    TDEFLStatus::Done => {
                        compressed_buf.truncate(out_pos);
                        break;
                    }
                    TDEFLStatus::Okay if bytes_in <= in_slice.len() => {
                        in_slice = &in_slice[bytes_in..];
                        if compressed_buf.len().saturating_sub(out_pos) < 4096 {
                            compressed_buf.resize(compressed_buf.len() * 2, 0);
                        }
                    }
                    _ => panic!("miniz_oxide compress failed"),
                }
            }
        }
    }

    /// Quantizes RGBA 32-bit pixels to 16-bit RGB565 equivalent color depth (R:5, G:6, B:5, A:8)
    /// by zeroing lower bits (R & 0xF8, G & 0xFC, B & 0xF8, A & 0xFF).
    /// This preserves 4-byte alignment and constant alpha (0xFF), enabling massive LZ77 match run-lengths
    /// and achieving 50-65% compressed size reduction on video frames without modifying the terminal.
    #[inline]
    pub fn quantize_rgb565(src: &[u8], dst: &mut [u8]) {
        assert_eq!(src.len(), dst.len());
        #[cfg(target_arch = "x86_64")]
        {
            if std::is_x86_feature_detected!("avx2") {
                unsafe {
                    Self::quantize_rgb565_avx2(src, dst);
                    return;
                }
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            unsafe {
                Self::quantize_rgb565_neon(src, dst);
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        Self::quantize_rgb565_scalar(src, dst);
    }

    /// In-place variant of 16-bit RGB565 quantization.
    #[inline]
    pub fn quantize_rgb565_in_place(buf: &mut [u8]) {
        #[cfg(target_arch = "x86_64")]
        {
            if std::is_x86_feature_detected!("avx2") {
                unsafe {
                    Self::quantize_rgb565_avx2_in_place(buf);
                    return;
                }
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            unsafe {
                Self::quantize_rgb565_neon_in_place(buf);
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        Self::quantize_rgb565_scalar_in_place(buf);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn quantize_rgb565_avx2(src: &[u8], dst: &mut [u8]) {
        use std::arch::x86_64::*;
        let mask = _mm256_set1_epi32(0xFFF8_FCF8u32 as i32);
        let len = src.len();
        let chunks = len / 32;
        let src_ptr = src.as_ptr() as *const __m256i;
        let dst_ptr = dst.as_mut_ptr() as *mut __m256i;

        for i in 0..chunks {
            let v = _mm256_loadu_si256(src_ptr.add(i));
            let q = _mm256_and_si256(v, mask);
            _mm256_storeu_si256(dst_ptr.add(i), q);
        }

        let rem_start = chunks * 32;
        Self::quantize_rgb565_scalar(&src[rem_start..], &mut dst[rem_start..]);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn quantize_rgb565_avx2_in_place(buf: &mut [u8]) {
        use std::arch::x86_64::*;
        let mask = _mm256_set1_epi32(0xFFF8_FCF8u32 as i32);
        let len = buf.len();
        let chunks = len / 32;
        let ptr = buf.as_mut_ptr() as *mut __m256i;

        for i in 0..chunks {
            let v = _mm256_loadu_si256(ptr.add(i));
            let q = _mm256_and_si256(v, mask);
            _mm256_storeu_si256(ptr.add(i), q);
        }

        let rem_start = chunks * 32;
        Self::quantize_rgb565_scalar_in_place(&mut buf[rem_start..]);
    }

    #[cfg(target_arch = "aarch64")]
    unsafe fn quantize_rgb565_neon(src: &[u8], dst: &mut [u8]) {
        use std::arch::aarch64::*;
        let mask = vdupq_n_u32(0xFFF8_FCF8);
        let len = src.len();
        let chunks = len / 16;
        let src_ptr = src.as_ptr() as *const uint32x4_t;
        let dst_ptr = dst.as_mut_ptr() as *mut uint32x4_t;

        for i in 0..chunks {
            let v = vld1q_u32(src_ptr.add(i) as *const u32);
            let q = vandq_u32(v, mask);
            vst1q_u32(dst_ptr.add(i) as *mut u32, q);
        }

        let rem_start = chunks * 16;
        Self::quantize_rgb565_scalar(&src[rem_start..], &mut dst[rem_start..]);
    }

    #[cfg(target_arch = "aarch64")]
    unsafe fn quantize_rgb565_neon_in_place(buf: &mut [u8]) {
        use std::arch::aarch64::*;
        let mask = vdupq_n_u32(0xFFF8_FCF8);
        let len = buf.len();
        let chunks = len / 16;
        let ptr = buf.as_mut_ptr() as *mut uint32x4_t;

        for i in 0..chunks {
            let v = vld1q_u32(ptr.add(i) as *const u32);
            let q = vandq_u32(v, mask);
            vst1q_u32(ptr.add(i) as *mut u32, q);
        }

        let rem_start = chunks * 16;
        Self::quantize_rgb565_scalar_in_place(&mut buf[rem_start..]);
    }

    #[inline]
    fn quantize_rgb565_scalar(src: &[u8], dst: &mut [u8]) {
        let mask = 0xFFF8_FCF8_FFF8_FCF8u64;
        let len = src.len();
        let chunks = len / 8;
        let src_u64 = src.as_ptr() as *const u64;
        let dst_u64 = dst.as_mut_ptr() as *mut u64;

        for i in 0..chunks {
            unsafe {
                let v = std::ptr::read_unaligned(src_u64.add(i));
                std::ptr::write_unaligned(dst_u64.add(i), v & mask);
            }
        }

        let rem_start = chunks * 8;
        for i in (rem_start..len).step_by(4) {
            if i + 4 <= len {
                dst[i] = src[i] & 0xF8;
                dst[i + 1] = src[i + 1] & 0xFC;
                dst[i + 2] = src[i + 2] & 0xF8;
                dst[i + 3] = src[i + 3];
            }
        }
    }

    #[inline]
    fn quantize_rgb565_scalar_in_place(buf: &mut [u8]) {
        let mask = 0xFFF8_FCF8_FFF8_FCF8u64;
        let len = buf.len();
        let chunks = len / 8;
        let ptr_u64 = buf.as_mut_ptr() as *mut u64;

        for i in 0..chunks {
            unsafe {
                let v = std::ptr::read_unaligned(ptr_u64.add(i));
                std::ptr::write_unaligned(ptr_u64.add(i), v & mask);
            }
        }

        let rem_start = chunks * 8;
        for i in (rem_start..len).step_by(4) {
            if i + 4 <= len {
                buf[i] &= 0xF8;
                buf[i + 1] &= 0xFC;
                buf[i + 2] &= 0xF8;
            }
        }
    }

    /// Enable or disable partial rectangular overlay placement.
    /// When disabled (default), all damaged frames are transmitted as full-screen base frames,
    /// completely preventing ghosting/duplicate images for moving content (like xeyes, cursor, dragging)
    /// and eliminating terminal emulator crashes caused by overlay lifecycle race conditions.
    pub fn set_enable_partial(&mut self, enable: bool) {
        self.enable_partial = enable;
    }

    pub fn enable_partial(&self) -> bool {
        self.enable_partial
    }

    /// Whether JPEG (f=101) streaming mode is enabled.
    pub fn use_jpeg(&self) -> bool {
        self.use_jpeg
    }

    /// Enable or disable JPEG (f=101) streaming mode.
    pub fn set_use_jpeg(&mut self, enable: bool) {
        self.use_jpeg = enable;
    }

    /// Returns the current JPEG compression quality (1-100).
    pub fn jpeg_quality(&self) -> u8 {
        self.jpeg_encoder.quality()
    }

    /// Set JPEG compression quality (1-100).
    pub fn set_jpeg_quality(&mut self, quality: u8) {
        self.jpeg_encoder.set_quality(quality);
    }

    /// Sets JPEG chroma subsampling mode (`4:2:0`, `4:2:2`, `4:4:4`, or `auto`).
    pub fn set_jpeg_subsampling(&mut self, subsampling: crate::protocol::JpegSubsampling) {
        self.jpeg_encoder.set_subsampling(subsampling);
    }

    /// Gets the current JPEG chroma subsampling mode.
    pub fn jpeg_subsampling(&self) -> crate::protocol::JpegSubsampling {
        self.jpeg_encoder.subsampling()
    }

    /// Returns the maximum screen area percentage (25..=95) eligible for partial overlays.
    pub fn partial_area_pct(&self) -> u8 {
        self.partial_area_pct
    }

    /// Sets the maximum screen area percentage (25..=95) eligible for partial overlays.
    pub fn set_partial_area_pct(&mut self, pct: u8) {
        self.partial_area_pct = pct.clamp(25, 95);
    }

    /// Whether local POSIX shared memory (`t=s`) transfer is enabled.
    pub fn use_shm(&self) -> bool {
        self.use_shm
    }

    /// Enable or disable local POSIX shared memory (`t=s`) transfer.
    pub fn set_use_shm(&mut self, enable: bool) {
        self.use_shm = enable;
    }

    /// Whether uncompressed raw `f=32` transfer (`--no-compress`) is enabled.
    pub fn no_compress(&self) -> bool {
        self.no_compress
    }

    /// Enable or disable uncompressed raw `f=32` transfer.
    pub fn set_no_compress(&mut self, enable: bool) {
        self.no_compress = enable;
    }

    /// Whether placements carry an explicit placement id (`p=1`).
    pub fn placement_id(&self) -> bool {
        self.placement_id
    }

    /// Enable (default) or omit the explicit placement id (`p=1`) on every placement.
    ///
    /// Noctty needs `p=1`: without it each `a=T` adds a new placement instead of replacing the
    /// previous one (ADR-0002). WezTerm needs it omitted: when an image is placed over cells that
    /// already hold another image, WezTerm re-attaches every old image that has a placement id
    /// on top of the cell it cloned (`VecStorage::set_cell`), so each placement doubles the images
    /// under it until the GPU vertex buffer allocation fails. Without `p=`, WezTerm still replaces
    /// the previous placement of the same image id.
    pub fn set_placement_id(&mut self, enable: bool) {
        self.placement_id = enable;
    }

    /// Whether tiled mode is requested.
    pub fn tiled(&self) -> bool {
        self.tiled
    }

    /// Requests tiled mode (off by default), meant for frames with translucent pixels.
    ///
    /// A translucent overlay would blend with the stale base image under it. Tiles never lie over
    /// another image, so only the terminal background shows through. A frame is tiled when it is
    /// sent over the PTY (no SHM, no JPEG), fits the cell grid exactly and needs at most
    /// `MAX_TILES` tiles; any other frame is encoded as without this mode.
    pub fn set_tiled(&mut self, enable: bool) {
        self.tiled = enable;
    }

    /// Sets the tile size in cells (16x4 by default); a change re-sends every tile.
    pub fn set_tile_cells(&mut self, cols: u16, rows: u16) {
        self.tile_cols = cols.max(1);
        self.tile_rows = rows.max(1);
    }

    fn placement_key(&self) -> &'static str {
        if self.placement_id {
            ",p=1"
        } else {
            ""
        }
    }

    /// Returns the effective transfer mode based on active options.
    pub fn transfer_mode(&self) -> KittyTransferMode {
        if self.use_jpeg {
            KittyTransferMode::Jpeg
        } else if self.use_shm {
            KittyTransferMode::Shm
        } else if self.no_compress {
            KittyTransferMode::Uncompressed
        } else {
            KittyTransferMode::Zlib
        }
    }

    fn write_posix_shm(bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() {
            return None;
        }
        let seq = SHM_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("/termway-{}-{}", std::process::id(), seq);
        let c_name = std::ffi::CString::new(name.as_str()).ok()?;
        let fd = unsafe {
            libc::shm_open(
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600,
            )
        };
        if fd < 0 {
            return None;
        }
        if unsafe { libc::ftruncate(fd, bytes.len() as libc::off_t) } != 0 {
            unsafe {
                libc::close(fd);
                libc::shm_unlink(c_name.as_ptr());
            }
            return None;
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                bytes.len(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            unsafe {
                libc::close(fd);
                libc::shm_unlink(c_name.as_ptr());
            }
            return None;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            libc::munmap(ptr, bytes.len());
            libc::close(fd);
        }
        Some(name)
    }

    fn track_shm_name(&mut self, name: String) {
        if self.shm_names.len() >= SHM_RING_CAP {
            if let Some(old) = self.shm_names.pop_front() {
                if let Ok(c_old) = std::ffi::CString::new(old.as_str()) {
                    unsafe {
                        libc::shm_unlink(c_old.as_ptr());
                    }
                }
            }
        }
        self.shm_names.push_back(name);
    }

    #[allow(clippy::too_many_arguments)]
    fn try_emit_shm(
        &mut self,
        pixels: &[u8],
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        image_id: u32,
        z_index: i32,
        output: &mut Vec<u8>,
    ) -> bool {
        let Some(name) = Self::write_posix_shm(pixels) else {
            return false;
        };
        let b64_len = base64::encoded_len(name.len(), true).expect("base64 len overflow");
        output.reserve(96 + b64_len);
        let _ = write!(
            output,
            "\x1b_Ga=T,q=2,i={}{},C=1,f=32,t=s,z={},s={},v={},c={},r={},S={};",
            image_id,
            self.placement_key(),
            z_index,
            width,
            height,
            term_cols,
            term_rows,
            pixels.len(),
        );
        let curr_len = output.len();
        output.resize(curr_len + b64_len, 0);
        BASE64
            .encode_slice(name.as_bytes(), &mut output[curr_len..])
            .expect("encode_slice failed");
        output.extend_from_slice(b"\x1b\\");
        self.track_shm_name(name);
        true
    }

    /// Reset stream state, forcing full-frame transmission on next frame.
    /// The overlays are kept: they are still placed on the terminal and that full frame clears them.
    /// So are the tiles and the base image: the next frame replaces or neutralizes them.
    pub fn reset(&mut self) {
        self.partial_frames_count = 0;
        self.has_full_frame = false;
        self.last_width = 0;
        self.last_height = 0;
        self.tile_geometry = None;
    }

    /// The tile grid of a frame, or `None` when the frame cannot be tiled (see `set_tiled`).
    fn tile_geometry_for(
        &self,
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        cw: u16,
        ch: u16,
    ) -> Option<TileGeometry> {
        // Unaligned, the terminal scales the image to the grid: each tile would be scaled alone.
        let aligned =
            width == term_cols as u32 * cw as u32 && height == term_rows as u32 * ch as u32;
        if !self.tiled || self.use_jpeg || self.use_shm || width == 0 || height == 0 || !aligned {
            return None;
        }
        let geometry = TileGeometry {
            width,
            height,
            term_cols,
            term_rows,
            cw,
            ch,
            tile_cols: self.tile_cols,
            tile_rows: self.tile_rows,
        };
        (geometry.count() <= MAX_TILES).then_some(geometry)
    }

    /// Encodes a frame as tiles: every tile without `damage` or after a geometry change, else the
    /// tiles the damage touches. Returns whether only part of the tiles was sent.
    fn encode_tiles_into(
        &mut self,
        rgba: &[u8],
        geometry: TileGeometry,
        damage: Option<&[DamageRect]>,
        output: &mut Vec<u8>,
    ) -> bool {
        let TileGeometry {
            width,
            height,
            term_cols,
            term_rows,
            tile_cols,
            tile_rows,
            ..
        } = geometry;
        let (cw, ch) = (geometry.cw as u32, geometry.ch as u32);
        let tiles_x = geometry.tiles_x();
        let count = geometry.count();

        // `None` sends every tile; otherwise the tiles marked in `dirty`.
        let rects = damage.filter(|_| self.tile_geometry == Some(geometry));
        let mut dirty = [0u64; TILE_WORDS];
        for r in rects.unwrap_or_default() {
            if r.width == 0 || r.height == 0 || r.x >= width || r.y >= height {
                continue;
            }
            let x1 = r.x.saturating_add(r.width).min(width) - 1;
            let y1 = r.y.saturating_add(r.height).min(height) - 1;
            let tx0 = (r.x / cw) as usize / tile_cols as usize;
            let tx1 = (x1 / cw) as usize / tile_cols as usize;
            let ty0 = (r.y / ch) as usize / tile_rows as usize;
            let ty1 = (y1 / ch) as usize / tile_rows as usize;
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    let n = ty * tiles_x + tx;
                    dirty[n / 64] |= 1 << (n % 64);
                }
            }
        }

        output.clear();
        let mut sent = 0;
        for n in 0..count {
            if rects.is_some() && dirty[n / 64] & (1 << (n % 64)) == 0 {
                continue;
            }
            let c0 = (n % tiles_x) as u16 * tile_cols;
            let r0 = (n / tiles_x) as u16 * tile_rows;
            let cols = tile_cols.min(term_cols - c0);
            let rows = tile_rows.min(term_rows - r0);
            self.encode_subimage_at_z(
                rgba,
                width,
                c0 as u32 * cw,
                r0 as u32 * ch,
                cols as u32 * cw,
                rows as u32 * ch,
                c0 + 1,
                r0 + 1,
                cols,
                rows,
                IMAGE_ID_TILE_BASE + n as u32,
                Z_CANVAS,
                output,
            );
            sent += 1;
        }

        // What the new tiles do not replace goes after them, so no hole shows mid-stream: the
        // tiles left out of a smaller grid, and the base image and overlays of a full frame.
        for n in count..self.tiles_placed {
            self.write_transparent_overlay(IMAGE_ID_TILE_BASE + n as u32, output);
        }
        if self.canvas_placed {
            self.write_transparent_overlay(IMAGE_ID_CANVAS, output);
        }
        for k in 0..MAX_OVERLAYS {
            if self.overlays[k].is_some() {
                self.write_transparent_overlay(IMAGE_ID_SUBIMAGE + k as u32, output);
            }
        }
        self.tiles_placed = count;
        self.tile_geometry = Some(geometry);
        self.canvas_placed = false;
        self.has_full_frame = false;
        self.overlays = [None; MAX_OVERLAYS];
        sent > 0 && sent < count
    }

    /// Encodes a frame into Kitty escape sequence using up to `MAX_OVERLAYS` disjoint partial
    /// overlays if they cover little enough (<= 75% screen area) and the re-sent ones are
    /// un-inflated, or full-frame otherwise.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_frame_into(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        cell_width_px: u16,
        cell_height_px: u16,
        damage: Option<&[DamageRect]>,
        needs_clear: bool,
        output: &mut Vec<u8>,
    ) -> bool {
        let total_area = (width as u64) * (height as u64);

        if needs_clear {
            self.reset();
        }

        // If explicitly no damage (empty damage list) and not forced clear, skip encoding
        if !needs_clear && damage.is_some_and(|d| d.is_empty()) {
            output.clear();
            return false;
        }

        if let Some(geometry) = self.tile_geometry_for(
            width,
            height,
            term_cols,
            term_rows,
            cell_width_px,
            cell_height_px,
        ) {
            return self.encode_tiles_into(rgba, geometry, damage, output);
        }

        let can_partial = self.enable_partial
            && !needs_clear
            && self.has_full_frame
            && self.last_width == width
            && self.last_height == height
            && cell_width_px > 0
            && cell_height_px > 0
            && damage.is_some_and(|d| !d.is_empty());

        if can_partial {
            let rects = damage.unwrap();
            let cw = cell_width_px as u32;
            let ch = cell_height_px as u32;

            // Invariant for Zero Ghosting: the base image under any cell an overlay ever covered is
            // stale, so every such cell stays covered by some overlay until the next rebase (see
            // `merge_damage`). Untouched overlays are not re-sent.
            // JPEG mode keeps a single cumulative overlay.
            let max_overlays = if self.use_jpeg { 1 } else { MAX_OVERLAYS };
            let had_overlays = self.overlays.iter().any(Option::is_some);
            let mut overlays = self.overlays;
            let dirty = merge_damage(
                &mut overlays,
                rects,
                max_overlays,
                cw,
                ch,
                term_cols,
                term_rows,
            );
            // The same damage merged with no overlay: what it costs right after a rebase.
            let mut fresh = [None; MAX_OVERLAYS];
            merge_damage(
                &mut fresh,
                rects,
                max_overlays,
                cw,
                ch,
                term_cols,
                term_rows,
            );

            let area = |o: &CellRect| {
                let (_, _, w, h) = o.px(cw, ch, width, height);
                (w as u64) * (h as u64)
            };
            let mut covered_area = 0u64;
            let mut sent_area = 0u64;
            for (k, o) in overlays.iter().enumerate() {
                if let Some(o) = o {
                    covered_area += area(o);
                    if dirty & (1 << k) != 0 {
                        sent_area += area(o);
                    }
                }
            }
            let fresh_area: u64 = fresh.iter().flatten().map(area).sum();

            // Inflated: the overlays the damage grew into cost far more than the same damage would
            // after a rebase. Comparing with the bare damage area would judge a damage that is
            // sparse by itself (an L of rects, more regions than overlays) inflated every frame.
            let is_area_ok = covered_area > 0
                && covered_area * 100 <= total_area * (self.partial_area_pct as u64);
            let is_sparse_inflated = had_overlays
                && sent_area > fresh_area * 2
                && (sent_area.saturating_sub(fresh_area) * 100) > (total_area * 12);

            if is_area_ok && !is_sparse_inflated {
                output.clear();
                for (k, o) in overlays.iter().enumerate() {
                    if dirty & (1 << k) == 0 {
                        continue;
                    }
                    let o = o.unwrap();
                    let (x, y, w, h) = o.px(cw, ch, width, height);
                    self.encode_subimage_into(
                        rgba,
                        width,
                        x,
                        y,
                        w,
                        h,
                        o.c0 + 1,
                        o.r0 + 1,
                        o.c1 - o.c0,
                        o.r1 - o.r0,
                        IMAGE_ID_SUBIMAGE + k as u32,
                        output,
                    );
                }
                // Overlays absorbed by another one: the absorbing overlay contains them, so they
                // can go after it has been placed. Their slots were not reused in this frame
                // (`merge_damage`), so no id is re-placed elsewhere before its absorber.
                for (k, (prev, next)) in self.overlays.iter().zip(overlays.iter()).enumerate() {
                    if prev.is_some() && next.is_none() {
                        self.write_transparent_overlay(IMAGE_ID_SUBIMAGE + k as u32, output);
                    }
                }
                self.overlays = overlays;
                self.partial_frames_count += 1;
                return true;
            }
        }

        // Full-frame rebase: clear every overlay placement and update base canvas (i=1, p=1)
        let stale_overlays = slot_mask(&self.overlays);
        self.partial_frames_count = 0;
        self.has_full_frame = true;
        self.overlays = [None; MAX_OVERLAYS];
        self.last_width = width;
        self.last_height = height;
        self.encode_fullscreen_frame_into_with_cleanup(
            rgba,
            width,
            height,
            term_cols,
            term_rows,
            IMAGE_ID_CANVAS,
            stale_overlays,
            output,
        );
        false
    }

    /// Overwrites an overlay with an invisible 1x1 transparent dummy pixel.
    /// Never issue a=d (image delete) because it triggers a Use-After-Free race condition
    /// in Ghostty/Noctty's multi-threaded GPU renderer.
    fn write_transparent_overlay(&self, image_id: u32, output: &mut Vec<u8>) {
        let _ = write!(
            output,
            "\x1b[1;1H\x1b_Ga=T,q=2,i={}{},C=1,f=32,s=1,v=1,c=1,r=1;AAAAAA==\x1b\\",
            image_id,
            self.placement_key()
        );
    }

    /// Compresses and encodes an RGBA sub-rectangle into Kitty protocol chunked escape sequences
    /// appended to `output`, as image `image_id` placed at character grid cell (col, row) without
    /// moving cursor.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_subimage_into(
        &mut self,
        full_rgba: &[u8],
        full_width: u32,
        rect_x: u32,
        rect_y: u32,
        rect_w: u32,
        rect_h: u32,
        col: u16,
        row: u16,
        cell_cols: u16,
        cell_rows: u16,
        image_id: u32,
        output: &mut Vec<u8>,
    ) {
        self.encode_subimage_at_z(
            full_rgba, full_width, rect_x, rect_y, rect_w, rect_h, col, row, cell_cols, cell_rows,
            image_id, Z_OVERLAY, output,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_subimage_at_z(
        &mut self,
        full_rgba: &[u8],
        full_width: u32,
        rect_x: u32,
        rect_y: u32,
        rect_w: u32,
        rect_h: u32,
        col: u16,
        row: u16,
        cell_cols: u16,
        cell_rows: u16,
        image_id: u32,
        z_index: i32,
        output: &mut Vec<u8>,
    ) {
        if !self.use_jpeg && self.use_shm {
            let stride = (full_width * 4) as usize;
            let row_bytes = (rect_w * 4) as usize;
            let sub_len = row_bytes * (rect_h as usize);
            self.sub_image_buf.clear();
            if self.sub_image_buf.capacity() < sub_len {
                self.sub_image_buf
                    .reserve(sub_len - self.sub_image_buf.capacity());
            }
            self.sub_image_buf.resize(sub_len, 0);
            for y in 0..rect_h {
                let src_y = (rect_y + y) as usize;
                let src_start = src_y * stride + (rect_x * 4) as usize;
                let src_end = src_start + row_bytes;
                let dst_start = (y as usize) * row_bytes;
                if src_end <= full_rgba.len() {
                    self.sub_image_buf[dst_start..dst_start + row_bytes]
                        .copy_from_slice(&full_rgba[src_start..src_end]);
                } else if src_start < full_rgba.len() {
                    let avail = full_rgba.len() - src_start;
                    self.sub_image_buf[dst_start..dst_start + avail]
                        .copy_from_slice(&full_rgba[src_start..]);
                }
            }
            let pos_start = output.len();
            let _ = write!(output, "\x1b[{};{}H", row, col);
            let shm_slice = std::mem::take(&mut self.sub_image_buf);
            let emitted = self.try_emit_shm(
                &shm_slice, rect_w, rect_h, cell_cols, cell_rows, image_id, z_index, output,
            );
            self.sub_image_buf = shm_slice;
            if emitted {
                return;
            }
            output.truncate(pos_start);
        }

        let use_raw_f32 = !self.use_jpeg && self.no_compress;
        let payload_len = if self.use_jpeg {
            self.jpeg_encoder.encode_subimage_into(
                full_rgba,
                full_width,
                rect_x,
                rect_y,
                rect_w,
                rect_h,
                &mut self.compressed_buf,
            );
            self.compressed_buf.len()
        } else {
            let stride = (full_width * 4) as usize;
            let row_bytes = (rect_w * 4) as usize;
            let sub_len = row_bytes * (rect_h as usize);

            self.sub_image_buf.clear();
            if self.sub_image_buf.capacity() < sub_len {
                self.sub_image_buf
                    .reserve(sub_len - self.sub_image_buf.capacity());
            }
            self.sub_image_buf.resize(sub_len, 0);

            for y in 0..rect_h {
                let src_y = (rect_y + y) as usize;
                let src_start = src_y * stride + (rect_x * 4) as usize;
                let src_end = src_start + row_bytes;
                let dst_start = (y as usize) * row_bytes;
                let dst_end = dst_start + row_bytes;
                if src_end <= full_rgba.len() {
                    if use_raw_f32 {
                        self.sub_image_buf[dst_start..dst_end]
                            .copy_from_slice(&full_rgba[src_start..src_end]);
                    } else {
                        Self::quantize_rgb565(
                            &full_rgba[src_start..src_end],
                            &mut self.sub_image_buf[dst_start..dst_end],
                        );
                    }
                } else if src_start < full_rgba.len() {
                    let avail = full_rgba.len() - src_start;
                    if use_raw_f32 {
                        self.sub_image_buf[dst_start..dst_start + avail]
                            .copy_from_slice(&full_rgba[src_start..]);
                    } else {
                        Self::quantize_rgb565(
                            &full_rgba[src_start..],
                            &mut self.sub_image_buf[dst_start..dst_start + avail],
                        );
                    }
                }
            }

            if use_raw_f32 {
                self.sub_image_buf.len()
            } else {
                // 1. Zero-allocation RFC 1950 zlib compression (level 1)
                Self::compress_raw(
                    &mut self.compressor,
                    &mut self.compressed_buf,
                    &self.sub_image_buf,
                );
                self.compressed_buf.len()
            }
        };
        let payload_bytes: &[u8] = if use_raw_f32 {
            &self.sub_image_buf
        } else {
            &self.compressed_buf
        };

        // 2. Direct streaming Base64 encoding into Kitty chunk packets
        let est_capacity = (payload_len * 4 / 3) + (payload_len / 3072 + 1) * 64 + 64;
        output.reserve(est_capacity);

        let _ = write!(output, "\x1b[{};{}H", row, col);

        let chunk_raw_size = 3072;
        let total_raw = payload_bytes.len();
        let p_key = self.placement_key();
        let mut offset = 0;
        let mut first = true;

        while offset < total_raw {
            let next_offset = std::cmp::min(offset + chunk_raw_size, total_raw);
            let raw_chunk = &payload_bytes[offset..next_offset];
            let is_last = next_offset >= total_raw;
            let m_flag = if is_last { 0 } else { 1 };

            if first {
                if self.use_jpeg {
                    let _ = write!(
                        output,
                        "\x1b_Ga=T,q=2,i={}{},C=1,f=101,z={},s={},v={},c={},r={},m={};",
                        image_id, p_key, z_index, rect_w, rect_h, cell_cols, cell_rows, m_flag
                    );
                } else if use_raw_f32 {
                    let _ = write!(
                        output,
                        "\x1b_Ga=T,q=2,i={}{},C=1,f=32,z={},s={},v={},c={},r={},m={};",
                        image_id, p_key, z_index, rect_w, rect_h, cell_cols, cell_rows, m_flag
                    );
                } else {
                    let _ = write!(
                        output,
                        "\x1b_Ga=T,q=2,i={}{},C=1,f=32,o=z,z={},s={},v={},c={},r={},m={};",
                        image_id, p_key, z_index, rect_w, rect_h, cell_cols, cell_rows, m_flag
                    );
                }
                first = false;
            } else if m_flag == 1 {
                output.extend_from_slice(b"\x1b_Gm=1;");
            } else {
                output.extend_from_slice(b"\x1b_Gm=0;");
            }

            let curr_len = output.len();
            let b64_len = base64::encoded_len(raw_chunk.len(), true).expect("base64 len overflow");
            output.resize(curr_len + b64_len, 0);
            BASE64
                .encode_slice(raw_chunk, &mut output[curr_len..])
                .expect("encode_slice failed");
            output.extend_from_slice(b"\x1b\\");

            offset = next_offset;
        }
    }

    /// Compresses and encodes an RGBA full-screen buffer into Kitty protocol chunked escape sequences.
    /// Reuses internal compression state and output capacity with zero heap reallocations.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_fullscreen_frame_into(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        image_id: u32,
        output: &mut Vec<u8>,
    ) {
        self.encode_fullscreen_frame_into_with_cleanup(
            rgba, width, height, term_cols, term_rows, image_id, 0, output,
        );
    }

    /// Fullscreen encoding followed by the cleanup of the overlays in `stale_overlays`
    /// (bit `k` is image id `IMAGE_ID_SUBIMAGE + k`).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_fullscreen_frame_into_with_cleanup(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        image_id: u32,
        stale_overlays: u8,
        output: &mut Vec<u8>,
    ) {
        if !self.use_jpeg && self.use_shm {
            output.clear();
            let extra = stale_overlays.count_ones() as usize * 80;
            output.reserve(256 + extra);
            output.extend_from_slice(b"\x1b[H");
            if self.try_emit_shm(
                rgba,
                width,
                height,
                term_cols,
                term_rows,
                image_id,
                -2147483648,
                output,
            ) {
                for k in 0..MAX_OVERLAYS {
                    if stale_overlays & (1 << k) != 0 {
                        self.write_transparent_overlay(IMAGE_ID_SUBIMAGE + k as u32, output);
                    }
                }
                self.base_image_sent(image_id, output);
                return;
            }
        }

        let use_raw_f32 = !self.use_jpeg && self.no_compress;
        let out_pos = if self.use_jpeg {
            self.jpeg_encoder.encode_subimage_into(
                rgba,
                width,
                0,
                0,
                width,
                height,
                &mut self.compressed_buf,
            );
            self.compressed_buf.len()
        } else if use_raw_f32 {
            rgba.len()
        } else {
            // 1. Zero-allocation 16-bit color (RGB565 equivalent) masking to maximize zlib LZ77 compression
            self.quantized_buf.clear();
            if self.quantized_buf.capacity() < rgba.len() {
                self.quantized_buf
                    .reserve(rgba.len() - self.quantized_buf.capacity());
            }
            self.quantized_buf.resize(rgba.len(), 0);
            Self::quantize_rgb565(rgba, &mut self.quantized_buf);

            // 2. Zero-allocation RFC 1950 zlib compression (level 1)
            Self::compress_raw(
                &mut self.compressor,
                &mut self.compressed_buf,
                &self.quantized_buf,
            );
            self.compressed_buf.len()
        };

        let payload_bytes: &[u8] = if use_raw_f32 {
            rgba
        } else {
            &self.compressed_buf
        };

        // 3. Direct streaming Base64 encoding into Kitty chunk packets (no intermediate string)
        output.clear();
        let extra = stale_overlays.count_ones() as usize * 80;
        let est_capacity = (out_pos * 4 / 3) + (out_pos / 3072 + 1) * 64 + 64 + extra;
        if output.capacity() < est_capacity {
            output.reserve(est_capacity - output.capacity());
        }

        output.extend_from_slice(b"\x1b[H");

        let chunk_raw_size = 3072;
        let total_raw = payload_bytes.len();
        let p_key = self.placement_key();
        let mut offset = 0;
        let mut first = true;

        while offset < total_raw {
            let next_offset = std::cmp::min(offset + chunk_raw_size, total_raw);
            let raw_chunk = &payload_bytes[offset..next_offset];
            let is_last = next_offset >= total_raw;
            let m_flag = if is_last { 0 } else { 1 };

            if first {
                if self.use_jpeg {
                    let _ = write!(
                        output,
                        "\x1b_Ga=T,q=2,i={}{},C=1,f=101,z=-2147483648,s={},v={},c={},r={},m={};",
                        image_id, p_key, width, height, term_cols, term_rows, m_flag
                    );
                } else if use_raw_f32 {
                    let _ = write!(
                        output,
                        "\x1b_Ga=T,q=2,i={}{},C=1,f=32,z=-2147483648,s={},v={},c={},r={},m={};",
                        image_id, p_key, width, height, term_cols, term_rows, m_flag
                    );
                } else {
                    let _ = write!(
                        output,
                        "\x1b_Ga=T,q=2,i={}{},C=1,f=32,o=z,z=-2147483648,s={},v={},c={},r={},m={};",
                        image_id, p_key, width, height, term_cols, term_rows, m_flag
                    );
                }
                first = false;
            } else if m_flag == 1 {
                output.extend_from_slice(b"\x1b_Gm=1;");
            } else {
                output.extend_from_slice(b"\x1b_Gm=0;");
            }

            let curr_len = output.len();
            let b64_len = base64::encoded_len(raw_chunk.len(), true).expect("base64 len overflow");
            output.resize(curr_len + b64_len, 0);
            BASE64
                .encode_slice(raw_chunk, &mut output[curr_len..])
                .expect("encode_slice failed");
            output.extend_from_slice(b"\x1b\\");

            offset = next_offset;
        }

        // After the new base, so the stale base never shows where the overlays were.
        for k in 0..MAX_OVERLAYS {
            if stale_overlays & (1 << k) != 0 {
                self.write_transparent_overlay(IMAGE_ID_SUBIMAGE + k as u32, output);
            }
        }
        self.base_image_sent(image_id, output);
    }

    /// Records a full frame sent as the base image, whichever call sent it, and neutralizes the
    /// tiles a frame that left tiled mode would leave over it.
    fn base_image_sent(&mut self, image_id: u32, output: &mut Vec<u8>) {
        if image_id != IMAGE_ID_CANVAS {
            return;
        }
        self.canvas_placed = true;
        for n in 0..self.tiles_placed {
            self.write_transparent_overlay(IMAGE_ID_TILE_BASE + n as u32, output);
        }
        self.tiles_placed = 0;
        self.tile_geometry = None;
    }
}

impl Drop for KittyStreamEncoder {
    fn drop(&mut self) {
        for name in self.shm_names.drain(..) {
            if let Ok(c_name) = std::ffi::CString::new(name.as_str()) {
                unsafe {
                    libc::shm_unlink(c_name.as_ptr());
                }
            }
        }
    }
}

thread_local! {
    static THREAD_KITTY_STREAM: std::cell::RefCell<KittyStreamEncoder> = std::cell::RefCell::new(KittyStreamEncoder::new());
}

impl KittyEncoder {
    /// Escape sequence to delete all placed images on screen
    pub fn clear_all_images() -> &'static str {
        "\x1b_Ga=d,d=a,q=2\x1b\\"
    }

    /// Encode a full-screen frame buffer to Kitty Graphics Protocol.
    /// Uses image ID and C=1 to suppress cursor movement and prevent screen scrolling.
    /// Prepends cursor home sequence `\x1b[H` so the frame aligns cleanly to the terminal viewport.
    pub fn encode_fullscreen_frame(
        rgba: &[u8],
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        image_id: u32,
    ) -> String {
        let mut output = Vec::new();
        THREAD_KITTY_STREAM.with(|stream| {
            stream.borrow_mut().encode_fullscreen_frame_into(
                rgba,
                width,
                height,
                term_cols,
                term_rows,
                image_id,
                &mut output,
            );
        });
        unsafe { String::from_utf8_unchecked(output) }
    }

    /// Encode a frame with automatic partial rectangular placement or full-screen fallback.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_frame(
        rgba: &[u8],
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        cell_width_px: u16,
        cell_height_px: u16,
        damage: Option<&[DamageRect]>,
        needs_clear: bool,
    ) -> String {
        let mut output = Vec::new();
        THREAD_KITTY_STREAM.with(|stream| {
            stream.borrow_mut().encode_frame_into(
                rgba,
                width,
                height,
                term_cols,
                term_rows,
                cell_width_px,
                cell_height_px,
                damage,
                needs_clear,
                &mut output,
            );
        });
        unsafe { String::from_utf8_unchecked(output) }
    }

    /// Optimized zero-allocation version reusing preallocated base64 and output string buffers.
    /// Uses RFC 1950 zlib compression (`o=z`) at compression level 1 to drastically reduce
    /// terminal PTY bandwidth and escape sequence parsing overhead.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_fullscreen_frame_into(
        rgba: &[u8],
        width: u32,
        height: u32,
        term_cols: u16,
        term_rows: u16,
        image_id: u32,
        _b64_buf: &mut String,
        output: &mut String,
    ) {
        THREAD_KITTY_STREAM.with(|stream| {
            let mut byte_buf = std::mem::take(output).into_bytes();
            stream.borrow_mut().encode_fullscreen_frame_into(
                rgba,
                width,
                height,
                term_cols,
                term_rows,
                image_id,
                &mut byte_buf,
            );
            *output = unsafe { String::from_utf8_unchecked(byte_buf) };
        });
    }

    /// Encode RGBA pixel data to Kitty Graphics Protocol escape sequence chunks.
    pub fn encode_rgba_image(
        rgba: &[u8],
        width: u32,
        height: u32,
        dst_col: Option<u16>,
        dst_row: Option<u16>,
    ) -> String {
        let b64_data = BASE64.encode(rgba);
        Self::format_chunks(&b64_data, width, height, dst_col, dst_row, None, None)
    }

    /// Encode a sub-rectangle of an RGBA image (dirty/damage region).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_rgba_subimage(
        full_rgba: &[u8],
        full_width: u32,
        _full_height: u32,
        rect_x: u32,
        rect_y: u32,
        rect_w: u32,
        rect_h: u32,
        dst_col: Option<u16>,
        dst_row: Option<u16>,
    ) -> String {
        let mut sub_rgba = Vec::with_capacity((rect_w * rect_h * 4) as usize);
        let stride = (full_width * 4) as usize;
        let row_bytes = (rect_w * 4) as usize;

        for y in 0..rect_h {
            let src_y = (rect_y + y) as usize;
            let src_start = src_y * stride + (rect_x * 4) as usize;
            let src_end = src_start + row_bytes;
            if src_end <= full_rgba.len() {
                sub_rgba.extend_from_slice(&full_rgba[src_start..src_end]);
            }
        }

        let b64_data = BASE64.encode(&sub_rgba);
        Self::format_chunks(&b64_data, rect_w, rect_h, dst_col, dst_row, None, None)
    }

    fn format_chunks(
        b64_data: &str,
        width: u32,
        height: u32,
        dst_col: Option<u16>,
        dst_row: Option<u16>,
        cell_cols: Option<u16>,
        cell_rows: Option<u16>,
    ) -> String {
        let chunk_size = 4096;
        let total_len = b64_data.len();
        let mut output = String::with_capacity(total_len + 256);

        let mut offset = 0;
        let mut first = true;

        if total_len == 0 {
            return output;
        }

        while offset < total_len {
            let next_offset = std::cmp::min(offset + chunk_size, total_len);
            let chunk = &b64_data[offset..next_offset];
            let is_last = next_offset >= total_len;
            let m_flag = if is_last { 0 } else { 1 };

            if first {
                output.push_str("\x1b_Ga=T,q=2,f=32");
                output.push_str(&format!(",s={},v={}", width, height));

                if let Some(c) = cell_cols {
                    output.push_str(&format!(",c={}", c));
                }
                if let Some(r) = cell_rows {
                    output.push_str(&format!(",r={}", r));
                }
                if let (Some(col), Some(row)) = (dst_col, dst_row) {
                    output.push_str(&format!(",X={},Y={}", col, row));
                }
                output.push_str(&format!(",m={};", m_flag));
                first = false;
            } else {
                output.push_str(&format!("\x1b_Gm={};", m_flag));
            }

            output.push_str(chunk);
            output.push_str("\x1b\\");

            offset = next_offset;
        }

        output
    }
}
