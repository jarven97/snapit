use std::{
    borrow::Cow,
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    sync::Arc,
};

use anyhow::{Context as _, Result};
use png::{BitDepth, ColorType, Compression, Encoder};
use snapit_capture::RgbaImage;
use snapit_codec::{
    apng::{ApngWriter, write_frame},
    gif_encode::{DirtyRect, dirty_rect},
    scale,
};

use super::PendingFrame;

pub(crate) fn encode(
    receiver: std::sync::mpsc::Receiver<PendingFrame>,
    file: File,
    max_width: Option<u32>,
) -> Result<()> {
    let started = std::time::Instant::now();
    let mut raw_writer = ApngWriter::new(BufWriter::new(file));
    let mut pending = receiver.into_iter();
    let first = loop {
        match pending.next() {
            Some(frame) => {
                if let Some(scaled) = prepared(&frame.image, max_width) {
                    break (frame, scaled);
                }
            }
            None => {
                raw_writer.flush().context("failed to flush APNG file")?;
                return Ok(());
            }
        }
    };
    let (first, first_image) = first;
    let (width, height) = first_image.dimensions();
    let mut encoder = Encoder::new(&mut raw_writer, width, height);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_color(ColorType::Rgba);
    encoder.set_compression(Compression::Fast);
    // The total is unknown while streaming; patch acTL after the final frame.
    encoder
        .set_animated(u32::MAX, 0)
        .context("failed to enable APNG animation")?;
    encoder.validate_sequence(false);
    encoder
        .set_sep_def_img(false)
        .context("failed to configure the APNG default image")?;
    let mut writer = encoder
        .write_header()
        .context("failed to write the APNG header")?;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    write_frame(&mut writer, &first_image, None, first.duration, &mut pixels)?;
    let mut previous = first_image;
    let mut encoded = 1u32;
    let mut diff_time = std::time::Duration::ZERO;
    let mut write_time = std::time::Duration::ZERO;

    for frame in pending {
        let Some(image) = prepared(&frame.image, max_width) else {
            continue;
        };
        if image.dimensions() != (width, height) {
            continue;
        }
        let tick = std::time::Instant::now();
        let changed = dirty_rect(&previous, &image).unwrap_or(DirtyRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        });
        diff_time += tick.elapsed();
        let tick = std::time::Instant::now();
        write_frame(
            &mut writer,
            &image,
            Some(changed),
            frame.duration,
            &mut pixels,
        )?;
        write_time += tick.elapsed();
        encoded += 1;
        previous = image;
    }

    writer
        .finish()
        .context("failed to finish the APNG container")?;
    raw_writer.patch_frame_count(encoded)?;
    log::info!(
        target: "timing",
        "apng writer: {encoded} frames, diff {:.1} ms, encode {:.1} ms, total {:.1} ms",
        super::ms(diff_time),
        super::ms(write_time),
        super::ms(started.elapsed())
    );
    Ok(())
}

fn prepared(image: &Arc<RgbaImage>, max_width: Option<u32>) -> Option<Arc<RgbaImage>> {
    match scale::prepare(image, max_width) {
        Cow::Borrowed(_) => Some(Arc::clone(image)),
        Cow::Owned(image) => Some(Arc::new(image)),
    }
}

pub(crate) fn create(output: &std::path::Path) -> Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .with_context(|| format!("failed to create {}", output.display()))
}

#[cfg(test)]
mod tests {
    use super::super::{FrameData, FrameSink, RecordFormat};
    use super::*;
    use png::{Decoder, Transformations};
    use std::io::BufReader;

    #[test]
    fn moving_dirty_rects_do_not_reuse_previous_offsets() {
        let path = std::env::temp_dir().join(format!(
            "snapit-apng-moving-rect-{}.png",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut sink = super::super::AnimationSink::new(
            &path,
            &super::super::RecordOptions::default(),
            RecordFormat::Apng,
            4 * 3 * 4,
            None,
            (0, 0),
        )
        .unwrap();
        let black = image::Rgba([0, 0, 0, 255]);
        let white = image::Rgba([255, 255, 255, 255]);
        for (index, pixels) in [
            [black, black, black, black],
            [black, black, black, white],
            [white, black, black, black],
        ]
        .into_iter()
        .enumerate()
        {
            let image = RgbaImage::from_fn(4, 1, |x, _| pixels[x as usize]);
            sink.push(
                FrameData::Sdr(Arc::new(image)),
                std::time::Duration::from_millis(index as u64 * 100),
            )
            .unwrap();
        }
        Box::new(sink)
            .finish(std::time::Duration::from_millis(300))
            .unwrap();

        let file = File::open(&path).unwrap();
        let mut decoder = Decoder::new(BufReader::new(file));
        decoder.set_transformations(Transformations::IDENTITY);
        let mut reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().animation_control.unwrap().num_frames, 3);
        let first = *reader.info().frame_control.as_ref().unwrap();
        assert_eq!(first.width, 4);
        for _ in 0..first.height {
            reader.next_row().unwrap().unwrap();
        }
        for expected in [(3, 1), (0, 4)] {
            let control = *reader.next_frame_info().unwrap();
            assert_eq!((control.x_offset, control.width), expected);
            for _ in 0..control.height {
                reader.next_row().unwrap().unwrap();
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn writes_lossless_partial_animation_frames() {
        let path = std::env::temp_dir().join(format!(
            "snapit-apng-test-{}.png",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut sink = super::super::AnimationSink::new(
            &path,
            &super::super::RecordOptions::default(),
            RecordFormat::Apng,
            4 * 3 * 4,
            None,
            (0, 0),
        )
        .unwrap();
        for (index, color) in [
            image::Rgba([10, 20, 30, 255]),
            image::Rgba([10, 20, 30, 255]),
            image::Rgba([200, 100, 50, 255]),
        ]
        .into_iter()
        .enumerate()
        {
            sink.push(
                FrameData::Sdr(Arc::new(RgbaImage::from_pixel(4, 3, color))),
                std::time::Duration::from_millis(index as u64 * 100),
            )
            .unwrap();
        }
        Box::new(sink)
            .finish(std::time::Duration::from_millis(300))
            .unwrap();

        let file = File::open(&path).unwrap();
        let mut decoder = Decoder::new(BufReader::new(file));
        decoder.set_transformations(Transformations::IDENTITY);
        let mut reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().animation_control.unwrap().num_frames, 3);
        assert_eq!(reader.info().animation_control.unwrap().num_plays, 0);
        for (expected, (width, height, color)) in [
            (4, 3, image::Rgba([10, 20, 30, 255])),
            (1, 1, image::Rgba([10, 20, 30, 255])),
            (4, 3, image::Rgba([200, 100, 50, 255])),
        ]
        .into_iter()
        .enumerate()
        {
            let control = if expected == 0 {
                *reader.info().frame_control.as_ref().unwrap()
            } else {
                *reader.next_frame_info().unwrap()
            };
            assert_eq!((control.width, control.height), (width, height));
            assert_eq!(control.delay_num, 100);
            assert_eq!(control.delay_den, 1_000);
            let mut row = vec![0; reader.output_line_size(control.width).unwrap()];
            for pixel in row.as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&color.0);
            }
            for _ in 0..control.height {
                let pixels = reader.next_row().unwrap().unwrap();
                assert_eq!(pixels.data(), row.as_slice());
            }
        }
        std::fs::remove_file(path).unwrap();
    }
}
