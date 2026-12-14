use std::fs::OpenOptions;
use super::*;

#[test]
fn quality_maps_onto_palette_training_samples() {
    assert!(quality_to_samples(1) < quality_to_samples(50));
    assert!(quality_to_samples(50) < quality_to_samples(100));
    assert_eq!(quality_to_samples(90), 50_176);
}

#[test]
fn the_palette_lut_maps_every_rgb_bin_to_a_valid_colour() {
    let mut frame = RgbaImage::from_pixel(64, 48, image::Rgba([10, 20, 30, 255]));
    for x in 0..frame.width() {
        for y in 0..frame.height() {
            frame.put_pixel(x, y, image::Rgba([x as u8 * 3, y as u8 * 4, 30, 255]));
        }
    }
    let mut map = PaletteMap::train(&frame, 90);
    assert_eq!(map.lut.len(), GIF_LUT_SIZE);
    assert_eq!(map.palette.len(), 256 * 3);
    assert!(
        map.lut
            .iter()
            .all(|index| (*index as usize) * 3 < map.palette.len())
    );
    assert_eq!(map.indices(&frame).len(), (64 * 48) as usize);
}

#[test]
fn the_gif_palette_reserves_every_click_color() {
    let frame = RgbaImage::from_pixel(64, 48, image::Rgba([250, 225, 224, 255]));
    let mut map = PaletteMap::train(&frame, 90);
    for color in pointer::CLICK_PALETTE {
        map.reserve_color(color);
    }
    assert_eq!(map.reserved.len(), pointer::CLICK_PALETTE.len());

    for color in pointer::CLICK_PALETTE {
        for y in 0..4 {
            for x in 0..4 {
                let index = map.index_at(&[color[0], color[1], color[2], 255], x, y) as usize;
                assert_eq!(&map.palette[index * 3..index * 3 + 3], &color);
            }
        }
    }
}

#[test]
fn reserving_click_colors_preserves_pure_white_background() {
    let mut frame = RgbaImage::from_pixel(64, 48, image::Rgba([255, 255, 255, 255]));
    for y in 4..12 {
        for x in 4..20 {
            frame.put_pixel(x, y, image::Rgba([30, 34, 40, 255]));
        }
    }
    let mut map = PaletteMap::train(&frame, 90);
    for color in pointer::CLICK_PALETTE {
        map.reserve_color(color);
    }

    let undithered = map.index(&[255, 255, 255, 255]) as usize;
    assert_eq!(&map.palette[undithered * 3..undithered * 3 + 3], &[255, 255, 255]);

    for y in 0..4 {
        for x in 0..4 {
            let index = map.index_at(&[255, 255, 255, 255], x, y) as usize;
            let [r, g, b] = [
                map.palette[index * 3],
                map.palette[index * 3 + 1],
                map.palette[index * 3 + 2],
            ];
            assert!(
                r >= 250 && g >= 250 && b >= 250 && r.abs_diff(g) <= 1 && r.abs_diff(b) <= 1,
                "white pixel at ({x}, {y}) drifted to [{r}, {g}, {b}]"
            );
        }
    }

    for color in pointer::CLICK_PALETTE {
        for y in 0..4 {
            for x in 0..4 {
                let index = map.index_at(&[color[0], color[1], color[2], 255], x, y) as usize;
                assert_eq!(&map.palette[index * 3..index * 3 + 3], &color);
            }
        }
    }
}

#[test]
fn gif_with_click_effects_keeps_white_frames_white() {
    let dir = temp_dir("gif-white-click-effects");
    let output = dir.join("out.gif");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output)
        .unwrap();
    let (sender, receiver) = sync_channel(2);
    let writer = thread::Builder::new()
        .name("snapit-test-gif-white".into())
        .spawn(move || encode_gif(receiver, file, 80, None, true, None, (0, 0)))
        .unwrap();
    let mut frame = RgbaImage::from_pixel(64, 48, image::Rgba([255, 255, 255, 255]));
    for y in 0..8 {
        for x in 0..16 {
            frame.put_pixel(x, y, image::Rgba([24, 28, 36, 255]));
        }
    }
    sender
        .send(PendingFrame {
            image: Arc::new(frame),
            duration: Duration::from_millis(100),
        })
        .unwrap();
    drop(sender);
    writer.join().unwrap().unwrap();

    let file = File::open(&output).unwrap();
    let mut decode = gif::DecodeOptions::new();
    decode.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = decode.read_info(file).unwrap();
    let decoded = decoder.read_next_frame().unwrap().unwrap();
    for y in 16..48usize {
        for x in 0..64usize {
            let at = (y * decoded.width as usize + x) * 4;
            let [r, g, b, a] = [
                decoded.buffer[at],
                decoded.buffer[at + 1],
                decoded.buffer[at + 2],
                decoded.buffer[at + 3],
            ];
            assert!(
                r >= 250
                    && g >= 250
                    && b >= 250
                    && a == 255
                    && r.abs_diff(g) <= 1
                    && r.abs_diff(b) <= 1,
                "white background pixel at ({x}, {y}) drifted to [{r}, {g}, {b}, {a}]"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_scene_change_requires_a_palette_refresh() {
    let dark = RgbaImage::from_pixel(96, 64, image::Rgba([12, 18, 24, 255]));
    let bright = RgbaImage::from_pixel(96, 64, image::Rgba([240, 200, 120, 255]));
    let mut map = PaletteMap::train(&dark, 90);
    assert!(!map.needs_refresh(&dark));
    assert!(map.needs_refresh(&bright));
}

#[test]
fn a_small_colourful_object_requires_a_palette_refresh() {
    let neutral = RgbaImage::from_pixel(96, 64, image::Rgba([128, 128, 128, 255]));
    let mut map = PaletteMap::train(&neutral, 90);
    let mut scene = neutral.clone();
    for y in 10..19 {
        for x in 10..19 {
            scene.put_pixel(x, y, image::Rgba([250, 0, 250, 255]));
        }
    }

    let sampled = spatial_sample(&scene, GIF_ERROR_SAMPLES);
    let mut total = 0u64;
    let mut bad = 0usize;
    for pixel in sampled.as_chunks::<4>().0 {
        let at = map.index(pixel) as usize * 3;
        let color = &map.palette[at..at + 3];
        let mut squared = 0u64;
        for (value, mapped) in pixel.iter().take(3).zip(color) {
            let delta = *value as i32 - *mapped as i32;
            squared += (delta * delta) as u64;
        }
        total += squared;
        if squared > GIF_REFRESH_BAD_PIXEL_ERROR {
            bad += 1;
        }
    }
    let pixels = sampled.len() / 4;
    assert!(total / pixels as u64 <= GIF_REFRESH_ERROR);
    assert!(bad * 100 >= pixels * GIF_REFRESH_BAD_PIXEL_PERCENT);
    assert!(map.needs_refresh(&scene));
}

#[test]
fn ordered_dithering_spreads_a_midtone_across_neighbouring_colours() {
    let mut ramp = RgbaImage::new(256, 1);
    for value in 0..256u16 {
        ramp.put_pixel(
            value as u32,
            0,
            image::Rgba([value as u8, value as u8, value as u8, 255]),
        );
    }
    let mut map = PaletteMap::train(&ramp, 100);
    let midtone = RgbaImage::from_pixel(4, 4, image::Rgba([65, 65, 65, 255]));
    let indices = map.indices(&midtone);
    assert!(indices.iter().any(|index| *index != indices[0]));
}

#[test]
fn partial_frames_use_the_same_dither_coordinates_as_full_frames() {
    let mut frame = RgbaImage::new(32, 32);
    for y in 0..frame.height() {
        for x in 0..frame.width() {
            frame.put_pixel(x, y, image::Rgba([x as u8 * 8, y as u8 * 8, 128, 255]));
        }
    }
    let mut map = PaletteMap::train(&frame, 90);
    let full = map.indices(&frame);
    let rect = DirtyRect {
        x: 5,
        y: 7,
        width: 9,
        height: 11,
    };
    let partial = map.indices_rect(&frame, rect);
    let expected: Vec<u8> = (rect.y..rect.y + rect.height)
        .flat_map(|y| {
            full[y as usize * frame.width() as usize + rect.x as usize
                ..y as usize * frame.width() as usize + (rect.x + rect.width) as usize]
                .iter()
                .copied()
        })
        .collect();
    assert_eq!(partial, expected);
}

#[test]
fn durations_become_whole_delay_ticks() {
    assert_eq!(duration_to_ticks(Duration::from_millis(0)), 1);
    assert_eq!(duration_to_ticks(Duration::from_millis(4)), 1);
    assert_eq!(duration_to_ticks(Duration::from_millis(83)), 8);
    // The 600 s duration cap still fits in u16 ticks.
    assert_eq!(duration_to_ticks(Duration::from_secs(600)), 60000);
    assert_eq!(duration_to_ticks(Duration::from_secs(700)), u16::MAX);
}

#[test]
fn a_full_animation_queue_keeps_the_oldest_pending_duration() {
    let (sender, receiver) = sync_channel(1);
    let mut sink = AnimationSink {
        format: RecordFormat::Apng,
        sender: Some(sender),
        queue_capacity: 1,
        writer: None,
        pending: None,
        pending_at: None,
        dropped: 0,
    };
    let first = Arc::new(RgbaImage::from_pixel(2, 2, image::Rgba([10, 0, 0, 255])));
    let second = Arc::new(RgbaImage::from_pixel(2, 2, image::Rgba([20, 0, 0, 255])));
    let third = Arc::new(RgbaImage::from_pixel(2, 2, image::Rgba([30, 0, 0, 255])));

    assert!(sink.push(FrameData::Sdr(first), Duration::ZERO).unwrap());
    assert!(
        sink.push(FrameData::Sdr(second.clone()), Duration::from_millis(100))
            .unwrap()
    );
    assert!(
        !sink
            .push(FrameData::Sdr(third), Duration::from_millis(200))
            .unwrap()
    );
    assert_eq!(sink.dropped, 1);
    assert_eq!(sink.pending_at, Some(Duration::from_millis(100)));
    assert!(Arc::ptr_eq(sink.pending.as_ref().unwrap(), &second));
    let queued = receiver.try_recv().unwrap();
    assert_eq!(queued.duration, Duration::from_millis(100));
    let finish = thread::spawn(move || Box::new(sink).finish(Duration::from_millis(500)));
    let held = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(held.duration, Duration::from_millis(400));
    finish.join().unwrap().unwrap();
}

/// The sink must flush through its writer thread; hanging here is the same
/// class of freeze users hit when SnapIt awaits `Recorder::stop`.
#[test]
fn encode_finishes_without_blocking_forever() {
    let dir = temp_dir("gif");
    let output = dir.join("out.gif");

    let options = RecordOptions::default()
        .with_quality(80)
        .with_max_width(Some(32));
    let mut sink =
        AnimationSink::new(&output, &options, RecordFormat::Gif, 4, None, (0, 0)).unwrap();

    let mut frame = RgbaImage::from_pixel(64, 48, image::Rgba([10, 20, 30, 255]));
    for x in 0..frame.width() {
        for y in 0..frame.height() {
            frame.put_pixel(x, y, image::Rgba([(x % 32) as u8, (y % 48) as u8, 30, 255]));
        }
    }
    for i in 0..8u64 {
        sink.push(sdr(frame.clone()), Duration::from_secs_f64(i as f64 * 0.1))
            .unwrap();
    }

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = Box::new(sink).finish(Duration::from_secs_f64(0.8));
        let _ = tx.send(result);
    });

    let result = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("GIF encode blocked for more than 10s");
    result.expect("GIF encode failed");
    assert!(
        output.metadata().map(|m| m.len() > 0).unwrap_or(false),
        "expected a non-empty GIF at {}",
        output.display()
    );
    assert_eq!(decode_frame_count(&output), 8, "the GIF lost frames");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scene change retrains the shared palette; every frame must still carry
/// a readable local palette so decoders can reconstruct it.
#[test]
fn a_palette_refresh_keeps_the_gif_decodable() {
    let dir = temp_dir("gif-refresh");
    let output = dir.join("out.gif");
    let quality = 80;
    let max_width = Some(32);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output)
        .unwrap();
    let (sender, receiver) = sync_channel(24);
    let writer = thread::Builder::new()
        .name("snapit-test-gif-writer".into())
        .spawn(move || encode_gif(receiver, file, quality, max_width, false, None, (0, 0)))
        .unwrap();
    for i in 0..24u64 {
        let color = if i < 10 { 12 } else { 240 };
        sender
            .send(PendingFrame {
                image: Arc::new(RgbaImage::from_pixel(
                    64,
                    48,
                    image::Rgba([color, color, color, 255]),
                )),
                duration: Duration::from_millis(100),
            })
            .unwrap();
    }
    drop(sender);
    writer.join().unwrap().unwrap();
    assert_eq!(decode_frame_count(&output), 24, "the GIF lost frames");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dirty_rect_covers_only_the_changed_pixels() {
    let before = RgbaImage::from_pixel(32, 20, image::Rgba([5, 5, 5, 255]));
    assert!(dirty_rect(&before, &before).is_none());
    let mut after = before.clone();
    after.put_pixel(3, 4, image::Rgba([200, 0, 0, 255]));
    after.put_pixel(9, 12, image::Rgba([200, 0, 0, 255]));
    let rect = dirty_rect(&before, &after).expect("two pixels changed");
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (3, 4, 7, 9));
}

/// Partial frames must compose back into the full screen: a decoder keeps
/// untouched pixels from the previous frame, so the GIF has to stay correct
/// after both a small change and a completely static frame.
#[test]
fn partial_frames_decode_to_the_full_screen() {
    let dir = temp_dir("gif-partial");
    let output = dir.join("out.gif");
    let options = RecordOptions::default().with_quality(80);
    let mut sink =
        AnimationSink::new(&output, &options, RecordFormat::Gif, 4, None, (0, 0)).unwrap();
    let base = RgbaImage::from_pixel(64, 48, image::Rgba([250, 225, 224, 255]));
    let mut lit = base.clone();
    for y in 10..20 {
        for x in 20..30 {
            lit.put_pixel(x, y, image::Rgba([238, 155, 44, 255]));
        }
    }
    sink.push(sdr(base), Duration::ZERO).unwrap();
    sink.push(sdr(lit.clone()), Duration::from_millis(100))
        .unwrap();
    sink.push(sdr(lit), Duration::from_millis(200)).unwrap();
    Box::new(sink).finish(Duration::from_millis(300)).unwrap();

    let file = File::open(&output).unwrap();
    let mut decode = gif::DecodeOptions::new();
    decode.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = decode.read_info(file).unwrap();
    let mut canvas = RgbaImage::new(decoder.width() as u32, decoder.height() as u32);
    let mut frames = Vec::new();
    while let Some(frame) = decoder.read_next_frame().unwrap() {
        for y in 0..frame.height as usize {
            for x in 0..frame.width as usize {
                let at = (y * frame.width as usize + x) * 4;
                canvas.put_pixel(
                    frame.left as u32 + x as u32,
                    frame.top as u32 + y as u32,
                    image::Rgba([
                        frame.buffer[at],
                        frame.buffer[at + 1],
                        frame.buffer[at + 2],
                        frame.buffer[at + 3],
                    ]),
                );
            }
        }
        frames.push(canvas.clone());
    }
    assert_eq!(frames.len(), 3, "a static frame must still be written");
    assert_eq!(frames[1].get_pixel(25, 15).0, [238, 155, 44, 255]);
    assert_eq!(
        frames[1].get_pixel(5, 5),
        frames[0].get_pixel(5, 5),
        "pixels outside the rectangle stay from the previous frame"
    );
    assert_eq!(
        frames[1].as_raw(),
        frames[2].as_raw(),
        "a static frame must not change the picture"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn decode_frame_count(path: &Path) -> usize {
    let file = File::open(path).expect("cannot reopen the GIF");
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options.read_info(file).expect("the GIF cannot be decoded");
    let mut count = 0;
    while let Some(frame) = decoder.read_next_frame().expect("bad GIF frame") {
        assert_eq!(
            frame.buffer.len(),
            frame.width as usize * frame.height as usize * 4,
            "a frame decoded to the wrong pixel count"
        );
        count += 1;
    }
    count
}

