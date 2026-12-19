use super::super::*;
use super::{make_document, viewport_frame};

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

