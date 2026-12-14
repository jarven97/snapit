use std::{
    borrow::Cow,
    fs::File,
    io::{BufWriter, Write as _},
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use color_quant::NeuQuant;
use gif::Repeat;
use snapit_capture::{PixelRect, RasterLayer, RgbaImage};

use crate::{PendingFrame, ms, pointer, video};

/// Bits per channel in the GIF colour lookup table. 7 bits keeps the table at
/// 2 MiB and limits the lookup approximation to one level per channel.
pub(crate) const GIF_LUT_BITS: usize = 7;
pub(crate) const GIF_LUT_BINS: usize = 1 << GIF_LUT_BITS;
pub(crate) const GIF_LUT_SHIFT: usize = 8 - GIF_LUT_BITS;
pub(crate) const GIF_LUT_SIZE: usize = GIF_LUT_BINS * GIF_LUT_BINS * GIF_LUT_BINS;
/// A 4×4 ordered matrix adds ±4 levels before lookup, breaking up gradients
/// without the full-frame error diffusion and its extra buffers.
pub(crate) const GIF_DITHER: [[i32; 4]; 4] = [
    [-4, 4, -2, 2],
    [2, -2, 3, -3],
    [-3, 3, -4, 4],
    [4, -4, 1, -1],
];
/// Pixels sampled to decide whether the current palette still fits the scene.
pub(crate) const GIF_ERROR_SAMPLES: usize = 4_096;
/// Average squared RGB error that triggers a new palette.
pub(crate) const GIF_REFRESH_ERROR: u64 = 900;
/// A small but colourful object must not be hidden by a large neutral background.
pub(crate) const GIF_REFRESH_BAD_PIXEL_PERCENT: usize = 1;
pub(crate) const GIF_REFRESH_BAD_PIXEL_ERROR: u64 = 2_500;
/// Never retrain more often than this many frames, even on noisy content.
pub(crate) const GIF_REFRESH_COOLDOWN: usize = 12;
/// Only encode a sub-rectangle when the changed area is below this share of the
/// frame; a nearly full redraw is cheaper as one full frame.
pub(crate) const GIF_PARTIAL_MAX_PERCENT: u64 = 70;

/// A NeuQuant palette plus a lazily filled 7-bit RGB lookup table. Building all
/// 2,097,152 entries up front is expensive because each one runs a nearest-colour
/// search, while a screen recording visits only a small fraction of the RGB
/// cube: resolve a bin the first time a frame actually contains it, then every
/// later pixel is one array read.
pub(crate) struct PaletteMap {
    pub(crate) palette: Vec<u8>,
    pub(crate) lut: Vec<u8>,
    pub(crate) resolved: Vec<u64>,
    pub(crate) reserved: Vec<u8>,
}

fn squared_rgb_distance(a: &[u8], b: &[u8]) -> u64 {
    a.iter()
        .zip(b)
        .take(3)
        .map(|(left, right)| {
            let delta = i32::from(*left) - i32::from(*right);
            (delta * delta) as u64
        })
        .sum()
}

fn nearest_palette_index(palette: &[u8], rgb: &[u8; 3]) -> u8 {
    palette
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .min_by_key(|(_, entry)| squared_rgb_distance(entry.as_slice(), rgb))
        .map(|(index, _)| index as u8)
        .expect("NeuQuant always returns 256 colors")
}

impl PaletteMap {
    /// Train on a sparse spatial sample of one frame. Screen captures are fully
    /// opaque, so alpha is ignored: GIF only has a 1-bit transparency mask.
    #[cfg(test)]
    pub(crate) fn train(frame: &RgbaImage, quality: u8) -> Self {
        Self::train_with_regions(frame, quality, &[])
    }

    pub(crate) fn train_with_regions(frame: &RgbaImage, quality: u8, regions: &[PixelRect]) -> Self {
        let samples = quality_to_samples(quality);
        let mut rgba = spatial_sample(frame, samples);
        rgba.extend(spatial_sample_regions(frame, regions, samples));
        let samplefac = quality_to_samplefac(quality);
        let quant = NeuQuant::new(samplefac, 256, &rgba);
        let palette = quant.color_map_rgb();
        Self {
            palette,
            lut: vec![0u8; GIF_LUT_SIZE],
            resolved: vec![0u64; GIF_LUT_SIZE / 64],
            reserved: Vec::new(),
        }
    }

    pub(crate) fn reserve_color(&mut self, color: [u8; 3]) {
        let entries = self.palette.as_chunks::<3>().0;
        if let Some(index) = entries.iter().position(|entry| entry == &color) {
            if !self.reserved.contains(&(index as u8)) {
                self.reserved.push(index as u8);
            }
            return;
        }
        // Sacrifice the most redundant unreserved entry (the one closest to
        // another palette entry) instead of overwriting the nearest colour to
        // `color`, so distinct scene colours such as pure white are preserved.
        let index = entries
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.reserved.contains(&(*index as u8)))
            .min_by_key(|(index, entry)| {
                entries
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| other != index)
                    .map(|(_, other)| squared_rgb_distance(entry.as_slice(), other.as_slice()))
                    .min()
                    .unwrap_or(u64::MAX)
            })
            .map(|(index, _)| index)
            .expect("NeuQuant always returns 256 colors");
        self.palette[index * 3..index * 3 + 3].copy_from_slice(&color);
        self.reserved.push(index as u8);
        self.resolved.fill(0);
    }

    pub(crate) fn index(&mut self, pixel: &[u8]) -> u8 {
        self.index_rgb(pixel[0], pixel[1], pixel[2])
    }

    #[cfg(test)]
    pub(crate) fn index_at(&mut self, pixel: &[u8], x: u32, y: u32) -> u8 {
        let offset = GIF_DITHER[y as usize % 4][x as usize % 4];
        self.index_rgb(
            (i32::from(pixel[0]) + offset).clamp(0, 255) as u8,
            (i32::from(pixel[1]) + offset).clamp(0, 255) as u8,
            (i32::from(pixel[2]) + offset).clamp(0, 255) as u8,
        )
    }

    #[inline]
    pub(crate) fn index_rgb(&mut self, red: u8, green: u8, blue: u8) -> u8 {
        let r = (red as usize) >> GIF_LUT_SHIFT;
        let g = (green as usize) >> GIF_LUT_SHIFT;
        let b = (blue as usize) >> GIF_LUT_SHIFT;
        let bin = (r << (2 * GIF_LUT_BITS)) | (g << GIF_LUT_BITS) | b;
        let word = bin >> 6;
        let mask = 1u64 << (bin & 63);
        if (self.resolved[word] & mask) == 0 {
            let step = 1 << GIF_LUT_SHIFT;
            let center = [
                (r * step + step / 2) as u8,
                (g * step + step / 2) as u8,
                (b * step + step / 2) as u8,
            ];
            self.lut[bin] = nearest_palette_index(&self.palette, &center);
            self.resolved[word] |= mask;
        }
        self.lut[bin]
    }

    pub(crate) fn indices(&mut self, frame: &RgbaImage) -> Vec<u8> {
        let (width, height) = frame.dimensions();
        self.indices_rect(
            frame,
            DirtyRect {
                x: 0,
                y: 0,
                width,
                height,
            },
        )
    }

    pub(crate) fn indices_rect(&mut self, frame: &RgbaImage, rect: DirtyRect) -> Vec<u8> {
        let width = frame.width() as usize;
        let raw = frame.as_raw();
        let mut out = Vec::with_capacity(rect.width as usize * rect.height as usize);
        let x0 = rect.x as usize;
        for y in rect.y..rect.y + rect.height {
            let dither_row = GIF_DITHER[(y as usize) & 3];
            let start = (y as usize * width + x0) * 4;
            let (pixels, _) = raw[start..start + rect.width as usize * 4].as_chunks::<4>();
            let mut x_phase = x0 & 3;
            for pixel in pixels {
                let offset = dither_row[x_phase];
                out.push(self.index_rgb(
                    (i32::from(pixel[0]) + offset).clamp(0, 255) as u8,
                    (i32::from(pixel[1]) + offset).clamp(0, 255) as u8,
                    (i32::from(pixel[2]) + offset).clamp(0, 255) as u8,
                ));
                x_phase = (x_phase + 1) & 3;
            }
        }
        out
    }

    /// Average squared RGB error over a small sample. A scene change makes the
    /// old palette a poor fit long before it becomes visible as banding. A small
    /// share of very bad pixels also triggers a refresh so a colourful object is
    /// not hidden by a large neutral background.
    pub(crate) fn needs_refresh(&mut self, frame: &RgbaImage) -> bool {
        let rgba = spatial_sample(frame, GIF_ERROR_SAMPLES);
        let mut total = 0u64;
        let mut bad = 0usize;
        for pixel in rgba.as_chunks::<4>().0 {
            let at = self.index(pixel) as usize * 3;
            let color = &self.palette[at..at + 3];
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
        let pixels = (rgba.len() / 4).max(1);
        total / pixels as u64 > GIF_REFRESH_ERROR
            || bad * 100 >= pixels * GIF_REFRESH_BAD_PIXEL_PERCENT
    }
}

/// Rectangle of a frame that must be redrawn. GIF's `Keep` disposal keeps every
/// pixel outside it from the previous frame, so LZW only has to encode this.
#[derive(Clone, Copy)]
pub(crate) struct DirtyRect {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl DirtyRect {
    pub(crate) fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// Bounding box of the pixels that changed since the last written frame. One
/// linear pass with no allocation; a static screen costs a comparison, not an
/// encode.
pub(crate) fn dirty_rect(previous: &RgbaImage, current: &RgbaImage) -> Option<DirtyRect> {
    let (width, height) = current.dimensions();
    if previous.dimensions() != (width, height) {
        return Some(DirtyRect {
            x: 0,
            y: 0,
            width,
            height,
        });
    }
    let row_bytes = width as usize * 4;
    let before = previous.as_raw();
    let after = current.as_raw();
    let row_changed = |y: usize| {
        let start = y * row_bytes;
        before[start..start + row_bytes] != after[start..start + row_bytes]
    };
    let first_y = (0..height as usize).find(|&y| row_changed(y))?;
    let last_y = (first_y + 1..height as usize)
        .rev()
        .find(|&y| row_changed(y))
        .unwrap_or(first_y);
    let mut min_x = usize::MAX;
    let mut max_x = 0;
    for y in first_y..=last_y {
        let start = y * row_bytes;
        let Some((min, max)) = changed_span(
            &before[start..start + row_bytes],
            &after[start..start + row_bytes],
        ) else {
            continue;
        };
        min_x = min_x.min(min);
        max_x = max_x.max(max);
    }
    Some(DirtyRect {
        x: min_x as u32,
        y: first_y as u32,
        width: (max_x - min_x + 1) as u32,
        height: (last_y - first_y + 1) as u32,
    })
}

pub(crate) fn changed_span(before: &[u8], after: &[u8]) -> Option<(usize, usize)> {
    let pixels = before.len() / 4;
    if pixels == 0 {
        return None;
    }
    // Skip identical 8-pixel (32-byte) blocks from both edges before refining
    // to the exact pixel, accelerating sparse UI updates.
    let (b_blocks, _) = before.as_chunks::<32>();
    let (a_blocks, _) = after.as_chunks::<32>();
    let first_block = b_blocks
        .iter()
        .zip(a_blocks)
        .position(|(lhs, rhs)| lhs != rhs);
    let start_px = match first_block {
        Some(block) => block * 8,
        None => b_blocks.len() * 8,
    };
    let different = |x: usize| before[x * 4..x * 4 + 4] != after[x * 4..x * 4 + 4];
    let min = (start_px..pixels).find(|&x| different(x))?;
    let end_px = if before[b_blocks.len() * 32..] != after[a_blocks.len() * 32..] {
        pixels
    } else if let Some(last_block) = b_blocks
        .iter()
        .zip(a_blocks)
        .rposition(|(lhs, rhs)| lhs != rhs)
    {
        ((last_block + 1) * 8).min(pixels)
    } else {
        min + 1
    };
    let max = (min + 1..end_px)
        .rev()
        .find(|&x| different(x))
        .unwrap_or(min);
    Some((min, max))
}

/// Pick at most `target` RGBA pixels on a square grid so the sample covers the
/// whole frame instead of just its first rows.
pub(crate) fn spatial_sample(frame: &RgbaImage, target: usize) -> Vec<u8> {
    let (width, height) = frame.dimensions();
    let pixels = width as usize * height as usize;
    let step = ((pixels as f64 / target.max(1) as f64).sqrt().ceil() as usize).max(1);
    let mut sample = Vec::with_capacity(target.min(pixels).max(1) * 4);
    let raw = frame.as_raw();
    for y in (0..height as usize).step_by(step) {
        for x in (0..width as usize).step_by(step) {
            let at = (y * width as usize + x) * 4;
            sample.extend_from_slice(&raw[at..at + 4]);
        }
    }
    sample
}

pub(crate) fn spatial_sample_regions(frame: &RgbaImage, regions: &[PixelRect], target: usize) -> Vec<u8> {
    if regions.is_empty() {
        return Vec::new();
    }
    let (width, height) = frame.dimensions();
    let raw = frame.as_raw();
    let per_tile = target.max(1).div_ceil(regions.len());
    let mut sample = Vec::with_capacity(target.clamp(1, 65_536) * 4);
    for region in regions {
        let right = region.right().min(width);
        let bottom = region.bottom().min(height);
        if region.x >= right || region.y >= bottom {
            continue;
        }
        let area = (right - region.x) as usize * (bottom - region.y) as usize;
        let step = (area as f64 / per_tile as f64).sqrt().ceil() as usize;
        let step = step.max(1);
        let mut taken = 0;
        for y in (region.y..bottom).step_by(step) {
            for x in (region.x..right).step_by(step) {
                let at = (y as usize * width as usize + x as usize) * 4;
                sample.extend_from_slice(&raw[at..at + 4]);
                taken += 1;
                if taken == per_tile {
                    break;
                }
            }
            if taken == per_tile {
                break;
            }
        }
    }
    sample
}

/// Quantize and append frames to the file until the channel closes.
pub(crate) fn encode_gif(
    receiver: Receiver<PendingFrame>,
    file: File,
    quality: u8,
    max_width: Option<u32>,
    click_effects: bool,
    watermark: Option<Arc<RasterLayer>>,
    source_dimensions: (u32, u32),
) -> Result<()> {
    let mut writer = BufWriter::new(file);
    let (mut t_prepare, mut t_diff, mut t_error, mut t_train, mut t_write) = (
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
    );
    let mut retrains = 0usize;
    let mut encoded = 0usize;
    // The encoder's screen size is fixed at creation, so anchor it on the
    // first frame that is encodable. A stream that yields none leaves the
    // file empty rather than corrupt.
    let anchored = loop {
        match receiver.recv() {
            Ok(pending) => {
                let scratch = Instant::now();
                let scaled = video::prepare(&pending.image, max_width);
                t_prepare += scratch.elapsed();
                if let Some((width, height)) = fit_u16(&scaled) {
                    let first_scaled = match scaled {
                        Cow::Borrowed(_) => pending.image.clone(),
                        Cow::Owned(image) => Arc::new(image),
                    };
                    break Some((pending, first_scaled, width, height));
                }
            }
            Err(_) => break None,
        }
    };
    let Some((first, first_scaled, width, height)) = anchored else {
        writer.flush().context("failed to flush the GIF file")?;
        return Ok(());
    };
    let mut encoder = gif::Encoder::new(&mut writer, width, height, &[])
        .context("failed to create GIF encoder")?;
    encoder
        .write_extension(gif::ExtensionData::Repetitions(Repeat::Infinite))
        .context("failed to set GIF looping")?;
    let mut palette = {
        let scratch = Instant::now();
        let regions = watermark
            .as_ref()
            .map(|layer| {
                layer.scaled_sample_regions(
                    source_dimensions.0,
                    source_dimensions.1,
                    first_scaled.width(),
                    first_scaled.height(),
                )
            })
            .unwrap_or_default();
        let palette = PaletteMap::train_with_regions(&first_scaled, quality, &regions);
        t_train += scratch.elapsed();
        palette
    };
    if click_effects {
        for color in pointer::CLICK_PALETTE {
            palette.reserve_color(color);
        }
    }
    let mut since_train = 0usize;
    {
        let scratch = Instant::now();
        write_indexed_frame(
            &mut encoder,
            &first,
            &first_scaled,
            width,
            height,
            &mut palette,
            None,
        )?;
        t_write += scratch.elapsed();
        encoded += 1;
    }
    let mut previous = first_scaled;
    let full_area = width as u64 * height as u64;
    // Frames whose size drifted (a display change) do not fit the fixed screen
    // and are skipped rather than corrupting the container.
    for pending in receiver.iter() {
        let scratch = Instant::now();
        let scaled = video::prepare(&pending.image, max_width);
        t_prepare += scratch.elapsed();
        let Some((frame_width, frame_height)) = fit_u16(&scaled) else {
            continue;
        };
        if (frame_width, frame_height) != (width, height) {
            continue;
        }
        let scratch = Instant::now();
        let retrain = since_train >= GIF_REFRESH_COOLDOWN && palette.needs_refresh(&scaled);
        t_error += scratch.elapsed();
        if retrain {
            let scratch = Instant::now();
            let regions = watermark
                .as_ref()
                .map(|layer| {
                    layer.scaled_sample_regions(
                        source_dimensions.0,
                        source_dimensions.1,
                        scaled.width(),
                        scaled.height(),
                    )
                })
                .unwrap_or_default();
            palette = PaletteMap::train_with_regions(&scaled, quality, &regions);
            t_train += scratch.elapsed();
            if click_effects {
                for color in pointer::CLICK_PALETTE {
                    palette.reserve_color(color);
                }
            }
            retrains += 1;
            since_train = 0;
        } else {
            since_train += 1;
        }
        let region = if retrain {
            // A new palette changes what every index means, so pixels outside
            // the changed rectangle can no longer be left as they were.
            None
        } else {
            // Even a completely static frame needs a frame of its own to keep
            // its delay and the frame count; one pixel is enough with Keep.
            let scratch = Instant::now();
            let changed = dirty_rect(&previous, &scaled).unwrap_or(DirtyRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            });
            t_diff += scratch.elapsed();
            (changed.area() * 100 < full_area * GIF_PARTIAL_MAX_PERCENT).then_some(changed)
        };
        let scratch = Instant::now();
        write_indexed_frame(
            &mut encoder,
            &pending,
            &scaled,
            width,
            height,
            &mut palette,
            region,
        )?;
        t_write += scratch.elapsed();
        encoded += 1;
        previous = match scaled {
            Cow::Borrowed(_) => pending.image,
            Cow::Owned(image) => Arc::new(image),
        };
    }
    drop(encoder);
    writer.flush().context("failed to flush the GIF file")?;
    log::info!(
        target: "timing",
        "gif writer: {encoded} frames, prepare {:.1} ms, diff {:.1} ms, palette error {:.1} ms, train {:.1} ms ({retrains} refreshes), encode {:.1} ms",
        ms(t_prepare),
        ms(t_diff),
        ms(t_error),
        ms(t_train),
        ms(t_write)
    );
    Ok(())
}

/// Map a frame (or just its changed rectangle) through the shared palette and
/// append it to the container. Every frame carries its own local palette so a
/// decoder can reconstruct it independently.
pub(crate) fn write_indexed_frame(
    encoder: &mut gif::Encoder<&mut BufWriter<File>>,
    pending: &PendingFrame,
    scaled: &RgbaImage,
    width: u16,
    height: u16,
    map: &mut PaletteMap,
    region: Option<DirtyRect>,
) -> Result<()> {
    let (left, top, frame_width, frame_height, indices) = match region {
        Some(rect) => (
            rect.x as u16,
            rect.y as u16,
            rect.width as u16,
            rect.height as u16,
            map.indices_rect(scaled, rect),
        ),
        None => (0, 0, width, height, map.indices(scaled)),
    };
    let mut frame = gif::Frame::from_palette_pixels(
        frame_width,
        frame_height,
        indices,
        map.palette.clone(),
        None,
    );
    frame.left = left;
    frame.top = top;
    frame.dispose = gif::DisposalMethod::Keep;
    frame.delay = duration_to_ticks(pending.duration);
    encoder
        .write_frame(&frame)
        .context("failed to encode GIF frame")
}

/// GIF dimensions are `u16`, so frames larger than 65535 pixels are skipped.
pub(crate) fn fit_u16(image: &RgbaImage) -> Option<(u16, u16)> {
    let (width, height) = image.dimensions();
    (width <= u16::MAX as u32 && height <= u16::MAX as u32).then_some((width as u16, height as u16))
}

/// GIF delays are `u16` ticks of 10 ms. Sub-tick durations round up so a frame
/// is never dropped, and never zero: browsers render a zero delay as fast as
/// the file can be parsed.
pub(crate) fn duration_to_ticks(duration: Duration) -> u16 {
    let ticks = (duration.as_secs_f64() * 100.).round();
    ticks.clamp(1., u16::MAX as f64) as u16
}

/// Map the 1-100 quality setting onto the number of pixels used to train the
/// palette. More samples give a better palette but cost a little more on the
/// (rare) retraining frames.
pub(crate) fn quality_to_samples(quality: u8) -> usize {
    4_096 + quality as usize * 512
}

/// Map the 1-100 quality setting to NeuQuant's `samplefac` (1 = highest fidelity,
/// larger = faster training).
pub(crate) fn quality_to_samplefac(quality: u8) -> i32 {
    match quality {
        90..=u8::MAX => 1,
        75..=89 => 2,
        50..=74 => 4,
        _ => 10,
    }
}

