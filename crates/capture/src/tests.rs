use super::*;
use image::{GenericImageView as _, ImageFormat};
use std::io::Cursor;

fn hdr_pixels(linear: &[[f32; 3]], white_nits: f32) -> HdrImage {
    let mut raw = Vec::new();
    for [r, g, b] in linear {
        for value in [r, g, b] {
            raw.extend_from_slice(&half_bits(*value).to_le_bytes());
        }
    }
    HdrImage::new(linear.len() as u32, 1, raw, white_nits)
}

/// Minimal f32 -> f16 conversion for the handful of test values.
fn half_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = (bits >> 13) & 0x3ff;
    sign | ((exponent as u16) << 10) | mantissa as u16
}

#[test]
fn public_image_saves_replace_existing_files_without_temporary_leftovers() {
    let dir = tempfile::tempdir().unwrap();
    let image = RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));

    let png = dir.path().join("capture.png");
    std::fs::write(&png, b"old png").unwrap();
    save_png(&image, &png).unwrap();
    assert_eq!(image::open(&png).unwrap().to_rgba8(), image);

    let jpeg = dir.path().join("capture.jpg");
    std::fs::write(&jpeg, b"old jpeg").unwrap();
    save_jpeg(&image, &jpeg, 90).unwrap();
    assert_eq!(image::open(&jpeg).unwrap().dimensions(), (2, 2));

    let webp = dir.path().join("capture.webp");
    std::fs::write(&webp, b"old webp").unwrap();
    save_webp(&image, &webp).unwrap();
    assert_eq!(image::open(&webp).unwrap().to_rgba8(), image);

    let hdr = hdr_pixels(&[[1.0, 1.0, 1.0]], 203.0);
    let hdr_path = dir.path().join("capture-hdr.png");
    std::fs::write(&hdr_path, b"old hdr").unwrap();
    save_png_hdr(&hdr, &hdr_path).unwrap();
    let reader = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(&hdr_path).unwrap(),
    ))
    .read_info()
    .unwrap();
    assert_eq!(reader.info().bit_depth, png::BitDepth::Sixteen);
    assert_eq!(reader.info().color_type, png::ColorType::Rgb);

    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 4);
}

#[test]
fn hdr_png_is_16_bit_pq_bt2020() {
    let hdr = hdr_pixels(&[[1.0, 1.0, 1.0], [4.0, 4.0, 4.0]], 203.0);
    let encoded = encode_png_hdr(&hdr).unwrap();

    let mut reader = png::Decoder::new(Cursor::new(encoded)).read_info().unwrap();
    assert_eq!(reader.info().bit_depth, png::BitDepth::Sixteen);
    assert_eq!(reader.info().color_type, png::ColorType::Rgb);
    let cicp = reader.info().coding_independent_code_points.unwrap();
    assert_eq!(cicp.color_primaries, 9);
    assert_eq!(cicp.transfer_function, 16);
    assert_eq!(cicp.matrix_coefficients, 0);
    assert!(cicp.is_video_full_range_image);

    let mut buf = vec![0; reader.output_buffer_size().expect("known image size")];
    let frame = reader.next_frame(&mut buf).unwrap();
    let samples = &buf[..frame.buffer_size()];
    let channel = |index: usize| {
        f32::from(u16::from_be_bytes([
            samples[index * 2],
            samples[index * 2 + 1],
        ])) / 65535.0
    };
    // PQ(203 nits) and PQ(812 nits).
    assert!((channel(0) - 0.58069).abs() < 0.002, "{}", channel(0));
    assert!((channel(3) - 0.72914).abs() < 0.002, "{}", channel(3));
}

#[test]
fn hdr_png_decodes_back_to_sdr_preview() {
    // 1.0 scRGB == 203 nits == SDR white -> 255; black -> 0.
    // f16 bits: 0.0 = 0x0000, 1.0 = 0x3C00, 4.0 = 0x4400 (little-endian).
    let mut raw = Vec::new();
    for pixel in [[0u16; 3], [0x3C00; 3], [0x4400; 3]] {
        for component in pixel {
            raw.extend_from_slice(&component.to_le_bytes());
        }
    }
    let hdr = HdrImage::new(3, 1, raw, 203.0);
    let encoded = encode_png_hdr(&hdr).unwrap();
    let preview = decode_hdr_png_preview(&encoded).unwrap().unwrap();
    assert_eq!(preview.dimensions(), (3, 1));
    let white_channel = preview.get_pixel(1, 0)[0];
    assert!(
        white_channel >= 254,
        "SDR white should map to ~255, got {white_channel}"
    );
    let black_channel = preview.get_pixel(0, 0)[0];
    assert!(
        black_channel <= 1,
        "black should map to ~0, got {black_channel}"
    );
    // Highlights clip to the same white, matching HdrImage::to_sdr().
    assert_eq!(preview.get_pixel(2, 0)[0], white_channel);

    // Ordinary SDR PNGs are reported as non-HDR for the generic decoder.
    let sdr = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(sdr)
        .write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    assert!(decode_hdr_png_preview(&buf).unwrap().is_none());
}

#[test]
fn crop_hdr_clamps_to_the_frame() {
    let mut raw = Vec::new();
    for value in 0..12u16 {
        let bits = half_bits(value as f32);
        raw.extend_from_slice(&bits.to_le_bytes());
    }
    let hdr = HdrImage::new(2, 2, raw, 80.0);
    let cropped = hdr.crop(1, 1, 5, 5).unwrap();
    assert_eq!((cropped.width(), cropped.height()), (1, 1));
}

#[test]
fn bt2020_matrix_preserves_neutral_and_keeps_red_inside() {
    for row in &BT2020_FROM_SRGB {
        assert!((row.iter().sum::<f32>() - 1.0).abs() < 1e-4);
    }
    // sRGB primaries are inside BT.2020, so pure red gains a little
    // green and blue instead of pushing another channel negative.
    let [r, g, b] = [
        BT2020_FROM_SRGB[0][0],
        BT2020_FROM_SRGB[1][0],
        BT2020_FROM_SRGB[2][0],
    ];
    assert!(r > 0.6 && (0.05..0.1).contains(&g) && b < 0.03);
}

#[test]
fn pq_encoding_matches_reference_levels() {
    let pq = pq_lut();
    assert_eq!(pq_sample(0.0, 80.0, pq), 0);
    assert_eq!(pq_sample(125.0, 80.0, pq), u16::MAX);
    // ST 2084 reference codes: 100 nits -> 0.5081, 1000 nits -> 0.7518.
    for (nits, expected) in [(100.0, 0.5081), (1000.0, 0.7518)] {
        let code = f32::from(pq_sample(nits / 80.0, 80.0, pq)) / 65535.0;
        assert!((code - expected).abs() < 0.001, "{nits} nits -> {code}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn share_bgra_transfers_buffer_without_copy_and_lazily_converts_rgba() {
    struct TestSharedBgra(RgbaImage);

    impl SharedBgra for TestSharedBgra {
        fn dimensions(&self) -> (u32, u32) {
            self.0.dimensions()
        }

        fn as_bgra_bytes(&self) -> &[u8] {
            self.0.as_raw()
        }
    }

    // BGRA bytes for one pixel: B=10, G=20, R=30, A=255.
    let bgra = RgbaImage::from_raw(1, 1, vec![10, 20, 30, 255]).unwrap();
    let original_ptr = bgra.as_raw().as_ptr();
    let mut shot = Screenshot {
        monitor: MonitorInfo {
            id: 1,
            name: "test".into(),
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            scale_factor: 1.0,
            is_primary: true,
        },
        pixels: Arc::new(ScreenshotPixels::LazyFromBgra {
            bgra: BgraBacking::Owned(bgra),
            rgba: OnceLock::new(),
        }),
        hdr: None,
        bgra: None,
        windows: Vec::new(),
    };

    let shared = shot
        .share_bgra(|owned| Arc::new(TestSharedBgra(owned)))
        .expect("lazy BGRA screenshot should share its buffer");
    // Same underlying allocation: zero-copy transfer.
    assert_eq!(shared.0.as_raw().as_ptr(), original_ptr);

    // Background warmer converts from the shared BGRA buffer into RGBA.
    let warmer = shot.warm_rgba_task().expect("RGBA should still be lazy");
    warmer.run();
    assert!(shot.warm_rgba_task().is_none());
    assert_eq!(shot.image().get_pixel(0, 0).0, [30, 20, 10, 255]);
}
