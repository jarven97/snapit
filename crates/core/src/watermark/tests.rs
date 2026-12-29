use crate::HdrImage;

#[cfg(feature = "system-fonts")]
use super::blend::blend_straight_rgba_pixel;
use super::layout::layout_tiles;
use super::render::fit_image_dimensions;
#[cfg(feature = "system-fonts")]
use super::render::{render_image, render_text};
use super::*;

#[test]
fn half_conversion_rounds_subnormals_and_saturates() {
    assert_eq!(f32_to_f16_bits(0.0), 0);
    assert_eq!(f32_to_f16_bits(-0.0), 0x8000);
    assert_eq!(f32_to_f16_bits(1.0), 0x3c00);
    assert_eq!(f32_to_f16_bits(f32::from_bits(0x3f80_1000)), 0x3c00);
    assert_eq!(f32_to_f16_bits(f32::from_bits(0x3f80_1001)), 0x3c01);
    assert_eq!(f32_to_f16_bits(f32::from_bits(0x3380_0000)), 1);
    assert_eq!(f32_to_f16_bits(65504.0), 0x7bff);
    assert_eq!(f32_to_f16_bits(1.0e10), 0x7bff);
    assert_eq!(f32_to_f16_bits(-1.0e10), 0xfbff);
    assert_eq!(f32_to_f16_bits(f32::INFINITY), 0x7bff);
    assert_eq!(f32_to_f16_bits(f32::NEG_INFINITY), 0xfbff);
    assert_eq!(f32_to_f16_bits(f32::NAN), 0);
    for bits in [0u16, 1, 0x3c00, 0x7bff, 0x8000, 0xfbff] {
        assert_eq!(f32_to_f16_bits(f16_bits_to_f32(bits)), bits);
    }
}

#[cfg(feature = "system-fonts")]
fn sample_text(content: &str) -> TextWatermark {
    TextWatermark {
        content: content.to_string(),
        font_size: 32.0,
        color: [250, 204, 21],
        bold: false,
        shadow: false,
        stroke_width: 0.0,
        stroke_color: [0, 0, 0],
        background: false,
        background_color: [15, 23, 42],
        background_opacity: 0.55,
    }
}

#[test]
fn image_fit_preserves_aspect_ratio_at_extreme_ratios() {
    assert_eq!(
        fit_image_dimensions(8_000, 1, 100_000.0, 1.0).unwrap(),
        (8_192, 1)
    );
    assert_eq!(
        fit_image_dimensions(1, 8_000, 100_000.0, 1.0).unwrap(),
        (1, 8_192)
    );
    assert_eq!(fit_image_dimensions(3, 1, 10.0, 1.0).unwrap(), (10, 3));
}

#[test]
fn image_fit_obeys_the_pixel_budget_without_independent_clamping() {
    let (width, height) = fit_image_dimensions(4_000, 4_000, 20_000.0, 1.0).unwrap();
    assert_eq!((width, height), (8_192, 8_192));
    assert!(u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS);
    for invalid in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(fit_image_dimensions(4, 4, invalid, 1.0).is_err());
        assert!(fit_image_dimensions(4, 4, 4.0, invalid).is_err());
    }
}

#[cfg(feature = "system-fonts")]
#[test]
fn overlong_text_returns_an_error_instead_of_dropping_glyphs() {
    let error = render_text(&sample_text(&"W".repeat(10_000)), 1.0, 1.0).unwrap_err();
    assert!(error.to_string().contains("text canvas exceeds"));
}

#[cfg(feature = "system-fonts")]
#[test]
fn text_watermark_raster_has_visible_colored_pixels() {
    let spec = WatermarkSpec {
        elements: vec![WatermarkElement {
            kind: WatermarkElementKind::Text(sample_text("SnapIt")),
            x: 0.0,
            y: 0.0,
            rotation_degrees: 0.0,
            scale: 1.0,
            opacity: 1.0,
        }],
        placement: WatermarkPlacement::BottomRight,
        ..WatermarkSpec::default()
    };
    let layer = spec.rasterize(320, 120, 1.0).unwrap();
    assert_eq!(layer.tiles.len(), 1);
    assert!(layer.tiles[0].pixels().any(|pixel| pixel[3] == 255));
    assert!(
        layer.tiles[0]
            .pixels()
            .any(|pixel| pixel[3] > 0 && pixel[..3] == [250, 204, 21])
    );
}

#[cfg(feature = "system-fonts")]
#[test]
fn tiled_rows_match_full_rasterization_across_strip_boundaries() {
    let spec = WatermarkSpec {
        elements: vec![WatermarkElement {
            kind: WatermarkElementKind::Text(sample_text("SnapIt")),
            x: 0.0,
            y: 0.0,
            rotation_degrees: 0.0,
            scale: 1.0,
            opacity: 1.0,
        }],
        tiled: true,
        tile_spacing_x: 13.0,
        tile_spacing_y: 9.0,
        ..WatermarkSpec::default()
    };
    let width = 160;
    let height = 97;
    let scale = 1.5;
    let mut full = RgbaImage::new(width, height);
    spec.rasterize(width, height, scale)
        .unwrap()
        .apply_sdr_mut(&mut full);
    for start in [0, 17, 32, 63, 96] {
        let rows = (height - start).min(23);
        let mut strip = RgbaImage::new(width, rows);
        let layer = spec
            .rasterize_rows(width, height, start, rows, scale)
            .unwrap();
        for tile in &layer.tiles {
            for row in 0..tile.bounds.height {
                let target_y = tile.bounds.y + row;
                let target = (target_y * width + tile.bounds.x) as usize;
                for (dst, src) in strip
                    .as_mut()
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .skip(target)
                    .take(tile.bounds.width as usize)
                    .zip(tile.row_pixels(row))
                {
                    blend_straight_rgba_pixel(dst, *src);
                }
            }
        }
        let expected = image::imageops::crop_imm(&full, 0, start, width, rows).to_image();
        if strip != expected {
            let mismatch = strip
                .pixels()
                .zip(expected.pixels())
                .position(|(actual, expected)| actual != expected)
                .unwrap();
            panic!(
                "strip starting at row {start} differs at pixel {mismatch}: {:?} != {:?}",
                strip
                    .get_pixel(mismatch as u32 % width, mismatch as u32 / width)
                    .0,
                expected
                    .get_pixel(mismatch as u32 % width, mismatch as u32 / width)
                    .0
            );
        }
    }
}

fn tiled_pixel_spec() -> WatermarkSpec {
    WatermarkSpec {
        elements: vec![WatermarkElement {
            kind: WatermarkElementKind::Image(ImageWatermark {
                image: Arc::new(RgbaImage::from_pixel(
                    1,
                    1,
                    image::Rgba([255, 255, 255, 255]),
                )),
                width: 1.0,
                corner_radius: 0.0,
            }),
            x: 0.0,
            y: 0.0,
            rotation_degrees: 0.0,
            scale: 1.0,
            opacity: 1.0,
        }],
        margin_x: 0.0,
        margin_y: 0.0,
        tiled: true,
        tile_spacing_x: 0.0,
        tile_spacing_y: 0.0,
        ..WatermarkSpec::default()
    }
}

#[test]
fn row_rasterization_enforces_the_tile_budget_for_the_requested_span() {
    let spec = tiled_pixel_spec();
    for (start, rows) in [(0, 5_000), (2_500, 1)] {
        let error = spec
            .rasterize_rows(5_000, 5_000, start, rows, 1.0)
            .unwrap_err();
        assert!(error.to_string().contains("too many tiles"), "{error:#}");
    }

    // The budget is per strip, not per full canvas: 64 * 64 is exactly the
    // limit and must remain usable even though the full 64 * 5000 is not.
    assert_eq!(
        spec.rasterize_rows(64, 5_000, 100, 64, 1.0)
            .unwrap()
            .tiles
            .len(),
        MAX_TILES
    );
    assert!(
        spec.rasterize_rows(64, 5_000, 100, 65, 1.0)
            .unwrap_err()
            .to_string()
            .contains("too many tiles")
    );
}

#[test]
fn row_rasterization_counts_an_oversized_base_in_each_column() {
    let base = Arc::new(RgbaImage::new(1, 5_000));
    let error = layout_tiles(
        &base,
        5_000,
        5_000,
        1.0,
        WatermarkPlacement::TopLeft,
        0.0,
        0.0,
        true,
        0.0,
        0.0,
        0,
        1,
    )
    .unwrap_err();
    assert!(error.to_string().contains("too many tiles"), "{error:#}");
}

#[cfg(feature = "system-fonts")]
#[test]
fn multi_element_stamp_composites_texts_and_images_in_z_order() {
    let red_image = Arc::new(RgbaImage::from_pixel(10, 10, image::Rgba([255, 0, 0, 255])));
    let blue_image = Arc::new(RgbaImage::from_pixel(10, 10, image::Rgba([0, 0, 255, 255])));
    let spec = WatermarkSpec {
        elements: vec![
            WatermarkElement {
                kind: WatermarkElementKind::Image(ImageWatermark {
                    image: red_image,
                    width: 10.0,
                    corner_radius: 0.0,
                }),
                x: 0.0,
                y: 0.0,
                rotation_degrees: 0.0,
                scale: 1.0,
                opacity: 1.0,
            },
            WatermarkElement {
                kind: WatermarkElementKind::Image(ImageWatermark {
                    image: blue_image,
                    width: 10.0,
                    corner_radius: 0.0,
                }),
                x: 4.0,
                y: 4.0,
                rotation_degrees: 0.0,
                scale: 1.0,
                opacity: 1.0,
            },
            WatermarkElement {
                kind: WatermarkElementKind::Text(TextWatermark {
                    font_size: 16.0,
                    color: [0, 255, 0],
                    ..sample_text("A")
                }),
                x: 20.0,
                y: 0.0,
                rotation_degrees: 0.0,
                scale: 1.0,
                opacity: 1.0,
            },
            WatermarkElement {
                kind: WatermarkElementKind::Text(TextWatermark {
                    font_size: 16.0,
                    color: [255, 255, 0],
                    ..sample_text("B")
                }),
                x: 20.0,
                y: 22.0,
                rotation_degrees: 0.0,
                scale: 1.0,
                opacity: 1.0,
            },
        ],
        ..WatermarkSpec::default()
    };
    let stamp = spec.compose_stamp(1.0).unwrap();
    assert_eq!(stamp.rendered_element_bounds.len(), 4);
    assert_eq!(stamp.image.get_pixel(1, 1).0, [255, 0, 0, 255]);
    assert_eq!(stamp.image.get_pixel(6, 6).0, [0, 0, 255, 255]);
    assert!(stamp.rendered_element_bounds[3].y > stamp.rendered_element_bounds[2].y);

    let mut rotated_spec = spec.clone();
    rotated_spec.rotation_degrees = 30.0;
    let rotated_stamp = rotated_spec.compose_stamp(1.0).unwrap();
    assert_eq!(rotated_stamp.rendered_element_bounds.len(), 4);
    for bounds in &rotated_stamp.rendered_element_bounds {
        assert!(bounds.x >= -0.5);
        assert!(bounds.y >= -0.5);
        assert!(bounds.x + bounds.width <= rotated_stamp.image.width() as f32 + 0.5);
        assert!(bounds.y + bounds.height <= rotated_stamp.image.height() as f32 + 0.5);
    }
}

#[cfg(feature = "system-fonts")]
#[test]
fn text_effects_and_multiline_and_image_corners_render_cleanly() {
    let single = render_text(&sample_text("A"), 1.0, 1.0).unwrap();
    let multi = render_text(&sample_text("A\nB"), 1.0, 1.0).unwrap();
    assert!(multi.height() > single.height());

    let shadowed = render_text(
        &TextWatermark {
            shadow: true,
            color: [255, 255, 255],
            ..sample_text("S")
        },
        1.0,
        1.0,
    )
    .unwrap();
    assert!(
        shadowed
            .pixels()
            .any(|p| p[3] > 0 && p[0] < 32 && p[1] < 32 && p[2] < 32)
    );

    let stroked = render_text(
        &TextWatermark {
            stroke_width: 2.0,
            stroke_color: [255, 0, 0],
            color: [255, 255, 255],
            ..sample_text("O")
        },
        1.0,
        1.0,
    )
    .unwrap();
    assert!(
        stroked
            .pixels()
            .any(|p| p[3] > 128 && p[0] > 200 && p[1] < 40 && p[2] < 40)
    );

    let pill = render_text(
        &TextWatermark {
            background: true,
            background_color: [10, 20, 30],
            background_opacity: 0.8,
            color: [255, 255, 255],
            ..sample_text("Badge")
        },
        1.0,
        1.0,
    )
    .unwrap();
    assert_eq!(pill.get_pixel(0, 0)[3], 0);
    assert!(pill.get_pixel(pill.width() / 2, 2)[3] > 150);

    let square = Arc::new(RgbaImage::from_pixel(
        40,
        40,
        image::Rgba([255, 255, 255, 255]),
    ));
    let circle = render_image(
        &ImageWatermark {
            image: square,
            width: 40.0,
            corner_radius: 50.0,
        },
        1.0,
        1.0,
    )
    .unwrap();
    assert_eq!(circle.get_pixel(0, 0)[3], 0);
    assert_eq!(circle.get_pixel(20, 20).0, [255, 255, 255, 255]);
}

#[test]
fn oversized_element_separation_returns_error() {
    let img = Arc::new(RgbaImage::from_pixel(
        4,
        4,
        image::Rgba([255, 255, 255, 255]),
    ));
    let spec = WatermarkSpec {
        elements: vec![
            WatermarkElement {
                kind: WatermarkElementKind::Image(ImageWatermark {
                    image: img.clone(),
                    width: 4.0,
                    corner_radius: 0.0,
                }),
                x: 0.0,
                y: 0.0,
                rotation_degrees: 0.0,
                scale: 1.0,
                opacity: 1.0,
            },
            WatermarkElement {
                kind: WatermarkElementKind::Image(ImageWatermark {
                    image: img,
                    width: 4.0,
                    corner_radius: 0.0,
                }),
                x: 10_000.0,
                y: 0.0,
                rotation_degrees: 0.0,
                scale: 1.0,
                opacity: 1.0,
            },
        ],
        ..WatermarkSpec::default()
    };
    assert!(spec.compose_stamp(1.0).is_err());
}

#[test]
fn placement_margins_and_clipping_are_pixel_exact() {
    let base = Arc::new(RgbaImage::from_raw(2, 2, vec![255; 16]).unwrap());
    let layer = layout_tiles(
        &base,
        10,
        8,
        1.0,
        WatermarkPlacement::BottomRight,
        1.0,
        2.0,
        false,
        10.0,
        10.0,
        0,
        8,
    )
    .unwrap();
    assert_eq!(layer.tiles.len(), 1);
    assert_eq!(
        layer.tiles[0].bounds,
        PixelRect {
            x: 7,
            y: 4,
            width: 2,
            height: 2
        }
    );
    let oversized = Arc::new(RgbaImage::new(20, 20));
    let layer = layout_tiles(
        &oversized,
        10,
        8,
        1.0,
        WatermarkPlacement::Center,
        0.0,
        0.0,
        false,
        10.0,
        10.0,
        0,
        8,
    )
    .unwrap();
    assert_eq!(
        layer.tiles[0].bounds,
        PixelRect {
            x: 0,
            y: 0,
            width: 10,
            height: 8
        }
    );
}

#[test]
fn tiling_respects_spacing() {
    let base = Arc::new(RgbaImage::from_raw(2, 2, vec![255; 16]).unwrap());
    let layer = layout_tiles(
        &base,
        8,
        6,
        1.0,
        WatermarkPlacement::TopLeft,
        0.0,
        0.0,
        true,
        2.0,
        1.0,
        0,
        6,
    )
    .unwrap();
    assert_eq!(layer.tiles.len(), 4);
    assert!(layer.tiles.iter().all(|tile| Arc::ptr_eq(&tile.image, &base)));
    assert_eq!(
        layer.bounding_box(),
        Some(PixelRect {
            x: 0,
            y: 0,
            width: 6,
            height: 5,
        })
    );
    assert_eq!(
        layer.tiles[3].bounds,
        PixelRect {
            x: 4,
            y: 3,
            width: 2,
            height: 2
        }
    );
}

#[test]
fn straight_alpha_is_applied_once() {
    let mut tile = RgbaImage::from_raw(1, 1, vec![255, 0, 0, 128]).unwrap();
    for pixel in tile.pixels_mut() {
        pixel[3] = 128;
    }
    let tile = Arc::new(tile);
    let layer = layout_tiles(
        &tile,
        1,
        1,
        1.0,
        WatermarkPlacement::TopLeft,
        0.0,
        0.0,
        false,
        1.0,
        1.0,
        0,
        1,
    )
    .unwrap();
    let mut image = RgbaImage::from_raw(1, 1, vec![0, 0, 0, 255]).unwrap();
    layer.apply_sdr_mut(&mut image);
    assert_eq!(image.get_pixel(0, 0).0, [128, 0, 0, 255]);
}

#[test]
fn translucent_watermarks_keep_straight_alpha_on_transparent_pixels() {
    let tile = Arc::new(RgbaImage::from_raw(1, 1, vec![200, 100, 50, 128]).unwrap());
    let layer = layout_tiles(
        &tile,
        1,
        1,
        1.0,
        WatermarkPlacement::TopLeft,
        0.0,
        0.0,
        false,
        1.0,
        1.0,
        0,
        1,
    )
    .unwrap();
    let mut transparent = RgbaImage::from_raw(1, 1, vec![0, 0, 0, 0]).unwrap();
    layer.apply_sdr_mut(&mut transparent);
    assert_eq!(transparent.get_pixel(0, 0).0, [200, 100, 50, 128]);

    let mut opaque = RgbaImage::from_raw(1, 1, vec![0, 0, 0, 255]).unwrap();
    layer.apply_sdr_mut(&mut opaque);
    assert_eq!(opaque.get_pixel(0, 0).0, [100, 50, 25, 255]);
}

#[test]
fn an_oversized_tiled_watermark_is_clipped_instead_of_rejected() {
    let base = Arc::new(RgbaImage::from_pixel(20, 20, image::Rgba([10, 20, 30, 255])));
    let layer = layout_tiles(
        &base,
        10,
        8,
        1.0,
        WatermarkPlacement::TopLeft,
        0.0,
        0.0,
        true,
        1.0,
        1.0,
        0,
        8,
    )
    .unwrap();
    assert_eq!(layer.tiles.len(), 1);
    assert_eq!(
        layer.tiles[0].bounds,
        PixelRect {
            x: 0,
            y: 0,
            width: 10,
            height: 8
        }
    );
}

#[test]
fn hdr_blend_preserves_uncovered_samples_and_white_point() {
    let mut raw = vec![0u8; 6 * 4];
    for channel in 0..3 {
        let at = channel * 2;
        raw[at..at + 2].copy_from_slice(&f32_to_f16_bits(4.0).to_le_bytes());
        raw[6 + at..8 + at].copy_from_slice(&f32_to_f16_bits(1.0).to_le_bytes());
    }
    let image = HdrImage::new(2, 2, raw, 80.0).with_sdr_white(200.0);
    let mut base = RgbaImage::new(1, 1);
    base.put_pixel(0, 0, image::Rgba([255, 255, 255, 128]));
    let base = Arc::new(base);
    let layer = layout_tiles(
        &base,
        2,
        2,
        1.0,
        WatermarkPlacement::TopLeft,
        0.0,
        0.0,
        false,
        1.0,
        1.0,
        0,
        2,
    )
    .unwrap();
    let result = layer.apply_hdr_owned(image);
    assert_eq!(result.reference_white_nits(), 80.0);
    assert_eq!(result.sdr_white_nits(), 200.0);
    let value = f16_bits_to_f32(u16::from_le_bytes([
        result.as_bytes()[0],
        result.as_bytes()[1],
    ]));
    assert!((value - 3.25).abs() < 0.01, "{value}");
    assert_eq!(&result.as_bytes()[6..12], &[0, 60, 0, 60, 0, 60]);
    assert!(result.as_bytes()[12..].iter().all(|byte| *byte == 0));
}
