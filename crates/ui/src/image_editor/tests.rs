use super::geometry::*;
use super::*;
use gpui_kit::{point, px, size};
use snapit_annotate::{ArrowPath, LineStyle, RectStyle, Style};
use snapit_core::{DiskImage, HdrImage, RgbaImage};

#[test]
fn tile_descriptors_keep_source_offsets_without_pixels() {
    let tiles = describe_tiles(1024, 4113).unwrap();
    assert_eq!(tiles.len(), 3);
    assert_eq!((tiles[0].id, tiles[0].y, tiles[0].height), (0, 0, 2048));
    assert_eq!((tiles[1].id, tiles[1].y, tiles[1].height), (1, 2048, 2048));
    assert_eq!((tiles[2].id, tiles[2].y, tiles[2].height), (2, 4096, 17));
    assert!(describe_tiles(0, 4096).unwrap().is_empty());
    assert!(describe_tiles(1024, 0).unwrap().is_empty());
}

#[test]
fn ultrawide_editor_tiles_stay_within_read_and_tile_budgets() {
    for width in [65_536, 65_537, 100_000, 1_000_000, TILE_BYTES as u32 / 4] {
        let rows = tile_rows(width).unwrap();
        if width > 65_536 {
            assert!(rows < 256);
        }
        let tiles = describe_tiles(width, 1025).unwrap();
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
    assert!(describe_tiles(too_wide, 1).is_err());
    assert!(visible_tile_range(too_wide, 1, 1.0, 1.0, 0.0..1.0, 0).is_empty());
}

#[test]
fn editor_tile_failures_are_bounded_and_revision_scoped() {
    let mut loads = TileLoadState::default();
    for attempt in 1..=MAX_TILE_ATTEMPTS {
        assert!(loads.can_attempt(2, 11));
        loads.fail(2, 11, format!("failure {attempt}"));
    }
    assert!(!loads.can_attempt(2, 11));
    assert_eq!(loads.error(2, 11), Some("failure 3"));
    assert!(loads.error(2, 12).is_none());
    assert!(loads.can_attempt(2, 12));

    loads.fail(2, 12, "new revision".to_string());
    let failure = loads.failures.get(&2).unwrap();
    assert_eq!(failure.revision, 12);
    assert_eq!(failure.attempts, 1);
    assert!(loads.retry(2));
    assert!(!loads.retry(2));
    assert!(loads.can_attempt(2, 12));

    loads.fail(2, 12, "transient".to_string());
    loads.loaded(2);
    assert!(loads.error(2, 12).is_none());
    loads.fail(7, 12, "offscreen".to_string());
    loads.retain(&(1..3));
    assert!(!loads.failures.contains_key(&7));
}

#[test]
fn tile_range_uses_half_open_visible_boundaries() {
    assert_eq!(
        visible_tile_range(1024, 6144, 1.0, 1.0, 0.0..4096.0, 0),
        0..2
    );
    assert_eq!(
        visible_tile_range(1024, 6144, 1.0, 1.0, 2048.0..2049.0, 0),
        1..2
    );
    assert_eq!(
        visible_tile_range(1024, 6144, 1.0, 1.0, 4096.0..5000.0, 0),
        2..3
    );
}

#[test]
fn tile_range_adds_bounded_overscan_and_clamps_to_image_edges() {
    assert_eq!(
        visible_tile_range(1024, 10_000, 1.0, 1.0, 4200.0..4300.0, TILE_OVERSCAN),
        1..4
    );
    assert_eq!(
        visible_tile_range(1024, 5000, 1.0, 1.0, 4900.0..6000.0, TILE_OVERSCAN),
        1..3
    );
    assert_eq!(
        visible_tile_range(1024, 10_000, 1.0, 1.0, 0.0..100.0, TILE_OVERSCAN),
        0..2
    );
}

#[test]
fn tile_range_maps_zoom_and_ignores_invalid_geometry() {
    assert_eq!(
        visible_tile_range(1024, 6000, 2.0, 0.5, 0.0..1000.0, 0),
        0..2
    );
    assert_eq!(
        visible_tile_range(1024, 6000, 2.0, 0.5, 1400.0..1600.0, 0),
        2..3
    );
    for range in [
        visible_tile_range(1024, 0, 1.0, 1.0, 0.0..100.0, 1),
        visible_tile_range(1024, 6000, 0.0, 1.0, 0.0..100.0, 1),
        visible_tile_range(1024, 6000, 1.0, f32::NAN, 0.0..100.0, 1),
        visible_tile_range(1024, 6000, 1.0, 1.0, f32::NAN..100.0, 1),
        visible_tile_range(1024, 6000, 1.0, 1.0, 100.0..100.0, 1),
        visible_tile_range(1024, 6000, 1.0, 1.0, -100.0..-10.0, 1),
        visible_tile_range(1024, 6000, 1.0, 1.0, 7000.0..8000.0, 1),
    ] {
        assert!(range.is_empty());
    }
}

#[test]
fn eviction_releases_tiles_outside_the_visible_range() {
    let retained = Arc::new(());
    let evicted = Arc::new(());
    let retained_weak = Arc::downgrade(&retained);
    let evicted_weak = Arc::downgrade(&evicted);
    let mut cache = HashMap::from([(1, evicted), (3, retained), (5, Arc::new(()))]);

    retain_visible_tiles(&mut cache, &(2..4));

    assert_eq!(cache.len(), 1);
    assert!(cache.contains_key(&3));
    assert!(retained_weak.upgrade().is_some());
    assert!(evicted_weak.upgrade().is_none());
}

#[test]
fn cropping_trim_shifts_annotations_in_two_dimensions() {
    let image = ImageSource::from(RgbaImage::new(400, 1000));
    let shapes = vec![Shape::Rect {
        from: [40.0, 120.0],
        to: [90.0, 200.0],
        rect_style: RectStyle::Outline,
        style: Style::default(),
    }];
    let crop = CropRect {
        left: 30,
        top: 100,
        right: 330,
        bottom: 800,
    };
    let content = crop_and_shift_shapes(&image, None, &shapes, 2.0, crop).unwrap();
    assert_eq!(content.image.dimensions(), (300, 700));
    assert!(content.hdr.is_none());
    let shifted = content.shapes.unwrap();
    match &shifted[0] {
        Shape::Rect { from, to, .. } => {
            assert_eq!(*from, [25.0, 70.0]);
            assert_eq!(*to, [75.0, 150.0]);
        }
        _ => panic!("expected Rect"),
    }
}

#[test]
fn cropping_disk_uses_2d_subregion() {
    let img = RgbaImage::from_fn(20, 100, |x, y| {
        image::Rgba([x as u8, y as u8, (x + y) as u8, 255])
    });
    let disk = ImageSource::Disk(Arc::new(DiskImage::from_image(&img).unwrap()));
    let crop = CropRect {
        left: 4,
        top: 30,
        right: 16,
        bottom: 80,
    };
    let content = crop_and_shift_shapes(&disk, None, &[], 1.0, crop).unwrap();
    assert_eq!(content.image.dimensions(), (12, 50));
    if let ImageSource::Disk(cropped_disk) = content.image {
        let rows = cropped_disk.read_rows(0, 50).unwrap();
        assert_eq!(rows.get_pixel(0, 0).0, [4, 30, 34, 255]);
        assert_eq!(rows.get_pixel(11, 49).0, [15, 79, 94, 255]);
    } else {
        panic!("expected disk image");
    }
}

#[test]
fn crop_and_shift_preserves_full_uncropped_image_and_unannotated_hdr() {
    let img = RgbaImage::from_pixel(24, 40, image::Rgba([10, 20, 30, 255]));
    let src = ImageSource::from(img);
    let hdr = HdrImage::new(24, 40, vec![0; 24 * 40 * 6], 203.0);

    let full =
        crop_and_shift_shapes(&src, Some(&hdr), &[], 2.0, CropRect::full(24, 40)).unwrap();
    assert_eq!(full.image.dimensions(), (24, 40));
    let full_hdr = full.hdr.unwrap();
    assert_eq!((full_hdr.width(), full_hdr.height()), (24, 40));
    assert!(full.shapes.is_none());

    let crop = CropRect {
        left: 4,
        top: 6,
        right: 22,
        bottom: 36,
    };
    let cropped = crop_and_shift_shapes(&src, Some(&hdr), &[], 2.0, crop).unwrap();
    assert_eq!(cropped.image.dimensions(), (18, 30));
    let cropped_hdr = cropped.hdr.unwrap();
    assert_eq!((cropped_hdr.width(), cropped_hdr.height()), (18, 30));

    let annotated = vec![Shape::Line {
        from: [2.0, 2.0],
        to: [8.0, 8.0],
        bends: Vec::new(),
        line_style: LineStyle::Solid,
        arrow_path: ArrowPath::Curve,
        style: Style::default(),
    }];
    let with_shapes = crop_and_shift_shapes(&src, Some(&hdr), &annotated, 2.0, crop).unwrap();
    assert!(with_shapes.hdr.is_none());
    assert!(with_shapes.shapes.is_some());
}

#[test]
fn apply_crop_drag_enforces_bounds_and_minimum_size() {
    let start = CropRect {
        left: 40,
        top: 50,
        right: 200,
        bottom: 180,
    };
    let tl = apply_crop_drag(start, CropHandle::TopLeft, [40, 50], [260, 240], 400, 300);
    assert_eq!(
        tl,
        CropRect {
            left: 200 - MIN_CROP_SIZE_PX,
            top: 180 - MIN_CROP_SIZE_PX,
            right: 200,
            bottom: 180,
        }
    );

    let moved = apply_crop_drag(start, CropHandle::Move, [100, 100], [450, 380], 400, 300);
    assert_eq!(moved.width(), 160);
    assert_eq!(moved.height(), 130);
    assert_eq!((moved.right, moved.bottom), (400, 300));

    let drawn = apply_crop_drag(
        CropRect::full(400, 300),
        CropHandle::New,
        [300, 220],
        [120, 60],
        400,
        300,
    );
    assert_eq!(
        drawn,
        CropRect {
            left: 120,
            top: 60,
            right: 300,
            bottom: 220,
        }
    );
}

#[test]
fn pinch_and_wheel_zoom_stay_within_bounds() {
    assert!((pinch_zoom(1.0, 0.25) - 1.25).abs() < 1e-5);
    assert_eq!(pinch_zoom(MAX_ZOOM, 1.0), MAX_ZOOM);
    assert_eq!(pinch_zoom(MIN_ZOOM, -0.9), MIN_ZOOM);
    assert!(wheel_zoom(1.0, 40.0) > 1.0);
    assert!(wheel_zoom(1.0, -40.0) < 1.0);
    assert_eq!(wheel_zoom(MAX_ZOOM, 500.0), MAX_ZOOM);
    assert_eq!(wheel_zoom(MIN_ZOOM, -500.0), MIN_ZOOM);
}

#[test]
fn clamp_scroll_offset_bounds_pan_to_content_overflow() {
    let clamped = clamp_scroll_offset(
        point(px(40.0), px(-900.0)),
        size(px(800.0), px(600.0)),
        size(px(1200.0), px(900.0)),
    );
    assert_eq!(clamped, point(px(0.0), px(-300.0)));

    let fits = clamp_scroll_offset(
        point(px(-50.0), px(-50.0)),
        size(px(800.0), px(600.0)),
        size(px(500.0), px(400.0)),
    );
    assert_eq!(fits, point(px(0.0), px(0.0)));
}

#[test]
fn zoomed_scroll_offset_keeps_anchor_pixel_stationary() {
    let viewport = Bounds::new(point(px(0.0), px(44.0)), size(px(800.0), px(600.0)));
    let anchor = point(px(450.0), px(344.0));
    let logical = (1000.0, 2000.0);
    let old_zoom = 1.0;
    let new_zoom = 2.0;
    let current = point(px(-100.0), px(-200.0));
    let next = zoomed_scroll_offset(current, viewport, anchor, logical, old_zoom, new_zoom);

    let local_before_x = anchor.x.as_f32() - current.x.as_f32() - VIEWPORT_PADDING_PX;
    let local_before_y =
        (anchor.y - viewport.origin.y).as_f32() - current.y.as_f32() - VIEWPORT_PADDING_PX;
    let local_after_x = anchor.x.as_f32() - next.x.as_f32() - VIEWPORT_PADDING_PX;
    let local_after_y =
        (anchor.y - viewport.origin.y).as_f32() - next.y.as_f32() - VIEWPORT_PADDING_PX;
    assert!((local_after_x - local_before_x * 2.0).abs() < 0.01);
    assert!((local_after_y - local_before_y * 2.0).abs() < 0.01);
}

#[test]
fn ocr_on_close_guard_runs_at_most_once() {
    let mut closed = false;
    let mut calls = 0usize;
    super::run_close_once(&mut closed, || calls += 1);
    super::run_close_once(&mut closed, || calls += 1);
    super::run_close_once(&mut closed, || calls += 1);
    assert!(closed);
    assert_eq!(calls, 1);
}
