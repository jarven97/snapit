use super::blend::{blend_cursor, blend_hdr_pixel, blend_pixel, checked_dib_size, needs_pointer_redraw};
use super::*;

#[test]
fn cursor_dib_size_is_checked() {
    assert_eq!(checked_dib_size(32, 32), Some(32 * 32 * 4));
    assert_eq!(checked_dib_size(0, 32), Some(0));
    assert!(checked_dib_size(-1, 32).is_none());
    assert!(checked_dib_size(i32::MAX, i32::MAX).is_none());
}

#[test]
fn hdr_blending_keeps_the_frame_in_linear_scrgb() {
    let mut raw = vec![0; 4 * 4 * 6];
    blend_hdr_pixel(4, &mut raw, 1, 1, [1.0, 0.5, 0.25], 1.0);
    let image = HdrImage::new(4, 4, raw, 203.0).with_sdr_white(203.0);
    assert_eq!(image.reference_white_nits(), 203.0);
    assert_eq!(image.sdr_white_nits(), 203.0);
    assert_eq!(image.pixel_f32(1, 1), [1.0, 0.5, 0.25]);
    assert_eq!(image.pixel_f32(0, 0), [0.0; 3]);
}

#[test]
fn click_positions_map_from_global_monitor_units_to_physical_pixels() {
    let region = Region::new(10.0, 20.0, 100.0, 50.0);
    assert_eq!(
        click_center(1_920, 100, region, (1_935, 145), 200, 100),
        (10.0, 50.0)
    );
    assert_eq!(click_ratio(1_920, 100, region, (1_935, 145)), (0.05, 0.5));
}

#[test]
fn live_clicks_snapshot_computes_progress_and_prunes_expired_entries() {
    let now = Instant::now();
    let live: LiveClicks = Arc::new(Mutex::new(vec![
        LiveClick {
            x_ratio: 0.25,
            y_ratio: 0.75,
            started: now - Duration::from_millis(225),
        },
        LiveClick {
            x_ratio: 0.5,
            y_ratio: 0.5,
            started: now - CLICK_DURATION,
        },
    ]));
    let active = snapshot_live_clicks(&live, now);
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].x_ratio, 0.25);
    assert_eq!(active[0].y_ratio, 0.75);
    assert!((active[0].progress - 0.5).abs() < 1e-6);
    assert_eq!(live.lock().unwrap().len(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_pointer_location_uses_a_real_event() {
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::CGEvent;

    let event = CGEvent::new(None).expect("mouse event");
    let expected = CGPoint::new(321.5, 654.25);
    CGEvent::set_location(Some(&event), expected);
    assert_eq!(CGEvent::location(Some(&event)), expected);
}

fn render_effect(effect: ClickEffect, progress: f64) -> RgbaImage {
    let mut image = RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 255]));
    effect.visit_preview(progress, 1.0, |x, y, color, opacity| {
        blend_pixel(image.get_pixel_mut(x, y), color, opacity);
    });
    image
}

#[test]
fn click_effects_draw_distinct_shapes() {
    let ring = render_effect(ClickEffect::Ring, 0.0);
    assert_eq!(ring.get_pixel(32, 20).0, [238, 155, 44, 255]);
    assert_eq!(ring.get_pixel(32, 32).0, [0, 0, 0, 255]);

    let dot = render_effect(ClickEffect::Dot, 0.0);
    assert_eq!(dot.get_pixel(32, 32).0, [238, 155, 44, 255]);
    assert_eq!(dot.get_pixel(32, 20).0, [0, 0, 0, 255]);

    let cross = render_effect(ClickEffect::Cross, 0.0);
    assert_eq!(cross.get_pixel(32, 32).0, [238, 155, 44, 255]);
    assert_eq!(cross.get_pixel(32, 24).0, [238, 155, 44, 255]);
    assert_eq!(cross.get_pixel(40, 40).0, [0, 0, 0, 255]);

    let burst = render_effect(ClickEffect::Burst, 0.0);
    assert_eq!(burst.get_pixel(46, 32).0, [238, 155, 44, 255]);
    assert_eq!(burst.get_pixel(32, 32).0, [0, 0, 0, 255]);
}

#[test]
fn every_click_effect_draws_and_fades_out() {
    for effect in ClickEffect::ALL {
        let image = render_effect(effect, 0.0);
        assert!(
            image.pixels().any(|pixel| pixel.0 != [0, 0, 0, 255]),
            "{effect:?} did not draw"
        );
        let image = render_effect(effect, 1.0);
        assert!(
            image.pixels().all(|pixel| pixel.0 == [0, 0, 0, 255]),
            "{effect:?} did not fade out"
        );
    }
}

#[test]
fn particle_and_glow_effects_emit_multiple_colors() {
    for effect in [
        ClickEffect::Sparkle,
        ClickEffect::Firework,
        ClickEffect::Comet,
        ClickEffect::Confetti,
        ClickEffect::Bloom,
        ClickEffect::Aurora,
        ClickEffect::Prism,
        ClickEffect::Orbit,
        ClickEffect::Radar,
        ClickEffect::Stardust,
        ClickEffect::Rocket,
        ClickEffect::Nebula,
        ClickEffect::Rainbow,
    ] {
        let mut colors = std::collections::HashSet::new();
        effect.visit_preview(0.0, 1.0, |_, _, color, _| {
            colors.insert(color);
        });
        assert!(colors.len() > 1, "{effect:?} did not emit multiple colors");
    }
}

#[test]
fn compositing_reuses_unique_allocations_and_copies_shared_frames() {
    let image = Arc::new(RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255])));
    let allocation = image.as_raw().as_ptr();
    let output = sdr_pixels_for_composite(image);
    assert_eq!(output.as_raw().as_ptr(), allocation);

    let image = Arc::new(RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255])));
    let shared = image.clone();
    let output = sdr_pixels_for_composite(shared);
    assert_ne!(output.as_raw().as_ptr(), image.as_raw().as_ptr());
    assert!(image.pixels().all(|pixel| pixel.0 == [10, 20, 30, 255]));

    let raw = vec![0; 4 * 4 * 6];
    let allocation = raw.as_ptr();
    let image = Arc::new(HdrImage::new(4, 4, raw, 203.0));
    let output = hdr_pixels_for_composite(image);
    assert_eq!(output.raw.as_ptr(), allocation);
    assert_eq!((output.width, output.height), (4, 4));
    assert_eq!(output.reference_white, 203.0);
}

#[test]
fn unchanged_visible_cursor_still_needs_compositing() {
    assert!(needs_pointer_redraw(0, 0, false, true));
    assert!(!needs_pointer_redraw(0, 0, false, false));
    assert!(needs_pointer_redraw(0, 1, false, false));
    assert!(needs_pointer_redraw(1, 0, false, false));
    assert!(needs_pointer_redraw(0, 0, true, false));
}

#[cfg(target_os = "windows")]
#[test]
fn windows_timeout_redraws_use_the_latest_clean_frame() {
    let Some(monitor) = snapit_capture::monitors()
        .ok()
        .and_then(|monitors| monitors.into_iter().next())
    else {
        return;
    };
    let region = Region::new(0.0, 0.0, 8.0, 8.0);
    let mut state = PointerState::new(
        monitor.id,
        region,
        None,
        true,
        false,
        true,
        ClickEffect::Dot,
        Arc::new(Mutex::new(Vec::new())),
    );
    // No pointer redraw is needed yet: the incoming allocation is returned
    // directly, but its clean pixels are retained for later timeouts.
    state.cursor_dirty = false;
    let clean = Arc::new(RgbaImage::from_pixel(8, 8, image::Rgba([10, 20, 30, 255])));
    let unchanged = state.apply(FrameData::Sdr(clean.clone()), Duration::ZERO);
    assert!(matches!(unchanged, FrameData::Sdr(ref image) if Arc::ptr_eq(image, &clean)));
    assert!(
        matches!(state.base, Some(FrameData::Sdr(ref image)) if Arc::ptr_eq(image, &clean))
    );

    // Even the monitor-unavailable early return refreshes the retained base.
    let latest = Arc::new(RgbaImage::from_pixel(8, 8, image::Rgba([30, 20, 10, 255])));
    state.monitor = None;
    state.apply(FrameData::Sdr(latest.clone()), Duration::from_millis(1));
    assert!(
        matches!(state.base, Some(FrameData::Sdr(ref image)) if Arc::ptr_eq(image, &latest))
    );
    state.monitor = Some(monitor.clone());

    let mut cursor = RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
    cursor.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    state.cursor = Some(CursorState {
        handle: 1,
        visible: true,
        image: Some(cursor),
        hotspot: (0.0, 0.0),
    });
    state.position = Some((monitor.x + 1, monitor.y + 1));
    state.cursor_dirty = true;
    state.pointer_dirty = true;
    let drawn = state
        .apply_timeout(Duration::from_millis(10))
        .expect("cursor movement redraw");
    let FrameData::Sdr(drawn) = drawn else {
        panic!("cursor redraw changed the frame variant");
    };
    assert_eq!(drawn.get_pixel(1, 1).0, [255, 0, 0, 255]);
    assert_eq!(drawn.get_pixel(5, 5).0, [30, 20, 10, 255]);

    // Moving again must erase the old cursor by starting from `latest`, not
    // from the previously composited timeout frame.
    state.position = Some((monitor.x + 4, monitor.y + 1));
    state.cursor_dirty = true;
    state.pointer_dirty = true;
    let moved = state
        .apply_timeout(Duration::from_millis(20))
        .expect("second cursor redraw");
    let FrameData::Sdr(moved) = moved else {
        panic!("cursor redraw changed the frame variant");
    };
    assert_eq!(moved.get_pixel(1, 1).0, [30, 20, 10, 255]);
    assert_eq!(moved.get_pixel(4, 1).0, [255, 0, 0, 255]);

    // Clicks use the same clean base, and the final redraw removes the
    // expired effect without removing the cursor.
    state.clicks.push(Click {
        position: (monitor.x + 5, monitor.y + 5),
        started: Duration::from_millis(20),
    });
    state.pointer_dirty = true;
    let clicked = state
        .apply_timeout(Duration::from_millis(20))
        .expect("click redraw");
    let FrameData::Sdr(clicked) = clicked else {
        panic!("click redraw changed the frame variant");
    };
    assert_eq!(
        clicked.get_pixel(5, 5).0,
        [
            crate::CLICK_COLOR[0],
            crate::CLICK_COLOR[1],
            crate::CLICK_COLOR[2],
            255
        ]
    );
    assert_eq!(clicked.get_pixel(4, 1).0, [255, 0, 0, 255]);

    state.pointer_dirty = true;
    let faded = state
        .apply_timeout(Duration::from_millis(500))
        .expect("expired click redraw");
    let FrameData::Sdr(faded) = faded else {
        panic!("click redraw changed the frame variant");
    };
    assert_eq!(faded.get_pixel(5, 5).0, [30, 20, 10, 255]);
    assert_eq!(faded.get_pixel(4, 1).0, [255, 0, 0, 255]);
    assert!(
        matches!(state.base, Some(FrameData::Sdr(ref image)) if Arc::ptr_eq(image, &latest))
    );
}

#[test]
fn cursor_blending_preserves_transparency() {
    let mut image = RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255]));
    let mut cursor = RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
    cursor.put_pixel(0, 0, image::Rgba([255, 0, 0, 128]));
    assert!(blend_cursor(&mut image, &cursor, 0, 0));
    assert_eq!(image.get_pixel(1, 1), &image::Rgba([0, 0, 0, 255]));
    assert_eq!(image.get_pixel(0, 0).0[0], 128);
}

#[test]
fn window_mode_click_mapping_follows_live_window_bounds() {
    let mut state = PointerState::new(
        0,
        Region::new(0.0, 0.0, 100.0, 100.0),
        Some(999),
        true,
        true,
        true,
        ClickEffect::Dot,
        Arc::new(Mutex::new(Vec::new())),
    );
    // Simulate a window moved onto a second display at global (2000, 300), size 200x100.
    state.cached_window_bounds = Some(Region::new(2000.0, 300.0, 200.0, 100.0));
    // Click at the center of that moved window: global (2100, 350).
    state.clicks.push(Click {
        position: (2100, 350),
        started: Duration::ZERO,
    });
    let frame = FrameData::Sdr(Arc::new(RgbaImage::from_pixel(
        100,
        50,
        image::Rgba([0, 0, 0, 255]),
    )));
    let drawn = state.apply(frame, Duration::ZERO);
    let FrameData::Sdr(img) = drawn else {
        panic!("expected SDR frame");
    };
    assert_eq!(
        img.get_pixel(50, 25).0,
        [
            crate::CLICK_COLOR[0],
            crate::CLICK_COLOR[1],
            crate::CLICK_COLOR[2],
            255
        ]
    );
    assert_eq!(img.get_pixel(5, 5).0, [0, 0, 0, 255]);
}

#[test]
fn static_window_click_animates_via_timeout_with_native_cursor() {
    let mut state = PointerState::new(
        0,
        Region::new(0.0, 0.0, 100.0, 100.0),
        Some(999),
        true,
        true,
        true,
        ClickEffect::Dot,
        Arc::new(Mutex::new(Vec::new())),
    );
    state.cached_window_bounds = Some(Region::new(100.0, 200.0, 100.0, 100.0));

    // Frame 0 arrives while idle (no clicks yet); must still retain clean base.
    let clean = Arc::new(RgbaImage::from_pixel(
        100,
        100,
        image::Rgba([20, 30, 40, 255]),
    ));
    let out = state.apply(FrameData::Sdr(clean.clone()), Duration::ZERO);
    assert!(matches!(out, FrameData::Sdr(ref img) if Arc::ptr_eq(img, &clean)));

    // Later click arrives with no new compositor frame -> timeout redraw must render it.
    state.clicks.push(Click {
        position: (150, 250),
        started: Duration::from_millis(50),
    });
    state.pointer_dirty = true;
    let drawn = state
        .apply_timeout(Duration::from_millis(50))
        .expect("static window timeout redraw must render click");
    let FrameData::Sdr(img) = drawn else {
        panic!("expected SDR frame");
    };
    assert_eq!(
        img.get_pixel(50, 50).0,
        [
            crate::CLICK_COLOR[0],
            crate::CLICK_COLOR[1],
            crate::CLICK_COLOR[2],
            255
        ]
    );

    // Once expired, timeout redraw cleanly restores the unmodified frame.
    state.pointer_dirty = true;
    let faded = state
        .apply_timeout(Duration::from_millis(600))
        .expect("expired click must restore clean frame");
    let FrameData::Sdr(img) = faded else {
        panic!("expected SDR frame");
    };
    assert_eq!(img.get_pixel(50, 50).0, [20, 30, 40, 255]);
}
