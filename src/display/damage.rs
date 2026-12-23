/// A dirty bounding rectangle to be redrawn
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Side in pixels of the tiles shared by [`TileSet`] and the compositor's [`DamageTracker`].
pub const TILE_SIZE: u32 = 32;

/// The part of the screen that a frame redraws, as a set of [`TILE_SIZE`] tiles.
/// Its rectangles never overlap, and its storage is reused across frames.
pub struct TileSet {
    width: u32,
    height: u32,
    tiles_x: u32,
    tiles: Vec<bool>,
}

impl TileSet {
    /// Empty set for a screen of `width` x `height` pixels.
    pub fn new(width: u32, height: u32) -> Self {
        let tiles_x = width.div_ceil(TILE_SIZE);
        let tiles_y = height.div_ceil(TILE_SIZE);
        Self {
            width,
            height,
            tiles_x,
            tiles: vec![false; (tiles_x * tiles_y) as usize],
        }
    }

    pub fn clear(&mut self) {
        self.tiles.fill(false);
    }

    pub fn fill(&mut self) {
        self.tiles.fill(true);
    }

    pub fn is_empty(&self) -> bool {
        !self.tiles.contains(&true)
    }

    pub fn contains(&self, tile_x: u32, tile_y: u32) -> bool {
        self.tiles[(tile_y * self.tiles_x + tile_x) as usize]
    }

    /// Adds the tiles touched by a rectangle, which may lie partly or fully off the screen.
    pub fn insert(&mut self, x: i32, y: i32, width: i32, height: i32) {
        let x1 = x.saturating_add(width).min(self.width as i32);
        let y1 = y.saturating_add(height).min(self.height as i32);
        let (x0, y0) = (x.max(0), y.max(0));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let tile = |px: i32| px as usize / TILE_SIZE as usize;
        for row in self
            .tiles
            .chunks_exact_mut(self.tiles_x as usize)
            .take(tile(y1 - 1) + 1)
            .skip(tile(y0))
        {
            row[tile(x0)..=tile(x1 - 1)].fill(true);
        }
    }

    /// Replaces `rects` with disjoint rectangles that cover the set, clipped to the screen.
    pub fn rects_into(&self, rects: &mut Vec<DamageRect>) {
        rects.clear();
        for (row, y) in self
            .tiles
            .chunks_exact(self.tiles_x.max(1) as usize)
            .zip((0..self.height).step_by(TILE_SIZE as usize))
        {
            let height = TILE_SIZE.min(self.height - y);
            let mut tx = 0;
            for run in row.chunk_by(|a, b| a == b) {
                let x = tx * TILE_SIZE;
                tx += run.len() as u32;
                if !run[0] {
                    continue;
                }
                let width = (tx * TILE_SIZE).min(self.width) - x;
                match rects
                    .iter_mut()
                    .find(|r| r.x == x && r.width == width && r.y + r.height == y)
                {
                    Some(above) => above.height += height,
                    None => rects.push(DamageRect {
                        x,
                        y,
                        width,
                        height,
                    }),
                }
            }
        }
    }
}

/// Tile-based damage tracker for screen updates.
/// Divides the screen into small tiles (e.g. 32x32) and computes fast hashes
/// to detect which tiles have changed between consecutive frames.
pub struct DamageTracker {
    width: u32,
    height: u32,
    tile_size: u32,
    tiles_x: u32,
    tiles_y: u32,
    prev_tile_hashes: Vec<u64>,
}

impl DamageTracker {
    pub fn new(width: u32, height: u32, tile_size: u32) -> Self {
        let tile_size = tile_size.max(8);
        let tiles_x = width.div_ceil(tile_size);
        let tiles_y = height.div_ceil(tile_size);
        let num_tiles = (tiles_x * tiles_y) as usize;

        Self {
            width,
            height,
            tile_size,
            tiles_x,
            tiles_y,
            prev_tile_hashes: vec![0; num_tiles],
        }
    }

    /// Fast 64-bit block hash using 8-byte word folding (with tail handling)
    #[inline(always)]
    pub fn fnv1a_hash(data: &[u8]) -> u64 {
        Self::hash_row_words(0xcbf29ce484222325u64, data)
    }

    #[inline(always)]
    fn hash_row_words(mut hash: u64, row: &[u8]) -> u64 {
        const PRIME: u64 = 0x100000001b3u64;
        const MASK64: u64 = 0xFFF8_FCF8_FFF8_FCF8u64;
        let (chunks, remainder) = row.as_chunks::<8>();
        for &chunk in chunks {
            let word = u64::from_le_bytes(chunk) & MASK64;
            hash = (hash ^ word).wrapping_mul(PRIME);
        }
        for (i, &byte) in remainder.iter().enumerate() {
            let m = match i % 4 {
                0 => 0xF8,
                1 => 0xFC,
                2 => 0xF8,
                _ => 0xFF,
            };
            hash = (hash ^ ((byte & m) as u64)).wrapping_mul(PRIME);
        }
        hash
    }

    /// AVX2 SIMD accelerated tile hash for 32-pixel wide rows (128 bytes per row)
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn hash_tile_avx2(
        rgba_data: &[u8],
        stride: usize,
        rect_x: usize,
        rect_y: usize,
        rect_w: usize,
        rect_h: usize,
    ) -> u64 {
        use std::arch::x86_64::*;
        let mask = _mm256_set1_epi32(0xFFF8_FCF8u32 as i32);
        let mut acc0 = _mm256_set1_epi64x(0x517cc1b727220a95u64 as i64);
        let mut acc1 = _mm256_set1_epi64x(0x9e3779b97f4a7c15u64 as i64);
        let row_bytes = rect_w * 4;
        let base_ptr = rgba_data.as_ptr();

        for y in 0..rect_h {
            let row_start = (rect_y + y) * stride + rect_x * 4;
            let mut ptr = base_ptr.add(row_start);
            let mut rem = row_bytes;

            // Mix row index y into accumulators to break symmetric row pattern collisions
            let y_mix = _mm256_set1_epi64x((y as u64).wrapping_mul(0x9e3779b97f4a7c15u64) as i64);
            acc0 = _mm256_xor_si256(acc0, y_mix);

            while rem >= 64 {
                let v0 = _mm256_and_si256(_mm256_loadu_si256(ptr as *const __m256i), mask);
                let v1 = _mm256_and_si256(_mm256_loadu_si256(ptr.add(32) as *const __m256i), mask);
                acc0 = _mm256_xor_si256(acc0, v0);
                acc0 = _mm256_add_epi64(_mm256_slli_epi64(acc0, 13), _mm256_srli_epi64(acc0, 51));
                acc0 = _mm256_add_epi64(acc0, v1);

                acc1 = _mm256_xor_si256(acc1, v1);
                acc1 = _mm256_add_epi64(_mm256_slli_epi64(acc1, 17), _mm256_srli_epi64(acc1, 47));
                acc1 = _mm256_add_epi64(acc1, v0);

                ptr = ptr.add(64);
                rem -= 64;
            }
            while rem >= 32 {
                let v0 = _mm256_and_si256(_mm256_loadu_si256(ptr as *const __m256i), mask);
                acc0 = _mm256_xor_si256(acc0, v0);
                acc0 = _mm256_add_epi64(_mm256_slli_epi64(acc0, 13), _mm256_srli_epi64(acc0, 51));
                ptr = ptr.add(32);
                rem -= 32;
            }
            if rem > 0 {
                let tail_slice = std::slice::from_raw_parts(ptr, rem);
                let tail_h = Self::hash_row_words(0xcbf29ce484222325u64, tail_slice);
                acc1 = _mm256_xor_si256(acc1, _mm256_set1_epi64x(tail_h as i64));
            }
        }

        let combined = _mm256_xor_si256(acc0, acc1);
        let mut lanes = [0u64; 4];
        _mm256_storeu_si256(lanes.as_mut_ptr() as *mut __m256i, combined);
        let mut h = 0xcbf29ce484222325u64;
        for &lane in &lanes {
            h = (h ^ lane).wrapping_mul(0x100000001b3u64);
        }
        if h == 0 {
            1
        } else {
            h
        }
    }

    /// ARM NEON SIMD accelerated tile hash for 64-bit lane accumulation
    #[cfg(target_arch = "aarch64")]
    unsafe fn hash_tile_neon(
        rgba_data: &[u8],
        stride: usize,
        rect_x: usize,
        rect_y: usize,
        rect_w: usize,
        rect_h: usize,
    ) -> u64 {
        use std::arch::aarch64::*;
        let mask = vdupq_n_u32(0xFFF8_FCF8);
        let mut acc0 = vdupq_n_u64(0x517cc1b727220a95u64);
        let mut acc1 = vdupq_n_u64(0x9e3779b97f4a7c15u64);
        let row_bytes = rect_w * 4;
        let base_ptr = rgba_data.as_ptr();

        for y in 0..rect_h {
            let row_start = (rect_y + y) * stride + rect_x * 4;
            let mut ptr = base_ptr.add(row_start);
            let mut rem = row_bytes;

            // Mix row index y into accumulators to break symmetric row pattern collisions
            let y_mix = vdupq_n_u64((y as u64).wrapping_mul(0x9e3779b97f4a7c15u64));
            acc0 = veorq_u64(acc0, y_mix);

            while rem >= 64 {
                let v0 = vandq_u32(vld1q_u32(ptr as *const u32), mask);
                let v1 = vandq_u32(vld1q_u32(ptr.add(16) as *const u32), mask);
                let v2 = vandq_u32(vld1q_u32(ptr.add(32) as *const u32), mask);
                let v3 = vandq_u32(vld1q_u32(ptr.add(48) as *const u32), mask);

                acc0 = veorq_u64(acc0, vreinterpretq_u64_u32(v0));
                acc0 = vaddq_u64(
                    vaddq_u64(vshlq_n_u64(acc0, 13), vshrq_n_u64(acc0, 51)),
                    vreinterpretq_u64_u32(v1),
                );

                acc1 = veorq_u64(acc1, vreinterpretq_u64_u32(v2));
                acc1 = vaddq_u64(
                    vaddq_u64(vshlq_n_u64(acc1, 17), vshrq_n_u64(acc1, 47)),
                    vreinterpretq_u64_u32(v3),
                );

                ptr = ptr.add(64);
                rem -= 64;
            }
            while rem >= 32 {
                let v0 = vandq_u32(vld1q_u32(ptr as *const u32), mask);
                let v1 = vandq_u32(vld1q_u32(ptr.add(16) as *const u32), mask);
                acc0 = veorq_u64(acc0, vreinterpretq_u64_u32(v0));
                acc0 = vaddq_u64(
                    vaddq_u64(vshlq_n_u64(acc0, 13), vshrq_n_u64(acc0, 51)),
                    vreinterpretq_u64_u32(v1),
                );
                ptr = ptr.add(32);
                rem -= 32;
            }
            while rem >= 16 {
                let v0 = vandq_u32(vld1q_u32(ptr as *const u32), mask);
                acc0 = veorq_u64(acc0, vreinterpretq_u64_u32(v0));
                acc0 = vaddq_u64(vshlq_n_u64(acc0, 13), vshrq_n_u64(acc0, 51));
                ptr = ptr.add(16);
                rem -= 16;
            }
            if rem > 0 {
                let tail_slice = std::slice::from_raw_parts(ptr, rem);
                let tail_h = Self::hash_row_words(0xcbf29ce484222325u64, tail_slice);
                acc1 = veorq_u64(acc1, vdupq_n_u64(tail_h));
            }
        }

        let combined = veorq_u64(acc0, acc1);
        let l0 = vgetq_lane_u64(combined, 0);
        let l1 = vgetq_lane_u64(combined, 1);
        let mut h = 0xcbf29ce484222325u64;
        h = (h ^ l0).wrapping_mul(0x100000001b3u64);
        h = (h ^ l1).wrapping_mul(0x100000001b3u64);
        if h == 0 {
            1
        } else {
            h
        }
    }

    /// Public helper to compute RGB565-quantized hash of an arbitrary rectangle in an RGBA buffer.
    pub fn compute_tile_hash_at(
        rgba_data: &[u8],
        stride: usize,
        rect_x: usize,
        rect_y: usize,
        rect_w: usize,
        rect_h: usize,
    ) -> u64 {
        if rect_w == 0 || rect_h == 0 {
            return 0xcbf29ce484222325u64;
        }
        let last_row_end = rect_y
            .checked_add(rect_h - 1)
            .and_then(|row| row.checked_mul(stride))
            .and_then(|row_off| {
                rect_x
                    .checked_mul(4)
                    .and_then(|x_off| {
                        rect_w
                            .checked_mul(4)
                            .and_then(|w_off| x_off.checked_add(w_off))
                    })
                    .and_then(|col_end| row_off.checked_add(col_end))
            });
        match last_row_end {
            Some(end) if end <= rgba_data.len() => {}
            _ => return 0,
        }

        #[cfg(target_arch = "x86_64")]
        {
            if std::is_x86_feature_detected!("avx2") {
                return unsafe {
                    Self::hash_tile_avx2(rgba_data, stride, rect_x, rect_y, rect_w, rect_h)
                };
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            return unsafe {
                Self::hash_tile_neon(rgba_data, stride, rect_x, rect_y, rect_w, rect_h)
            };
        }
        #[allow(unreachable_code)]
        {
            let mut h = 0xcbf29ce484222325u64;
            for y in 0..rect_h {
                let cur_y = rect_y + y;
                let row_start = cur_y * stride + rect_x * 4;
                let row_end = row_start + rect_w * 4;
                h = Self::hash_row_words(h, &rgba_data[row_start..row_end]);
            }
            if h == 0 {
                1
            } else {
                h
            }
        }
    }

    /// Resize damage tracker to new resolution
    pub fn resize(&mut self, width: u32, height: u32) {
        if self.width == width && self.height == height {
            return;
        }
        *self = Self::new(width, height, self.tile_size);
    }

    /// Compare current frame buffer against previous frame and return modified bounding rectangles.
    /// Uses AVX2 SIMD vector hashing on x86_64, NEON vector hashing on aarch64, and falls back to 64-bit word folding.
    pub fn track_damage(&mut self, rgba_data: &[u8]) -> Vec<DamageRect> {
        self.scan(rgba_data, None)
    }

    /// Like [`Self::track_damage`], for a frame that differs from the previous one only inside
    /// `area`: the other tiles are not read. Scans every tile if `area` is for another grid.
    pub fn track_damage_in(&mut self, rgba_data: &[u8], area: &TileSet) -> Vec<DamageRect> {
        let same_grid =
            (self.width, self.height, self.tile_size) == (area.width, area.height, TILE_SIZE);
        self.scan(rgba_data, same_grid.then_some(area))
    }

    fn scan(&mut self, rgba_data: &[u8], area: Option<&TileSet>) -> Vec<DamageRect> {
        let stride = (self.width * 4) as usize;
        let mut dirty_tiles = Vec::new();

        for ty in 0..self.tiles_y {
            for tx in 0..self.tiles_x {
                if area.is_some_and(|area| !area.contains(tx, ty)) {
                    continue;
                }
                let tile_idx = (ty * self.tiles_x + tx) as usize;

                let rect_x = tx * self.tile_size;
                let rect_y = ty * self.tile_size;
                let rect_w = (self.tile_size).min(self.width.saturating_sub(rect_x));
                let rect_h = (self.tile_size).min(self.height.saturating_sub(rect_y));

                let last_row_end = ((rect_y + rect_h.saturating_sub(1)) as usize) * stride
                    + ((rect_x + rect_w) * 4) as usize;

                let current_hash = if last_row_end <= rgba_data.len() && rect_h > 0 && rect_w > 0 {
                    Self::compute_tile_hash_at(
                        rgba_data,
                        stride,
                        rect_x as usize,
                        rect_y as usize,
                        rect_w as usize,
                        rect_h as usize,
                    )
                } else {
                    // Bounds/empty-tile guard: if a caller supplies a truncated buffer shorter than
                    // width * height * 4 (e.g. during a transient resize mismatch), avoid panicking
                    // and fall back to the sentinel `0` (matching reset `prev_tile_hashes`), so the
                    // tile is marked dirty again once a full-sized buffer is provided.
                    0
                };

                if current_hash != self.prev_tile_hashes[tile_idx] {
                    self.prev_tile_hashes[tile_idx] = current_hash;
                    dirty_tiles.push(DamageRect {
                        x: rect_x,
                        y: rect_y,
                        width: rect_w,
                        height: rect_h,
                    });
                }
            }
        }

        let total_tiles = (self.tiles_x * self.tiles_y) as usize;
        Self::coalesce_rects(dirty_tiles, total_tiles)
    }

    /// Reset tracked state (forces all tiles to be considered dirty on next check)
    pub fn reset(&mut self) {
        self.prev_tile_hashes.fill(0);
    }

    /// Coalesce dirty tiles into merged bounding rectangles.
    /// Combines horizontally contiguous tiles on the same row, then vertically merges identical column runs.
    /// Only falls back to a single screen-wide bounding box when >= 50% of total tiles are dirty.
    fn coalesce_rects(dirty_tiles: Vec<DamageRect>, total_tiles: usize) -> Vec<DamageRect> {
        if dirty_tiles.is_empty() {
            return Vec::new();
        }

        // If >= 50% of the screen tiles are dirty, coalesce into a single bounding box
        if dirty_tiles.len() >= total_tiles / 2 {
            let mut min_x = u32::MAX;
            let mut min_y = u32::MAX;
            let mut max_x = 0;
            let mut max_y = 0;

            for r in &dirty_tiles {
                min_x = min_x.min(r.x);
                min_y = min_y.min(r.y);
                max_x = max_x.max(r.x + r.width);
                max_y = max_y.max(r.y + r.height);
            }

            return vec![DamageRect {
                x: min_x,
                y: min_y,
                width: max_x - min_x,
                height: max_y - min_y,
            }];
        }

        // 1. Horizontal merge: combine adjacent tiles on the same row
        let mut row_merged: Vec<DamageRect> = Vec::with_capacity(dirty_tiles.len());
        for tile in dirty_tiles {
            if let Some(last) = row_merged.last_mut() {
                if last.y == tile.y && last.height == tile.height && last.x + last.width == tile.x {
                    last.width += tile.width;
                    continue;
                }
            }
            row_merged.push(tile);
        }

        // 2. Vertical merge: combine contiguous rows with matching X span
        let mut merged: Vec<DamageRect> = Vec::with_capacity(row_merged.len());
        for rect in row_merged {
            let mut merged_vertically = false;
            for existing in &mut merged {
                if existing.x == rect.x
                    && existing.width == rect.width
                    && existing.y + existing.height == rect.y
                {
                    existing.height += rect.height;
                    merged_vertically = true;
                    break;
                }
            }
            if !merged_vertically {
                merged.push(rect);
            }
        }

        merged
    }
}
