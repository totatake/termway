/// RGBA8888 Pixel Framebuffer
#[derive(Debug, Clone)]
pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>, // RGBA8888 formatted bytes
}

impl Framebuffer {
    pub fn new(width: u32, height: u32) -> Self {
        let size = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .expect("framebuffer dimensions overflow usize");
        Self {
            width,
            height,
            pixels: vec![0; size],
        }
    }

    /// Copy 32-bit BGRX/ARGB scanlines into this RGBA8888 framebuffer.
    pub fn copy_from_bgrx(&mut self, src_data: &[u8], bytes_per_line: usize, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        let Some(row_bytes) = (w as usize).checked_mul(4) else {
            return;
        };
        let Some(dst_len) = (h as usize).checked_mul(row_bytes) else {
            return;
        };
        let Some(min_len) = (h as usize - 1)
            .checked_mul(bytes_per_line)
            .and_then(|o| o.checked_add(row_bytes))
        else {
            return;
        };
        if src_data.len() < min_len {
            return;
        }

        if w != self.width || h != self.height || self.pixels.len() != dst_len {
            self.width = w;
            self.height = h;
            self.pixels.resize(dst_len, 0);
        }

        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            unsafe {
                Self::copy_bgrx_to_rgba_avx2(
                    src_data.as_ptr(),
                    bytes_per_line,
                    &mut self.pixels,
                    w as usize,
                    h as usize,
                );
            }
            return;
        }

        #[cfg(target_arch = "aarch64")]
        {
            unsafe {
                Self::copy_bgrx_to_rgba_neon(
                    src_data.as_ptr(),
                    bytes_per_line,
                    &mut self.pixels,
                    w as usize,
                    h as usize,
                );
            }
        }

        #[cfg(not(target_arch = "aarch64"))]
        for y in 0..h {
            let row_offset = (y as usize) * bytes_per_line;
            let dst_row_start = (y as usize) * row_bytes;

            for x in 0..w {
                let src_idx = row_offset + (x as usize) * 4;
                let b = src_data[src_idx];
                let g = src_data[src_idx + 1];
                let r = src_data[src_idx + 2];

                let dst_idx = dst_row_start + (x as usize) * 4;
                self.pixels[dst_idx] = r;
                self.pixels[dst_idx + 1] = g;
                self.pixels[dst_idx + 2] = b;
                self.pixels[dst_idx + 3] = 255u8;
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn copy_bgrx_to_rgba_avx2(
        src_data: *const u8,
        bytes_per_line: usize,
        dst_pixels: &mut [u8],
        w: usize,
        h: usize,
    ) {
        use std::arch::x86_64::*;

        let shuf = _mm256_setr_epi8(
            2, 1, 0, -1, 6, 5, 4, -1, 10, 9, 8, -1, 14, 13, 12, -1, 2, 1, 0, -1, 6, 5, 4, -1, 10,
            9, 8, -1, 14, 13, 12, -1,
        );
        let alpha_mask = _mm256_set1_epi32(0xFF00_0000u32 as i32);
        let dst_ptr = dst_pixels.as_mut_ptr();

        for y in 0..h {
            let src_row = src_data.add(y * bytes_per_line);
            let dst_row = dst_ptr.add(y * w * 4);
            let mut x = 0usize;

            while x + 8 <= w {
                let v = _mm256_loadu_si256(src_row.add(x * 4) as *const __m256i);
                let rgba = _mm256_or_si256(_mm256_shuffle_epi8(v, shuf), alpha_mask);
                _mm256_storeu_si256(dst_row.add(x * 4) as *mut __m256i, rgba);
                x += 8;
            }

            while x < w {
                let idx = x * 4;
                *dst_row.add(idx) = *src_row.add(idx + 2);
                *dst_row.add(idx + 1) = *src_row.add(idx + 1);
                *dst_row.add(idx + 2) = *src_row.add(idx);
                *dst_row.add(idx + 3) = 255u8;
                x += 1;
            }
        }
    }

    #[cfg(target_arch = "aarch64")]
    unsafe fn copy_bgrx_to_rgba_neon(
        src_data: *const u8,
        bytes_per_line: usize,
        dst_pixels: &mut [u8],
        w: usize,
        h: usize,
    ) {
        use std::arch::aarch64::*;

        let alpha = vdupq_n_u8(255);
        let dst_ptr = dst_pixels.as_mut_ptr();

        for y in 0..h {
            let src_row = src_data.add(y * bytes_per_line);
            let dst_row = dst_ptr.add(y * w * 4);
            let mut x = 0usize;

            while x + 16 <= w {
                let v = vld4q_u8(src_row.add(x * 4));
                // v.0 is B, v.1 is G, v.2 is R, v.3 is X -> store as R, G, B, 255
                let rgba = uint8x16x4_t(v.2, v.1, v.0, alpha);
                vst4q_u8(dst_row.add(x * 4), rgba);
                x += 16;
            }

            while x < w {
                let idx = x * 4;
                *dst_row.add(idx) = *src_row.add(idx + 2);
                *dst_row.add(idx + 1) = *src_row.add(idx + 1);
                *dst_row.add(idx + 2) = *src_row.add(idx);
                *dst_row.add(idx + 3) = 255u8;
                x += 1;
            }
        }
    }

    /// Encode raw RGBA8888 pixels into a standard PNG image using `miniz_oxide`.
    pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let Some(row_bytes) = (width as usize).checked_mul(4) else {
            return Vec::new();
        };
        let Some(total_bytes) = row_bytes.checked_mul(height as usize) else {
            return Vec::new();
        };
        if rgba.len() < total_bytes {
            return Vec::new();
        }
        let Some(raw_cap) = row_bytes
            .checked_add(1)
            .and_then(|r| r.checked_mul(height as usize))
        else {
            return Vec::new();
        };
        let mut raw_scanlines = Vec::with_capacity(raw_cap);
        for y in 0..(height as usize) {
            raw_scanlines.push(0u8); // Filter type 0 (None)
            let start = y * row_bytes;
            raw_scanlines.extend_from_slice(&rgba[start..start + row_bytes]);
        }
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&raw_scanlines, 6);

        let mut out = Vec::with_capacity(64 + compressed.len());
        out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG signature

        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&width.to_be_bytes());
        ihdr[4..8].copy_from_slice(&height.to_be_bytes());
        ihdr[8] = 8; // 8 bits per channel
        ihdr[9] = 6; // Color type 6 (RGBA)
        Self::write_png_chunk(&mut out, b"IHDR", &ihdr);
        Self::write_png_chunk(&mut out, b"IDAT", &compressed);
        Self::write_png_chunk(&mut out, b"IEND", &[]);
        out
    }

    fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(data);
        let mut crc = 0xFFFF_FFFFu32;
        for &b in chunk_type.iter().chain(data.iter()) {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }
}
