use super::*;

#[test]
fn mosaic_blur_and_brush_styles_bake_distinct_regions() {
    let gradient = RgbaImage::from_fn(80, 60, |x, _| {
        let v = if x < 40 { 20 } else { 230 };
        Rgba([v, v / 2, 255 - v, 255])
    });

    // BlurRect softens the seam at x=40 without uniform 12px stepping.
    let mut blurred = gradient.clone();
    bake(
        &mut blurred,
        &[Shape::Mosaic {
            from: [20.0, 10.0],
            to: [60.0, 50.0],
            points: Vec::new(),
            mosaic_style: MosaicStyle::BlurRect,
            style: Style {
                color: 0,
                size: 12.0,
            },
        }],
        1.0,
    );
    let seam_left = blurred.get_pixel(39, 30).0[0];
    let seam_right = blurred.get_pixel(40, 30).0[0];
    assert!(seam_left > 25 && seam_left < 220, "seam_left={seam_left}");
    assert!(
        seam_right > 25 && seam_right < 220,
        "seam_right={seam_right}"
    );

    // PixelBrush and BlurBrush record stroke points and only modify stroked area.
    for style in [MosaicStyle::PixelBrush, MosaicStyle::BlurBrush] {
        let mut layer = Layer::default();
        layer.set_tool(Tool::Mosaic);
        layer.set_mosaic_style(style);
        layer.pointer_down(25.0, 30.0);
        layer.pointer_move(55.0, 30.0);
        layer.pointer_up();
        let mut img = gradient.clone();
        bake(&mut img, layer.committed(), 1.0);
        assert_eq!(img.get_pixel(2, 2), gradient.get_pixel(2, 2));
        let changed = img
            .pixels()
            .zip(gradient.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed > 40, "{style:?} should modify pixels along stroke");
    }
}

#[test]
fn multiline_and_styled_text_bakes_every_variant() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.set_text_style(TextStyle::Pill);
    layer.set_text_font(TextFont::Mono);
    layer.pointer_down(12.0, 12.0);
    layer.insert_text("Line 1");
    layer.insert_newline();
    layer.insert_text("Line 2");
    layer.commit();
    let Shape::Text {
        text,
        text_style,
        text_font,
        ..
    } = &layer.committed()[0]
    else {
        panic!("expected Text");
    };
    assert_eq!(text, "Line 1\nLine 2");
    assert_eq!(*text_style, TextStyle::Pill);
    assert_eq!(*text_font, TextFont::Mono);

    for style in TextStyle::ALL {
        let mut img = solid(160, 90, [0, 0, 0, 255]);
        bake(
            &mut img,
            &[Shape::Text {
                at: [10.0, 10.0],
                text: "Hi\nThere".into(),
                text_style: style,
                text_font: TextFont::System,
                style: Style {
                    color: 0xEF4444,
                    size: 18.0,
                },
            }],
            1.0,
        );
        let painted = img.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count();
        assert!(painted > 60, "{style:?} should paint visible pixels");
    }

    for font_preset in TextFont::ALL {
        let mut img = solid(160, 60, [0, 0, 0, 255]);
        bake(
            &mut img,
            &[Shape::Text {
                at: [10.0, 10.0],
                text: "Aa中文123".into(),
                text_style: TextStyle::Plain,
                text_font: font_preset,
                style: Style {
                    color: 0xFFFFFF,
                    size: 18.0,
                },
            }],
            1.0,
        );
        let painted = img.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count();
        assert!(painted > 40, "{font_preset:?} should rasterize visible pixels");
    }
}

#[test]
fn step_letters_callout_tail_and_reset_counter_work() {
    assert_eq!(StepStyle::Letter.format_label(1), "A");
    assert_eq!(StepStyle::Letter.format_label(26), "Z");
    assert_eq!(StepStyle::Letter.format_label(27), "AA");

    let mut layer = Layer::default();
    layer.set_tool(Tool::Step);
    layer.set_step_style(StepStyle::LetterCallout);
    layer.pointer_down(40.0, 40.0);
    layer.pointer_down(90.0, 40.0);
    layer.reset_step_counter();
    layer.pointer_down(140.0, 40.0);

    let nums: Vec<u32> = layer
        .committed()
        .iter()
        .map(|s| match s {
            Shape::Step { number, tail, .. } => {
                assert!(tail.is_some());
                *number
            }
            _ => panic!("expected Step"),
        })
        .collect();
    assert_eq!(nums, vec![1, 2, 1]);

    let mut img = solid(180, 90, [0, 0, 0, 255]);
    bake(&mut img, layer.committed(), 1.0);
    let painted = img.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count();
    assert!(painted > 400);
}

#[test]
fn spotlight_dims_exterior_and_preserves_highlighted_region() {
    let mut img = solid(100, 80, [200, 200, 200, 255]);
    let mut layer = Layer::default();
    layer.set_tool(Tool::Spotlight);
    layer.set_size(60.0);
    layer.pointer_down(20.0, 20.0);
    layer.pointer_move(60.0, 60.0);
    layer.pointer_up();
    bake(&mut img, layer.committed(), 1.0);

    // Inside spotlight stays bright (200), outside is dimmed (~80).
    assert_eq!(img.get_pixel(40, 40).0[0], 200);
    assert!(img.get_pixel(5, 5).0[0] < 100);
}

#[test]
fn spotlight_supports_all_four_shapes_and_circle_constraint() {
    for style in SpotlightStyle::ALL {
        let mut img = solid(120, 100, [200, 200, 200, 255]);
        let mut layer = Layer::default();
        layer.set_tool(Tool::Spotlight);
        layer.set_size(60.0);
        layer.set_spotlight_style(style);
        layer.pointer_down(20.0, 20.0);
        layer.pointer_move(100.0, 70.0);
        layer.pointer_up();

        // Circle constrains drag bounds and handle drags to a square automatically.
        if style == SpotlightStyle::Circle {
            let (_, _, w, h) = layer.committed()[0].extents();
            assert!((w - h).abs() < 0.5, "circle spotlight should be square: {w}x{h}");
            // Dragging a corner handle unevenly should still keep the circle square.
            let (_, corner) = layer
                .selected_handles()
                .into_iter()
                .nth(2)
                .expect("circle spotlight corner handle");
            assert_eq!(layer.begin_edit(corner[0], corner[1]), EditStart::Handle);
            layer.drag_edit(corner[0] + 24.0, corner[1] + 6.0, [120.0, 100.0]);
            layer.end_edit();
            let (_, _, rw, rh) = layer.committed()[0].extents();
            assert!(
                (rw - rh).abs() < 0.5,
                "circle spotlight handle resize should stay square: {rw}x{rh}"
            );
        }

        bake(&mut img, layer.committed(), 1.0);
        let (x, y, w, h) = layer.committed()[0].extents();
        let cx = (x + w * 0.5) as u32;
        let cy = (y + h * 0.5) as u32;
        // Center stays bright, outer margin is dimmed.
        assert_eq!(img.get_pixel(cx, cy).0[0], 200, "{style:?} center should remain un-dimmed");
        assert!(img.get_pixel(4, 4).0[0] < 100, "{style:?} exterior should be dimmed");

        // Bounding-box corner (just inside top-left) is bright for Rect,
        // but dimmed for Rounded / Ellipse / Circle.
        let corner_val = img.get_pixel((x + 2.0) as u32, (y + 2.0) as u32).0[0];
        match style {
            SpotlightStyle::Rect => assert!(corner_val >= 195, "Rect corner={corner_val}"),
            SpotlightStyle::Rounded | SpotlightStyle::Ellipse | SpotlightStyle::Circle => {
                assert!(corner_val < 160, "{style:?} corner should be dimmed, got {corner_val}");
            }
        }
    }
}

#[test]
fn loupe_magnifies_source_region_onto_lens_with_leader() {
    let mut img = solid(160, 100, [20, 20, 20, 255]);
    // Paint a bright green patch at source (30, 50).
    for y in 42..58 {
        for x in 22..38 {
            img.put_pixel(x, y, Rgba([0, 220, 40, 255]));
        }
    }
    let mut layer = Layer::default();
    layer.set_tool(Tool::Loupe);
    layer.set_size(32.0);
    layer.pointer_down(30.0, 50.0);
    layer.pointer_move(115.0, 50.0);
    layer.pointer_up();
    bake(&mut img, layer.committed(), 1.0);

    // The center of the lens at (115, 50) must now show the magnified green pixel.
    let center = img.get_pixel(115, 50).0;
    assert!(center[1] > 180, "expected magnified green at lens center, got {center:?}");
}

#[test]
fn loupe_bicubic_and_hdr_baking_preserve_smooth_gradients() {
    // Smooth horizontal gradient around x = 40: bicubic 2.2x magnification
    // should produce smoothly increasing samples rather than coarse nearest blocks.
    let mut sdr = RgbaImage::from_fn(200, 120, |x, _| {
        let v = (x.min(100) * 2).min(255) as u8;
        Rgba([v, v, v, 255])
    });
    let loupe = Shape::Loupe {
        source: [40.0, 60.0],
        lens: [140.0, 60.0],
        style: Style {
            color: 0x3B82F6,
            size: 30.0,
        },
    };
    bake(&mut sdr, std::slice::from_ref(&loupe), 1.0);
    let samples: Vec<u8> = (128..=152).step_by(2).map(|x| sdr.get_pixel(x, 60).0[0]).collect();
    assert!(
        samples.windows(2).all(|w| w[1] >= w[0]),
        "bicubic loupe should remain monotonic across a smooth gradient: {samples:?}"
    );
    let unique: std::collections::BTreeSet<u8> = samples.iter().copied().collect();
    assert!(
        unique.len() >= 10,
        "bicubic loupe should interpolate smoothly without coarse stepping: {samples:?}"
    );

    // HDR bilinear loupe magnifies bright source pixels onto the lens center.
    let width = 160u32;
    let height = 100u32;
    let mut raw = vec![0u8; (width * height * 6) as usize];
    let bright = snapit_capture::f32_to_f16_bits(2.0).to_le_bytes();
    for y in 42..58 {
        for x in 22..38 {
            let idx = ((y * width + x) * 6) as usize;
            raw[idx + 2..idx + 4].copy_from_slice(&bright);
        }
    }
    let hdr = snapit_capture::HdrImage::new(width, height, raw, 80.0);
    let baked = bake_hdr(
        hdr,
        &[Shape::Loupe {
            source: [30.0, 50.0],
            lens: [115.0, 50.0],
            style: Style {
                color: 0x3B82F6,
                size: 28.0,
            },
        }],
        1.0,
    )
    .expect("bake HDR loupe");
    let bytes = baked.into_bytes();
    let center_idx = ((50 * width + 115) * 6) as usize;
    let green = snapit_capture::f16_bits_to_f32(u16::from_le_bytes([
        bytes[center_idx + 2],
        bytes[center_idx + 3],
    ]));
    assert!(green > 1.5, "expected HDR green > 1.5 at lens center, got {green}");
}

#[test]
fn bar_ends_ruler_bakes_pixel_dimension_label() {
    let mut solid_img = solid(200, 100, [0, 0, 0, 255]);
    let mut ruler_img = solid(200, 100, [0, 0, 0, 255]);
    let make_line = |line_style| Shape::Line {
        from: [30.0, 60.0],
        to: [158.0, 60.0],
        bends: Vec::new(),
        line_style,
        arrow_path: ArrowPath::Curve,
        style: Style {
            color: 0x3B82F6,
            size: 3.0,
        },
    };
    bake(&mut solid_img, &[make_line(LineStyle::Solid)], 1.0);
    bake(&mut ruler_img, &[make_line(LineStyle::BarEnds)], 1.0);

    let solid_px = solid_img.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count();
    let ruler_px = ruler_img.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count();
    assert!(
        ruler_px > solid_px + 250,
        "BarEnds ruler should bake end bars and pixel dimension pill (solid={solid_px}, ruler={ruler_px})"
    );
}
