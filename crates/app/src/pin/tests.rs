use super::*;

#[test]
fn pin_tiles_split_long_images_at_the_byte_budget() {
    for width in [1, 512, 1024, 2048, 4096] {
        let rows = tile_rows(width).unwrap();
        assert!((1..=MAX_TILE_ROWS).contains(&rows));
        assert!(rows as usize * width as usize * 4 <= TILE_BYTES);
    }

    let tiles = describe_pin_tiles(4096, 2300).unwrap();
    let heights: Vec<u32> = tiles.iter().map(|tile| tile.height).collect();
    assert_eq!(heights, vec![1024, 1024, 252]);
    assert_eq!(tiles[1].y, 1024);
    assert!(describe_pin_tiles(0, 2300).unwrap().is_empty());
    assert!(describe_pin_tiles(4096, 0).unwrap().is_empty());
}

#[test]
fn ultrawide_pin_tiles_stay_within_read_and_tile_budgets() {
    for width in [65_536, 65_537, 100_000, 1_000_000, TILE_BYTES as u32 / 4] {
        let rows = tile_rows(width).unwrap();
        if width > 65_536 {
            assert!(rows < 256);
        }
        let tiles = describe_pin_tiles(width, 1025).unwrap();
        let mut next_y = 0;
        for tile in tiles {
            assert_eq!(tile.y, next_y);
            assert!(tile.height > 0);
            let bytes = tile.height as usize * width as usize * 4;
            assert!(bytes <= TILE_BYTES);
            assert!(bytes <= 64 * 1024 * 1024);
            next_y += tile.height;
        }
        assert_eq!(next_y, 1025);
    }

    let too_wide = TILE_BYTES as u32 / 4 + 1;
    let error = tile_rows(too_wide).unwrap_err();
    assert!(error.to_string().contains("tile budget"));
    assert!(describe_pin_tiles(too_wide, 1).is_err());
    assert!(visible_tile_range(too_wide, 1, 1.0, 1.0, 0.0..1.0, 0).is_empty());
}

#[test]
fn pin_tile_failures_are_bounded_and_revision_scoped() {
    let mut loads = TileLoadState::default();
    for attempt in 1..=MAX_TILE_ATTEMPTS {
        assert!(loads.can_attempt(4, 7));
        loads.fail(4, 7, format!("failure {attempt}"));
    }
    assert!(!loads.can_attempt(4, 7));
    assert_eq!(loads.error(4, 7), Some("failure 3"));
    assert!(loads.error(4, 8).is_none());
    assert!(loads.can_attempt(4, 8));

    loads.fail(4, 8, "new revision".to_string());
    let failure = loads.failures.get(&4).unwrap();
    assert_eq!(failure.revision, 8);
    assert_eq!(failure.attempts, 1);
    assert!(loads.retry(4));
    assert!(!loads.retry(4));
    assert!(loads.can_attempt(4, 8));

    loads.fail(4, 8, "transient".to_string());
    loads.loaded(4);
    assert!(loads.error(4, 8).is_none());
    loads.fail(9, 8, "offscreen".to_string());
    loads.retain(&(1..3));
    assert!(!loads.failures.contains_key(&9));
}

#[test]
fn visible_pin_tiles_include_overscan_and_clamp_to_content() {
    assert_eq!(
        visible_tile_range(4096, 5000, 1.0, 1.0, 1024.0..2049.0, 1),
        0..4
    );
    assert_eq!(
        visible_tile_range(4096, 5000, 2.0, 0.5, -100.0..10000.0, 0),
        0..5
    );
    assert_eq!(
        visible_tile_range(4096, 5000, 1.0, 1.0, 100.0..100.0, 1),
        0..0
    );
}

#[test]
fn pin_cache_drops_tiles_outside_the_visible_range() {
    let mut cache = HashMap::new();
    for id in 0..5 {
        cache.insert(
            id,
            Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
        );
    }
    retain_visible_tiles(&mut cache, &(1..3));
    let mut ids: Vec<_> = cache.keys().copied().collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2]);
}

#[test]
fn local_content_coords_tracks_zoom_and_scroll_bounds() {
    use gpui_kit::point;
    let bounds = Bounds::new(point(px(10.0), px(-120.0)), size(px(300.0), px(900.0)));
    assert_eq!(
        ocr::local_content_coords(point(px(60.0), px(30.0)), bounds),
        Some((50.0, 150.0, 300.0, 900.0, true))
    );
    assert_eq!(
        ocr::local_content_coords(point(px(320.0), px(30.0)), bounds),
        Some((310.0, 150.0, 300.0, 900.0, false))
    );
    assert_eq!(
        ocr::local_content_coords(
            point(px(10.0), px(10.0)),
            Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(100.0)))
        ),
        None
    );
}

#[test]
fn pin_shadow_bounds_round_trip_and_clamp_tiny_windows() {
    use gpui_kit::point;

    let enabled = PinShadowInsets::for_enabled(true);
    assert_eq!(enabled, PinShadowInsets::ENABLED);
    assert!(enabled.is_enabled());

    let content_size = size(px(320.0), px(180.0));
    let expanded_size = enabled.expand_size(content_size);
    assert_eq!(
        expanded_size,
        size(
            px(320.0 + enabled.horizontal()),
            px(180.0 + enabled.vertical())
        )
    );
    assert_eq!(enabled.inset_size(expanded_size), content_size);

    let content_bounds = Bounds::new(point(px(120.0), px(80.0)), content_size);
    let expanded_bounds = enabled.expand_bounds(content_bounds);
    assert_eq!(
        expanded_bounds.origin,
        point(
            px(120.0 - SHADOW_INSET_LEFT),
            px(80.0 - SHADOW_INSET_TOP)
        )
    );
    assert_eq!(enabled.inset_bounds(expanded_bounds), content_bounds);
    assert_eq!(
        enabled.card_bounds(expanded_size),
        Bounds::new(point(px(SHADOW_INSET_LEFT), px(SHADOW_INSET_TOP)), content_size)
    );

    let tiny = enabled.inset_size(size(px(10.0), px(12.0)));
    assert_eq!(tiny, size(px(0.0), px(0.0)));

    let disabled = PinShadowInsets::for_enabled(false);
    assert_eq!(disabled, PinShadowInsets::ZERO);
    assert!(!disabled.is_enabled());
    assert_eq!(disabled.expand_size(content_size), content_size);
    assert_eq!(disabled.inset_size(content_size), content_size);
    assert_eq!(disabled.expand_bounds(content_bounds), content_bounds);
    assert_eq!(disabled.inset_bounds(content_bounds), content_bounds);
    assert_eq!(
        disabled.card_bounds(content_size),
        Bounds::new(point(px(0.0), px(0.0)), content_size)
    );
}

#[test]
fn pin_shadow_clearance_covers_blur_tail_on_every_side() {
    for shadow in pin_card_shadows(1.0) {
        let blur = shadow.blur_radius.as_f32();
        let spread = shadow.spread_radius.as_f32();
        let dx = shadow.offset.x.as_f32();
        let dy = shadow.offset.y.as_f32();

        let left_clearance = SHADOW_INSET_LEFT - (spread - dx);
        let right_clearance = SHADOW_INSET_RIGHT - (spread + dx);
        let top_clearance = SHADOW_INSET_TOP - (spread - dy);
        let bottom_clearance = SHADOW_INSET_BOTTOM - (spread + dy);

        for (side, clearance) in [
            ("left", left_clearance),
            ("right", right_clearance),
            ("top", top_clearance),
            ("bottom", bottom_clearance),
        ] {
            assert!(
                clearance >= 2.5 * blur,
                "{side} clearance {clearance} must be >= 2.5 * blur ({})",
                2.5 * blur
            );
        }
    }
}

#[test]
fn translucent_shadow_regions_are_disjoint_and_outside_rounded_card() {
    let cards = [
        size(px(24.0), px(24.0)),
        size(px(300.0), px(200.0)),
    ];
    for card_size in cards {
        let window_size = PinShadowInsets::ENABLED.expand_size(card_size);
        let card = PinShadowInsets::ENABLED.card_bounds(window_size);
        for radius in [0.0f32, 8.0, 10.0] {
            let regions = translucent_shadow_regions(window_size, card, radius);
            if radius == 0.0 {
                assert_eq!(regions.len(), 4);
            } else {
                assert_eq!(regions.len(), 8);
            }

            // Every region stays inside the window bounds.
            for (i, r) in regions.iter().enumerate() {
                assert!(r.left() >= px(0.0) && r.top() >= px(0.0));
                assert!(r.right() <= window_size.width && r.bottom() <= window_size.height);

                // Disjointness between every pair of regions.
                for (j, other) in regions.iter().enumerate() {
                    if i >= j {
                        continue;
                    }
                    let inter = r.intersect(other);
                    assert!(
                        inter.size.width <= px(0.0) || inter.size.height <= px(0.0),
                        "regions {i} and {j} overlap: {inter:?}"
                    );
                }

                // Every region stays strictly outside the rounded card interior.
                let card_inter = r.intersect(&card);
                if card_inter.size.width > px(0.0) && card_inter.size.height > px(0.0) {
                    assert!(radius > 0.0);
                    let r_left = card_inter.left().as_f32();
                    let r_right = card_inter.right().as_f32();
                    let r_top = card_inter.top().as_f32();
                    let r_bottom = card_inter.bottom().as_f32();
                    let c_left = card.left().as_f32();
                    let c_right = card.right().as_f32();
                    let c_top = card.top().as_f32();
                    let c_bottom = card.bottom().as_f32();

                    // Check the inner-most corner of the spandrel box against the nearest corner circle.
                    let (ix, iy, cx_arc, cy_arc) = if r_left < c_left + radius && r_top < c_top + radius
                    {
                        (r_right, r_bottom, c_left + radius, c_top + radius)
                    } else if r_right > c_right - radius && r_top < c_top + radius {
                        (r_left, r_bottom, c_right - radius, c_top + radius)
                    } else if r_left < c_left + radius && r_bottom > c_bottom - radius {
                        (r_right, r_top, c_left + radius, c_bottom - radius)
                    } else {
                        (r_left, r_top, c_right - radius, c_bottom - radius)
                    };
                    let dist = ((ix - cx_arc).powi(2) + (iy - cy_arc).powi(2)).sqrt();
                    assert!(
                        dist >= radius - 1e-3,
                        "spandrel inner corner ({ix}, {iy}) entered rounded arc (dist={dist}, r={radius})"
                    );
                }
            }
        }
    }
}

#[test]
fn tile_corner_radii_rounds_only_edges_touching_card_viewport() {
    use gpui_kit::{Corners, point};

    let clip = Bounds::new(point(px(20.0), px(16.0)), size(px(300.0), px(400.0)));
    let r = px(10.0);

    // Full single tile touching both top and bottom.
    assert_eq!(tile_corner_radii(clip, clip, r), Corners::all(r));

    // Top-clipped tile.
    let top_tile = Bounds::new(point(px(20.0), px(16.0)), size(px(300.0), px(150.0)));
    assert_eq!(
        tile_corner_radii(top_tile, clip, r),
        Corners {
            top_left: r,
            top_right: r,
            bottom_right: px(0.0),
            bottom_left: px(0.0),
        }
    );

    // Middle tile.
    let mid_tile = Bounds::new(point(px(20.0), px(166.0)), size(px(300.0), px(100.0)));
    assert_eq!(tile_corner_radii(mid_tile, clip, r), Corners::default());

    // Bottom-clipped tile.
    let bot_tile = Bounds::new(point(px(20.0), px(266.0)), size(px(300.0), px(150.0)));
    assert_eq!(
        tile_corner_radii(bot_tile, clip, r),
        Corners {
            top_left: px(0.0),
            top_right: px(0.0),
            bottom_right: r,
            bottom_left: r,
        }
    );

    // Zero corner radius always yields zero corners.
    assert_eq!(tile_corner_radii(clip, clip, px(0.0)), Corners::default());
}
