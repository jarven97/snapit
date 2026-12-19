use super::super::matcher::estimate_shift;
use super::super::profile::{BandWeights, COARSE_STRIDE};
use super::super::*;
use super::{make_document, viewport_frame};

#[test]
fn preview_tile_carries_its_rendered_range_across_unflushed_growth() {
    let doc = make_document(400, 1600);
    let view_h = 440u32;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.feed(viewport_frame(&doc, 0, view_h, 0, 0, false, false));
    stitcher.set_preview_range_with_follow(0, 600, true);
    stitcher.refresh_preview().unwrap();

    let first_tile = stitcher.preview_tile().unwrap();
    assert_eq!(first_tile.source_start, 0);
    assert_eq!(first_tile.source_rows, view_h);
    assert_eq!(first_tile.total_height, view_h);

    // Grow without refreshing preview; existing tile must still carry its rendered bounds.
    let _ = stitcher.feed_shared(
        Arc::new(PooledImage::unpooled(viewport_frame(
            &doc, 220, view_h, 0, 0, false, false,
        ))),
        false,
    );
    let stale_tile = stitcher.preview_tile().unwrap();
    assert_eq!(stale_tile.source_start, 0);
    assert_eq!(stale_tile.source_rows, view_h);
    assert_eq!(stale_tile.total_height, view_h);
    assert!(stitcher.total_height() > view_h);
}

fn make_vertical_graph_doc(width: u32, height: u32, unique_amplitude: u8) -> RgbaImage {
    let mut doc = RgbaImage::new(width, height);
    for y in 0..height {
        let row_idx = y / 32;
        let ly = y % 32;
        for x in 0..width {
            let mut px = image::Rgba([28, 30, 34, 255]);
            // Left 80% is continuous colored vertical lanes (constant along y).
            if x < width * 4 / 5 && x >= 40 && x % 24 < 4 {
                let lane = (x / 24) as u8;
                px = image::Rgba([
                    40 + (lane.wrapping_mul(53) % 180),
                    60 + (lane.wrapping_mul(97) % 170),
                    100 + (lane.wrapping_mul(131) % 140),
                    255,
                ]);
            } else if x >= width - 140 && x < width - 20 {
                // Shared periodic row structure so wrong row multiples have sharp local minima.
                if ly == 8 && x < width - 80 {
                    px = image::Rgba([90, 96, 110, 255]);
                }
                // Narrow unique per-row payload inside band 7 only (~64 px wide, 8% of frame).
                if (10..26).contains(&ly) && x >= width - 92 && x < width - 28 {
                    let cell = (x - (width - 92)) / 4;
                    let hash = row_idx
                        .wrapping_mul(2654435761)
                        .wrapping_add(cell.wrapping_mul(1597334677));
                    let bucket = (hash >> 2) % 3;
                    if bucket != 0 {
                        let delta = ((hash >> 4) as u8) % unique_amplitude.max(1);
                        let base = if bucket == 1 { 70 } else { 130 };
                        px = image::Rgba([
                            base + delta,
                            base + delta / 2,
                            base.saturating_add(delta / 3),
                            255,
                        ]);
                    }
                }
            }
            doc.put_pixel(x, y, px);
        }
    }
    doc
}

#[test]
fn narrow_window_rejects_vertical_line_periodic_false_match() {
    let w = 800;
    let view_h = 640;
    let doc = make_vertical_graph_doc(w, 1200, 90);
    let prev = FrameProfile::from_image(viewport_frame(&doc, 0, view_h, 0, 0, false, false), 1.0);
    let curr =
        FrameProfile::from_image(viewport_frame(&doc, 224, view_h, 0, 0, false, false), 1.0);
    let fine_x = curr.fine_x_range(0, 0);
    let prev_weights = BandWeights::new(&prev, &fine_x);

    let dy = estimate_shift(&prev, &curr, 0, view_h, &fine_x, Some(128), &prev_weights)
        .expect("full search should recover shift outside narrow window");
    assert_eq!(dy, 224);
}

#[test]
fn near_ties_does_not_prefer_band_mismatched_periodic_shift() {
    let w = 800;
    let view_h = 640;
    // Moderate unique payload inside band 7: wrong periodic shift fails narrow-window
    // band quality (> 6.5) and stays within `standard_ok()` (~12 MAD), while true shift is 0.0.
    let doc = make_vertical_graph_doc(w, 1200, 32);
    let prev = FrameProfile::from_image(viewport_frame(&doc, 0, view_h, 0, 0, false, false), 1.0);
    let curr =
        FrameProfile::from_image(viewport_frame(&doc, 384, view_h, 0, 0, false, false), 1.0);
    let fine_x = curr.fine_x_range(0, 0);
    let prev_weights = BandWeights::new(&prev, &fine_x);

    let dy = estimate_shift(&prev, &curr, 0, view_h, &fine_x, Some(128), &prev_weights)
        .expect("should keep exact shift instead of band-mismatched near tie");
    assert_eq!(dy, 384);
}

#[test]
fn band_weights_subrange_matches_direct_pixel_gradients_and_stitches_with_sidebars() {
    let w = 640u32;
    let view_h = 480u32;
    let doc = make_document(w, 1200);
    let prev = FrameProfile::from_image(viewport_frame(&doc, 0, view_h, 0, 0, false, false), 1.0);
    let curr =
        FrameProfile::from_image(viewport_frame(&doc, 160, view_h, 0, 0, false, false), 1.0);

    let left_margin = 96u32;
    let right_margin = 80u32;
    let subrange = prev.fine_x_range(left_margin, right_margin);
    assert!(subrange.start > 0 && subrange.end < prev.fine_w);

    let weights = BandWeights::new(&prev, &subrange);
    let span = subrange.len();
    let mut expected_vg = vec![0.0_f32; view_h as usize];
    for (y, slot) in expected_vg.iter_mut().enumerate() {
        let row = &prev.fine_luma[y * prev.fine_w + subrange.start..y * prev.fine_w + subrange.end];
        let expected_hg = if span > 1 {
            row.windows(2)
                .map(|p| f32::from(p[1].abs_diff(p[0])))
                .sum::<f32>()
                / (span - 1) as f32
        } else {
            0.0
        };
        assert!(
            (weights.row_grad[y] - expected_hg).abs() < 1e-5,
            "row_grad[{y}] mismatch: {} vs {expected_hg}",
            weights.row_grad[y]
        );
        if y > 0 {
            let prev_row = &prev.fine_luma
                [(y - 1) * prev.fine_w + subrange.start..(y - 1) * prev.fine_w + subrange.end];
            *slot = prev_row
                .iter()
                .zip(row)
                .map(|(a, b)| f32::from(a.abs_diff(*b)))
                .sum::<f32>()
                / span as f32;
        }
    }
    for y in 0..view_h as usize {
        let vg = expected_vg[y].max(if y + 1 < view_h as usize {
            expected_vg[y + 1]
        } else {
            0.0
        });
        let expected_mw = weights.row_grad[y].min(vg);
        assert!(
            (weights.row_match_weight[y] - expected_mw).abs() < 1e-5,
            "row_match_weight[{y}] mismatch: {} vs {expected_mw}",
            weights.row_match_weight[y]
        );
    }
    for cy in 0..prev.coarse_h {
        let y0 = cy * COARSE_STRIDE;
        let y1 = (y0 + COARSE_STRIDE).min(view_h as usize);
        let expected_cw = weights.row_match_weight[y0..y1]
            .iter()
            .copied()
            .fold(0.0_f32, f32::max);
        assert!(
            (weights.coarse_weight[cy] - expected_cw).abs() < 1e-5,
            "coarse_weight[{cy}] mismatch: {} vs {expected_cw}",
            weights.coarse_weight[cy]
        );
    }

    let dy = estimate_shift(&prev, &curr, 0, view_h, &subrange, Some(120), &weights)
        .expect("narrowed fine_x should estimate shift cleanly");
    assert_eq!(dy, 160);
}

#[test]
fn normal_range_match_beats_tiny_overlap_extreme_shift() {
    let w = 640u32;
    let view_h = 500u32;
    let doc = make_document(w, 1200);
    let prev_img = viewport_frame(&doc, 0, view_h, 0, 0, false, false);
    let mut curr_img = viewport_frame(&doc, 100, view_h, 0, 0, false, false);
    // Copy bottom 70 rows of `prev` into top 70 rows of `curr` so `dy = 430` (86%)
    // has a verbatim 0.0-MAD tiny overlap.
    for y in 0..70u32 {
        for x in 0..w {
            curr_img.put_pixel(x, y, *prev_img.get_pixel(x, 430 + y));
        }
    }
    // Apply a localized hover tint in the middle of `curr` (~8% of viewport height)
    // so `dy = 100` has higher global MAD than `430`'s 0.0 yet still passes `standard_ok()`.
    for y in 220..260u32 {
        for x in 16..w - 16 {
            let mut p = *curr_img.get_pixel(x, y);
            p.0[0] = p.0[0].saturating_sub(18);
            p.0[1] = p.0[1].saturating_sub(12);
            p.0[2] = p.0[2].saturating_sub(8);
            curr_img.put_pixel(x, y, p);
        }
    }
    let prev = FrameProfile::from_image(prev_img, 1.0);
    let curr = FrameProfile::from_image(curr_img, 1.0);
    let fine_x = curr.fine_x_range(0, 0);
    let prev_weights = BandWeights::new(&prev, &fine_x);

    let dy = estimate_shift(
        &prev,
        &curr,
        0,
        view_h,
        &fine_x,
        Some(100),
        &prev_weights,
    )
    .expect("normal-range match should win over tiny-overlap extreme jump");
    assert_eq!(dy, 100);
}

#[test]
fn incremental_preview_matches_full_preview_slice_pixel_for_pixel() {
    let width = 760u32;
    let view_h = 460u32;
    let left_w = 120u32;
    let right_w = 140u32;
    let doc = make_document(width, 2800);
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.set_preview_range_with_follow(0, 1200, true);

    let build_frame = |scroll_y: u32| {
        let mut frame = viewport_frame(&doc, scroll_y, view_h, 44, 32, false, false);
        for y in 44..view_h - 32 {
            let is_chrome = y < 120 || y >= view_h - 80;
            for x in 0..left_w {
                let px = if x == left_w - 1 {
                    image::Rgba([65, 65, 70, 255])
                } else if is_chrome && y % 20 < 8 && (16..left_w - 16).contains(&x) {
                    image::Rgba([140, 160, 190, 255])
                } else {
                    image::Rgba([28, 30, 34, 255])
                };
                frame.put_pixel(x, y, px);
            }
            let r0 = width - right_w;
            for x in r0..width {
                let px = if x == r0 {
                    image::Rgba([65, 65, 70, 255])
                } else if is_chrome && y % 24 < 10 && (r0 + 16..width - 16).contains(&x) {
                    image::Rgba([180, 150, 110, 255])
                } else {
                    image::Rgba([32, 34, 38, 255])
                };
                frame.put_pixel(x, y, px);
            }
        }
        frame
    };

    for scroll_y in (0..=2200).step_by(110) {
        let _ = stitcher.feed(build_frame(scroll_y as u32));
        let tile = stitcher.preview_tile().expect("preview tile present");
        let full = stitcher
            .render_preview_slice(
                tile.image.width(),
                tile.source_start,
                tile.source_start + tile.source_rows,
            )
            .expect("full preview render succeeds");
        assert_eq!(
            tile.image.dimensions(),
            full.dimensions(),
            "dimensions mismatch at scroll_y={scroll_y}"
        );
        assert_eq!(
            tile.image.as_raw(),
            full.as_raw(),
            "incremental preview diverged at scroll_y={scroll_y} (total_h={})",
            stitcher.total_height()
        );
    }
}

#[test]
fn committed_anchor_releases_rgba_image_to_pool() {
    struct TestPool(std::sync::Mutex<Vec<Vec<u8>>>);
    impl TestPool {
        fn take(&self, _len: usize) -> Vec<u8> {
            self.0.lock().unwrap().pop().expect("recycled buffer")
        }
    }
    impl FrameBufferRecycler for TestPool {
        fn recycle(&self, buffer: Vec<u8>) {
            self.0.lock().unwrap().push(buffer);
        }
    }
    let pool = Arc::new(TestPool(std::sync::Mutex::new(Vec::new())));
    let recycler: Arc<dyn FrameBufferRecycler> = pool.clone();
    let doc = make_document(400, 1600);
    let view_h = 480u32;
    let mut stitcher = Stitcher::new(StitchConfig::default());

    let img0 = Arc::new(PooledImage::new(
        viewport_frame(&doc, 0, view_h, 0, 0, false, false),
        Some(recycler.clone()),
    ));
    let weak0 = Arc::downgrade(&img0);
    let ptr0 = img0.as_raw().as_ptr();
    let len0 = img0.as_raw().len();
    assert_eq!(
        stitcher.feed_shared(img0, false),
        FeedOutcome::Initial
    );
    // After initialization, stitcher.prev holds the only strong ref.
    assert_eq!(weak0.strong_count(), 1);

    // Scroll far enough to trigger commit_frame (commit_threshold = 480 / 3 = 160),
    // then one more frame so `prev` is replaced by img2.
    let img1 = Arc::new(PooledImage::new(
        viewport_frame(&doc, 200, view_h, 0, 0, false, false),
        Some(recycler.clone()),
    ));
    let weak1 = Arc::downgrade(&img1);
    let ptr1 = img1.as_raw().as_ptr();
    assert!(matches!(
        stitcher.feed_shared(img1, false),
        FeedOutcome::Stitched { .. }
    ));
    // `img1` is now `committed` AND `prev`; `committed` does not hold `PooledImage`,
    // only `prev` does, and `img0` has already been released.
    assert_eq!(weak0.strong_count(), 0);
    assert_eq!(weak1.strong_count(), 1);

    let img2 = Arc::new(PooledImage::new(
        viewport_frame(&doc, 260, view_h, 0, 0, false, false),
        Some(recycler.clone()),
    ));
    let weak2 = Arc::downgrade(&img2);
    assert!(matches!(
        stitcher.feed_shared(img2, false),
        FeedOutcome::Moved { .. }
    ));

    // After `img2` becomes `prev`, committed `img1` also has 0 image references left
    // and both recycled buffers sit in `pool`.
    assert_eq!(weak1.strong_count(), 0);
    assert_eq!(weak2.strong_count(), 1);
    let reused_a = pool.take(len0);
    let reused_b = pool.take(len0);
    let reused = [reused_a.as_ptr(), reused_b.as_ptr()];
    assert!(
        reused == [ptr0, ptr1] || reused == [ptr1, ptr0],
        "expected both recycled buffers ({ptr0:?}, {ptr1:?}), got {reused:?}"
    );
}

#[test]
fn anchor_caches_and_invalidates_band_weights_by_fine_x() {
    let doc = make_document(640, 800);
    let profile = Arc::new(FrameProfile::from_image(
        viewport_frame(&doc, 0, 480, 0, 0, false, false),
        1.0,
    ));
    let mut anchor = CommittedAnchor::new(profile.clone(), 0);
    let full = 0..profile.fine_w;
    let sub = 8..profile.fine_w.saturating_sub(8);

    let w1 = anchor.weights_for(&full);
    let w2 = anchor.weights_for(&full);
    assert!(Arc::ptr_eq(&w1, &w2));

    let w3 = anchor.weights_for(&sub);
    assert!(!Arc::ptr_eq(&w1, &w3));
    let w4 = anchor.weights_for(&sub);
    assert!(Arc::ptr_eq(&w3, &w4));
}

#[test]
fn left_sidebar_with_sparse_long_item_snaps_to_divider_without_swallowing_git_rail() {
    let width = 1920u32;
    let view_h = 600u32;
    let doc_h = 2600u32;
    let left_w = 250u32; // Divider at x=248..249; first rail at x=262..263
    let rail_x = left_w + 12;
    let left_bg = image::Rgba([38, 39, 39, 255]);
    let main_bg = image::Rgba([33, 33, 33, 255]);
    let divider = image::Rgba([53, 53, 53, 255]);
    let rail_color = image::Rgba([64, 85, 154, 255]);

    let mut center_doc = RgbaImage::from_pixel(width, doc_h, main_bg);
    for y in 0..doc_h {
        // Vertical blue git rail in the scrolling canvas.
        center_doc.put_pixel(rail_x, y, rail_color);
        center_doc.put_pixel(rail_x + 1, y, rail_color);

        // Commit dots at top (y < 700) and bottom (y > 1900), leaving a long
        // dot-free vertical-line stretch in y = 700..1900.
        let row_idx = y / 36;
        if !(700..=1900).contains(&y) && (y % 36 >= 14 && y % 36 < 22) {
            for x in rail_x.saturating_sub(4)..=rail_x + 160 {
                center_doc.put_pixel(x, y, image::Rgba([115, 160, 220, 255]));
            }
        }
        // Rich commit list content to the right of the git rail.
        if y % 36 >= 10 && y % 36 < 24 {
            for x in (rail_x + 180)..(width - 40) {
                let cell = x / 8;
                if (row_idx.wrapping_mul(29) + cell) % 3 != 0 && x % 8 < 5 {
                    center_doc.put_pixel(
                        x,
                        y,
                        image::Rgba([
                            175 + ((row_idx * 19) % 60) as u8,
                            185 + ((cell * 13) % 55) as u8,
                            205,
                            255,
                        ]),
                    );
                }
            }
        }
    }

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 48, 0, true, false);
        for y in 48..view_h {
            for x in 0..left_w {
                let mut p = if x >= left_w - 2 { divider } else { left_bg };
                // Short tree items ending at x=180 (70 px short of the divider).
                if (64..380).contains(&y)
                    && y % 32 >= 10
                    && y % 32 < 22
                    && (24..180).contains(&x)
                    && x % 7 < 4
                {
                    let item = y / 32;
                    p = image::Rgba([150 + ((item * 17) % 60) as u8, 175, 205, 255]);
                }
                // One sparse long filename extending up to x=225 (`earth-web @ 9e304d1`),
                // leaving its trailing end outside `x = 180 + pad_cols` unless snapped!
                if (170..182).contains(&y) && (180..225).contains(&x) && x % 6 < 4 {
                    p = image::Rgba([195, 195, 200, 255]);
                }
                // Bottom fixed gear icon.
                if (view_h - 40..view_h - 12).contains(&y) && (20..48).contains(&x) {
                    p = image::Rgba([140, 145, 155, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default().with_scale(2.0));
    for scroll_y in (0..=2000).step_by(80) {
        let _ = stitcher.feed(make_frame(scroll_y as u32));
    }

    let (fl, fr) = stitcher.fixed_sidebars();
    assert!(
        (left_w - 2..=left_w + 1).contains(&fl),
        "expected left sidebar to snap to divider at {left_w}, got fixed_left={fl}"
    );
    assert_eq!(fr, 0);

    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), (width, doc_h));
    // The sparse long filename's trailing tip (x = 215..247) must NOT repeat down the canvas.
    for y in 700..doc_h - 150 {
        for x in 215..left_w - 2 {
            assert_eq!(
                *assembled.get_pixel(x, y),
                left_bg,
                "repeated sidebar glyph leaked at ({x}, {y})"
            );
        }
    }
    // The blue vertical git rail and commit lines at x=262..263 must remain untouched
    // (shifted down by the 48 px sticky header in the assembled image).
    for y in view_h..doc_h {
        assert_eq!(
            *assembled.get_pixel(rail_x, y),
            *center_doc.get_pixel(rail_x, y - 48),
            "git rail corrupted at ({rail_x}, {y})"
        );
    }
}
