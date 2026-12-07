use super::*;
use super::matcher::estimate_shift;
use super::profile::{BandWeights, COARSE_STRIDE, raw_rows};

/// Build a rich synthetic long document with horizontal bars, text-like
/// vertical glyphs, optional sticky header/footer, and an optional moving
/// scrollbar on the right edge.
fn make_document(width: u32, content_height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, content_height);
    for y in 0..content_height {
        let band = y / 40;
        let bg = if band % 2 == 0 { 246u8 } else { 234u8 };
        for x in 0..width {
            let mut r = bg;
            let mut g = bg;
            let mut b = bg;
            // Distinct per-row color/pattern bars so shifts are unambiguous.
            let local_y = y % 40;
            if (10..26).contains(&local_y) && x >= 24 && x < width - 40 {
                // Pseudo-text blocks seeded by `band` and `x`.
                let cell = x / 10;
                let hash = band
                    .wrapping_mul(2654435761)
                    .wrapping_add(cell.wrapping_mul(1597334677));
                if hash % 3 != 0 && x % 10 < 7 {
                    r = ((band * 37) % 160 + 20) as u8;
                    g = ((band * 73) % 160 + 20) as u8;
                    b = ((band * 113) % 160 + 20) as u8;
                }
            }
            if local_y == 0 {
                r = 210;
                g = 215;
                b = 225;
            }
            img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    img
}

fn viewport_frame(
    doc: &RgbaImage,
    scroll_y: u32,
    view_h: u32,
    sticky_top: u32,
    sticky_bottom: u32,
    shadow: bool,
    scrollbar: bool,
) -> RgbaImage {
    let w = doc.width();
    let mut out = RgbaImage::new(w, view_h);
    let active_h = view_h - sticky_top - sticky_bottom;
    for y in 0..view_h {
        for x in 0..w {
            let mut px = if y < sticky_top {
                // Textured sticky header
                let v = if y == sticky_top - 1 {
                    80
                } else {
                    42 + ((x / 12 + y) % 5) as u8 * 15
                };
                image::Rgba([v, v + 10, v + 25, 255])
            } else if y >= view_h - sticky_bottom {
                // Textured sticky footer
                let ly = y - (view_h - sticky_bottom);
                let v = if ly == 0 {
                    90
                } else {
                    52 + ((x / 12 + ly) % 4) as u8 * 14
                };
                image::Rgba([v + 15, v, v + 5, 255])
            } else {
                let doc_y = (scroll_y + (y - sticky_top)).min(doc.height() - 1);
                let mut p = *doc.get_pixel(x, doc_y);
                // Simulate sticky header drop shadow on the top 6 px of content.
                if shadow && sticky_top > 0 && y - sticky_top < 6 {
                    let fade = (6 - (y - sticky_top)) as u8 * 8;
                    p.0[0] = p.0[0].saturating_sub(fade);
                    p.0[1] = p.0[1].saturating_sub(fade);
                    p.0[2] = p.0[2].saturating_sub(fade);
                }
                p
            };
            if scrollbar && x >= w - 12 && x < w - 2 {
                let thumb_y = (scroll_y * (view_h - 60) / doc.height().max(1)).min(view_h - 60);
                if y >= thumb_y && y < thumb_y + 50 {
                    px = image::Rgba([110, 110, 120, 255]);
                } else {
                    px = image::Rgba([225, 225, 228, 255]);
                }
            }
            out.put_pixel(x, y, px);
        }
    }
    let _ = active_h;
    out
}

#[test]
fn downward_scroll_stitches_exact_height_and_pixels() {
    let doc = make_document(400, 1800);
    let view_h = 480;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0, 20, 45, 110, 260, 450, 680, 910, 1120, 1320] {
        let frame = viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false);
        let _ = stitcher.feed(frame);
    }
    let result = stitcher.assemble().unwrap().unwrap();
    assert_eq!(result.dimensions(), (400, 1800));
    assert_eq!(result.as_raw(), doc.as_raw());
}

#[test]
fn upward_scroll_stitches_exact_height_and_pixels() {
    let doc = make_document(360, 1400);
    let view_h = 440;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [960, 820, 640, 460, 280, 120, 0] {
        let frame = viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false);
        let _ = stitcher.feed(frame);
    }
    let result = stitcher.assemble().unwrap().unwrap();
    assert_eq!(result.dimensions(), (360, 1400));
    let first = result
        .as_raw()
        .iter()
        .zip(doc.as_raw())
        .position(|(a, b)| a != b);
    assert_eq!(
        first.map(|index| (index / 4, index % 4)),
        None,
        "pixel mismatch"
    );
}

#[test]
fn changing_direction_preserves_the_complete_document() {
    let doc = make_document(360, 1800);
    let view_h = 440;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [520, 400, 220, 60, 0, 240, 600, 820, 1000, 1180, 1360] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false));
    }
    assert!(stitcher.content_shift() > 0);
    let result = stitcher.assemble().unwrap().unwrap();
    assert_eq!(result.dimensions(), doc.dimensions());
    assert_eq!(result.as_raw(), doc.as_raw());
}

#[test]
fn upward_scroll_keeps_sticky_margins_once() {
    let doc = make_document(420, 1300);
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [700, 884, 700, 520, 340, 120, 0] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 500, 48, 36, true, true));
    }
    let result = stitcher.assemble().unwrap().unwrap();
    assert_eq!(
        result.height(),
        1384,
        "margins={:?}",
        stitcher.fixed_margins()
    );
    assert_eq!(stitcher.fixed_margins(), (48, 36));
}

#[test]
fn sticky_header_footer_with_shadow_and_scrollbar_never_repeat() {
    let active_doc = make_document(420, 1300);
    let view_h = 500;
    let sticky_top = 48;
    let sticky_bottom = 36;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0, 90, 210, 360, 520, 700, 884] {
        let frame = viewport_frame(
            &active_doc,
            scroll_y,
            view_h,
            sticky_top,
            sticky_bottom,
            true,
            true,
        );
        let _ = stitcher.feed(frame);
    }
    let result = stitcher.assemble().unwrap().unwrap();
    let (ft, fb) = stitcher.fixed_margins();
    assert!(ft >= sticky_top - 4 && ft <= sticky_top + 4, "ft={ft}");
    assert!(
        fb >= sticky_bottom - 4 && fb <= sticky_bottom + 4,
        "fb={fb}"
    );
    assert_eq!(
        result.height(),
        1300 + sticky_top + sticky_bottom,
        "sticky bars should appear only once"
    );
}

#[test]
fn plain_white_header_is_not_misclassified_as_sticky_bar() {
    let mut doc = make_document(320, 1200);
    // Make top 100 rows plain white.
    for y in 0..100 {
        for x in 0..320 {
            doc.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0, 30, 60, 150, 300] {
        let frame = viewport_frame(&doc, scroll_y, 420, 0, 0, false, false);
        let _ = stitcher.feed(frame);
    }
    assert_eq!(stitcher.fixed_margins(), (0, 0));
}

#[test]
fn git_graph_vertical_lines_are_not_a_sticky_header() {
    let mut doc = RgbaImage::new(320, 1200);
    for y in 0..1200 {
        for x in 0..320 {
            let mut pixel = image::Rgba([20, 22, 28, 255]);
            if (24..300).contains(&x) && (x - 24) % 40 < 2 {
                let branch = (x - 24) / 40;
                pixel = image::Rgba([(60 + branch * 18) as u8, 90, 180, 255]);
            }
            if y % 80 < 8 {
                let band = y / 80;
                let cell = x / 12;
                pixel = image::Rgba([
                    40 + ((band * 17) % 160) as u8,
                    70 + (cell * 5) as u8,
                    120,
                    255,
                ]);
            }
            doc.put_pixel(x, y, pixel);
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in (0..=400).step_by(40) {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 400, 0, 0, false, false));
    }

    assert_eq!(stitcher.fixed_margins(), (0, 0));
}

#[test]
fn rubber_band_bounce_produces_no_duplication() {
    let doc = make_document(360, 1000);
    let view_h = 400;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    // Scroll down to bottom (600), bounce back to 540, then settle at 600.
    for scroll_y in [0, 150, 320, 500, 600, 540, 570, 600] {
        let frame = viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false);
        let _ = stitcher.feed(frame);
    }
    let result = stitcher.assemble().unwrap().unwrap();
    assert_eq!(result.dimensions(), (360, 1000));
    assert_eq!(result.as_raw(), doc.as_raw());
}

#[test]
fn fast_scroll_warns_and_recovers_when_scrolled_back() {
    let doc = make_document(360, 1600);
    let view_h = 400;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    assert!(matches!(
        stitcher.feed(viewport_frame(&doc, 0, view_h, 0, 0, false, false)),
        FeedOutcome::Initial
    ));
    assert!(matches!(
        stitcher.feed(viewport_frame(&doc, 160, view_h, 0, 0, false, false)),
        FeedOutcome::Stitched { .. } | FeedOutcome::Moved { .. }
    ));
    // Jump far past overlap -> TooFast warning
    let outcome = stitcher.feed(viewport_frame(&doc, 800, view_h, 0, 0, false, false));
    assert_eq!(outcome, FeedOutcome::Warning(ScrollWarning::TooFast));
    // Scroll back into overlap with anchor (340) -> recovers cleanly
    let recover = stitcher.feed(viewport_frame(&doc, 340, view_h, 0, 0, false, false));
    assert!(
        matches!(
            recover,
            FeedOutcome::Stitched { .. } | FeedOutcome::Moved { .. }
        ),
        "expected recovery, got {recover:?}"
    );
}

#[test]
fn dimension_change_is_an_explicit_failure() {
    let mut stitcher = Stitcher::new(StitchConfig::default());
    assert_eq!(
        stitcher.feed(RgbaImage::new(320, 240)),
        FeedOutcome::Initial
    );
    assert_eq!(
        stitcher.feed(RgbaImage::new(321, 240)),
        FeedOutcome::DimensionsChanged {
            expected: (320, 240),
            actual: (321, 240),
        }
    );
}

#[test]
fn reset_preview_never_reuses_revisions() {
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.feed(RgbaImage::new(320, 1200));
    let old_revision = stitcher.preview_revision();
    stitcher = Stitcher::new(StitchConfig::default());
    stitcher.feed(RgbaImage::new(320, 1200));
    assert_ne!(stitcher.preview_revision(), old_revision);
    assert_eq!(
        stitcher.preview_tile().unwrap().image.dimensions(),
        (320, 1)
    );
}

#[test]
fn canvas_accepts_frames_beyond_the_legacy_height_limit() {
    let mut stitcher = Stitcher::new(StitchConfig::default());
    assert!(matches!(
        stitcher.feed(RgbaImage::new(4, 30_001)),
        FeedOutcome::Initial
    ));
    assert_eq!(stitcher.total_height(), 30_001);
}

#[test]
fn disjoint_commits_are_rejected() {
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.width = 4;
    stitcher.frame_height = 100;
    let initial = Arc::new(FrameProfile::from_image(RgbaImage::new(4, 100), 1.0));
    stitcher.committed = Some(CommittedAnchor::new(initial, 0));
    stitcher.rows = PagedRows::new(4);
    stitcher.rows.append_down(0, &vec![0; 100 * 16]).unwrap();
    stitcher.below_rows = 100;

    let raw_img = RgbaImage::new(4, 100);
    let frame = Arc::new(FrameProfile::from_image(raw_img.clone(), 1.0));
    assert!(stitcher.commit_frame(frame.clone(), &raw_img, 150).is_err());
    assert_eq!(stitcher.total_height(), 100);
    assert_eq!(stitcher.committed.as_ref().unwrap().y, 0);

    stitcher.rows = PagedRows::new(4);
    stitcher.rows.prepend_up(0, &vec![0; 100 * 16]).unwrap();
    stitcher.below_rows = 0;
    stitcher.above_rows = 100;
    assert!(stitcher.commit_frame(frame, &raw_img, -250).is_err());
    assert_eq!(stitcher.total_height(), 100);
    assert_eq!(stitcher.committed.as_ref().unwrap().y, 0);
}

#[test]
fn seam_scoring_ignores_scrollbar_pixels() {
    let mut frame = RgbaImage::new(400, 100);
    for y in 0..100 {
        for x in 0..400 {
            frame.put_pixel(x, y, image::Rgba([120, 120, 120, 255]));
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.width = 400;
    stitcher.frame_height = 100;
    stitcher.rows = PagedRows::new(400);
    stitcher
        .rows
        .append_down(0, &vec![0; 100 * 400 * 4])
        .unwrap();
    stitcher.below_rows = 100;
    let mut row = frame.as_raw()[50 * 400 * 4..51 * 400 * 4].to_vec();
    row[390 * 4..391 * 4].fill(0);
    stitcher.rows.write_row(50, &row).unwrap();

    let seam = stitcher.best_seam_down(&frame, 0, 0, 0, 100).unwrap();
    assert_eq!(seam, 50);
}

#[test]
fn preview_at_canvas_end_uses_last_row() {
    let mut image = RgbaImage::new(320, 1200);
    for y in 0..1200 {
        for x in 0..320 {
            image.put_pixel(x, y, image::Rgba([x as u8, y as u8, 80, 255]));
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.feed(image.clone());
    stitcher.set_preview_range(1200, 100);
    stitcher.refresh_preview().unwrap();

    assert_eq!(stitcher.preview_range(), (1199, 1));
    let tile = stitcher.preview_tile().unwrap();
    assert_eq!(tile.image.dimensions(), (320, 1));
    assert_eq!(tile.image.as_raw(), &image.as_raw()[1199 * 320 * 4..]);
}

#[test]
fn fixed_margins_can_shrink_without_losing_active_rows() {
    let mut frame = RgbaImage::new(4, 300);
    for y in 0..300 {
        let value = (y % 251) as u8;
        for x in 0..4 {
            frame.put_pixel(x, y, image::Rgba([value, x as u8, y as u8, 255]));
        }
    }
    let profile = Arc::new(FrameProfile::from_image(frame.clone(), 1.0));
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.width = 4;
    stitcher.frame_height = 300;
    stitcher.fixed_top = 40;
    stitcher.fixed_bottom = 20;
    stitcher.above_rows = 60;
    stitcher.below_rows = 180;
    let mut active = Vec::new();
    for y in -60i32..180 {
        for x in 0..4 {
            active.extend_from_slice(&[y as u8, x as u8, 90, 255]);
        }
    }
    stitcher.rows = PagedRows::new(4);
    stitcher.rows.append_down(-60, &active).unwrap();
    stitcher.committed = Some(CommittedAnchor::new(profile.clone(), 17));
    stitcher.prev = Some(PendingAnchor::new(
        profile,
        Arc::new(PooledImage::unpooled(frame.clone())),
        23,
    ));
    stitcher.viewport_y = 23;
    stitcher.header_rows = raw_rows(&frame, 0, 40).to_vec();
    stitcher.footer_rows = raw_rows(&frame, 280, 300).to_vec();

    stitcher.apply_fixed_margins(24, 8, &frame).unwrap();

    assert_eq!(stitcher.fixed_margins(), (24, 8));
    assert_eq!(stitcher.above_rows, 76);
    assert_eq!(stitcher.below_rows, 192);
    assert_eq!(stitcher.total_height(), 300);
    assert_eq!(
        stitcher.rows.read_rows(-60, 240).unwrap().as_raw(),
        active.as_slice()
    );
    assert_eq!(stitcher.header_rows, raw_rows(&frame, 0, 24));
    assert_eq!(
        stitcher.rows.read_rows(-76, 16).unwrap().as_raw(),
        raw_rows(&frame, 24, 40)
    );
    assert_eq!(stitcher.footer_rows, raw_rows(&frame, 292, 300));
    assert_eq!(
        stitcher.rows.read_rows(180, 12).unwrap().as_raw(),
        raw_rows(&frame, 280, 292)
    );
    assert_eq!(stitcher.committed.as_ref().unwrap().y, 1);
    assert_eq!(stitcher.prev.as_ref().unwrap().y, 7);
    assert_eq!(stitcher.viewport_y, 7);
}

#[test]
fn small_sticky_margins_require_exact_votes() {
    assert_eq!(Stitcher::next_margin_vote(Some((2, 2)), 0), Some((0, 1)));
    assert_eq!(Stitcher::next_margin_vote(Some((0, 2)), 2), Some((2, 1)));
    assert_eq!(Stitcher::next_margin_vote(Some((0, 1)), 0), Some((0, 2)));
    assert_eq!(
        Stitcher::next_margin_vote(Some((48, MARGIN_CHANGE_VOTES)), 47),
        Some((48, MARGIN_CHANGE_VOTES))
    );
}

#[test]
fn zero_sticky_votes_clear_an_existing_header() {
    let doc = make_document(400, 1200);
    let prev_img = viewport_frame(&doc, 0, 300, 48, 0, false, false);
    let curr_img = viewport_frame(&doc, 40, 300, 0, 0, false, false);
    let prev = FrameProfile::from_image(prev_img.clone(), 1.0);
    let curr = FrameProfile::from_image(curr_img.clone(), 1.0);
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.width = 400;
    stitcher.frame_height = 300;
    stitcher.fixed_top = 48;
    stitcher.cand_top_votes = Some((48, 2));
    stitcher.cand_bottom_votes = Some((0, 2));
    stitcher.rows = PagedRows::new(400);
    stitcher
        .rows
        .append_down(0, raw_rows(&prev_img, 48, 300))
        .unwrap();
    stitcher.below_rows = 252;
    stitcher.header_rows = raw_rows(&prev_img, 0, 48).to_vec();

    stitcher.update_fixed_margins(&prev, &curr, &curr_img).unwrap();
    assert_eq!(stitcher.cand_top_votes, Some((0, 1)));
    assert_eq!(stitcher.fixed_margins(), (48, 0));
    for _ in 1..MARGIN_CHANGE_VOTES - 1 {
        stitcher.update_fixed_margins(&prev, &curr, &curr_img).unwrap();
        assert_eq!(stitcher.fixed_margins(), (48, 0));
    }
    stitcher.update_fixed_margins(&prev, &curr, &curr_img).unwrap();

    assert_eq!(stitcher.cand_top_votes, Some((0, MARGIN_CHANGE_VOTES)));
    assert_eq!(stitcher.fixed_margins(), (0, 0));
    assert!(stitcher.header_rows.is_empty());
    assert_eq!(stitcher.total_height(), 300);
}

#[test]
fn delayed_sticky_margins_keep_upward_origin() {
    let mut frame = RgbaImage::new(4, 300);
    for y in 0..300 {
        let value = (y % 251) as u8;
        for x in 0..4 {
            frame.put_pixel(x, y, image::Rgba([value, x as u8, y as u8, 255]));
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.width = 4;
    stitcher.frame_height = 300;
    stitcher.rows = PagedRows::new(4);
    stitcher.rows.append_down(-100, frame.as_raw()).unwrap();
    stitcher.above_rows = 100;
    stitcher.below_rows = 200;

    stitcher.apply_fixed_margins(40, 20, &frame).unwrap();

    assert_eq!(stitcher.fixed_margins(), (40, 20));
    assert_eq!(stitcher.above_rows, 60);
    assert_eq!(stitcher.content_shift(), 60);
    assert_eq!(stitcher.below_rows, 180);
    assert_eq!(stitcher.total_height(), 300);
    assert_eq!(stitcher.header_rows, raw_rows(&frame, 0, 40));
    assert_eq!(stitcher.footer_rows, raw_rows(&frame, 280, 300));
}

#[test]
fn upward_canvas_rows_and_flush_preserve_final_content_shift() {
    let doc = make_document(360, 1400);
    let view_h = 440;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [960, 820, 640, 460, 280, 120, 0, 35] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false));
    }
    let shift_before_flush = stitcher.content_shift();
    stitcher.flush_pending().unwrap();
    let shift = stitcher.content_shift();
    assert!(shift >= shift_before_flush);
    assert_eq!(shift, stitcher.above_rows);
    let assembled = stitcher.assemble().unwrap().unwrap();
    for y in 0..assembled.height() {
        let stride = assembled.width() as usize * 4;
        let offset = y as usize * stride;
        assert_eq!(
            stitcher.canvas_row(y).unwrap(),
            assembled.as_raw()[offset..offset + stride],
            "canvas row {y}"
        );
    }
}

#[test]
fn initial_frame_has_no_configured_height_limit() {
    let mut stitcher = Stitcher::new(StitchConfig::default());
    assert!(matches!(
        stitcher.feed(RgbaImage::new(32, 301)),
        FeedOutcome::Initial
    ));
    assert_eq!(stitcher.total_height(), 301);
    assert_eq!(stitcher.width(), 32);
}

#[test]
fn visible_preview_matches_its_assembled_source_rows() {
    let doc = make_document(640, 3200);
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in (0..=2700).step_by(200) {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 500, 0, 0, false, false));
    }
    stitcher.set_preview_range(700, 900);
    stitcher.refresh_preview().unwrap();
    let assembled = stitcher.assemble().unwrap().unwrap();
    let tile = stitcher.preview_tile().unwrap();
    assert_eq!(stitcher.preview_range(), (700, 900));
    assert!(tile.image.width() <= PREVIEW_MAX_WIDTH);
    for py in 0..tile.image.height() {
        let sy = 700
            + (u64::from(py) * u64::from(assembled.width()) / u64::from(tile.image.width()))
                as u32;
        for px in 0..tile.image.width() {
            let sx = (u64::from(px) * u64::from(assembled.width())
                / u64::from(tile.image.width())) as u32;
            assert_eq!(
                tile.image.get_pixel(px, py),
                assembled.get_pixel(sx, sy.min(1599)),
                "pixel ({px}, {py})"
            );
        }
    }
}

#[test]
fn annotation_frame_matches_the_final_canvas_with_sticky_margins() {
    let doc = make_document(320, 2400);
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in (0..=1000).step_by(100) {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 500, 40, 20, true, true));
    }
    stitcher.flush_pending().unwrap();
    let (paused, origin) = stitcher.annotation_frame().unwrap().unwrap();
    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(paused.dimensions(), (320, 500));
    assert_eq!(
        paused,
        image::imageops::crop_imm(
            &assembled,
            0,
            origin.clamp(0, assembled.height().saturating_sub(500) as i64) as u32,
            320,
            500,
        )
        .to_image()
    );
}

#[test]
fn annotation_frame_at_scrolls_back_to_earlier_content() {
    let doc = make_document(320, 2400);
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in (0..=1000).step_by(100) {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 500, 0, 0, false, false));
    }
    stitcher.flush_pending().unwrap();
    let assembled = stitcher.assemble().unwrap().unwrap();
    let live_origin = stitcher.viewport_origin_y();
    assert!(live_origin > 0, "downward capture must end below the top");

    let (top, origin) = stitcher.annotation_frame_at(0).unwrap().unwrap();
    assert_eq!(origin, 0);
    assert_eq!(
        top,
        image::imageops::crop_imm(&assembled, 0, 0, 320, 500).to_image()
    );

    let mid_origin = live_origin / 2;
    let (mid, origin) = stitcher.annotation_frame_at(mid_origin).unwrap().unwrap();
    assert_eq!(origin, mid_origin);
    assert_eq!(
        mid,
        image::imageops::crop_imm(&assembled, 0, mid_origin as u32, 320, 500).to_image()
    );

    let (_, clamped) = stitcher.annotation_frame_at(i64::MAX).unwrap().unwrap();
    assert_eq!(clamped, assembled.height().saturating_sub(500) as i64);
}

#[test]
fn long_canvas_keeps_the_visible_preview_bounded() {
    let doc = make_document(640, 32_000);
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in (0..=31_500).step_by(200) {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 500, 0, 0, false, false));
    }
    stitcher.flush_pending().unwrap();
    let assembled = stitcher.assemble().unwrap().unwrap();
    assert!(assembled.height() > 30_000);
    let tile = stitcher.preview_tile().unwrap();
    assert!(tile.image.width() <= PREVIEW_MAX_WIDTH);
    assert_eq!(tile.image.dimensions(), (320, 1));
}

#[test]
fn large_86_percent_jump_stitches_cleanly_when_unambiguous() {
    let doc = make_document(400, 1400);
    let view_h = 500;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    assert!(matches!(
        stitcher.feed(viewport_frame(&doc, 0, view_h, 0, 0, false, false)),
        FeedOutcome::Initial
    ));
    let outcome = stitcher.feed(viewport_frame(&doc, 430, view_h, 0, 0, false, false));
    assert!(
        matches!(
            outcome,
            FeedOutcome::Stitched { dy: 430, .. } | FeedOutcome::Moved { dy: 430 }
        ),
        "expected 86% jump to match, got {outcome:?}"
    );
    let outcome2 = stitcher.feed(viewport_frame(&doc, 860, view_h, 0, 0, false, false));
    assert!(
        matches!(
            outcome2,
            FeedOutcome::Stitched { dy: 430, .. } | FeedOutcome::Moved { dy: 430 }
        ),
        "expected second 86% jump to match, got {outcome2:?}"
    );
    let result = stitcher.assemble().unwrap().unwrap();
    assert_eq!(result.dimensions(), (400, 1360));
}

#[test]
fn floating_sidebar_overlay_does_not_trigger_too_fast() {
    let doc = make_document(480, 1400);
    let view_h = 440;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    let with_floating_widget = |scroll_y: u32| {
        let mut frame = viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false);
        // Draw a textured fixed widget covering ~18% on the right side.
        for y in 40..380 {
            for x in 380..468 {
                let v = if (x + y) % 10 < 5 { 30 } else { 220 };
                frame.put_pixel(x, y, image::Rgba([v, 60, 180, 255]));
            }
        }
        frame
    };
    assert!(matches!(
        stitcher.feed(with_floating_widget(0)),
        FeedOutcome::Initial
    ));
    for scroll_y in [110, 230, 360, 500, 640] {
        let outcome = stitcher.feed(with_floating_widget(scroll_y));
        assert!(
            matches!(
                outcome,
                FeedOutcome::Stitched { .. } | FeedOutcome::Moved { .. }
            ),
            "expected match despite floating widget at {scroll_y}, got {outcome:?}"
        );
    }
}

#[test]
fn narrow_centered_text_with_white_margins_still_rejects_disjoint_jump() {
    let mut doc = RgbaImage::from_pixel(480, 1400, image::Rgba([255, 255, 255, 255]));
    for y in 0..1400u32 {
        let band = y / 32;
        let local_y = y % 32;
        if (8..22).contains(&local_y) {
            for x in 190..290u32 {
                let mut h = band
                    .wrapping_mul(2654435761)
                    .wrapping_add((x / 8).wrapping_mul(1597334677));
                h ^= h >> 15;
                h = h.wrapping_mul(2246822519);
                if (h >> 16) % 3 != 0 {
                    let r = ((band * 53) % 160 + 15) as u8;
                    let g = ((band * 97) % 160 + 15) as u8;
                    let b = ((band * 139) % 160 + 15) as u8;
                    doc.put_pixel(x, y, image::Rgba([r, g, b, 255]));
                }
            }
        }
    }
    let view_h = 400;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    assert!(matches!(
        stitcher.feed(viewport_frame(&doc, 0, view_h, 0, 0, false, false)),
        FeedOutcome::Initial
    ));
    let outcome = stitcher.feed(viewport_frame(&doc, 700, view_h, 0, 0, false, false));
    assert_eq!(outcome, FeedOutcome::Warning(ScrollWarning::TooFast));
}

#[test]
fn subpixel_blur_still_matches_sharp_peak() {
    let doc = make_document(400, 1200);
    let view_h = 440;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    assert!(matches!(
        stitcher.feed(viewport_frame(&doc, 0, view_h, 0, 0, false, false)),
        FeedOutcome::Initial
    ));
    // Simulate mild subpixel vertical AA/jitter on the moving frame.
    let sharp = viewport_frame(&doc, 140, view_h, 0, 0, false, false);
    let mut blurred = sharp.clone();
    for y in 1..view_h - 1 {
        for x in 0..400 {
            let p0 = sharp.get_pixel(x, y).0;
            let p1 = sharp.get_pixel(x, y + 1).0;
            let mix = |a: u8, b: u8| ((u16::from(a) * 3 + u16::from(b)) / 4) as u8;
            blurred.put_pixel(
                x,
                y,
                image::Rgba([mix(p0[0], p1[0]), mix(p0[1], p1[1]), mix(p0[2], p1[2]), 255]),
            );
        }
    }
    let outcome = stitcher.feed(blurred);
    assert!(
        matches!(
            outcome,
            FeedOutcome::Stitched { dy, .. } | FeedOutcome::Moved { dy } if (dy - 140).abs() <= 1
        ),
        "expected subpixel blurred frame to match around 140, got {outcome:?}"
    );
}

#[test]
fn live_preview_follow_tracks_bottom_without_lag() {
    let doc = make_document(400, 1800);
    let view_h = 440;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    stitcher.feed(viewport_frame(&doc, 0, view_h, 0, 0, false, false));
    stitcher.set_preview_range_with_follow(0, 600, true);
    for scroll_y in [160, 360, 620, 900, 1180, 1360] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false));
        let (start, rows) = stitcher.preview_range();
        assert_eq!(start + rows, stitcher.total_height());
    }
}

#[test]
fn vertical_rails_do_not_trigger_fixed_margins() {
    let width = 480u32;
    let height = 2200u32;
    let mut doc = RgbaImage::from_pixel(width, height, image::Rgba([24, 26, 32, 255]));
    // 16 vertical git-graph rails covering the left half plus sparsely
    // spaced commit message rows (simulating dense branch lines where top
    // 40px can happen to contain only rails + 1 thin row).
    for y in 0..height {
        for lane in 0..16u32 {
            let rx = 20 + lane * 14;
            let r = 60 + ((lane * 37) % 170) as u8;
            let g = 80 + ((lane * 73) % 160) as u8;
            let b = 90 + ((lane * 113) % 150) as u8;
            for dx in 0..3 {
                doc.put_pixel(rx + dx, y, image::Rgba([r, g, b, 255]));
            }
        }
        if y % 56 >= 18 && y % 56 < 32 {
            let commit = y / 56;
            for x in 260..440u32 {
                if (x / 6 + commit) % 3 != 0 {
                    let c = 150 + ((commit * 29 + x) % 90) as u8;
                    doc.put_pixel(x, y, image::Rgba([c, c, 210, 255]));
                }
            }
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in (0..=1680).step_by(56) {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 500, 0, 0, false, false));
    }
    let _ = stitcher.feed(viewport_frame(&doc, 1700, 500, 0, 0, false, false));
    assert_eq!(stitcher.fixed_margins(), (0, 0));
    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), doc.dimensions());
    assert_eq!(assembled.as_raw(), doc.as_raw());
}

#[test]
fn toggling_fixed_top_mid_scroll_preserves_top_and_alignment() {
    let doc = make_document(400, 2400);
    let view_h = 500u32;
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 140, 300, 480, 680, 900] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false));
    }
    stitcher.flush_pending().unwrap();
    let mid_frame = viewport_frame(&doc, 900, view_h, 0, 0, false, false);
    // Simulate transient top/bottom detection mid-page and back to (0, 0),
    // including growing while `above_rows > 0`.
    stitcher.apply_fixed_margins(24, 16, &mid_frame).unwrap();
    stitcher.apply_fixed_margins(0, 0, &mid_frame).unwrap();
    stitcher.apply_fixed_margins(32, 0, &mid_frame).unwrap();
    stitcher.apply_fixed_margins(0, 0, &mid_frame).unwrap();

    for scroll_y in [1120u32, 1360, 1620, 1900] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, view_h, 0, 0, false, false));
    }
    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), doc.dimensions());
    assert_eq!(assembled.as_raw(), doc.as_raw());
}

#[test]
fn fixed_sidebars_keep_top_once_and_extend_background_below() {
    let width = 800u32;
    let view_h = 480u32;
    let doc_h = 1600u32;
    let left_w = 200u32;
    let right_w = 160u32;
    let center_doc = make_document(width, doc_h);
    let left_bg = image::Rgba([242, 244, 248, 255]);
    let right_bg = image::Rgba([245, 246, 250, 255]);
    let divider = image::Rgba([210, 214, 222, 255]);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            // Static left sidebar with menu items & 1 px right divider.
            for x in 0..left_w {
                let mut p = left_bg;
                if x == left_w - 1 {
                    p = divider;
                } else if y % 36 >= 10 && y % 36 < 22 && (16..left_w - 16).contains(&x) {
                    let item = y / 36;
                    if x % 9 < 6 {
                        p = image::Rgba([
                            40 + ((item * 19) % 80) as u8,
                            55,
                            95 + ((item * 23) % 90) as u8,
                            255,
                        ]);
                    }
                }
                img.put_pixel(x, y, p);
            }
            // Static right outline sidebar with 1 px left divider.
            let right_start = width - right_w;
            for x in right_start..width {
                let mut p = right_bg;
                if x == right_start {
                    p = divider;
                } else if y % 32 >= 8
                    && y % 32 < 18
                    && (right_start + 12..width - 24).contains(&x)
                {
                    let item = y / 32;
                    if x % 8 < 5 {
                        p = image::Rgba([70, 80 + ((item * 17) % 80) as u8, 120, 255]);
                    }
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 880, 1020, 1120] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }

    let (fl, fr) = stitcher.fixed_sidebars();
    assert!(fl >= left_w - 12 && fl <= left_w + 12, "fl={fl}");
    assert!(fr >= right_w - 12 && fr <= right_w + 12, "fr={fr}");

    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), (width, doc_h));

    let top_frame = make_frame(0);
    let left_layout = stitcher.left_sidebar.as_ref().expect("left layout");
    let right_layout = stitcher.right_sidebar.as_ref().expect("right layout");
    assert!(left_layout.top_h > 0 && left_layout.bottom_h > 0);
    assert!(right_layout.top_h > 0 && right_layout.bottom_h > 0);

    for y in 0..left_layout.top_h {
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in left_layout.top_h..doc_h - left_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(40, y), left_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(left_w - 1, y), divider, "y={y}");
    }
    for i in 0..left_layout.bottom_h {
        let fy = view_h - left_layout.bottom_h + i;
        let ay = doc_h - left_layout.bottom_h + i;
        for x in 0..left_w {
            assert_eq!(
                assembled.get_pixel(x, ay),
                top_frame.get_pixel(x, fy),
                "left bottom mismatch at ({x}, {ay})"
            );
        }
    }

    for y in 0..right_layout.top_h {
        for x in width - right_w..width {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in right_layout.top_h..doc_h - right_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(width - 40, y), right_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(width - right_w, y), divider, "y={y}");
    }
    for i in 0..right_layout.bottom_h {
        let fy = view_h - right_layout.bottom_h + i;
        let ay = doc_h - right_layout.bottom_h + i;
        for x in width - right_w..width {
            assert_eq!(
                assembled.get_pixel(x, ay),
                top_frame.get_pixel(x, fy),
                "right bottom mismatch at ({x}, {ay})"
            );
        }
    }

    for y in 0..doc_h {
        for x in left_w + 16..width - right_w - 24 {
            assert_eq!(
                assembled.get_pixel(x, y),
                center_doc.get_pixel(x, y),
                "center mismatch at ({x}, {y})"
            );
        }
    }
}

#[test]
fn plain_white_margins_are_not_treated_as_fixed_sidebars() {
    let width = 800u32;
    let doc_h = 1400u32;
    let mut doc = RgbaImage::from_pixel(width, doc_h, image::Rgba([255, 255, 255, 255]));
    for y in 0..doc_h {
        let band = y / 40;
        // Centered column 240..560 for most of the document, plus a full-width
        // textured banner at y=900..960 that must stay untouched.
        let x_range = if (900..960).contains(&y) {
            20..width - 20
        } else {
            240..560
        };
        for x in x_range {
            if y % 40 == 0 {
                doc.put_pixel(x, y, image::Rgba([220, 224, 232, 255]));
            } else if y % 40 >= 10 && y % 40 < 24 && x % 10 < 6 {
                let row_shade = ((y % 40 - 10) * 11) as u8;
                doc.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        40 + ((band * 31 + u32::from(row_shade)) % 160) as u8,
                        60 + ((band * 67) % 150) as u8,
                        110,
                        255,
                    ]),
                );
            }
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 120, 260, 420, 600, 780, 920] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 480, 0, 0, false, false));
    }
    assert_eq!(stitcher.fixed_sidebars(), (0, 0));
    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), doc.dimensions());
    assert_eq!(assembled.as_raw(), doc.as_raw());
}

#[test]
fn git_graph_adjacent_to_left_sidebar_is_not_swallowed_into_fixed_left() {
    // UGit layout: static left file tree (0..180), scrolling multi-lane git
    // graph (180..360) with vertical rails + horizontal connectors + dots,
    // scrolling commit list (360..760), and static right inspector (760..960).
    let width = 960u32;
    let view_h = 480u32;
    let doc_h = 1800u32;
    let left_w = 180u32;
    let right_w = 200u32;
    let bg = image::Rgba([28, 30, 36, 255]);
    let left_bg = image::Rgba([34, 36, 44, 255]);
    let right_bg = image::Rgba([32, 34, 42, 255]);
    let divider = image::Rgba([62, 66, 78, 255]);

    let mut center_doc = RgbaImage::from_pixel(width, doc_h, bg);
    for y in 0..doc_h {
        let row_idx = y / 36;
        // 10 dense vertical branch rails right next to the left sidebar.
        for lane in 0..10u32 {
            let rx = left_w + 16 + lane * 16;
            let color = image::Rgba([
                80 + ((lane * 47) % 160) as u8,
                90 + ((lane * 83) % 150) as u8,
                110 + ((lane * 113) % 130) as u8,
                255,
            ]);
            for dx in 0..2 {
                center_doc.put_pixel(rx + dx, y, color);
            }
        }
        // Commit dot + horizontal branch line every 36 px.
        if y % 36 >= 14 && y % 36 < 20 {
            let active_lane = row_idx % 10;
            let dot_x = left_w + 16 + active_lane * 16;
            for x in dot_x..left_w + 176 {
                center_doc.put_pixel(x, y, image::Rgba([220, 180, 90, 255]));
            }
        }
        // Commit message / author / hash columns.
        if y % 36 >= 10 && y % 36 < 24 {
            for x in 380..730u32 {
                let cell = x / 8;
                if (row_idx.wrapping_mul(31) + cell) % 3 != 0 && x % 8 < 5 {
                    center_doc.put_pixel(
                        x,
                        y,
                        image::Rgba([
                            180 + ((row_idx * 23) % 60) as u8,
                            185 + ((cell * 17) % 55) as u8,
                            205,
                            255,
                        ]),
                    );
                }
            }
        }
    }

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            for x in 0..left_w {
                let mut p = left_bg;
                if x == left_w - 1 {
                    p = divider;
                } else if y % 32 >= 8 && y % 32 < 20 && (16..left_w - 18).contains(&x) && x % 8 < 5 {
                    let item = y / 32;
                    p = image::Rgba([140 + ((item * 17) % 80) as u8, 175, 210, 255]);
                }
                img.put_pixel(x, y, p);
            }
            let r0 = width - right_w;
            for x in r0..width {
                let mut p = right_bg;
                if x == r0 {
                    p = divider;
                } else if y % 40 >= 10 && y % 40 < 22 && (r0 + 16..width - 20).contains(&x) && x % 7 < 4 {
                    let item = y / 40;
                    p = image::Rgba([170, 150 + ((item * 29) % 80) as u8, 200, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 880, 1100, 1320] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }
    let (fl, fr) = stitcher.fixed_sidebars();
    assert!(fl <= left_w + 8, "git graph swallowed into fixed_left={fl}");
    assert!(fr >= right_w - 12 && fr <= right_w + 12, "fr={fr}");

    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), (width, doc_h));
    // Verify git-graph rails and commit dots remain intact below viewport.
    for y in view_h..doc_h {
        for x in left_w + 16..left_w + 176 {
            assert_eq!(
                assembled.get_pixel(x, y),
                center_doc.get_pixel(x, y),
                "git graph pixel lost at ({x}, {y})"
            );
        }
    }
}

#[test]
fn narrow_static_right_sidebar_does_not_flap_to_zero() {
    let width = 760u32;
    let view_h = 480u32;
    let doc_h = 1600u32;
    let sticky_top = 48u32;
    let right_w = 72u32;
    let center_doc = make_document(width, doc_h);
    let right_bg = image::Rgba([28, 30, 36, 255]);
    let divider = image::Rgba([70, 74, 86, 255]);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, sticky_top, 0, true, false);
        let r0 = width - right_w;
        for y in sticky_top..view_h {
            for x in r0..width {
                let mut p = right_bg;
                if x == r0 {
                    p = divider;
                } else if y % 48 >= 14 && y % 48 < 26 && (r0 + 10..width - 10).contains(&x) && x % 7 < 4 {
                    let item = y / 48;
                    p = image::Rgba([180, 160 + ((item * 19) % 70) as u8, 210, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    let mut locked_right = None;
    for scroll_y in [0u32, 80, 170, 270, 380, 500, 620, 740, 860, 980, 1100] {
        let _ = stitcher.feed(make_frame(scroll_y));
        let (_, fr) = stitcher.fixed_sidebars();
        if fr > 0 {
            if let Some(prev_fr) = locked_right {
                assert_eq!(fr, prev_fr, "right sidebar flapped from {prev_fr} to {fr}");
            }
            locked_right = Some(fr);
        } else {
            assert!(locked_right.is_none(), "right sidebar flapped back to 0");
        }
    }
    assert!(locked_right.is_some(), "expected right sidebar to lock");
}

#[test]
fn dense_git_graph_matches_true_shift_without_false_negative_or_rail_ties() {
    // GitKraken center-pane layout: wide dark left branch-label zone,
    // dense 16-lane vertical rails across center, and narrow commit text on right.
    let width = 800u32;
    let view_h = 500u32;
    let doc_h = 2600u32;
    let sticky_top = 48u32;
    let mut doc = RgbaImage::from_pixel(width, doc_h, image::Rgba([24, 26, 32, 255]));
    for y in 0..doc_h {
        let row = y / 34;
        for lane in 0..16u32 {
            let rx = 240 + lane * 20;
            let c = image::Rgba([
                70 + ((lane * 43) % 170) as u8,
                80 + ((lane * 79) % 160) as u8,
                120 + ((lane * 107) % 120) as u8,
                255,
            ]);
            for dx in 0..2 {
                doc.put_pixel(rx + dx, y, c);
            }
        }
        if row % 5 == 0 && y % 34 >= 10 && y % 34 < 22 {
            for x in 32..190u32 {
                let mut h = row
                    .wrapping_mul(2654435761)
                    .wrapping_add((x / 6).wrapping_mul(1597334677));
                h ^= h >> 15;
                h = h.wrapping_mul(2246822519);
                if (h >> 16) % 3 != 0 && x % 6 < 4 {
                    doc.put_pixel(x, y, image::Rgba([90, 140, 210, 255]));
                }
            }
        }
        if y % 34 >= 12 && y % 34 < 22 {
            let lane = (row.wrapping_mul(7) ^ (row >> 2)) % 16;
            let cx = 240 + lane * 20;
            for x in cx..580 {
                doc.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        150 + ((row * 41) % 90) as u8,
                        120 + ((row * 67) % 100) as u8,
                        100 + ((row * 89) % 110) as u8,
                        255,
                    ]),
                );
            }
            for x in 600..780u32 {
                let mut h = row
                    .wrapping_mul(2246822519)
                    .wrapping_add((x / 6).wrapping_mul(3266489917));
                h ^= h >> 15;
                h = h.wrapping_mul(2246822519);
                if (h >> 16) % 2 == 0 && x % 6 < 4 {
                    doc.put_pixel(
                        x,
                        y,
                        image::Rgba([
                            150 + ((row * 31) % 90) as u8,
                            160 + ((row * 53) % 85) as u8,
                            210,
                            255,
                        ]),
                    );
                }
            }
        }
    }

    let mut stitcher = Stitcher::new(StitchConfig::default());
    // Include steady scrolls and a large 83% active-height jump (375 / 452 = 83%).
    for scroll_y in [0u32, 80, 160, 250, 625, 850, 1100, 1450, 1800, 2148] {
        let outcome = stitcher.feed(viewport_frame(&doc, scroll_y, view_h, sticky_top, 0, true, false));
        match outcome {
            FeedOutcome::Initial => {}
            FeedOutcome::Moved { dy } | FeedOutcome::Stitched { dy, .. } => {
                assert!(dy > 0, "unexpected negative dy={dy} at scroll_y={scroll_y}");
            }
            other => panic!("unexpected outcome at scroll_y={scroll_y}: {other:?}"),
        }
    }

    // A truly disjoint jump (no overlap) must still be rejected.
    let disjoint = stitcher.feed(viewport_frame(&doc, 0, view_h, sticky_top, 0, true, false));
    assert_eq!(disjoint, FeedOutcome::Warning(ScrollWarning::TooFast));

    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.height(), doc_h + sticky_top);
}

#[test]
fn fixed_sidebars_place_bottom_chrome_at_bottom_and_fill_middle() {
    let width = 840u32;
    let view_h = 480u32;
    let doc_h = 1600u32;
    let left_w = 210u32;
    let right_w = 180u32;
    let rail_w = 40u32;
    let center_doc = make_document(width, doc_h);
    let rail_bg = image::Rgba([26, 28, 34, 255]);
    let left_bg = image::Rgba([38, 41, 49, 255]);
    let right_bg = image::Rgba([34, 37, 45, 255]);
    let divider = image::Rgba([72, 76, 88, 255]);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            for x in 0..left_w {
                let mut p = if x < rail_w {
                    rail_bg
                } else if x == rail_w || x == left_w - 1 {
                    divider
                } else {
                    left_bg
                };
                if y < 140
                    && y % 28 >= 8
                    && y % 28 < 18
                    && (rail_w + 14..left_w - 16).contains(&x)
                    && x % 8 < 5
                {
                    p = image::Rgba([140, 175, 220, 255]);
                } else if (420..464).contains(&y)
                    && (10..left_w - 14).contains(&x)
                    && x % 10 < 6
                {
                    p = image::Rgba([200, 160, 90, 255]);
                }
                img.put_pixel(x, y, p);
            }
            let r0 = width - right_w;
            for x in r0..width {
                let mut p = if x == r0 { divider } else { right_bg };
                if y < 150
                    && y % 30 >= 8
                    && y % 30 < 18
                    && (r0 + 14..width - 14).contains(&x)
                    && x % 7 < 4
                {
                    p = image::Rgba([160, 200, 170, 255]);
                } else if (430..466).contains(&y)
                    && (r0 + 12..width - 12).contains(&x)
                    && x % 9 < 5
                {
                    p = image::Rgba([220, 120, 140, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 880, 1020, 1120] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }

    let assembled = stitcher.assemble().unwrap().unwrap();
    let disk = stitcher
        .assemble_disk()
        .unwrap()
        .unwrap()
        .read_rows(0, doc_h)
        .unwrap();
    assert_eq!(assembled.as_raw(), disk.as_raw());
    assert_eq!(assembled.dimensions(), (width, doc_h));

    let top_frame = make_frame(0);
    let left_layout = stitcher.left_sidebar.as_ref().expect("left layout");
    let right_layout = stitcher.right_sidebar.as_ref().expect("right layout");
    assert_eq!(left_layout.top_h, 130);
    assert_eq!(left_layout.bottom_h, 60);
    assert_eq!(right_layout.top_h, 138);
    assert_eq!(right_layout.bottom_h, 50);

    // Top remains at top; middle preserves dual-pane fill + dividers; bottom chrome moves to bottom.
    for y in 0..left_layout.top_h {
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in left_layout.top_h..doc_h - left_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(16, y), rail_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(rail_w, y), divider, "y={y}");
        assert_eq!(*assembled.get_pixel(100, y), left_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(left_w - 1, y), divider, "y={y}");
    }
    for i in 0..left_layout.bottom_h {
        let fy = view_h - left_layout.bottom_h + i;
        let ay = doc_h - left_layout.bottom_h + i;
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, ay), top_frame.get_pixel(x, fy));
        }
    }
    for y in right_layout.top_h..doc_h - right_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(width - right_w, y), divider, "y={y}");
        assert_eq!(*assembled.get_pixel(width - 40, y), right_bg, "y={y}");
    }
    for i in 0..right_layout.bottom_h {
        let fy = view_h - right_layout.bottom_h + i;
        let ay = doc_h - right_layout.bottom_h + i;
        for x in width - right_w..width {
            assert_eq!(assembled.get_pixel(x, ay), top_frame.get_pixel(x, fy));
        }
    }
    let (paused, origin) = stitcher.annotation_frame().unwrap().unwrap();
    assert_eq!(
        paused,
        image::imageops::crop_imm(&assembled, 0, origin as u32, width, view_h).to_image()
    );
}

#[test]
fn fixed_sidebar_with_empty_bottom_keeps_top_and_extends_fill() {
    let width = 760u32;
    let view_h = 480u32;
    let doc_h = 1500u32;
    let left_w = 180u32;
    let left_bg = image::Rgba([34, 36, 44, 255]);
    let divider = image::Rgba([70, 74, 86, 255]);
    let center_doc = make_document(width, doc_h);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            for x in 0..left_w {
                let mut p = if x == left_w - 1 { divider } else { left_bg };
                if y < 220
                    && y % 28 >= 8
                    && y % 28 < 18
                    && (14..left_w - 14).contains(&x)
                    && x % 8 < 5
                {
                    p = image::Rgba([150, 180, 220, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 860, 1020] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }
    let assembled = stitcher.assemble().unwrap().unwrap();
    let (left_top_h, left_bottom_h) = stitcher
        .left_sidebar
        .as_ref()
        .map_or((0, 0), |s| (s.top_h, s.bottom_h));
    assert_eq!(left_bottom_h, 0);
    let top_frame = make_frame(0);
    for y in 0..left_top_h {
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in left_top_h..doc_h {
        assert_eq!(*assembled.get_pixel(40, y), left_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(left_w - 1, y), divider, "y={y}");
    }
}

#[test]
fn right_sidebar_recovers_after_pre_scroll_change_and_cursor_hover() {
    let width = 960u32;
    let view_h = 480u32;
    let doc_h = 2400u32;
    let right_w = 240u32;
    let right_bg = image::Rgba([33, 35, 42, 255]);
    let divider = image::Rgba([72, 76, 88, 255]);
    let center_doc = make_document(width, doc_h);

    let draw_right = |img: &mut RgbaImage, variant: u32, hover_band: Option<u32>| {
        let r0 = width - right_w;
        for y in 0..view_h {
            for x in r0..width {
                let mut p = if x == r0 { divider } else { right_bg };
                if y < 180
                    && y % 30 >= 8
                    && y % 30 < 18
                    && (r0 + 16..width - 16).contains(&x)
                    && x % 8 < 5
                {
                    p = if variant == 0 {
                        image::Rgba([140, 190, 230, 255])
                    } else {
                        image::Rgba([225, 175, 110, 255])
                    };
                } else if (430..466).contains(&y)
                    && (r0 + 16..width - 16).contains(&x)
                    && x % 8 < 5
                {
                    p = image::Rgba([180, 210, 160, 255]);
                }
                if let Some(hy) = hover_band
                    && (hy..hy + 44).contains(&y)
                    && (r0 + 12..width - 12).contains(&x)
                {
                    p = image::Rgba([95, 105, 125, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    // Frame 0: initial state before a user clicks a different commit & hovers.
    let mut frame0 = viewport_frame(&center_doc, 0, view_h, 0, 0, false, false);
    draw_right(&mut frame0, 0, None);
    assert!(matches!(stitcher.feed(frame0), FeedOutcome::Initial));

    // Frame 1 (idle): right sidebar switched to variant 1 and hovered before scrolling starts.
    let mut idle = viewport_frame(&center_doc, 0, view_h, 0, 0, false, false);
    draw_right(&mut idle, 1, Some(100));
    let _ = stitcher.feed(idle);

    // Next 2 scrolling frames have transient cursor hover across the right sidebar, then 12 clean scrolling frames.
    for (idx, scroll_y) in (80..=1880).step_by(120).enumerate() {
        let mut frame = viewport_frame(&center_doc, scroll_y as u32, view_h, 0, 0, false, false);
        let hover = (idx < 2).then_some(140 + (idx as u32) * 60);
        draw_right(&mut frame, 1, hover);
        let _ = stitcher.feed(frame);
    }

    let (_, fr) = stitcher.fixed_sidebars();
    assert!(
        fr >= right_w - 16 && fr <= right_w + 16,
        "expected right sidebar to recover and lock, got fr={fr}"
    );
    let assembled = stitcher.assemble().unwrap().unwrap();
    let right_layout = stitcher.right_sidebar.as_ref().expect("right layout");
    assert!(right_layout.bottom_h > 0);
    // Middle of the stitched right sidebar must stay uniformly filled, never repeating variant 1 items.
    for y in right_layout.top_h..assembled.height() - right_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(width - 80, y), right_bg, "y={y}");
    }
}

#[test]
fn wide_retina_right_sidebar_locks_despite_one_fine_column_scrollbar_jitter() {
    let width = 2400u32;
    let view_h = 600u32;
    let doc_h = 2400u32;
    let right_w = 520u32;
    let right_bg = image::Rgba([33, 33, 33, 255]);
    let divider = image::Rgba([68, 68, 68, 255]);
    let center_doc = make_document(width, doc_h);

    let mut stitcher = Stitcher::new(StitchConfig::default().with_scale(2.0));
    for (idx, scroll_y) in (0..=1800).step_by(150).enumerate() {
        let mut frame = viewport_frame(&center_doc, scroll_y as u32, view_h, 0, 0, false, false);
        let r0 = width - right_w;
        for y in 0..view_h {
            for x in r0..width {
                let mut p = if x == r0 { divider } else { right_bg };
                if y < 260
                    && y % 34 >= 8
                    && y % 34 < 20
                    && (r0 + 24..width - 24).contains(&x)
                    && x % 10 < 6
                {
                    p = image::Rgba([190, 175, 120, 255]);
                }
                frame.put_pixel(x, y, p);
            }
            // Scrollbar thumb inside the right-sidebar edge jitters in width by 12 px across frames.
            let sb_w = if idx % 2 == 0 { 4 } else { 16 };
            if (60 + idx as u32 * 20..180 + idx as u32 * 20).contains(&y) {
                for x in r0 + 2..r0 + 2 + sb_w {
                    frame.put_pixel(x, y, image::Rgba([130, 130, 130, 255]));
                }
            }
        }
        let _ = stitcher.feed(frame);
    }

    let (_, fr) = stitcher.fixed_sidebars();
    assert!(
        fr >= right_w - 24 && fr <= right_w + 16,
        "expected wide right sidebar to lock despite scrollbar jitter, got fr={fr}"
    );
}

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
    let pool = snapit_capture::FrameBufferPool::new(4);
    let doc = make_document(400, 1600);
    let view_h = 480u32;
    let mut stitcher = Stitcher::new(StitchConfig::default());

    let img0 = Arc::new(PooledImage::new(
        viewport_frame(&doc, 0, view_h, 0, 0, false, false),
        Some(pool.clone()),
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
        Some(pool.clone()),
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
        Some(pool.clone()),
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
    assert_eq!(reused_a.as_ptr(), ptr1);
    assert_eq!(reused_b.as_ptr(), ptr0);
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
