use termway::display::{DamageTracker, TileSet, TILE_SIZE};

#[test]
fn test_damage_tracker_initial_frame() {
    let mut tracker = DamageTracker::new(64, 64, 32); // 2x2 = 4 tiles
    let mut frame = vec![0u8; 64 * 64 * 4];

    // First frame: all tiles are dirty compared to initial 0-hash
    frame[0] = 255;
    let damage = tracker.track_damage(&frame);
    assert!(!damage.is_empty());
}

#[test]
fn test_damage_tracker_no_change() {
    let mut tracker = DamageTracker::new(64, 64, 32);
    let mut frame = vec![0u8; 64 * 64 * 4];
    frame[0] = 100;

    // First check
    let _ = tracker.track_damage(&frame);

    // Second check with unchanged data
    let damage2 = tracker.track_damage(&frame);
    assert!(
        damage2.is_empty(),
        "Should report no damage when pixels are identical"
    );
}

#[test]
fn test_damage_tracker_partial_change() {
    let mut tracker = DamageTracker::new(64, 64, 32); // 4 tiles (32x32 each)
    let mut frame = vec![0u8; 64 * 64 * 4];
    let _ = tracker.track_damage(&frame);

    // Modify a pixel in bottom-right tile (tile at x=32, y=32)
    let idx = (32 * 64 + 32) * 4;
    frame[idx] = 200;

    let damage = tracker.track_damage(&frame);
    assert_eq!(damage.len(), 1, "Should report exactly 1 modified tile");
    assert_eq!(damage[0].x, 32);
    assert_eq!(damage[0].y, 32);
    assert_eq!(damage[0].width, 32);
    assert_eq!(damage[0].height, 32);
}

#[test]
fn test_damage_tracker_reset() {
    let mut tracker = DamageTracker::new(64, 64, 32);
    let mut frame = vec![0u8; 64 * 64 * 4];
    frame[0] = 50;
    let _ = tracker.track_damage(&frame);

    // Identical frame produces no damage
    assert!(tracker.track_damage(&frame).is_empty());

    // Reset forces next frame to be marked as dirty
    tracker.reset();
    assert!(!tracker.track_damage(&frame).is_empty());
}

#[test]
fn test_damage_tracker_resize() {
    let mut tracker = DamageTracker::new(64, 64, 32);
    let frame1 = vec![128u8; 64 * 64 * 4];
    let _ = tracker.track_damage(&frame1);

    // Resize to 96x96
    tracker.resize(96, 96);
    let frame2 = vec![128u8; 96 * 96 * 4];
    let damage = tracker.track_damage(&frame2);
    assert!(!damage.is_empty());
}

#[test]
fn test_damage_tracker_simd_edge_tiles_and_benchmark_1080x720() {
    let w = 1080u32; // 1080 = 33 * 32 + 24 (tests both 32px full tiles and 24px edge tiles)
    let h = 720u32;
    let mut tracker = DamageTracker::new(w, h, 32);
    let mut frame = vec![42u8; (w * h * 4) as usize];

    // Warmup initial frame
    let initial_damage = tracker.track_damage(&frame);
    assert!(!initial_damage.is_empty());

    // Benchmark unchanged frame scan across 1080x720 (3.1 MB)
    let start = std::time::Instant::now();
    for _ in 0..20 {
        let d = tracker.track_damage(&frame);
        assert!(d.is_empty());
    }
    let elapsed = start.elapsed() / 20;
    eprintln!(
        "\n[BENCHMARK] 1080x720 DamageTracker SIMD scan avg took: {:?}",
        elapsed
    );

    // Mutate the last pixel in the rightmost 24px partial edge tile (x=1079, y=719)
    let last_pixel_idx = ((719 * w + 1079) * 4) as usize;
    frame[last_pixel_idx] ^= 0xFF;
    let edge_damage = tracker.track_damage(&frame);
    assert_eq!(edge_damage.len(), 1);
    assert_eq!(edge_damage[0].x, 33 * 32);
    assert_eq!(edge_damage[0].width, 24);
}

#[test]
fn test_damage_tracker_rgb565_noise_filtering() {
    let mut tracker = DamageTracker::new(64, 64, 32);
    let mut frame = vec![0u8; 64 * 64 * 4];

    // Establish baseline frame
    frame.fill(100); // 100 & 0xF8 = 96
    let _ = tracker.track_damage(&frame);

    // Perturb lowest bits: 100 (0b01100100) -> 102 (0b01100110)
    // For R (& 0xF8), G (& 0xFC), B (& 0xF8), these small perturbations are masked to 0
    frame[0] = 102; // R: 102 & 0xF8 = 96
    frame[1] = 101; // G: 101 & 0xFC = 100
    frame[2] = 103; // B: 103 & 0xF8 = 96

    let damage = tracker.track_damage(&frame);
    assert!(
        damage.is_empty(),
        "Noise in lower bits masked by RGB565 must not trigger damage"
    );

    // But perturbation in high bits must trigger damage
    frame[0] = 120; // 120 & 0xF8 = 120 != 96
    let damage_high = tracker.track_damage(&frame);
    assert_eq!(
        damage_high.len(),
        1,
        "Significant color change must trigger damage"
    );
}

#[test]
fn test_damage_tracker_symmetric_pattern_collision_resistance() {
    let mut tracker = DamageTracker::new(64, 64, 32);
    let mut frame1 = vec![0u8; 64 * 64 * 4];
    // Baseline
    let _ = tracker.track_damage(&frame1);

    // Frame with symmetric two-pixel modification in tile 0 at row 1 and row 2
    frame1[(64 + 1) * 4] = 200;
    frame1[(2 * 64 + 1) * 4] = 200;
    let damage1 = tracker.track_damage(&frame1);
    assert_eq!(
        damage1.len(),
        1,
        "Must detect damage on symmetric pixel changes"
    );

    // Frame with inverted rows
    let mut frame2 = vec![0u8; 64 * 64 * 4];
    frame2[(64 + 2) * 4] = 200;
    frame2[(2 * 64 + 2) * 4] = 200;
    let damage2 = tracker.track_damage(&frame2);
    assert_eq!(
        damage2.len(),
        1,
        "Must detect damage on symmetric column shift"
    );
}

#[test]
fn test_damage_tracker_adjacent_and_sparse_coalescing() {
    // 320x320 with 32px tile size -> 10x10 = 100 tiles
    let mut tracker = DamageTracker::new(320, 320, 32);
    let mut frame = vec![0u8; 320 * 320 * 4];
    let _ = tracker.track_damage(&frame);

    // Modify a 2x2 contiguous tile block at (0, 0) -> (tile x: 0..2, y: 0..2)
    // and a separate 1x1 tile at bottom right (tile x: 9, y: 9)
    for y in 0..64 {
        for x in 0..64 {
            frame[(y * 320 + x) * 4] = 200;
        }
    }
    frame[((9 * 32 * 320) + (9 * 32)) * 4] = 200;

    let damage = tracker.track_damage(&frame);
    // Before this fix (>16 threshold or no 2D merging), disjoint tiles would either stay unmerged or inflate.
    // Here, the 2x2 contiguous tiles should be merged into a single 64x64 rect,
    // and the bottom-right tile remains a separate 32x32 rect (total 2 rects, NOT inflated to full screen).
    assert_eq!(damage.len(), 2, "Expected 2 coalesced damage rectangles");
    assert!(damage
        .iter()
        .any(|r| r.x == 0 && r.y == 0 && r.width == 64 && r.height == 64));
    assert!(damage
        .iter()
        .any(|r| r.x == 288 && r.y == 288 && r.width == 32 && r.height == 32));
}

#[test]
fn test_framebuffer_unaligned_and_overflow_safety() {
    use termway::display::Framebuffer;

    // Unaligned source slice (&buf[1..]) with odd stride and tail pixels (hits scalar tail loop)
    let w = 19u32;
    let h = 3u32;
    let stride = (w as usize) * 4 + 3;
    let mut backing = vec![0u8; 1 + (h as usize) * stride];
    let src = &mut backing[1..];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let i = y * stride + x * 4;
            src[i] = 10 + x as u8; // B
            src[i + 1] = 20 + y as u8; // G
            src[i + 2] = 30 + (x + y) as u8; // R
            src[i + 3] = 0; // X
        }
    }
    let mut fb = Framebuffer::new(1, 1);
    fb.copy_from_bgrx(src, stride, w, h);
    assert_eq!(fb.width, w);
    assert_eq!(fb.height, h);
    let last_px = ((h as usize - 1) * w as usize + (w as usize - 1)) * 4;
    assert_eq!(fb.pixels[last_px], 30 + 18 + 2);
    assert_eq!(fb.pixels[last_px + 1], 22);
    assert_eq!(fb.pixels[last_px + 2], 28);
    assert_eq!(fb.pixels[last_px + 3], 255);

    // Overflowing dimensions (would wrap u32 width * height * 4) must be rejected cleanly
    fb.copy_from_bgrx(&[0u8; 16], 4, 65536, 16384);
    assert_eq!(fb.width, w);
    assert_eq!(fb.height, h);

    // Truncated source slice must be ignored
    fb.copy_from_bgrx(&[0u8; 8], 16, 4, 4);
    assert_eq!(fb.width, w);

    // Truncated PNG input returns empty Vec instead of panicking
    assert!(Framebuffer::encode_png(&[0u8; 4], 4, 4).is_empty());

    // compute_tile_hash_at OOB & overflowing coordinates return 0 safely
    let small = vec![1u8; 16];
    assert_eq!(
        DamageTracker::compute_tile_hash_at(&small, 16, 0, 0, 8, 8),
        0
    );
    assert_eq!(
        DamageTracker::compute_tile_hash_at(&small, usize::MAX, 1, 2, 4, 4),
        0
    );
    assert_eq!(
        DamageTracker::compute_tile_hash_at(&small, 16, usize::MAX, 0, 2, 2),
        0
    );
}

#[test]
fn test_tile_set_rects_cover_the_touched_tiles_once() {
    // The last column and row are cut by the screen edge.
    let (width, height) = (200u32, 150u32);
    let mut area = TileSet::new(width, height);
    let mut rects = Vec::new();
    area.rects_into(&mut rects);
    assert!(area.is_empty() && rects.is_empty());
    // Off the screen or empty: nothing to add.
    for (x, y, w, h) in [
        (-40, 0, 40, 9),
        (200, 0, 9, 9),
        (0, 150, 9, 9),
        (5, 5, 0, 9),
    ] {
        area.insert(x, y, w, h);
    }
    assert!(area.is_empty());

    let inserted = [(-10, -10, 12, 12), (31, 40, 2, 30), (190, 140, 500, 500)];
    for (x, y, w, h) in inserted {
        area.insert(x, y, w, h);
    }
    area.rects_into(&mut rects);
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let covered = rects
                .iter()
                .filter(|r| {
                    let (rx, ry) = (r.x as i32, r.y as i32);
                    (rx..rx + r.width as i32).contains(&x)
                        && (ry..ry + r.height as i32).contains(&y)
                })
                .count();
            let (tx, ty) = (x as u32 / TILE_SIZE, y as u32 / TILE_SIZE);
            assert_eq!(covered, usize::from(area.contains(tx, ty)), "{x},{y}");
            let touched = inserted
                .iter()
                .any(|&(ix, iy, w, h)| (ix..ix + w).contains(&x) && (iy..iy + h).contains(&y));
            assert!(covered == 1 || !touched, "{x},{y} is missing");
        }
    }
    // Corner tile, a 2x2 block merged in one rectangle, and the cut corner.
    assert_eq!(rects.len(), 3);
    assert!(rects
        .iter()
        .all(|r| r.x + r.width <= width && r.y + r.height <= height));

    area.fill();
    area.rects_into(&mut rects);
    assert_eq!(rects.len(), 1);
    assert_eq!((rects[0].width, rects[0].height), (width, height));
    area.clear();
    assert!(area.is_empty());
}

#[test]
fn test_track_damage_in_reads_only_the_area() {
    let mut tracker = DamageTracker::new(128, 96, TILE_SIZE);
    let mut frame = vec![0u8; 128 * 96 * 4];
    let _ = tracker.track_damage(&frame);
    let mut area = TileSet::new(128, 96);
    area.insert(0, 0, 40, 10);

    // Pixels 5,5 (inside the area) and 100,80 (outside).
    frame[(5 * 128 + 5) * 4] = 255;
    frame[(80 * 128 + 100) * 4] = 255;
    let damage = tracker.track_damage_in(&frame, &area);
    assert_eq!(damage.len(), 1);
    assert_eq!((damage[0].x, damage[0].y), (0, 0));
    // The hash of the tile left out is still the old one.
    let damage = tracker.track_damage(&frame);
    assert_eq!(damage.len(), 1);
    assert_eq!((damage[0].x, damage[0].y), (96, 64));

    // An area for another screen size cannot be trusted: everything is scanned.
    frame[(80 * 128 + 100) * 4] = 0;
    let other = TileSet::new(64, 64);
    assert_eq!(tracker.track_damage_in(&frame, &other).len(), 1);
}
