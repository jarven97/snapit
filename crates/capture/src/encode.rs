//! PNG, JPEG, and 16-bit HDR PQ/BT.2020 PNG encoding and atomic saving.

use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

use anyhow::{Context as _, Result};
use image::{ImageEncoder as _, RgbaImage};
use xcap::HdrImage;

use crate::atomic::atomic_write;

/// PNG for the clipboard. The default encoder spends most of its time choosing
/// an adaptive filter per scanline; `Sub` skips that (20 ms -> 3 ms for a
/// 1560x1040 capture) for ~27% more bytes, which is the right trade for a
/// transient pasteboard payload. [`save_png`] keeps the small-file default.
pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut bytes,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )
    .write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgba8,
    )
    .context("failed to encode PNG")?;
    Ok(bytes)
}

pub fn save_png(image: &RgbaImage, path: &Path) -> Result<()> {
    atomic_write(path, |writer| {
        let mut encoder = png::Encoder::new(writer, image.width(), image.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let large = u64::from(image.width()) * u64::from(image.height()) > 4_000_000;
        encoder.set_compression(if large {
            png::Compression::Fast
        } else {
            png::Compression::Balanced
        });
        encoder.set_filter(png::Filter::Sub);
        let mut writer = encoder
            .write_header()
            .context("failed to write PNG header")?;
        writer
            .write_image_data(image.as_raw())
            .context("failed to encode PNG pixels")?;
        writer.finish().context("failed to finish PNG")
    })
    .with_context(|| format!("failed to save {}", path.display()))
}

/// JPEG has no alpha channel, so pixels are flattened to RGB first.
pub fn save_jpeg(image: &RgbaImage, path: &Path, quality: u8) -> Result<()> {
    let mut rgb = Vec::with_capacity(image.as_raw().len() / 4 * 3);
    for &pixel in image.as_raw().as_chunks::<4>().0 {
        rgb.extend_from_slice(&pixel[..3]);
    }
    atomic_write(path, |writer| {
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(writer, quality.clamp(1, 100));
        encoder
            .encode(
                rgb.as_slice(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgb8,
            )
            .context("failed to encode JPEG")
    })
    .with_context(|| format!("failed to save {}", path.display()))
}

/// Lossless RGBA WebP save.
pub fn save_webp(image: &RgbaImage, path: &Path) -> Result<()> {
    atomic_write(path, |writer| {
        image::codecs::webp::WebPEncoder::new_lossless(writer)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .context("failed to encode WebP")
    })
    .with_context(|| format!("failed to save {}", path.display()))
}

/// HDR stills are BT.2020 primaries with the PQ transfer function, written as
/// 16-bit RGB. The cICP chunk carries `(primaries, transfer, matrix, full
/// range)`; PNG has no matrix stage, so it is 0 (identity / RGB).
pub(crate) const HDR_CICP: [u8; 4] = [9, 16, 0, 1];

/// linear sRGB (scRGB primaries) -> linear BT.2020, so PQ-encoded values land
/// in the same wide-gamut container as HDR video.
pub(crate) const BT2020_FROM_SRGB: [[f32; 3]; 3] = [
    [0.627_404, 0.329_282, 0.043_313_6],
    [0.069_097, 0.919_54, 0.011_361_2],
    [0.016_391_6, 0.088_013_2, 0.895_595],
];

pub(crate) const PQ_STEPS: usize = 65536;

/// One HDR PNG encoding shared by clipboard, save and history exports.
pub struct HdrPngCache {
    source: HdrImage,
    encoded: OnceLock<std::result::Result<Arc<Vec<u8>>, String>>,
}

impl HdrPngCache {
    pub fn new(source: &HdrImage) -> Self {
        Self {
            source: source.clone(),
            encoded: OnceLock::new(),
        }
    }

    pub fn get(&self) -> std::result::Result<Arc<Vec<u8>>, String> {
        self.encoded
            .get_or_init(|| {
                encode_png_hdr(&self.source)
                    .map(Arc::new)
                    .map_err(|err| format!("{err:#}"))
            })
            .clone()
    }
}

/// Encode an HDR frame as a 16-bit RGB PNG labelled with cICP.
pub fn encode_png_hdr(hdr: &HdrImage) -> Result<Vec<u8>> {
    let data = pq_bt2020_samples(hdr);
    let mut bytes = Vec::new();
    write_hdr_png(&mut bytes, hdr, &data).context("failed to encode HDR PNG")?;
    Ok(bytes)
}

pub fn save_png_hdr(hdr: &HdrImage, path: &Path) -> Result<()> {
    log::info!(
        "encoding HDR PNG: {}x{} 16-bit RGB cICP={:?} -> {}",
        hdr.width(),
        hdr.height(),
        HDR_CICP,
        path.display()
    );
    let data = pq_bt2020_samples(hdr);
    atomic_write(path, |writer| {
        write_hdr_png(writer, hdr, &data).context("failed to encode HDR PNG")
    })
    .with_context(|| format!("failed to save {}", path.display()))
}

fn write_hdr_png<W: std::io::Write>(
    writer: W,
    hdr: &HdrImage,
    data: &[u8],
) -> std::result::Result<(), png::EncodingError> {
    let mut encoder = png::Encoder::new(writer, hdr.width(), hdr.height());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Sixteen);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::Sub);
    let mut writer = encoder.write_header()?;
    writer.write_chunk(png::chunk::cICP, &HDR_CICP)?;
    writer.write_image_data(data)?;
    writer.finish()
}

/// PQ-encode every pixel as big-endian 16-bit BT.2020 RGB.
fn pq_bt2020_samples(hdr: &HdrImage) -> Vec<u8> {
    let width = hdr.width() as usize;
    let height = hdr.height() as usize;
    let mut out = vec![0u8; width * height * 6];
    let white_nits = hdr.reference_white_nits();
    let pq = pq_lut();
    // Same threshold as the overlay's RGBA->BGRA swap: below it, spawning
    // threads costs more than the conversion.
    if out.len() < 1024 * 1024 {
        write_pq_band(hdr, &mut out, 0, white_nits, pq);
        return out;
    }
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4)
        .clamp(2, 8);
    let row_bytes = width * 6;
    let rows_per_band = height.div_ceil(threads).max(1);
    let band_bytes = rows_per_band * row_bytes;
    std::thread::scope(|scope| {
        for (band_index, band) in out.chunks_mut(band_bytes).enumerate() {
            scope.spawn(move || {
                write_pq_band(hdr, band, band_index * rows_per_band, white_nits, pq);
            });
        }
    });
    out
}

fn write_pq_band(
    hdr: &HdrImage,
    band: &mut [u8],
    first_row: usize,
    white_nits: f32,
    pq: &[u16; PQ_STEPS],
) {
    let width = hdr.width() as usize;
    let row_bytes = width * 6;
    let raw = hdr.as_bytes();
    let m = &BT2020_FROM_SRGB;
    let inv_10k = 1.0_f32 / 10_000.0;
    let max_idx = (PQ_STEPS - 1) as f32;
    for (row, line) in band.chunks_mut(row_bytes).enumerate() {
        let src_start = (first_row + row) * row_bytes;
        let src_line = &raw[src_start..src_start + row_bytes];
        for (dst, src) in line.as_chunks_mut::<6>().0.iter_mut().zip(src_line.as_chunks::<6>().0) {
            let r = crate::watermark::f16_bits_to_f32(u16::from_le_bytes([src[0], src[1]]));
            let g = crate::watermark::f16_bits_to_f32(u16::from_le_bytes([src[2], src[3]]));
            let b = crate::watermark::f16_bits_to_f32(u16::from_le_bytes([src[4], src[5]]));
            let c0 = m[0][0] * r + m[0][1] * g + m[0][2] * b;
            let c1 = m[1][0] * r + m[1][1] * g + m[1][2] * b;
            let c2 = m[2][0] * r + m[2][1] * g + m[2][2] * b;
            let i0 = ((((c0 * white_nits).clamp(0.0, 10_000.0) * inv_10k).sqrt() * max_idx)
                .round() as usize)
                .min(PQ_STEPS - 1);
            let i1 = ((((c1 * white_nits).clamp(0.0, 10_000.0) * inv_10k).sqrt() * max_idx)
                .round() as usize)
                .min(PQ_STEPS - 1);
            let i2 = ((((c2 * white_nits).clamp(0.0, 10_000.0) * inv_10k).sqrt() * max_idx)
                .round() as usize)
                .min(PQ_STEPS - 1);
            let [b0, b1] = pq[i0].to_be_bytes();
            let [b2, b3] = pq[i1].to_be_bytes();
            let [b4, b5] = pq[i2].to_be_bytes();
            dst[0] = b0;
            dst[1] = b1;
            dst[2] = b2;
            dst[3] = b3;
            dst[4] = b4;
            dst[5] = b5;
        }
    }
}

/// Map one linear scRGB component to a 16-bit PQ code.
#[cfg(test)]
pub(crate) fn pq_sample(linear: f32, white_nits: f32, pq: &[u16; PQ_STEPS]) -> u16 {
    let nits = (linear * white_nits).clamp(0.0, 10_000.0);
    // Indexing by sqrt keeps sub-nit precision where PQ needs it most; the
    // table itself is linear in nits.
    let index = ((nits / 10_000.0).sqrt() * (PQ_STEPS - 1) as f32).round() as usize;
    pq[index.min(PQ_STEPS - 1)]
}

/// 16-bit PQ codes over 0..=10000 nits, indexed by `sqrt(nits / 10000)`.
pub(crate) fn pq_lut() -> &'static [u16; PQ_STEPS] {
    static LUT: std::sync::OnceLock<Box<[u16; PQ_STEPS]>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        // SMPTE ST 2084 constants.
        const M1: f64 = 2610.0 / 16384.0;
        const M2: f64 = 2523.0 / 32.0;
        const C1: f64 = 3424.0 / 4096.0;
        const C2: f64 = 2413.0 / 128.0;
        const C3: f64 = 2392.0 / 128.0;
        let mut lut = Box::new([0u16; PQ_STEPS]);
        for (index, code) in lut.iter_mut().enumerate() {
            let normalized = index as f64 / (PQ_STEPS - 1) as f64;
            let luminance = normalized * normalized;
            let powered = luminance.powf(M1);
            let encoded = ((C1 + C2 * powered) / (1.0 + C3 * powered)).powf(M2);
            *code = (encoded.clamp(0.0, 1.0) * f64::from(u16::MAX)).round() as u16;
        }
        lut
    })
}

