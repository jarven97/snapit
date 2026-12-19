use std::{
    borrow::Cow,
    fs::File,
    io::{BufWriter, Write},
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gif::Repeat;
use snapit_capture::{RasterLayer, RgbaImage};
pub(crate) use snapit_codec::gif_encode::{
    DirtyRect, GIF_PARTIAL_MAX_PERCENT, GIF_REFRESH_COOLDOWN, PaletteMap, dirty_rect, fit_u16,
    write_indexed_frame_to,
};
#[cfg(test)]
pub(crate) use snapit_codec::gif_encode::{
    GIF_ERROR_SAMPLES, GIF_LUT_SIZE, GIF_REFRESH_BAD_PIXEL_ERROR, GIF_REFRESH_BAD_PIXEL_PERCENT,
    GIF_REFRESH_ERROR, duration_to_ticks, quality_to_samples, spatial_sample,
    spatial_sample_regions,
};
use snapit_codec::scale;

use crate::{PendingFrame, ms, pointer};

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
    let anchored = loop {
        match receiver.recv() {
            Ok(pending) => {
                let scratch = Instant::now();
                let scaled = scale::prepare(&pending.image, max_width);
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
    for pending in receiver.iter() {
        let scratch = Instant::now();
        let scaled = scale::prepare(&pending.image, max_width);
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
            None
        } else {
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

pub(crate) fn write_indexed_frame(
    encoder: &mut gif::Encoder<&mut BufWriter<File>>,
    pending: &PendingFrame,
    scaled: &RgbaImage,
    width: u16,
    height: u16,
    map: &mut PaletteMap,
    region: Option<DirtyRect>,
) -> Result<()> {
    write_indexed_frame_to(encoder, pending.duration, scaled, width, height, map, region)
}
