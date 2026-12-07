
use super::*;
use crate::gif_encode::*;
use std::{borrow::Cow, fs::File};
use snapit_capture::{PixelRect, RasterTile};
use std::sync::mpsc;

fn red_watermark() -> Arc<RasterLayer> {
    Arc::new(RasterLayer {
        tiles: vec![RasterTile::from_image(
            PixelRect {
                x: 4,
                y: 4,
                width: 8,
                height: 8,
            },
            Arc::new(RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]))),
        )],
    })
}

#[test]
fn watermark_composition_is_opt_in_and_does_not_mutate_the_shared_source() {
    let source = Arc::new(RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 0, 255])));
    let unchanged = FrameData::Sdr(source.clone()).apply_watermark(None);
    assert!(matches!(unchanged, FrameData::Sdr(ref image) if Arc::ptr_eq(&source, image)));

    let watermark = Arc::new(RasterLayer {
        tiles: vec![RasterTile::from_image(
            PixelRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 128]))),
        )],
    });
    let composed = FrameData::Sdr(source.clone()).apply_watermark(Some(&watermark));
    assert_eq!(source.get_pixel(0, 0).0, [0, 0, 0, 255]);
    assert!(
        matches!(composed, FrameData::Sdr(ref image) if image.get_pixel(0, 0).0 == [128, 0, 0, 255])
    );
}

#[test]
fn animation_first_frames_include_the_watermark() {
    for format in [RecordFormat::Gif, RecordFormat::Apng] {
        let dir = temp_dir("watermark-first-frame");
        let output = dir.join(format!("out.{}", format.extension()));
        let options = RecordOptions::default()
            .with_format(format)
            .with_quality(90);
        let watermark = red_watermark();
        let first = sdr(RgbaImage::from_pixel(32, 24, image::Rgba([0, 0, 0, 255])));
        let (sink, thumbnail) =
            open_first_sink(&output, &options, &first, Duration::ZERO, Some(&watermark))
                .unwrap();
        assert_eq!(thumbnail.get_pixel(5, 5).0, [255, 0, 0, 255]);
        Box::new(sink).finish(Duration::from_millis(100)).unwrap();

        let decoded = match format {
            RecordFormat::Gif => {
                let mut options = gif::DecodeOptions::new();
                options.set_color_output(gif::ColorOutput::RGBA);
                let mut decoder = options.read_info(File::open(&output).unwrap()).unwrap();
                let frame = decoder.read_next_frame().unwrap().unwrap();
                RgbaImage::from_raw(
                    u32::from(frame.width),
                    u32::from(frame.height),
                    frame.buffer.to_vec(),
                )
                .unwrap()
            }
            RecordFormat::Apng => image::ImageReader::open(&output)
                .unwrap()
                .decode()
                .unwrap()
                .to_rgba8(),
            RecordFormat::Mp4 => unreachable!(),
        };
        assert_eq!(decoded.get_pixel(5, 5).0, [255, 0, 0, 255]);
        assert!(
            decoded.get_pixel(0, 0).0[..3]
                .iter()
                .all(|value| *value <= 1)
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn gif_palette_training_samples_the_composed_watermark_region() {
    let mut frame = RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 255]));
    let color = [250, 0, 250];
    let region = PixelRect {
        x: 24,
        y: 24,
        width: 16,
        height: 16,
    };
    for y in region.y..region.bottom() {
        for x in region.x..region.right() {
            frame.put_pixel(x, y, image::Rgba([color[0], color[1], color[2], 255]));
        }
    }
    let samples = spatial_sample_regions(&frame, &[region], 64);
    assert_eq!(samples.len(), 64 * 4);
    assert!(
        samples
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| { pixel[..3] == color && pixel[3] == 255 })
    );
    let palette = PaletteMap::train_with_regions(&frame, 90, &[region]);
    assert!(
        palette
            .palette
            .as_chunks::<3>()
            .0
            .iter()
            .any(|entry| entry.as_slice() == color)
    );
}

/// A frame as the capture loop hands it to a sink.
fn sdr(image: RgbaImage) -> FrameData {
    FrameData::Sdr(Arc::new(image))
}

#[test]
fn click_effects_round_trip_through_their_config_names() {
    for effect in ClickEffect::ALL {
        assert_eq!(ClickEffect::parse(effect.config_name()), Some(effect));
    }
    assert_eq!(ClickEffect::parse(" BURST "), Some(ClickEffect::Burst));
    assert_eq!(ClickEffect::parse("sparkle"), Some(ClickEffect::Sparkle));
    assert_eq!(ClickEffect::parse("unknown"), None);
    assert_eq!(RecordOptions::default().click_effect, ClickEffect::Ring);
}

#[test]
fn click_effect_groups_cover_every_style_once() {
    let grouped = ClickEffectGroup::ALL
        .into_iter()
        .flat_map(ClickEffectGroup::effects)
        .copied()
        .collect::<Vec<_>>();
    assert_eq!(grouped.len(), ClickEffect::ALL.len());
    for effect in ClickEffect::ALL {
        assert_eq!(grouped.iter().filter(|item| **item == effect).count(), 1);
        assert!(effect.group().effects().contains(&effect));
    }
}

#[test]
fn click_effects_require_cursor_capture_without_erasing_the_preference() {
    let options = RecordOptions::default().with_cursor(false);
    assert!(options.click_effects);
    assert!(!options.click_effects_enabled());
    assert!(options.clone().with_cursor(true).click_effects_enabled());
    assert!(!options.with_click_effects(false).click_effects_enabled());
}

#[test]
fn formats_round_trip_through_their_config_names() {
    for format in [RecordFormat::Gif, RecordFormat::Apng, RecordFormat::Mp4] {
        assert_eq!(RecordFormat::parse(format.config_name()), Some(format));
    }
    assert_eq!(RecordFormat::parse("png"), Some(RecordFormat::Apng));
    assert_eq!(RecordFormat::Apng.extension(), "png");
    assert_eq!(RecordFormat::Apng.config_name(), "apng");
}

#[test]
fn duplicate_filter_keeps_exact_comparison_as_the_final_authority() {
    let first_image = RgbaImage::from_pixel(128, 128, image::Rgba([10, 20, 30, 255]));
    let first = sdr(first_image.clone());
    let mut changed = first_image.clone();
    changed.put_pixel(7, 9, image::Rgba([200, 30, 10, 255]));
    let changed = sdr(changed);
    assert!(first.likely_same_as(&changed));
    assert!(!first.is_same_as(&changed));

    let mut moved = first_image;
    moved.put_pixel(32, 0, image::Rgba([1, 2, 3, 255]));
    assert!(!first.likely_same_as(&sdr(moved)));
}

#[test]
fn animation_queue_scales_down_at_physical_resolution() {
    assert_eq!(animation_queue_capacity(1), 8);
    assert_eq!(animation_queue_capacity(1920 * 1080 * 4), 8);
    assert_eq!(animation_queue_capacity(5120 * 2880 * 4), 2);
    assert_eq!(animation_queue_capacity(7680 * 4320 * 4), 1);
    assert_eq!(animation_queue_capacity(ANIMATION_QUEUE_BUDGET), 1);
    assert_eq!(animation_queue_capacity(ANIMATION_QUEUE_BUDGET + 1), 1);
}

#[test]
fn animation_queue_rejects_a_frame_larger_than_its_budget() {
    assert!(validate_animation_frame_size(ANIMATION_QUEUE_BUDGET).is_ok());
    let error = validate_animation_frame_size(ANIMATION_QUEUE_BUDGET + 1).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("first animation frame"));
    assert!(message.contains("128 MiB queue budget"));
    assert!(message.contains("not downscaled"));

    let dir = temp_dir("oversized-animation");
    let output = dir.join("out.gif");
    let error = AnimationSink::new(
        &output,
        &RecordOptions::default(),
        RecordFormat::Gif,
        ANIMATION_QUEUE_BUDGET + 1,
        None,
        (1, 1),
    )
    .err()
    .expect("oversized animation frame must be rejected");
    assert!(error.to_string().contains("128 MiB queue budget"));
    assert!(!output.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn animation_queue_rejects_later_frames_that_exceed_its_byte_budget() {
    assert!(validate_animation_queue_frame(ANIMATION_QUEUE_BUDGET / 8, 8).is_ok());
    let error = validate_animation_queue_frame(ANIMATION_QUEUE_BUDGET / 8 + 1, 8).unwrap_err();
    assert!(error.to_string().contains("per-frame limit"));
}

#[test]
fn recording_time_starts_at_the_media_origin_and_subtracts_pauses() {
    let backend_started = Instant::now();
    let warmup = Duration::from_secs(2);
    let media_origin = backend_started + warmup;
    let paused = Duration::from_millis(750);

    assert_eq!(
        recording_elapsed(None, backend_started + warmup, paused),
        Duration::ZERO
    );
    assert_eq!(
        recording_elapsed(Some(media_origin), media_origin, paused),
        Duration::ZERO
    );
    assert_eq!(
        recording_elapsed(
            Some(media_origin),
            media_origin + Duration::from_secs(3),
            paused
        ),
        Duration::from_millis(2250)
    );
    assert_eq!(
        recording_elapsed(Some(media_origin), media_origin - warmup, paused),
        Duration::ZERO
    );
}

#[test]
fn zero_duration_never_expires() {
    assert_eq!(RecordOptions::default().max_duration, Duration::ZERO);
    assert!(!past_duration_limit(Duration::ZERO, Duration::ZERO));
    assert!(!past_duration_limit(
        Duration::from_secs(3600),
        Duration::ZERO
    ));
    assert!(!past_duration_limit(
        Duration::from_secs(29),
        Duration::from_secs(30)
    ));
    assert!(past_duration_limit(
        Duration::from_secs(30),
        Duration::from_secs(30)
    ));
}

#[test]
fn pause_clock_freezes_time_until_resumed() {
    let clock = PauseClock::default();
    assert!(!clock.is_paused());
    assert!(clock.paused_duration().is_zero());
    clock.set_paused(true);
    clock.set_paused(true); // idempotent
    std::thread::sleep(Duration::from_millis(20));
    let during = clock.paused_duration();
    assert!(during >= Duration::from_millis(10));
    clock.set_paused(false);
    clock.set_paused(false); // idempotent
    assert!(!clock.is_paused());
    let frozen = clock.paused_duration();
    assert!(frozen >= during);
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(clock.paused_duration(), frozen);
}

#[test]
fn the_remembered_format_reads_back_from_config_text() {
    for format in [RecordFormat::Gif, RecordFormat::Apng, RecordFormat::Mp4] {
        assert_eq!(RecordFormat::parse(format.extension()), Some(format));
    }
    assert_eq!(RecordFormat::parse(" MP4 "), Some(RecordFormat::Mp4));
    assert_eq!(RecordFormat::parse("webm"), None);
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "snapit-recorder-{tag}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_sink_never_truncates_an_existing_recording() {
    let dir = temp_dir("existing");
    let output = dir.join("out.gif");
    std::fs::write(&output, b"previous recording").unwrap();

    assert!(
        AnimationSink::new(
            &output,
            &RecordOptions::default(),
            RecordFormat::Gif,
            4,
            None,
            (0, 0)
        )
        .is_err()
    );
    assert_eq!(std::fs::read(&output).unwrap(), b"previous recording");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_full_gif_queue_drops_frames_instead_of_blocking_capture() {
    let (sender, receiver) = sync_channel(1);
    let mut sink = AnimationSink {
        format: RecordFormat::Gif,
        sender: Some(sender),
        queue_capacity: 1,
        writer: None,
        pending: None,
        pending_at: None,
        dropped: 0,
    };
    for value in 1..=3 {
        sink.push(
            sdr(RgbaImage::from_pixel(2, 2, image::Rgba([value, 0, 0, 255]))),
            Duration::from_millis(value as u64 * 100),
        )
        .unwrap();
    }

    assert_eq!(sink.dropped, 1);
    assert_eq!(receiver.try_recv().unwrap().image.as_raw()[0], 1);
    assert_eq!(sink.pending_at, Some(Duration::from_millis(200)));
    assert_eq!(sink.pending.unwrap().as_raw()[0], 2);
}

#[test]
fn dropping_a_recorder_signals_capture_to_exit() {
    let dir = temp_dir("drop");
    let stop = Arc::new(AtomicBool::new(false));
    let capture_stop = stop.clone();
    let (exited_tx, exited_rx) = mpsc::channel();
    let capture_thread = thread::Builder::new()
        .name("snapit-test-capture".into())
        .spawn(move || {
            while !capture_stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(1));
            }
            let _ = exited_tx.send(());
            Ok::<_, anyhow::Error>((Duration::ZERO, None))
        })
        .unwrap();
    let recorder = Recorder {
        stop,
        paused: Arc::new(PauseClock::default()),
        frames: Arc::new(AtomicUsize::new(0)),
        started: Instant::now(),
        max_duration: Duration::ZERO,
        output: dir.join("unused.gif"),
        format: RecordFormat::Gif,
        capture_thread: Some(capture_thread),
    };

    drop(recorder);
    exited_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("dropping a recorder left its capture thread running");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn default_options_preserve_physical_frame_pixels() {
    let options = RecordOptions::default();
    assert_eq!(options.max_width, None);
    let image = RgbaImage::new(2560, 1600);
    let prepared = video::prepare(&image, options.max_width);
    assert!(matches!(prepared, Cow::Borrowed(_)));
    assert_eq!(prepared.dimensions(), (2560, 1600));
}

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

/// `Recorder::stop` must return after the duration cap without needing a UI
/// thread. Skipped when Screen Recording permission is missing.
#[test]
fn a_cancelled_start_never_opens_the_capture_backend() {
    let start = RecorderStart::default();
    start.cancel();
    let result = Recorder::start_with_cancel(
        u32::MAX,
        Region::new(0., 0., 1., 1.),
        RecordOptions::default(),
        std::env::temp_dir().join("snapit-cancelled-start.gif"),
        start,
    );
    assert!(result.is_err());
}

#[test]
fn recorder_stop_after_cap_completes() {
    let dir = temp_dir("live");
    let output = dir.join("live.gif");
    let options = RecordOptions::default()
        .with_fps(8)
        .with_max_duration(Duration::from_millis(400))
        .with_max_width(Some(160));
    let summary = match record_to_end(&output, options) {
        Some(summary) => summary,
        None => {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
    };
    assert!(summary.frames >= 1, "expected at least one frame");
    assert_eq!(summary.format, RecordFormat::Gif);
    assert!(
        summary.path.is_file(),
        "missing GIF at {}",
        summary.path.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A paused recording must not advance its clock, and cancel must not
/// leave a container behind. Skipped when Screen Recording is missing.
#[test]
fn pause_freezes_the_clock_and_discard_leaves_no_file() {
    let dir = temp_dir("discard");
    let output = dir.join("cancelled.gif");
    let options = RecordOptions::default()
        .with_fps(8)
        .with_max_duration(Duration::from_millis(400))
        .with_max_width(Some(160));
    let Some(recorder) = (|| {
        let monitor = snapit_capture::monitors()
            .ok()?
            .into_iter()
            .find(|m| m.is_primary)?;
        Recorder::start(
            monitor.id,
            Region::new(0., 0., 160., 120.),
            options,
            &output,
        )
        .ok()
    })() else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };

    recorder.set_paused(true);
    assert!(recorder.is_paused());
    let paused_at = recorder.elapsed();
    thread::sleep(Duration::from_millis(120));
    assert!(
        recorder.elapsed() <= paused_at + Duration::from_millis(30),
        "the effective recording clock kept running while paused"
    );
    recorder.discard().expect("discard failed");
    assert!(
        !output.exists(),
        "a cancelled recording left its file behind"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The MP4 path shares the capture loop with GIF, so this exercises the
/// platform encoder and the container end to end.
#[test]
fn mp4_recording_writes_a_container() {
    let dir = temp_dir("mp4");
    let output = dir.join("live.mp4");
    let options = RecordOptions::default()
        .with_format(RecordFormat::Mp4)
        .with_fps(8)
        .with_max_duration(Duration::from_millis(400))
        .with_max_width(Some(160));
    let Some(summary) = record_to_end(&output, options) else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    assert_eq!(summary.format, RecordFormat::Mp4);
    let bytes = std::fs::read(&summary.path).expect("the MP4 was not written");
    assert!(
        bytes.len() > 1_000,
        "suspiciously small: {} bytes",
        bytes.len()
    );
    assert!(
        bytes.get(4..8) == Some(b"ftyp"),
        "an MP4 starts with its file type box"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Start a capped recording and stop it once frames are flowing. Returns
/// `None` when the machine cannot capture (no permission, no monitor).
fn record_to_end(output: &Path, options: RecordOptions) -> Option<RecordingSummary> {
    let monitors = snapit_capture::monitors().ok()?;
    let monitor = monitors.into_iter().find(|m| m.is_primary)?;
    let recorder =
        Recorder::start(monitor.id, Region::new(0., 0., 160., 120.), options, output).ok()?;

    // The capture thread builds its monitor handle after spawning, so wait
    // for the first frame before stopping; otherwise it exits with none.
    let deadline = Instant::now() + Duration::from_secs(5);
    while recorder.frame_count() == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(recorder.stop());
    });
    let summary = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("Recorder::stop blocked for more than 20s")
        .expect("Recorder::stop failed");
    Some(summary)
}
