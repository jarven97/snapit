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
