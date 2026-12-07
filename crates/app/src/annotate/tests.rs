use super::*;
use super::mosaic::*;
use super::paint::{text_edit_box, text_runs};
use super::raster::rgba;
use gpui_kit::{Hsla, point, px, rgb};
use snapit_capture::{HdrImage, ImageSource, RgbaImage, WatermarkSpec};
use snapit_store::AnnotationTool;
use image::Rgba;
use snapit_capture::{f16_bits_to_f32, f32_to_f16_bits};

fn solid(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(width, height, Rgba(color))
}

fn hdr_sample(width: u32, height: u32, values: &[[f32; 3]]) -> HdrImage {
    let mut raw = Vec::with_capacity(values.len() * 6);
    for value in values {
        for channel in value {
            raw.extend_from_slice(&f32_to_f16_bits(*channel).to_le_bytes());
        }
    }
    HdrImage::new(width, height, raw, 203.0)
}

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

fn rect(layer: &mut Layer, from: (f32, f32), to: (f32, f32)) {
    layer.pointer_down(from.0, from.1);
    layer.pointer_move(to.0, to.1);
    layer.pointer_up();
}

/// Every tool draws through the same `bake` match, and a silently skipped
/// arm is invisible until someone exports a screenshot. Draw one of each on
/// a noisy background and require the canvas to change.
#[test]
fn every_tool_leaves_a_mark_in_the_export() {
    let mut image = RgbaImage::from_fn(960, 640, |x, y| {
        let wave = ((x as f32 / 37.0).sin() * 26.0 + (y as f32 / 23.0).cos() * 18.0) as i32;
        let grain = ((x * 7 + y * 13) % 41) as i32 - 20;
        Rgba([
            (70 + wave + grain).clamp(0, 255) as u8,
            (120 + wave / 2 + grain).clamp(0, 255) as u8,
            (190 - wave + grain).clamp(0, 255) as u8,
            255,
        ])
    });
    let before = image.clone();
    let mut layer = Layer::default();

    layer.set_tool(Tool::Rect);
    layer.set_color(0xFF3B30);
    rect(&mut layer, (60.0, 70.0), (300.0, 200.0));

    layer.set_tool(Tool::Arrow);
    layer.set_color(0x34C759);
    rect(&mut layer, (520.0, 90.0), (860.0, 190.0));

    layer.set_tool(Tool::Line);
    layer.set_color(0xFFCC00);
    layer.set_size(6.0);
    rect(&mut layer, (520.0, 230.0), (860.0, 300.0));

    layer.set_tool(Tool::Pen);
    layer.set_color(0xAF52DE);
    layer.set_size(4.0);
    layer.pointer_down(60.0, 300.0);
    for step in 0..240 {
        let t = step as f32 / 10.0;
        layer.pointer_move(60.0 + step as f32 * 1.6, 380.0 + t.sin() * 40.0);
    }
    layer.pointer_up();

    layer.set_tool(Tool::Mosaic);
    layer.set_size(14.0);
    rect(&mut layer, (60.0, 480.0), (420.0, 600.0));

    layer.set_tool(Tool::Step);
    layer.set_color(0xFF9500);
    layer.set_size(18.0);
    layer.pointer_down(470.0, 470.0);
    layer.pointer_up();
    layer.pointer_down(540.0, 470.0);
    layer.pointer_up();

    layer.set_tool(Tool::Text);
    layer.set_color(0xFFFFFF);
    layer.set_size(28.0);
    layer.pointer_down(600.0, 500.0);
    layer.insert_text("SnapIt 标注 1");
    layer.commit();

    bake(&mut image, layer.committed(), 1.0);
    assert_eq!(layer.committed().len(), 8);
    let changed = image
        .pixels()
        .zip(before.pixels())
        .filter(|(after, was)| after != was)
        .count();
    assert!(
        changed > 4000,
        "each tool must paint something, got {changed}"
    );
}

#[test]
fn the_last_drawn_shape_stays_picked() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (20.0, 20.0));
    assert_eq!(layer.selected(), Some(0));
    rect(&mut layer, (60.0, 60.0), (80.0, 80.0));
    assert_eq!(layer.selected(), Some(1));

    // The style controls now restyle the shape just drawn.
    layer.set_size(12.0);
    assert_eq!(layer.committed()[1].style().size, 12.0);
    assert_eq!(layer.committed()[0].style(), Style::default());
    assert_eq!(layer.config().rect, AnnotationTool::Rect.default_style());

    // Starting the next shape drops the pick, so its own drag is clean.
    layer.pointer_down(200.0, 200.0);
    assert_eq!(layer.selected(), None);
}

#[test]
fn a_stamp_and_finished_text_stay_picked_too() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Step);
    layer.pointer_down(30.0, 30.0);
    assert_eq!(layer.selected(), Some(0));

    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(20.0, 20.0);
    layer.insert_text("hi");
    layer.commit();
    assert_eq!(layer.selected(), Some(0));
    assert_eq!(layer.committed().len(), 1);
}

#[test]
fn picking_is_independent_of_the_armed_tool() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (40.0, 40.0));
    assert_eq!(layer.selected(), Some(0));
    // The rectangle tool is still armed, so the handles can be grabbed.
    assert_eq!(layer.tool(), Tool::Rect);
    assert!(layer.shows_pick());
    assert!(!layer.selected_handles().is_empty());

    assert!(layer.deselect());
    assert!(!layer.shows_pick());
    assert!(!layer.deselect());

    // Empty canvas is reported without changing the pick.
    assert!(!layer.hits_at(300.0, 300.0));
    assert!(layer.hits_at(4.0, 20.0));
    assert!(layer.shows_pick() == layer.selected().is_some());
}

#[test]
fn empty_canvas_press_drops_the_pick_and_starts_a_shape() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (40.0, 40.0));
    assert_eq!(layer.selected(), Some(0));
    layer.pointer_down(200.0, 200.0);
    assert_eq!(layer.selected(), None);
    assert!(layer.is_dragging());
}

#[test]
fn restyling_a_picked_shape_leaves_the_others_alone() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (20.0, 20.0));
    rect(&mut layer, (60.0, 60.0), (80.0, 80.0));
    assert_eq!(layer.committed().len(), 2);

    assert!(layer.select_at(5.0, 5.0));
    assert_eq!(layer.selected(), Some(0));
    layer.set_color(0x3B82F6);
    layer.set_size(12.0);

    assert_eq!(layer.committed()[0].style().color, 0x3B82F6);
    assert_eq!(layer.committed()[0].style().size, 12.0);
    assert_eq!(layer.committed()[1].style(), Style::default());
    assert_eq!(layer.config().rect, AnnotationTool::Rect.default_style());

    assert!(layer.delete_selected());
    assert_eq!(layer.committed().len(), 1);
    assert_eq!(layer.selected(), None);
}

#[test]
fn a_restyle_is_one_undo_step() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (20.0, 20.0));
    let original = layer.committed()[0].style();
    assert_eq!(layer.selected(), Some(0));

    // A slider drag arrives as one change per tick, then a palette click.
    for size in 5..=18 {
        layer.set_size(size as f32);
    }
    layer.set_color(0x3B82F6);
    assert_eq!(layer.committed()[0].style().size, 18.0);
    assert_eq!(layer.committed()[0].style().color, 0x3B82F6);

    layer.undo();
    assert_eq!(layer.committed().len(), 1, "the shape must survive undo");
    assert_eq!(layer.committed()[0].style(), original);
}

#[test]
fn a_new_gesture_starts_a_new_style_step() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (104.0, 104.0));
    let original = layer.committed()[0].style();

    layer.set_size(10.0);
    // Moving the shape ends the style run: the next restyle needs its own
    // snapshot, or undo would step back past the move as well.
    assert_eq!(layer.begin_edit(4.0, 40.0), EditStart::Shape);
    layer.drag_edit(14.0, 50.0, [400.0, 400.0]);
    assert!(layer.end_edit());

    layer.set_color(0x22C55E);
    assert_eq!(layer.committed()[0].style().color, 0x22C55E);

    layer.undo();
    assert_eq!(layer.committed()[0].style().color, original.color);
    assert_eq!(layer.committed()[0].style().size, 10.0);
}

#[test]
fn a_press_drags_the_topmost_annotation() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (204.0, 204.0));
    rect(&mut layer, (60.0, 60.0), (140.0, 140.0));
    // Pick the big one first, away from the small one on top of it.
    assert!(layer.select_at(4.0, 100.0));
    assert_eq!(layer.selected(), Some(0));
    assert_eq!(layer.begin_edit(60.0, 100.0), EditStart::Shape);
    assert_eq!(layer.selected(), Some(1), "the overlap drags the top shape");
}

#[test]
fn deleting_during_a_drag_drops_the_drag() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (104.0, 104.0));
    rect(&mut layer, (200.0, 200.0), (300.0, 300.0));
    assert_eq!(layer.begin_edit(4.0, 40.0), EditStart::Shape);
    layer.drag_edit(14.0, 50.0, [400.0, 400.0]);
    assert!(layer.delete_selected());
    assert!(!layer.is_editing());

    // The neighbour moved into the deleted slot; the stale drag must not
    // follow it there.
    let neighbour = layer.committed()[0].bounds();
    layer.drag_edit(80.0, 80.0, [400.0, 400.0]);
    assert_eq!(layer.committed()[0].bounds(), neighbour);
}

#[test]
fn hit_test_picks_the_topmost_shape_and_clears_on_empty_space() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (40.0, 40.0));
    rect(&mut layer, (10.0, 10.0), (24.0, 24.0));
    assert!(layer.select_at(12.0, 12.0));
    assert_eq!(layer.selected(), Some(1));
    assert!(!layer.select_at(300.0, 300.0));
    assert_eq!(layer.selected(), None);
}

#[test]
fn arrow_head_grows_at_every_slider_step() {
    let (min, max) = AnnotationTool::Arrow.size_range();
    let mut previous = 0.0;
    for size in min..=max {
        let head = arrow_head(size as f32);
        assert!(head > previous, "size {size} must enlarge the arrow head");
        previous = head;
    }
    // The default still looks like the old 14px head.
    let default = AnnotationTool::Arrow.default_style().size as f32;
    assert!((arrow_head(default) - 14.0).abs() < 2.0);
}

#[test]
fn baked_arrow_head_follows_the_size() {
    // Both renderers derive the head from `arrow_head(style.size)`; bake
    // proves the enlarged triangle really reaches the exported bitmap.
    fn pixel(size: f32) -> [u8; 4] {
        let mut image = solid(96, 56, [0, 0, 0, 255]);
        bake(
            &mut image,
            &[Shape::Arrow {
                from: [4.0, 20.0],
                to: [60.0, 20.0],
                bends: Vec::new(),
                arrow_style: ArrowStyle::Classic,
                arrow_path: ArrowPath::Curve,
                style: Style {
                    color: 0xFFFFFF,
                    size,
                },
            }],
            1.0,
        );
        image.get_pixel(38, 28).0
    }
    let bg = [0, 0, 0, 255];
    assert_eq!(pixel(2.0), bg, "thin arrow head must not reach (38, 28)");
    assert_ne!(pixel(12.0), bg, "thick arrow head must reach (38, 28)");
}

#[test]
fn short_arrow_never_turns_inside_out() {
    let (shaft, head) = arrow_geometry([0.0, 0.0], [10.0, 0.0], arrow_head(24.0)).unwrap();
    assert!(shaft[0] > 0.0 && shaft[0] < 10.0);
    assert!(head.iter().all(|p| (0.0..=10.0).contains(&p[0])));
}

#[test]
fn arrow_head_wing_is_pickable() {
    let shape = Shape::Arrow {
        from: [4.0, 20.0],
        to: [80.0, 20.0],
        bends: Vec::new(),
        arrow_style: ArrowStyle::Classic,
        arrow_path: ArrowPath::Curve,
        style: Style {
            color: 0xFFFFFF,
            size: 24.0,
        },
    };
    // Outside the shaft's hit slack, so only the triangle can pick it.
    assert!(shape.hits(36.0, 38.5));
    assert!(!shape.hits(36.0, 50.0));
}

#[test]
fn every_arrow_style_bakes_distinct_pixels_and_supports_undo() {
    let bg = [0, 0, 0, 255];
    for arrow_style in ArrowStyle::ALL {
        let mut image = solid(120, 48, bg);
        bake(
            &mut image,
            &[Shape::Arrow {
                from: [12.0, 24.0],
                to: [108.0, 24.0],
                bends: Vec::new(),
                arrow_style,
                arrow_path: ArrowPath::Curve,
                style: Style {
                    color: 0xFFFFFF,
                    size: 4.0,
                },
            }],
            1.0,
        );
        let lit = image.pixels().filter(|p| p.0 != bg).count();
        assert!(lit > 40, "arrow style {arrow_style:?} must paint pixels");
    }

    // Double-headed arrow exposes hit-testing on its start head too.
    let double = Shape::Arrow {
        from: [12.0, 40.0],
        to: [120.0, 40.0],
        bends: Vec::new(),
        arrow_style: ArrowStyle::Double,
        arrow_path: ArrowPath::Curve,
        style: Style {
            color: 0xFFFFFF,
            size: 20.0,
        },
    };
    assert!(double.hits(45.0, 52.0));

    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    layer.set_arrow_style(ArrowStyle::Tapered);
    assert_eq!(layer.config().arrow_style, ArrowStyle::Tapered);
    rect(&mut layer, (10.0, 10.0), (80.0, 10.0));
    assert_eq!(layer.arrow_style(), ArrowStyle::Tapered);
    layer.set_arrow_style(ArrowStyle::Dashed);
    assert_eq!(layer.arrow_style(), ArrowStyle::Dashed);
    assert_eq!(layer.config().arrow_style, ArrowStyle::Tapered);
    layer.undo();
    assert_eq!(layer.arrow_style(), ArrowStyle::Tapered);
}

#[test]
fn midpoint_handle_bends_snaps_straight_and_removes_on_double_click() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    rect(&mut layer, (10.0, 50.0), (110.0, 50.0));
    assert_eq!(layer.selected(), Some(0));

    // Grab midpoint (60, 50) and drag down to (60, 90).
    assert_eq!(layer.begin_edit(60.0, 50.0), EditStart::Handle);
    assert!(layer.drag_edit(60.0, 90.0, [200.0, 200.0]));
    assert!(layer.end_edit());
    let Shape::Arrow { bends, .. } = &layer.committed()[0] else {
        panic!("expected Arrow");
    };
    assert_eq!(bends, &[[60.0, 90.0]]);

    // Dragging within BEND_SNAP_STRAIGHT of the chord snaps back straight.
    assert_eq!(layer.begin_edit(60.0, 90.0), EditStart::Handle);
    assert!(layer.drag_edit(60.0, 52.0, [200.0, 200.0]));
    assert!(layer.end_edit());
    let Shape::Arrow { bends, .. } = &layer.committed()[0] else {
        panic!("expected Arrow");
    };
    assert!(bends.is_empty(), "near-chord bend should snap straight");

    // Re-bend and double-click the bend handle to remove it.
    assert_eq!(layer.begin_edit(60.0, 50.0), EditStart::Handle);
    layer.drag_edit(60.0, 90.0, [200.0, 200.0]);
    layer.end_edit();
    assert!(layer.remove_bend_at(60.0, 90.0));
    let Shape::Arrow { bends, .. } = &layer.committed()[0] else {
        panic!("expected Arrow");
    };
    assert!(bends.is_empty());
}

#[test]
fn click_click_double_click_draws_multi_bend_arrow_and_bakes_both_paths() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    // First click places start point and enters multi-bend mode.
    layer.pointer_down(10.0, 20.0);
    layer.pointer_up();
    assert!(layer.is_drawing_multi_arrow());

    // Hover updates rubber-band preview; single click places bend 1 & bend 2.
    assert!(layer.pointer_hover(60.0, 20.0));
    assert!(layer.click_multi_arrow(60.0, 20.0, false));
    assert!(layer.click_multi_arrow(60.0, 80.0, false));
    // Double-click at end point (first click placed a bend at 110,80; second commits).
    assert!(layer.click_multi_arrow(110.0, 80.0, false));
    assert!(layer.click_multi_arrow(110.0, 80.0, true));
    assert!(!layer.is_drawing_multi_arrow());
    assert_eq!(layer.committed().len(), 1);

    let Shape::Arrow {
        from, to, bends, ..
    } = &layer.committed()[0]
    else {
        panic!("expected Arrow");
    };
    assert_eq!(*from, [10.0, 20.0]);
    assert_eq!(*to, [110.0, 80.0]);
    assert_eq!(bends, &[[60.0, 20.0], [60.0, 80.0]]);

    // Both Curve and Polyline paths bake visible pixels across all arrow styles.
    let bg = [0, 0, 0, 255];
    for arrow_path in ArrowPath::ALL {
        for arrow_style in ArrowStyle::ALL {
            let mut image = solid(140, 110, bg);
            bake(
                &mut image,
                &[Shape::Arrow {
                    from: [10.0, 20.0],
                    to: [110.0, 80.0],
                    bends: vec![[60.0, 20.0], [60.0, 80.0]],
                    arrow_style,
                    arrow_path,
                    style: Style {
                        color: 0xFFFFFF,
                        size: 4.0,
                    },
                }],
                1.0,
            );
            let lit = image.pixels().filter(|p| p.0 != bg).count();
            assert!(
                lit > 80,
                "curved/multi-bend arrow {arrow_style:?}/{arrow_path:?} must paint pixels"
            );
        }
    }
}

#[test]
fn multi_bend_arrow_backspace_cancel_translate_and_hdr_bake() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    // Click start, add 2 bends, pop 1 with Backspace, then Esc cancels draft.
    layer.pointer_down(10.0, 10.0);
    layer.pointer_up();
    assert!(layer.is_drawing_multi_arrow());
    layer.click_multi_arrow(40.0, 10.0, false);
    layer.click_multi_arrow(40.0, 40.0, false);
    layer.backspace();
    assert!(layer.is_drawing_multi_arrow());
    layer.backspace();
    assert!(layer.is_drawing_multi_arrow());
    layer.backspace();
    assert!(!layer.is_drawing_multi_arrow());
    assert!(layer.committed().is_empty());

    // Commit a curved arrow, translate it, and verify bends move together.
    layer.pointer_down(10.0, 10.0);
    layer.pointer_up();
    layer.click_multi_arrow(50.0, 10.0, false);
    layer.click_multi_arrow(90.0, 50.0, false);
    layer.click_multi_arrow(90.0, 50.0, true);
    layer.translate(15.0, 25.0);
    let Shape::Arrow {
        from, to, bends, ..
    } = &layer.committed()[0]
    else {
        panic!("expected Arrow");
    };
    assert_eq!(*from, [25.0, 35.0]);
    assert_eq!(*to, [105.0, 75.0]);
    assert_eq!(bends, &[[65.0, 35.0]]);

    // Degenerate zero-length arrow with coincident bends never panics on hit or bake.
    let degenerate = Shape::Arrow {
        from: [20.0, 20.0],
        to: [20.0, 20.0],
        bends: vec![[20.0, 20.0]],
        arrow_style: ArrowStyle::Tapered,
        arrow_path: ArrowPath::Curve,
        style: Style::default(),
    };
    assert!(!degenerate.is_meaningful());
    let mut img = solid(40, 40, [0, 0, 0, 255]);
    bake(&mut img, &[degenerate], 1.0);

    // Curved/multi-bend arrows also bake into linear HDR buffers.
    let hdr = hdr_sample(120, 100, &vec![[0.0; 3]; 120 * 100]);
    let before = hdr.as_bytes().to_vec();
    let baked_hdr = bake_hdr(hdr, layer.committed(), 1.0).unwrap();
    assert_ne!(baked_hdr.as_bytes(), before);
}

#[test]
fn arrow_render_plan_covers_all_styles_and_rejects_degenerate_spans() {
    for path in ArrowPath::ALL {
        for style in ArrowStyle::ALL {
            assert!(
                build_arrow_render_plan([10.0, 10.0], &[], [10.5, 10.0], style, path, 4.0)
                    .is_none(),
                "degenerate short span must yield None"
            );
            let plan = build_arrow_render_plan(
                [10.0, 20.0],
                &[[60.0, 10.0], [80.0, 70.0]],
                [140.0, 60.0],
                style,
                path,
                4.0,
            )
            .expect("valid arrow must produce a render plan");
            match (style, plan) {
                (ArrowStyle::Classic, ArrowRenderPlan::Classic { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::Hollow, ArrowRenderPlan::Hollow { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::Tapered, ArrowRenderPlan::Tapered { polygon }) => {
                    assert!(polygon.len() >= 7);
                }
                (ArrowStyle::Barbed, ArrowRenderPlan::Barbed { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::Open, ArrowRenderPlan::Open { spine, .. }) => {
                    assert!(spine.len() >= 2);
                }
                (ArrowStyle::Dashed, ArrowRenderPlan::Dashed { segments, .. }) => {
                    assert!(!segments.is_empty());
                }
                (ArrowStyle::Dot, ArrowRenderPlan::Dot { shaft, dot_radius, .. }) => {
                    assert!(shaft.len() >= 2);
                    assert!(dot_radius > 0.0);
                }
                (ArrowStyle::Double, ArrowRenderPlan::Double { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::HollowDouble, ArrowRenderPlan::HollowDouble { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                _ => panic!("render plan variant mismatch for {style:?}"),
            }
        }
    }
}

#[test]
fn size_changes_text_and_step_in_the_baked_bitmap() {
    fn painted_pixels(font_size: f32) -> usize {
        let mut image = solid(120, 40, [0, 0, 0, 255]);
        let style = Style {
            color: 0xFFFFFF,
            size: font_size,
        };
        bake(
            &mut image,
            &[Shape::Text {
                at: [2.0, 2.0],
                text: "8".into(),
                style,
            }],
            1.0,
        );
        image.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count()
    }
    assert!(painted_pixels(32.0) > painted_pixels(12.0));
}

#[test]
fn only_irregular_shapes_keep_the_selection_outline() {
    let style = Style {
        color: 0xFFFFFF,
        size: 4.0,
    };
    let outlined = |shape: Shape| shape.shows_bounds_outline();
    assert!(outlined(Shape::Pen {
        points: vec![[0.0, 0.0], [10.0, 10.0]],
        style,
    }));
    assert!(outlined(Shape::Text {
        at: [0.0, 0.0],
        text: "hi".into(),
        style,
    }));
    // These show their own silhouette or their grab handles instead.
    assert!(!outlined(Shape::Rect {
        from: [0.0, 0.0],
        to: [40.0, 20.0],
        style,
    }));
    assert!(!outlined(Shape::Mosaic {
        from: [0.0, 0.0],
        to: [40.0, 20.0],
        style,
    }));
    assert!(!outlined(Shape::Arrow {
        from: [0.0, 0.0],
        to: [40.0, 0.0],
        bends: Vec::new(),
        arrow_style: ArrowStyle::Classic,
        arrow_path: ArrowPath::Curve,
        style,
    }));
    assert!(!outlined(Shape::Line {
        from: [0.0, 0.0],
        to: [40.0, 0.0],
        style,
    }));
    assert!(!outlined(Shape::Step {
        at: [20.0, 20.0],
        number: 1,
        style,
    }));
}

#[test]
fn text_edit_box_fits_the_line_and_the_font() {
    let pos = point(px(20.), px(30.));
    let empty = text_edit_box(pos, px(0.), px(16.));
    assert!(
        empty.size.width > px(8.),
        "empty draft still needs a visible box"
    );

    let filled = text_edit_box(pos, px(120.), px(16.));
    assert!(filled.size.width >= px(120.));
    assert!(filled.size.width > empty.size.width);
    assert!(filled.origin.x < pos.x && filled.origin.y < pos.y);
    // The caret at the end of the line stays inside the frame.
    assert!(pos.x + px(120.) < filled.origin.x + filled.size.width);

    let larger_font = text_edit_box(pos, px(120.), px(32.));
    assert!(larger_font.size.height > filled.size.height);
}

#[test]
fn line_tool_bakes_a_straight_stroke() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(4.0, 10.0);
    layer.pointer_move(40.0, 10.0);
    layer.pointer_up();
    assert_eq!(layer.committed().len(), 1);
    let line = &layer.committed()[0];
    assert_eq!(line.tool(), Tool::Line);
    assert_eq!(
        line.style().size,
        AnnotationTool::Line.default_style().size as f32
    );
    assert!(line.hits(20.0, 10.0));
    assert!(!line.hits(20.0, 20.0));

    let mut image = solid(48, 24, [0, 0, 0, 255]);
    bake(&mut image, layer.committed(), 1.0);
    assert_ne!(image.get_pixel(20, 10).0, [0, 0, 0, 255]);
    assert_eq!(image.get_pixel(20, 20).0, [0, 0, 0, 255]);
}

#[test]
fn line_click_without_drag_is_discarded_and_lines_move_with_the_selection() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(5.0, 5.0);
    layer.pointer_up();
    assert!(layer.committed().is_empty(), "a click must not leave a dot");

    layer.pointer_down(4.0, 10.0);
    layer.pointer_move(40.0, 10.0);
    layer.pointer_up();
    assert!(layer.select_at(20.0, 10.0));
    layer.set_size(9.0);
    assert_eq!(layer.committed()[0].style().size, 9.0);
    assert_eq!(layer.config().line, AnnotationTool::Line.default_style());

    layer.translate(3.0, 4.0);
    let Shape::Line { from, to, .. } = &layer.committed()[0] else {
        panic!("line tool must produce a Line shape");
    };
    assert_eq!(*from, [7.0, 14.0]);
    assert_eq!(*to, [43.0, 14.0]);
}

#[test]
fn dragging_a_picked_line_moves_it_and_stays_inside_the_capture() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(30.0, 10.0);
    layer.pointer_up();

    assert!(layer.select_at(20.0, 10.0));
    assert_eq!(layer.begin_edit(20.0, 10.0), EditStart::Shape);
    // 40 wide viewport, line is 20 wide and starts at 10: at most +10.
    layer.drag_edit(75.0, 18.0, [40.0, 40.0]);
    assert!(layer.end_edit());

    let Shape::Line { from, to, .. } = &layer.committed()[0] else {
        panic!("line tool must produce a Line shape");
    };
    assert_eq!(*from, [20.0, 18.0]);
    assert_eq!(*to, [40.0, 18.0]);
}

#[test]
fn a_drag_pinned_at_the_edge_reports_no_move() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Pen);
    layer.pointer_down(30.0, 30.0);
    layer.pointer_move(60.0, 30.0);
    layer.pointer_up();

    assert_eq!(layer.begin_edit(45.0, 30.0), EditStart::Shape);
    assert!(layer.drag_edit(-40.0, -40.0, [100.0, 100.0]));
    // Past the corner the clamp yields the offset already applied, so the
    // canvas must not be repainted again for the same position.
    assert!(!layer.drag_edit(-80.0, -80.0, [100.0, 100.0]));
    let (x, y, _, _) = layer.committed()[0].extents();
    assert_eq!((x, y), (0.0, 0.0), "the stroke stops at the capture edge");
    assert!(layer.end_edit());
}

#[test]
fn a_plain_click_on_the_pick_adds_no_history_step() {
    let mut layer = Layer::default();
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(60.0, 50.0);
    layer.pointer_up();
    let history = layer.history.len();

    layer.select_at(10.0, 10.0);
    assert_eq!(layer.begin_edit(45.0, 10.0), EditStart::Shape);
    assert!(!layer.end_edit());
    assert_eq!(layer.history.len(), history);
}

#[test]
fn corner_handle_resizes_a_rect_around_the_opposite_corner() {
    let mut layer = Layer::default();
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(60.0, 50.0);
    layer.pointer_up();

    layer.select_at(10.0, 10.0);
    assert_eq!(layer.begin_edit(10.0, 10.0), EditStart::Handle);
    layer.drag_edit(20.0, 24.0, [100.0, 100.0]);
    assert!(layer.end_edit());

    let Shape::Rect { from, to, .. } = &layer.committed()[0] else {
        panic!("rect tool must produce a Rect shape");
    };
    assert_eq!(*from, [20.0, 24.0]);
    assert_eq!(*to, [60.0, 50.0], "the opposite corner must not move");
}

#[test]
fn a_handle_drag_cannot_collapse_or_escape_the_capture() {
    let mut layer = Layer::default();
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(60.0, 50.0);
    layer.pointer_up();

    layer.select_at(10.0, 10.0);
    assert_eq!(layer.begin_edit(10.0, 10.0), EditStart::Handle);
    // Way past the opposite corner and outside the viewport.
    layer.drag_edit(300.0, -40.0, [100.0, 100.0]);
    layer.end_edit();

    let Shape::Rect { from, to, .. } = &layer.committed()[0] else {
        panic!("rect tool must produce a Rect shape");
    };
    assert_eq!(*from, [58.0, 0.0], "kept MIN_SPAN and clamped to the top");
    assert_eq!(*to, [60.0, 50.0]);
}

#[test]
fn double_click_text_edits_in_place_instead_of_appending() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(10.0, 10.0);
    layer.insert_text("hi");
    layer.pointer_up();
    layer.commit();
    assert_eq!(layer.committed().len(), 1);

    assert!(layer.begin_text_edit(12.0, 12.0));
    assert_eq!(layer.draft_text(), Some("hi"));
    layer.insert_text("!");
    layer.commit();

    assert_eq!(layer.committed().len(), 1, "edit must replace, not append");
    let Shape::Text { text, .. } = &layer.committed()[0] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "hi!");
}

#[test]
fn double_click_from_the_text_tool_reopens_the_existing_text() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(10.0, 10.0);
    layer.insert_text("old");
    layer.commit();

    // First click of the double click opens an empty draft on top.
    layer.pointer_down(12.0, 12.0);
    assert_eq!(layer.draft_text(), Some(""));
    // Second click reopens the text underneath instead of the empty draft.
    assert!(layer.begin_text_edit(12.0, 12.0));
    assert_eq!(layer.draft_text(), Some("old"));
    layer.insert_text("!");
    layer.commit();

    assert_eq!(layer.committed().len(), 1);
    let Shape::Text { text, .. } = &layer.committed()[0] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "old!");
}

#[test]
fn cancelling_a_text_edit_restores_the_original() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(10.0, 10.0);
    layer.insert_text("keep");
    layer.pointer_up();
    layer.commit();

    assert!(layer.begin_text_edit(12.0, 12.0));
    layer.insert_text(" and drop this");
    layer.cancel_draft();

    let Shape::Text { text, .. } = &layer.committed()[0] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "keep");
}

#[test]
fn undo_reverts_a_move_and_a_text_edit() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(30.0, 10.0);
    layer.pointer_up();

    layer.select_at(20.0, 10.0);
    layer.begin_edit(20.0, 10.0);
    layer.drag_edit(25.0, 15.0, [80.0, 80.0]);
    layer.end_edit();
    let moved = layer.committed()[0].extents();
    assert_eq!(moved, (15.0, 15.0, 20.0, 0.0));

    layer.undo();
    assert_eq!(layer.committed()[0].extents(), (10.0, 10.0, 20.0, 0.0));

    layer.set_tool(Tool::Text);
    layer.pointer_down(40.0, 40.0);
    layer.insert_text("mm");
    layer.pointer_up();
    layer.commit();
    layer.begin_text_edit(42.0, 42.0);
    layer.insert_text("!");
    layer.commit();
    layer.undo();
    let Shape::Text { text, .. } = &layer.committed()[1] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "mm");
}

#[test]
fn upward_translation_also_moves_undo_history_and_drafts() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(30.0, 10.0);
    layer.pointer_up();
    layer.select_at(20.0, 10.0);
    layer.begin_edit(20.0, 10.0);
    layer.drag_edit(25.0, 20.0, [80.0, 80.0]);
    layer.end_edit();

    layer.translate(0.0, 100.0);
    assert_eq!(layer.committed()[0].extents(), (15.0, 120.0, 20.0, 0.0));
    layer.undo();
    assert_eq!(layer.committed()[0].extents(), (10.0, 110.0, 20.0, 0.0));

    layer.set_tool(Tool::Text);
    layer.pointer_down(40.0, 40.0);
    layer.translate(0.0, 25.0);
    assert_eq!(layer.draft_origin(), Some([40.0, 65.0]));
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
            style: Style::default(),
        },
        Shape::Mosaic {
            from: [4.0, 70.0],
            to: [30.0, 100.0],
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
