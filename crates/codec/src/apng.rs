use std::{
    io::{Cursor, Seek, SeekFrom, Write},
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow};
use png::{BitDepth, ColorType, Compression, DisposeOp, Encoder};
use snapit_core::RgbaImage;

use crate::{
    gif_encode::{DirtyRect, dirty_rect},
    scale,
};

/// Encode frames into an in-memory animated PNG (APNG) byte buffer (cross-platform).
pub fn encode_apng_bytes(
    frames: &[(RgbaImage, Duration)],
    max_width: Option<u32>,
) -> Result<Vec<u8>> {
    let mut raw_writer = ApngWriter::new(Cursor::new(Vec::new()));
    let mut iter = frames.iter();
    let Some((first_image, first_duration)) = iter
        .next()
        .map(|(img, dur)| (scale::prepare(img, max_width).into_owned(), *dur))
    else {
        return Ok(Vec::new());
    };
    let (width, height) = first_image.dimensions();
    let mut encoder = Encoder::new(&mut raw_writer, width, height);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_color(ColorType::Rgba);
    encoder.set_compression(Compression::Fast);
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
    write_frame(&mut writer, &first_image, None, first_duration, &mut pixels)?;
    let mut previous = first_image;
    let mut encoded = 1u32;
    for (frame, duration) in iter {
        let image = scale::prepare(frame, max_width);
        if image.dimensions() != (width, height) {
            continue;
        }
        let changed = dirty_rect(&previous, &image).unwrap_or(DirtyRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        });
        write_frame(&mut writer, &image, Some(changed), *duration, &mut pixels)?;
        encoded += 1;
        previous = image.into_owned();
    }
    writer
        .finish()
        .context("failed to finish the APNG container")?;
    raw_writer.patch_frame_count(encoded)?;
    Ok(raw_writer.into_inner().into_inner())
}

pub fn write_frame<W: Write>(
    writer: &mut png::Writer<W>,
    image: &RgbaImage,
    region: Option<DirtyRect>,
    duration: Duration,
    pixels: &mut Vec<u8>,
) -> Result<()> {
    let (x, y, width, height) = region.map_or((0, 0, image.width(), image.height()), |rect| {
        (rect.x, rect.y, rect.width, rect.height)
    });
    let (numerator, denominator) = delay(duration);
    // Clear retained offsets before png::Writer validates a new frame size.
    writer
        .reset_frame_position()
        .context("failed to reset APNG frame position")?;
    writer
        .set_frame_dimension(width, height)
        .context("failed to set APNG frame dimensions")?;
    writer
        .set_frame_position(x, y)
        .context("failed to set APNG frame position")?;
    writer
        .set_dispose_op(DisposeOp::None)
        .context("failed to set APNG disposal")?;
    writer
        .set_blend_op(png::BlendOp::Source)
        .context("failed to set APNG blending")?;
    writer
        .set_frame_delay(numerator, denominator)
        .context("failed to set APNG frame delay")?;
    let row_bytes = width as usize * 4;
    pixels.clear();
    pixels.reserve(width as usize * height as usize * 4);
    for row in y..y + height {
        let start = row as usize * image.width() as usize * 4 + x as usize * 4;
        pixels.extend_from_slice(&image.as_raw()[start..start + row_bytes]);
    }
    writer
        .write_image_data(&pixels[..])
        .context("failed to write APNG pixels")?;
    Ok(())
}

pub fn delay(duration: Duration) -> (u16, u16) {
    let milliseconds = duration.as_millis().max(1);
    if milliseconds <= u16::MAX as u128 {
        (milliseconds as u16, 1_000)
    } else if milliseconds <= u16::MAX as u128 * 10 {
        ((milliseconds / 10) as u16, 10)
    } else {
        ((milliseconds / 1_000).clamp(1, u16::MAX as u128) as u16, 1)
    }
}

pub struct ApngWriter<W: Write> {
    inner: W,
    written: u64,
    prefix: Vec<u8>,
    animation_control: Option<AnimationControlPatch>,
}

struct AnimationControlPatch {
    frames: u64,
    crc: u64,
}

impl<W: Write> ApngWriter<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            written: 0,
            prefix: Vec::new(),
            animation_control: None,
        }
    }

    pub fn into_inner(self) -> W {
        self.inner
    }

    fn observe(&mut self, bytes: &[u8]) {
        if self.animation_control.is_some() {
            return;
        }
        self.prefix.extend_from_slice(bytes);
        if let Some(at) = self.prefix.windows(4).position(|chunk| chunk == b"acTL") {
            let start = self.written - self.prefix.len() as u64;
            let frames = start + at as u64 + 4;
            self.animation_control = Some(AnimationControlPatch {
                frames,
                crc: frames + 8,
            });
            self.prefix.clear();
        }
    }
}

impl<W: Write> Write for ApngWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let count = self.inner.write(bytes)?;
        self.written += count as u64;
        self.observe(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write + Seek> ApngWriter<W> {
    pub fn patch_frame_count(&mut self, frames: u32) -> Result<()> {
        let offset = self
            .animation_control
            .as_ref()
            .ok_or_else(|| anyhow!("APNG animation control chunk was not written"))?;
        self.inner
            .seek(SeekFrom::Start(offset.frames))
            .context("failed to seek to the APNG frame count")?;
        self.inner
            .write_all(&frames.to_be_bytes())
            .context("failed to patch the APNG frame count")?;
        self.inner
            .seek(SeekFrom::Start(offset.crc))
            .context("failed to seek to the APNG frame count CRC")?;
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(b"acTL");
        hasher.update(&frames.to_be_bytes());
        hasher.update(&0u32.to_be_bytes());
        self.inner
            .write_all(&hasher.finalize().to_be_bytes())
            .context("failed to patch the APNG frame count CRC")?;
        self.inner
            .seek(SeekFrom::End(0))
            .context("failed to restore the APNG write position")?;
        self.inner
            .flush()
            .context("failed to flush the APNG frame count")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use png::{Decoder, Transformations};

    #[test]
    fn frame_count_is_patched_from_the_chunk_type() {
        let mut writer = ApngWriter::new(Cursor::new(Vec::new()));
        writer.write_all(b"\x89PNG\r\n\x1a\nacTLxxxx").unwrap();
        assert_eq!(
            writer.animation_control.as_ref().map(|patch| patch.frames),
            Some(12)
        );
    }

    #[test]
    fn delays_are_nonzero_and_millisecond_precise() {
        assert_eq!(delay(Duration::ZERO), (1, 1_000));
        assert_eq!(delay(Duration::from_millis(83)), (83, 1_000));
    }

    #[test]
    fn in_memory_gif_and_apng_encoders_produce_valid_containers() {
        let frames = vec![
            (
                RgbaImage::from_pixel(16, 12, image::Rgba([20, 40, 80, 255])),
                Duration::from_millis(100),
            ),
            (
                RgbaImage::from_pixel(16, 12, image::Rgba([220, 120, 40, 255])),
                Duration::from_millis(100),
            ),
        ];
        let gif_bytes = crate::encode_gif_bytes(&frames, 80, None).unwrap();
        assert!(gif_bytes.starts_with(b"GIF89a"));

        let apng_bytes = crate::encode_apng_bytes(&frames, None).unwrap();
        assert!(apng_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let mut decoder = Decoder::new(Cursor::new(apng_bytes));
        decoder.set_transformations(Transformations::IDENTITY);
        let reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().animation_control.unwrap().num_frames, 2);
    }
}
