use termway::protocol::{SixelEncoder, SixelPaletteMode, SixelStreamEncoder};

#[test]
fn test_sixel_blank_image() {
    let rgba = vec![0u8; 4 * 4 * 4]; // 4x4 completely transparent/black image
    let encoded = SixelEncoder::encode_fullscreen_frame(&rgba, 4, 4);

    // It should start with DCS 7;0;q"1;1;4;4
    assert!(encoded.starts_with("\x1bP7;0;q\"1;1;4;4"));
    // It should define color 0
    assert!(encoded.contains("#0;2;0;0;0"));
    // It should have some blank RLE `!4?` (4 empty pixels)
    assert!(encoded.contains("!4N"));
    // It should end with ST
    assert!(encoded.ends_with("\x1b\\"));
}

#[test]
fn test_sixel_rle() {
    let mut rgba = vec![0u8; 10 * 4]; // 10x1 image
    for i in 0..10 {
        rgba[i * 4] = 255; // Red
        rgba[i * 4 + 1] = 0; // Green
        rgba[i * 4 + 2] = 0; // Blue
        rgba[i * 4 + 3] = 255;
    }
    let encoded = SixelEncoder::encode_fullscreen_frame(&rgba, 10, 1);

    // We expect color 224 (111_000_00 = 224)
    assert!(encoded.contains("#224;2;100;0;0"));

    // RLE for 10 pixels of 1 row high -> mask 1 -> character 64 '@'
    // !10@
    assert!(encoded.contains("!10@"));
}

#[test]
fn test_sixel_multiple_bands() {
    let mut rgba = vec![0u8; 4 * 10 * 4]; // 4x10 image (requires 2 bands: 6 + 4)
    for y in 0..10 {
        for x in 0..4 {
            let i = (y * 4 + x) * 4;
            rgba[i] = 0;
            rgba[i + 1] = 255; // Green
            rgba[i + 2] = 0;
            rgba[i + 3] = 255;
        }
    }
    let encoded = SixelEncoder::encode_fullscreen_frame(&rgba, 4, 10);
    // Green = 000_111_00 = 28
    assert!(encoded.contains("#28;2;0;100;0"));
    // Band 1: 6 rows of green -> mask 63 -> char 126 '~'
    assert!(encoded.contains("!4~"));
    // Band 2: 4 rows of green -> mask 15 -> char 78 'N'
    assert!(encoded.contains("!4N"));
    // LF separating bands
    assert!(encoded.contains("-"));
}

#[test]
fn test_sixel_performance_1080x720() {
    let w = 1080;
    let h = 720;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            rgba[i] = (x % 256) as u8;
            rgba[i + 1] = (y % 256) as u8;
            rgba[i + 2] = ((x + y) % 256) as u8;
            rgba[i + 3] = 255;
        }
    }
    let mut out = Vec::with_capacity((w * h) as usize / 2);
    let mut quantized = Vec::with_capacity((w * h) as usize);

    // Warmup
    SixelEncoder::encode_fullscreen_frame_into(&rgba, w, h, &mut out, &mut quantized);

    let start = std::time::Instant::now();
    for _ in 0..5 {
        SixelEncoder::encode_fullscreen_frame_into(&rgba, w, h, &mut out, &mut quantized);
    }
    let elapsed = start.elapsed() / 5;
    eprintln!(
        "\n[BENCHMARK] 1080x720 Sixel zero-allocation encode avg took: {:?}, size: {} KB",
        elapsed,
        out.len() / 1024
    );
    assert!(out.len() > 1000);
}

#[test]
fn test_sixel_solid_band_fastpath() {
    let w = 100;
    let h = 12; // 2 bands of 6 lines
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    // Fill completely with solid blue (0, 0, 255)
    for i in (0..rgba.len()).step_by(4) {
        rgba[i] = 0;
        rgba[i + 1] = 0;
        rgba[i + 2] = 255;
        rgba[i + 3] = 255;
    }
    let encoded = SixelEncoder::encode_fullscreen_frame(&rgba, w, h);
    // Blue is color 3 (000_000_11)
    assert!(encoded.contains("#3;2;0;0;100"));
    // Full 6-row run of 100 width should emit !100~
    assert!(encoded.contains("!100~"));
}

#[test]
fn test_sixel_simd_mixed_patterns_and_widths() {
    for &w in &[31u32, 32, 33, 64, 77, 128] {
        let h = 12u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        // Draw a red horizontal stripe on row 0 across the entire width,
        // and sparse green pixels at x = 0, w/2, w-1 on row 3.
        for x in 0..w {
            let p0 = (x * 4) as usize;
            rgba[p0] = 255; // Red (224)
            rgba[p0 + 3] = 255;
        }
        for &gx in &[0, w / 2, w - 1] {
            let p3 = ((3 * w + gx) * 4) as usize;
            rgba[p3 + 1] = 255; // Green (28)
            rgba[p3 + 3] = 255;
        }

        let encoded = SixelEncoder::encode_fullscreen_frame(&rgba, w, h);
        assert!(encoded.starts_with(&format!("\x1bP7;0;q\"1;1;{};{}", w, h)));
        assert!(encoded.contains("#224;2;100;0;0"));
        assert!(encoded.contains("#28;2;0;100;0"));
        assert!(encoded.ends_with("\x1b\\"));
    }
}

#[test]
fn test_sixel_stream_encoder_damage_caching() {
    use termway::display::DamageRect;
    use termway::protocol::SixelStreamEncoder;

    let w = 64u32;
    let h = 24u32; // 4 bands of 6 pixels
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let mut stream = SixelStreamEncoder::new();
    let mut out1 = Vec::new();

    // Initial frame
    stream.encode_frame_into(&rgba, w, h, None, &mut out1);
    assert!(out1.starts_with(b"\x1bP7;0;q\"1;1;64;24"));
    assert!(out1.ends_with(b"\x1b\\"));

    // Modify a single pixel in band 2 (y = 12..18)
    let idx = ((14 * w + 5) * 4) as usize;
    rgba[idx] = 255; // Red
    rgba[idx + 3] = 255;

    let mut out2 = Vec::new();
    let damage = [DamageRect {
        x: 5,
        y: 14,
        width: 1,
        height: 1,
    }];
    stream.encode_frame_into(&rgba, w, h, Some(&damage), &mut out2);

    assert!(out2.starts_with(b"\x1bP7;0;q\"1;1;64;24"));
    assert!(out2.ends_with(b"\x1b\\"));
    // Color 224 (Red) should now be present in the stream
    let s2 = String::from_utf8_lossy(&out2);
    assert!(s2.contains("#224;2;100;0;0"));
}

#[test]
fn test_sixel_adaptive_median_cut_lower_mse_than_rgb332() {
    let w = 128u32;
    let h = 96u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            // Warm smooth gradient in a narrow chroma region where RGB332 steps are coarse
            rgba[i] = (160 + (x / 2)) as u8;
            rgba[i + 1] = (110 + (y / 2)) as u8;
            rgba[i + 2] = (130 + ((x + y) / 4)) as u8;
            rgba[i + 3] = 255;
        }
    }

    let mut rgb332_stream = SixelStreamEncoder::new();
    let mut rgb332_out = Vec::new();
    rgb332_stream.encode_frame_into(&rgba, w, h, None, &mut rgb332_out);

    let mut rgb332_mse: u64 = 0;
    for (idx, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let q = rgb332_stream.quantized_pixels()[idx];
        let r_level = ((q >> 5) & 7) as i64;
        let g_level = ((q >> 2) & 7) as i64;
        let b_level = (q & 3) as i64;
        let qr = r_level * 255 / 7;
        let qg = g_level * 255 / 7;
        let qb = if r_level == g_level && b_level == (r_level >> 1) {
            qr
        } else {
            b_level * 255 / 3
        };
        let dr = px[0] as i64 - qr;
        let dg = px[1] as i64 - qg;
        let db = px[2] as i64 - qb;
        rgb332_mse += (dr * dr + dg * dg + db * db) as u64;
    }

    let mut stream = SixelStreamEncoder::with_palette_mode(SixelPaletteMode::Adaptive);
    let mut out = Vec::new();
    stream.encode_frame_into(&rgba, w, h, None, &mut out);
    assert!(out.starts_with(b"\x1bP7;0;q\"1;1;128;96"));
    assert!(out.ends_with(b"\x1b\\"));
    assert_eq!(stream.palette_rebuilds(), 1);

    let (palette, num_colors) = stream
        .adaptive_palette_colors()
        .expect("adaptive palette should exist");
    assert!((32..=256).contains(&num_colors));

    let mut adaptive_mse: u64 = 0;
    for (idx, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let p_idx = stream.quantized_pixels()[idx] as usize;
        let [pr, pg, pb] = palette[p_idx];
        let dr = px[0] as i64 - pr as i64;
        let dg = px[1] as i64 - pg as i64;
        let db = px[2] as i64 - pb as i64;
        adaptive_mse += (dr * dr + dg * dg + db * db) as u64;
    }

    assert!(
        adaptive_mse < rgb332_mse,
        "Median-Cut MSE ({}) should be lower than RGB332 MSE ({})",
        adaptive_mse,
        rgb332_mse
    );
}

#[test]
fn test_sixel_adaptive_palette_hysteresis_and_cache() {
    use termway::display::DamageRect;

    let w = 64u32;
    let h = 60u32; // 10 sixel bands
    let mut rgba = vec![40u8; (w * h * 4) as usize];
    for i in (3..rgba.len()).step_by(4) {
        rgba[i] = 255;
    }

    let mut stream = SixelStreamEncoder::with_palette_mode(SixelPaletteMode::Adaptive);
    let mut out = Vec::new();

    // Frame 0: initial build
    stream.encode_frame_into(&rgba, w, h, None, &mut out);
    assert_eq!(stream.palette_rebuilds(), 1);

    // Frames 1..=20: small 1-band damage (10% of bands) must not trigger palette rebuild
    let small_dmg = [DamageRect {
        x: 0,
        y: 0,
        width: 16,
        height: 6,
    }];
    for frame in 1..=20u8 {
        rgba[0] = frame;
        stream.encode_frame_into(&rgba, w, h, Some(&small_dmg), &mut out);
        assert_eq!(stream.palette_rebuilds(), 1);
    }

    // Frame 21: >= 50% dirty bands after >= 15 frames triggers exactly one rebuild
    let large_dmg = [DamageRect {
        x: 0,
        y: 0,
        width: w,
        height: 36,
    }];
    for p in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .take((w * 36) as usize)
    {
        p[0] = 220;
        p[1] = 80;
        p[2] = 40;
    }
    stream.encode_frame_into(&rgba, w, h, Some(&large_dmg), &mut out);
    assert_eq!(stream.palette_rebuilds(), 2);

    // Immediate next large damage frame (< 15 frames since rebuild) must NOT thrash palette
    stream.encode_frame_into(&rgba, w, h, Some(&large_dmg), &mut out);
    assert_eq!(stream.palette_rebuilds(), 2);
}
