use super::super::*;
use super::{make_document, viewport_frame};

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

