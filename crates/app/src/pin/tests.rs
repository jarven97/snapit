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
