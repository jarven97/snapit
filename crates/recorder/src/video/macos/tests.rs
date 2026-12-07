mod presentation_tests {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferGetHeightOfPlane,
    };
    use super::super::*;

    #[test]
    fn bgra_pixel_buffer_rows_require_a_valid_stride_and_data_size() {
        assert!(validate_bgra_rows(2, 2, 8, 16).is_ok());
        assert!(validate_bgra_rows(2, 2, 7, 16).is_err());
        assert!(validate_bgra_rows(2, 2, 8, 11).is_err());
        assert!(validate_bgra_rows(0, 2, 8, 16).is_err());
        assert!(validate_bgra_rows(usize::MAX, 2, usize::MAX, usize::MAX).is_err());
    }

    #[test]
    fn planar_pixel_buffer_rows_require_valid_offsets_strides_and_lengths() {
        assert!(validate_plane_rows(0, 8, 2, 8, 16).is_ok());
        assert!(validate_plane_rows(16, 8, 1, 8, 24).is_ok());
        assert!(validate_plane_rows(0, 8, 2, 7, 16).is_err());
        assert!(validate_plane_rows(0, 8, 2, 8, 15).is_err());
        assert!(validate_plane_rows(16, 8, 1, 8, 23).is_err());
        assert!(validate_plane_rows(0, 8, 2, 16, 24).is_err());
        assert!(validate_plane_rows(0, 8, 0, 8, 16).is_err());
        assert!(validate_plane_rows(usize::MAX, 8, 2, usize::MAX, usize::MAX).is_err());
    }

    #[test]
    fn created_planar_buffer_satisfies_the_checked_layout() {
        let buffer = planar_pixel_buffer(320, 200).expect("10-bit pixel buffer");
        let _lock = lock_pixel_buffer(&buffer).expect("lock pixel buffer");
        let data_size = CVPixelBufferGetDataSize(&buffer);
        let first = CVPixelBufferGetBaseAddressOfPlane(&buffer, 0) as usize;
        assert_ne!(first, 0);
        for plane in 0..2 {
            let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, plane) as usize;
            let offset = base.checked_sub(first).expect("plane follows luma");
            validate_plane_rows(
                offset,
                320 * 2,
                CVPixelBufferGetHeightOfPlane(&buffer, plane),
                CVPixelBufferGetBytesPerRowOfPlane(&buffer, plane),
                data_size,
            )
            .expect("CoreVideo's planar layout fits its data size");
        }
    }

    #[test]
    fn source_pixel_buffer_attributes_create_a_working_pool() {
        use objc2_core_foundation::CFDictionary;
        for format in [
            kCVPixelFormatType_32BGRA,
            kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
        ] {
            let attrs = source_pixel_buffer_attributes(format, 320, 200);
            let cf_attrs: &CFDictionary =
                unsafe { &*(&*attrs as *const _ as *const CFDictionary) };
            let mut pool: *mut CVPixelBufferPool = std::ptr::null_mut();
            let status = unsafe {
                CVPixelBufferPool::create(None, None, Some(cf_attrs), NonNull::from(&mut pool))
            };
            assert_eq!(status, 0, "CVPixelBufferPool::create failed for {format:#x}");
            let pool = unsafe { CFRetained::from_raw(NonNull::new(pool).unwrap()) };
            let mut raw: *mut CVPixelBuffer = std::ptr::null_mut();
            let status = unsafe {
                CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut raw))
            };
            assert_eq!(
                status, 0,
                "CVPixelBufferPool::create_pixel_buffer failed for {format:#x}"
            );
            let _buffer = unsafe { CFRetained::from_raw(NonNull::new(raw).unwrap()) };
        }
    }

    #[test]
    fn sub_tick_timestamps_still_advance_by_one_media_tick() {
        let mut times = PresentationTimes::default();
        assert_eq!(times.next(Duration::ZERO), 0);
        assert_eq!(times.next(Duration::from_micros(500)), 1);
        assert_eq!(times.next(Duration::from_micros(1_000)), 2);
        assert_eq!(times.next(Duration::from_micros(1_100)), 3);
        assert_eq!(times.next(Duration::from_millis(2)), 4);
    }


    #[test]
    fn copy_rgba_row_to_bgra_matches_scalar_across_lengths() {
        for count in [0usize, 1, 3, 4, 5, 15, 17, 64] {
            let src: Vec<[u8; 4]> = (0..count)
                .map(|i| [(i * 7) as u8, (i * 13) as u8, (i * 29) as u8, (255 - i) as u8])
                .collect();
            let mut dst = vec![[0u8; 4]; count];
            copy_rgba_row_to_bgra(&src, &mut dst);
            let expected: Vec<[u8; 4]> = src.iter().map(|p| [p[2], p[1], p[0], p[3]]).collect();
            assert_eq!(dst, expected);
        }
    }

    #[test]
    fn backwards_timestamps_never_repeat_or_move_back() {
        let mut times = PresentationTimes::default();
        assert_eq!(times.next(Duration::from_millis(100)), 60);
        assert_eq!(times.next(Duration::from_millis(90)), 61);
        assert_eq!(times.next(Duration::from_millis(90)), 62);
    }
}

mod hdr_sink_tests {
    use std::sync::Arc;

    use super::super::*;
    use crate::RecordFormat;
    use crate::video::hdr::synth_solid;
    use snapit_capture::{PixelRect, RasterLayer, RasterTile};

    fn watermark() -> Arc<RasterLayer> {
        Arc::new(RasterLayer {
            tiles: vec![RasterTile::from_image(
                PixelRect {
                    x: 280,
                    y: 160,
                    width: 32,
                    height: 32,
                },
                Arc::new(RgbaImage::from_pixel(32, 32, image::Rgba([0, 96, 255, 255]))),
            )],
        })
    }

    /// Encode synthetic extended-range frames through the real AVAssetWriter
    /// pipeline and read the container back. The frames are built by hand, so
    /// this checks the HEVC Main10 path on a machine whose display need not be
    /// in HDR mode. Run it with
    /// `cargo test -p snapit-recorder hdr_sink -- --ignored`, then play the
    /// file it names.
    #[test]
    #[ignore = "encodes with the system H.264 encoder and writes a file"]
    fn sdr_sink_keeps_native_dimensions_and_tags_bt709() {
        let path = std::env::temp_dir().join("snapit-sdr-macos-test.mp4");
        let _ = std::fs::remove_file(&path);
        let options = RecordOptions::default()
            .with_format(RecordFormat::Mp4)
            .with_fps(15);
        let colours = [[240, 240, 240], [220, 40, 30], [30, 200, 60]];
        let watermark = watermark();
        let first = FrameData::Sdr(Arc::new(RgbaImage::from_pixel(
            323,
            203,
            image::Rgba([colours[0][0], colours[0][1], colours[0][2], 255]),
        )))
        .apply_watermark(Some(&watermark));
        let mut sink = open(&path, &options, &first).expect("mp4 sink");

        for index in 0..320 {
            let colour = colours[index % colours.len()];
            let frame = FrameData::Sdr(Arc::new(RgbaImage::from_pixel(
                323,
                203,
                image::Rgba([colour[0], colour[1], colour[2], 255]),
            )))
            .apply_watermark(Some(&watermark));
            let at = match index {
                0 => Duration::ZERO,
                1 => Duration::from_micros(500),
                2 => Duration::from_millis(1),
                3 => Duration::from_micros(1_100),
                _ => Duration::from_millis((index as u64 - 3) * 33),
            };
            sink.push(frame, at).expect("push");
        }
        sink.finish(Duration::from_secs(11)).expect("finalize");

        let bytes = std::fs::read(&path).expect("the encoder wrote nothing");
        let entry = find(&bytes, b"avc1").expect("no avc1 sample entry") - 4;
        let width = u16::from_be_bytes(bytes[entry + 32..entry + 34].try_into().unwrap());
        let height = u16::from_be_bytes(bytes[entry + 34..entry + 36].try_into().unwrap());
        assert_eq!((width, height), (322, 202));
        let colr = find(&bytes, b"colrnclx").expect("no colr/nclx box in the file");
        assert_eq!(
            &bytes[colr + 8..colr + 15],
            &[0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            "expected BT.709 primaries, transfer and matrix with video range"
        );
    }

    #[test]
    #[ignore = "encodes with the system HEVC encoder and writes a file"]
    fn main10_sink_writes_an_hdr10_container() {
        let path = std::env::temp_dir().join("snapit-main10-macos-test.mp4");
        let _ = std::fs::remove_file(&path);
        let options = RecordOptions::default()
            .with_format(RecordFormat::Mp4)
            .with_fps(15)
            .with_hdr(true);
        // A hard cut between colours each frame, so the encoder has real
        // motion to encode rather than one infinite-length P frame.
        let colours = [[1.0, 1.0, 1.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        let (width, height) = (320, 200);
        let watermark = watermark();
        let first = FrameData::Hdr(Arc::new(synth_solid(width, height, colours[0], 203.0)))
            .apply_watermark(Some(&watermark));
        let mut sink = open(&path, &options, &first).expect("mp4 sink");

        for (index, colour) in colours.into_iter().cycle().take(10).enumerate() {
            let frame = if index == 5 {
                // SCK may deliver SDR after an HDR first frame. Exercise the
                // real sink's promotion branch, not only the converter test.
                FrameData::Sdr(Arc::new(RgbaImage::from_pixel(
                    width,
                    height,
                    image::Rgba([255, 255, 255, 255]),
                )))
            } else {
                FrameData::Hdr(Arc::new(synth_solid(width, height, colour, 203.0)))
            }
            .apply_watermark(Some(&watermark));
            sink.push(frame, Duration::from_millis(index as u64 * 66))
                .expect("push");
        }
        sink.finish(Duration::from_millis(700)).expect("finalize");

        let bytes = std::fs::read(&path).expect("the encoder wrote nothing");
        println!("{}: {} bytes", path.display(), bytes.len());
        assert!(
            bytes.len() > 1024,
            "a 10-frame clip cannot be {} bytes",
            bytes.len()
        );
        let hvc = find(&bytes, b"hvcC").expect("no hvcC: the file is not HEVC");
        // `find` lands on the box type; the payload follows it. Byte 1 holds
        // profile_space (2 bits) | tier (1) | profile_idc (5), and the SPS bit
        // depths sit 16 and 17 bytes into the payload, biased by 8.
        assert_eq!(bytes[hvc + 5] & 0x7f, 2, "HEVC profile must be Main 10");
        assert_eq!(
            (bytes[hvc + 21] & 0x07, bytes[hvc + 22] & 0x07),
            (2, 2),
            "both planes must be 10-bit"
        );

        // AVFoundation writes this box from AVVideoColorPropertiesKey; without
        // it a player shows the PQ stream as dull SDR and never switches the
        // display into HDR mode. `find` lands on the box type, so `nclx`
        // follows it and the three code points start four bytes later.
        let colr = find(&bytes, b"colrnclx").expect("no colr/nclx box in the file");
        let nclx = &bytes[colr + 8..colr + 15];
        println!("colr nclx payload: {nclx:02x?}");
        assert_eq!(&nclx[0..2], &[0x00, 0x09], "expected BT.2020 primaries");
        assert_eq!(&nclx[2..4], &[0x00, 0x10], "expected the PQ transfer");
        assert_eq!(&nclx[4..6], &[0x00, 0x09], "expected the BT.2020 matrix");
        // The encoder is told video range, so the full-range flag must be 0.
        assert_eq!(nclx[6] & 0x80, 0, "expected video range");
    }

    fn find(bytes: &[u8], tag: &[u8]) -> Option<usize> {
        bytes.windows(tag.len()).position(|window| window == tag)
    }
}
