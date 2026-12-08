use super::*;

#[test]
fn hdr_mosaic_averages_linear_samples() {
    let image = hdr_sample(
        2,
        2,
        &[
            [1.0, 2.0, 3.0],
            [3.0, 4.0, 5.0],
            [3.0, 4.0, 5.0],
            [5.0, 6.0, 7.0],
        ],
    );
    let image = bake_hdr(
        image,
        &[Shape::Mosaic {
            from: [0.0, 0.0],
            to: [2.0, 2.0],
            points: Vec::new(),
            mosaic_style: MosaicStyle::PixelRect,
            style: Style {
                color: 0,
                size: 2.0,
            },
        }],
        1.0,
    )
    .unwrap();
    for pixel in image.as_bytes().as_chunks::<6>().0 {
        for channel in 0..3 {
            let bits = u16::from_le_bytes([pixel[channel * 2], pixel[channel * 2 + 1]]);
            assert_eq!(f16_bits_to_f32(bits), 3.0 + channel as f32);
        }
    }
}

#[test]
fn hdr_step_leaves_uncovered_samples_untouched() {
    let image = hdr_sample(16, 16, &vec![[0.0; 3]; 16 * 16]);
    let before = image.as_bytes().to_vec();
    let image = bake_hdr(
        image,
        &[Shape::Step {
            at: [8.0, 8.0],
            number: 1,
            step_style: StepStyle::Number,
            tail: None,
            style: Style {
                color: 0xEF4444,
                size: 3.0,
            },
        }],
        1.0,
    )
    .unwrap();
    assert_ne!(image.as_bytes(), before);
    assert_eq!(&image.as_bytes()[..6], &before[..6]);
}

#[test]
fn bake_rect_changes_pixels() {
    let mut image = solid(32, 32, [10, 20, 30, 255]);
    let before = image.clone();
    bake(
        &mut image,
        &[Shape::Rect {
            from: [4.0, 4.0],
            to: [20.0, 16.0],
            rect_style: RectStyle::Outline,
            style: Style::default(),
        }],
        1.0,
    );
    assert_ne!(image.as_raw(), before.as_raw());
    assert_eq!(image.get_pixel(0, 0), before.get_pixel(0, 0));
    assert_eq!(image.get_pixel(4, 4).0[0], rgba(Style::default().color)[0]);
}

#[test]
fn bake_uses_per_shape_style() {
    let bg = [10, 20, 30, 255];
    let blue = 0x3B82F6;
    let mut image = solid(48, 48, bg);
    bake(
        &mut image,
        &[Shape::Rect {
            from: [12.0, 12.0],
            to: [36.0, 36.0],
            rect_style: RectStyle::Outline,
            style: Style {
                color: blue,
                size: 6.0,
            },
        }],
        1.0,
    );
    let stroke = image.get_pixel(12, 24).0;
    assert_eq!(&stroke[..3], &rgba(blue)[..3]);
    assert_eq!(image.get_pixel(24, 24).0, bg, "rect interior stays clear");
}

#[test]
fn wider_stroke_covers_more_pixels() {
    fn stroke_pixels(width: f32) -> usize {
        let mut image = solid(48, 48, [0, 0, 0, 255]);
        bake(
            &mut image,
            &[Shape::Rect {
                from: [12.0, 12.0],
                to: [36.0, 36.0],
                rect_style: RectStyle::Outline,
                style: Style {
                    color: Style::default().color,
                    size: width,
                },
            }],
            1.0,
        );
        image.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count()
    }
    assert!(stroke_pixels(8.0) > stroke_pixels(2.0));
}

#[test]
fn mosaic_blocks_are_sampled_once_per_geometry() {
    // Two 8 px colour fields, so a block never straddles the seam.
    let mut image = RgbaImage::new(64, 64);
    for (x, _, pixel) in image.enumerate_pixels_mut() {
        *pixel = Rgba(if x < 32 {
            [0, 0, 0, 255]
        } else {
            [255, 0, 0, 255]
        });
    }
    let source = MosaicSource::memory(&image, 1);
    let clip = [
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::INFINITY,
    ];
    let blocks = mosaic_blocks([0.0, 0.0], [64.0, 64.0], 8.0, source, clip);
    // Each row is two flat fields, so its four blocks per field merge into
    // one wide quad: 8 rows paint as 16 blocks instead of 64.
    assert_eq!(blocks.len(), 16, "flat neighbours are one block");
    assert!(
        blocks.iter().all(|block| block.size == [32.0, 8.0]),
        "a merged block spans exactly the field it sampled"
    );
    let covered: f32 = blocks
        .iter()
        .map(|block| block.size[0] * block.size[1])
        .sum();
    assert!(
        (covered - 64.0 * 64.0).abs() < 0.01,
        "the same area is painted"
    );
    assert!(
        blocks
            .iter()
            .all(|block| block.color == [0, 0, 0, 255] || block.color == [255, 0, 0, 255]),
        "each block takes the average of its own pixels"
    );

    let mut cache = MosaicCache::default();
    let mut sampled = 0;
    let key = MosaicKey::new(0, [0.0, 0.0], [64.0, 64.0], 8.0, 1.0, clip, source);
    let first = cache
        .blocks(key, || {
            sampled += 1;
            mosaic_blocks([0.0, 0.0], [64.0, 64.0], 8.0, source, clip)
        })
        .len();
    // The next frame asks for the same geometry: no pixel reads at all.
    let second = cache
        .blocks(key, || {
            sampled += 1;
            mosaic_blocks([0.0, 0.0], [64.0, 64.0], 8.0, source, clip)
        })
        .len();
    assert_eq!(first, second);
    assert_eq!(sampled, 1, "the painted frames must reuse the samples");

    // New source pixels must resample even though the rectangle is the same.
    cache.blocks(
        MosaicKey::new(
            0,
            [0.0, 0.0],
            [64.0, 64.0],
            8.0,
            1.0,
            clip,
            MosaicSource::memory(&image, 2),
        ),
        || {
            sampled += 1;
            Vec::new()
        },
    );
    assert_eq!(sampled, 2);

    // A mosaic too small to draw paints nothing rather than one block.
    assert!(mosaic_blocks([0.0, 0.0], [1.0, 1.0], 8.0, source, clip).is_empty());
}

#[test]
fn mosaic_blocks_merge_only_equal_neighbours() {
    // Every 8 px block is flat but its own colour, so nothing may merge and
    // the grid stays exactly as the geometry asks for.
    let mut image = RgbaImage::new(64, 64);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        *pixel = Rgba([((x / 8) * 32) as u8, ((y / 8) * 32) as u8, 0, 255]);
    }
    let source = MosaicSource::memory(&image, 1);
    let clip = [
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::INFINITY,
    ];
    let blocks = mosaic_blocks([0.0, 0.0], [64.0, 64.0], 8.0, source, clip);
    assert_eq!(blocks.len(), 64, "distinct colours never merge");
    assert!(blocks.iter().all(|block| block.size == [8.0, 8.0]));
}

#[test]
fn mosaic_cache_keeps_a_bounded_number_of_entries() {
    let mut cache = MosaicCache::default();
    for index in 0..MosaicCache::KEEP + 3 {
        cache.blocks(
            MosaicKey::new(
                index,
                [0.0, 0.0],
                [16.0, 16.0],
                8.0,
                1.0,
                [
                    f32::NEG_INFINITY,
                    f32::NEG_INFINITY,
                    f32::INFINITY,
                    f32::INFINITY,
                ],
                MosaicSource::memory(&RgbaImage::new(1, 1), 1),
            ),
            Vec::new,
        );
    }
    assert_eq!(cache.entries.len(), MosaicCache::KEEP);
}

#[test]
fn mosaic_preview_uses_tile_ratio_not_retina_layout_scale() {
    // A 1280×960 snapshot at scale 2 is previewed by a 320×240 tile, so
    // one logical unit is 0.5 preview pixels (not 2). Logical x 200..600
    // must therefore sample preview x 100..300.
    let image = RgbaImage::from_fn(320, 240, |x, _| {
        if (100..300).contains(&x) {
            Rgba([40, 80, 120, 255])
        } else {
            Rgba([240, 240, 240, 255])
        }
    });
    let ratio = 320.0_f32 * 2.0 / 1280.0_f32;
    assert_eq!(ratio, 0.5);
    assert_eq!(
        MosaicSource::memory(&image, 1)
            .for_paint(2.0)
            .pixels_per_logical_unit,
        2.0,
        "full-resolution sources still inherit the Retina layout scale"
    );
    let source = MosaicSource::source_at_with_ratio(&image, 1, [0.0, 0.0], ratio);
    assert_eq!(source.for_paint(2.0).pixels_per_logical_unit, ratio);
    let clip = [200.0, 40.0, 600.0, 200.0];
    let blocks = mosaic_blocks([200.0, 40.0], [600.0, 200.0], 20.0, source, clip);

    assert_eq!(blocks.len(), 8, "one merged block per logical row");
    for (row, block) in blocks.iter().enumerate() {
        assert_eq!(block.at, [200.0, 40.0 + row as f32 * 20.0]);
        assert_eq!(block.size, [400.0, 20.0]);
        assert_eq!(block.color, [40, 80, 120, 255]);
    }
}

#[test]
fn mosaic_preview_keeps_nonzero_logical_y_origin() {
    // This tile starts at logical y 480 of the snapshot. Its first 40
    // preview pixels represent logical y 480..560 at the 0.5 tile ratio.
    let image = RgbaImage::from_fn(320, 240, |_, y| {
        if y < 40 {
            Rgba([10, 20, 30, 255])
        } else {
            Rgba([200, 200, 200, 255])
        }
    });
    let source = MosaicSource::source_at_with_ratio(&image, 1, [0.0, 480.0], 0.5);
    let blocks = mosaic_blocks(
        [0.0, 480.0],
        [320.0, 560.0],
        20.0,
        source,
        [0.0, 480.0, 320.0, 560.0],
    );

    assert_eq!(blocks.len(), 4);
    for (row, block) in blocks.iter().enumerate() {
        assert_eq!(block.at, [0.0, 480.0 + row as f32 * 20.0]);
        assert_eq!(block.size, [320.0, 20.0]);
        assert_eq!(block.color, [10, 20, 30, 255]);
    }
}

#[test]
fn mosaic_cache_key_includes_original_grid_phase_and_clip() {
    let image = RgbaImage::from_fn(16, 16, |x, _| Rgba([(x / 4) as u8 * 20, 0, 0, 255]));
    let source = MosaicSource::memory(&image, 1);
    let clip = [4.0, 4.0, 12.0, 12.0];
    let first_from = [0.0, 0.0];
    let first_to = [12.0, 12.0];
    let second_from = [2.0, 2.0];
    let second_to = [14.0, 14.0];
    let first_key = MosaicKey::new(0, first_from, first_to, 4.0, 1.0, clip, source);
    let second_key = MosaicKey::new(0, second_from, second_to, 4.0, 1.0, clip, source);
    assert_ne!(first_key, second_key, "the clipped rectangle is identical");

    let mut cache = MosaicCache::default();
    let mut sampled = 0;
    let first = cache.blocks(first_key, || {
        sampled += 1;
        mosaic_blocks(first_from, first_to, 4.0, source, clip)
    });
    let second = cache.blocks(second_key, || {
        sampled += 1;
        mosaic_blocks(second_from, second_to, 4.0, source, clip)
    });
    assert_eq!(sampled, 2, "different grid phases must not reuse colours");
    assert_ne!(first[1].color, second[1].color);
}

#[test]
fn mosaic_cache_evicts_lru_entries_to_fit_byte_budget() {
    let block = MosaicBlock {
        at: [0.0, 0.0],
        size: [2.0, 2.0],
        color: [0, 0, 0, 255],
    };
    let block_bytes = std::mem::size_of::<MosaicBlock>();
    let image = solid(1, 1, [0, 0, 0, 255]);
    let source = MosaicSource::memory(&image, 1);
    let key = |index| {
        MosaicKey::new(
            index,
            [0.0, 0.0],
            [8.0, 8.0],
            2.0,
            1.0,
            [0.0, 0.0, 8.0, 8.0],
            source,
        )
    };
    let mut cache = MosaicCache::with_limits(block_bytes * 2, usize::MAX);
    let mut sampled = 0;
    cache.blocks(key(0), || {
        sampled += 1;
        vec![block]
    });
    cache.blocks(key(1), || {
        sampled += 1;
        vec![block]
    });
    cache.blocks(key(0), || {
        sampled += 1;
        vec![block]
    });
    cache.blocks(key(2), || {
        sampled += 1;
        vec![block]
    });

    assert_eq!(sampled, 3, "the refreshed entry must still be cached");
    assert_eq!(cache.entries.len(), 2);
    assert_eq!(cache.entries[0].0.index, 0);
    assert_eq!(cache.entries[1].0.index, 2);
    assert_eq!(cache.retained_bytes(), block_bytes * 2);
}

#[test]
fn mosaic_cache_retains_only_visible_clip_blocks() {
    let image = RgbaImage::from_fn(64, 64, |x, y| {
        Rgba([(x / 2) as u8 * 8, (y / 2) as u8 * 8, 0, 255])
    });
    let source = MosaicSource::memory(&image, 1);
    let clip = [0.0, 0.0, 20.0, 20.0];
    let key = MosaicKey::new(0, [0.0, 0.0], [64.0, 64.0], 2.0, 1.0, clip, source);
    // The full mosaic has 1024 distinct blocks; only the visible 100 may
    // consume the cache budget.
    let mut cache = MosaicCache::with_limits(usize::MAX, 100);
    let blocks = cache.blocks(key, || {
        mosaic_blocks([0.0, 0.0], [64.0, 64.0], 2.0, source, clip)
    });

    assert_eq!(blocks.len(), 100);
    assert_eq!(cache.entries.len(), 1);
    assert!(blocks.iter().all(|block| {
        block.at[0] >= clip[0]
            && block.at[1] >= clip[1]
            && block.at[0] + block.size[0] <= clip[2]
            && block.at[1] + block.size[1] <= clip[3]
    }));
}

#[test]
fn mosaic_cache_does_not_retain_oversized_entries() {
    let block = MosaicBlock {
        at: [0.0, 0.0],
        size: [2.0, 2.0],
        color: [0, 0, 0, 255],
    };
    let block_bytes = std::mem::size_of::<MosaicBlock>();
    let image = solid(1, 1, [0, 0, 0, 255]);
    let source = MosaicSource::memory(&image, 1);
    let key = MosaicKey::new(
        0,
        [0.0, 0.0],
        [8.0, 8.0],
        2.0,
        1.0,
        [0.0, 0.0, 8.0, 8.0],
        source,
    );

    for mut cache in [
        MosaicCache::with_limits(block_bytes * 2, usize::MAX),
        MosaicCache::with_limits(usize::MAX, 2),
    ] {
        let mut sampled = 0;
        for _ in 0..2 {
            let blocks = cache.blocks(key, || {
                sampled += 1;
                vec![block; 3]
            });
            assert_eq!(blocks.len(), 3, "the oversized frame is still painted");
            assert!(cache.entries.is_empty(), "oversized results are not cached");
        }
        assert_eq!(sampled, 2);
    }
}

#[test]
fn bake_mosaic_is_block_average_not_a_blur() {
    // Two 12×12 color fields so the default mosaic block does not straddle them.
    let mut image = RgbaImage::new(24, 24);
    for y in 0..24 {
        for x in 0..24 {
            let v = if x < 12 { 0 } else { 255 };
            image.put_pixel(x, y, Rgba([v, 0, 0, 255]));
        }
    }
    bake(
        &mut image,
        &[Shape::Mosaic {
            from: [0.0, 0.0],
            to: [24.0, 24.0],
            points: Vec::new(),
            mosaic_style: MosaicStyle::PixelRect,
            style: Style::from_config(AnnotationTool::Mosaic.default_style()),
        }],
        1.0,
    );
    let a = image.get_pixel(0, 0).0;
    let b = image.get_pixel(11, 11).0;
    let c = image.get_pixel(12, 0).0;
    let d = image.get_pixel(23, 23).0;
    assert_eq!(a, b, "block interior must be uniform");
    assert_eq!(c, d, "block interior must be uniform");
    assert_ne!(a, c, "adjacent mosaic blocks keep distinct averages");
    assert_eq!(a, [0, 0, 0, 255]);
    assert_eq!(c, [255, 0, 0, 255]);
}

#[test]
fn undo_and_clear() {
    let mut layer = Layer::default();
    layer.pointer_down(1.0, 1.0);
    layer.pointer_move(12.0, 10.0);
    layer.pointer_up();
    assert_eq!(layer.committed().len(), 1);
    layer.undo();
    assert!(layer.committed().is_empty());
    layer.pointer_down(2.0, 2.0);
    layer.pointer_move(8.0, 9.0);
    layer.pointer_up();
    layer.clear();
    assert!(!layer.can_undo());
}

#[test]
fn ime_composition_replaces_marked_text() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(1.0, 1.0);
    layer.replace_and_mark_text(None, "ni");
    layer.replace_and_mark_text(None, "nihao");
    assert_eq!(layer.draft_text(), Some("nihao"));
    assert_eq!(layer.marked_text_range(), Some(0..5));
    layer.replace_text(Some(0..5), "你好");
    assert_eq!(layer.draft_text(), Some("你好"));
    assert_eq!(layer.marked_text_range(), None);

    let (text, range) = layer.text_for_range(0..1).unwrap();
    assert_eq!(text, "你");
    assert_eq!(range, 0..1);

    layer.replace_text(None, "！");
    assert_eq!(layer.draft_text(), Some("你好！"));
    layer.commit();
    assert_eq!(layer.committed().len(), 1);
    assert!(layer.draft_text().is_none());
}

#[test]
fn ime_empty_marked_text_clears_marked_range() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(1.0, 1.0);
    layer.replace_and_mark_text(None, "ni");
    assert_eq!(layer.marked_text_range(), Some(0..2));
    assert_eq!(layer.marked_byte_range(), Some(0..2));
    layer.replace_and_mark_text(None, "");
    assert_eq!(layer.draft_text(), Some(""));
    assert_eq!(layer.marked_text_range(), None);
    assert_eq!(layer.marked_byte_range(), None);
}

#[test]
fn text_runs_underlines_marked_slice_only() {
    let color = Hsla::from(rgb(0xEF4444));
    let runs = text_runs("你好nihao", Some(6..11), color);
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].len, 6);
    assert!(runs[0].underline.is_none());
    assert_eq!(runs[1].len, 5);
    assert!(runs[1].underline.is_some());

    let plain_empty = text_runs("你好", Some(3..3), color);
    assert_eq!(plain_empty.len(), 1);
    assert!(plain_empty[0].underline.is_none());

    let plain_invalid = text_runs("你好", Some(1..4), color);
    assert_eq!(plain_invalid.len(), 1);
    assert!(plain_invalid[0].underline.is_none());
}


#[test]
fn strip_bake_matches_full_bake_at_retina_scale() {
    let source = RgbaImage::from_fn(64, 128, |x, y| {
        image::Rgba([x as u8 * 4, y as u8 * 2, (x + y) as u8, 255])
    });
    let shapes = [
        Shape::Rect {
            from: [8.0, 20.0],
            to: [40.0, 60.0],
            rect_style: RectStyle::Outline,
            style: Style::default(),
        },
        Shape::Mosaic {
            from: [4.0, 70.0],
            to: [30.0, 100.0],
            points: Vec::new(),
            mosaic_style: MosaicStyle::PixelRect,
            style: Style {
                color: 0,
                size: 4.0,
            },
        },
    ];
    let mut full = source.clone();
    bake(&mut full, &shapes, 2.0);
    let disk = ImageSource::Memory(Arc::new(source));
    let first = bake_strip(&disk, 16, 24, &shapes, &WatermarkSpec::default(), 2.0).unwrap();
    let second = bake_strip(&disk, 80, 24, &shapes, &WatermarkSpec::default(), 2.0).unwrap();
    assert_eq!(
        first,
        image::imageops::crop_imm(&full, 0, 16, 64, 24).to_image()
    );
    assert_eq!(
        second,
        image::imageops::crop_imm(&full, 0, 80, 64, 24).to_image()
    );
}

#[test]
fn strip_bake_keeps_mosaic_blocks_whole_across_boundaries() {
    let source = RgbaImage::from_fn(64, 128, |x, y| {
        image::Rgba([x as u8 * 4, y as u8 * 2, (x + y) as u8, 255])
    });
    let shapes = [Shape::Mosaic {
        from: [4.0, 20.0],
        to: [30.0, 100.0],
        points: Vec::new(),
        mosaic_style: MosaicStyle::PixelRect,
        style: Style::default(),
    }];
    let mut full = source.clone();
    bake(&mut full, &shapes, 1.0);
    let disk = ImageSource::Memory(Arc::new(source));

    for start in [0, 17, 32, 63, 96] {
        let strip =
            bake_strip(&disk, start, 24, &shapes, &WatermarkSpec::default(), 1.0).unwrap();
        assert_eq!(
            strip,
            image::imageops::crop_imm(&full, 0, start, 64, 24).to_image(),
            "strip starting at {start}"
        );
    }
}

#[test]
fn clipped_mosaic_blocks_match_the_same_full_frame_blocks() {
    let source = RgbaImage::from_fn(16, 16, |x, y| {
        image::Rgba([x as u8 * 16, y as u8 * 16, 0, 255])
    });
    let from = [2.0, 2.0];
    let to = [12.0, 12.0];
    let full = mosaic_blocks(
        from,
        to,
        2.0,
        MosaicSource::memory(&source, 1),
        [
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::INFINITY,
        ],
    );
    let clip = [4.0, 4.0, 10.0, 10.0];
    let clipped = mosaic_blocks(from, to, 2.0, MosaicSource::memory(&source, 1), clip);
    assert!(!clipped.is_empty());
    for block in &clipped {
        assert!(block.at[0] >= clip[0] && block.at[1] >= clip[1]);
        assert!(block.at[0] + block.size[0] <= clip[2]);
        assert!(block.at[1] + block.size[1] <= clip[3]);
        assert!(full.iter().any(|candidate| {
            candidate.at == block.at
                && candidate.size == block.size
                && candidate.color == block.color
        }));
    }
}

#[test]
fn mosaic_source_strip_uses_logical_origin_for_sampling_and_painting() {
    let source = RgbaImage::from_fn(4, 4, |_, y| image::Rgba([0, y as u8 * 60, 0, 255]));
    let blocks = mosaic_blocks(
        [0.0, 10.0],
        [4.0, 14.0],
        2.0,
        MosaicSource::source_at(&source, 1, [0.0, 10.0]),
        [0.0, 10.0, 4.0, 14.0],
    );
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].at, [0.0, 10.0]);
    assert_eq!(blocks[0].color, [0, 30, 0, 255]);
    assert_eq!(blocks[1].at, [0.0, 12.0]);
    assert_eq!(blocks[1].color, [0, 150, 0, 255]);
}

#[test]
fn baked_step_number_is_centered_in_its_circle() {
    for number in [1, 12] {
        let mut image = RgbaImage::from_pixel(128, 128, image::Rgba([0, 0, 0, 255]));
        let shapes = [Shape::Step {
            at: [64.0, 64.0],
            number,
            step_style: StepStyle::Number,
            tail: None,
            style: Style {
                color: 0xEF4444,
                size: 20.0,
            },
        }];
        bake(&mut image, &shapes, 1.0);

        let (mut min_x, mut max_x) = (u32::MAX, 0_u32);
        let (mut min_y, mut max_y) = (u32::MAX, 0_u32);
        for (x, y, px) in image.enumerate_pixels() {
            // Digit glyphs blend toward white over the 0xEF4444 circle.
            if px.0[1] > 140 && px.0[2] > 140 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        assert!(
            min_x <= max_x && min_y <= max_y,
            "missing digits for {number}"
        );
        let cx = (min_x + max_x) as f32 / 2.0;
        let cy = (min_y + max_y) as f32 / 2.0;
        assert!(
            (cx - 64.0).abs() <= 1.0 && (cy - 64.0).abs() <= 1.0,
            "step {number} center drifted to ({cx}, {cy})"
        );
    }
}
