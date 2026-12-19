//! Platform-independent high-dynamic-range frame representation in linear
//! extended sRGB (scRGB) half-precision samples.

use std::sync::OnceLock;

use anyhow::{Result, anyhow};
use image::RgbaImage;

use crate::watermark::{f16_bits_to_f32, f32_to_f16_bits};

/// A high-dynamic-range screen capture in scRGB.
///
/// Pixels are three IEEE 754 half-precision values in RGB order, little-endian,
/// six bytes per pixel. The color space is linear extended sRGB: `1.0` is the
/// platform's reference white (80 nits on Windows, SDR white on macOS), values
/// above it are HDR highlights and negative values are wide-gamut colors
/// outside the sRGB triangle. Windows composites SDR content above that
/// reference, so [`with_sdr_white`](Self::with_sdr_white) records where SDR
/// white actually sits in the frame.
#[derive(Debug, Clone)]
pub struct HdrImage {
    width: u32,
    height: u32,
    raw: Vec<u8>,
    white_nits: f32,
    sdr_white_nits: f32,
}

impl HdrImage {
    /// Build a frame from raw half-float samples (RGB, little-endian, six
    /// bytes per pixel) and the luminance of `1.0` in nits.
    pub fn new(width: u32, height: u32, raw: Vec<u8>, white_nits: f32) -> Self {
        Self::try_new(width, height, raw, white_nits).expect("valid HDR frame")
    }

    /// Fallible constructor for raw half-float samples and their reference
    /// white.
    pub fn try_new(width: u32, height: u32, raw: Vec<u8>, white_nits: f32) -> Result<Self> {
        let white_nits = checked_white(white_nits)?;
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(6));
        if expected != Some(raw.len()) {
            return Err(anyhow!(
                "HDR samples are 6 bytes per pixel: expected {expected:?}, got {}",
                raw.len()
            ));
        }
        Ok(Self {
            width,
            height,
            raw,
            white_nits,
            sdr_white_nits: white_nits,
        })
    }

    /// Declare the luminance SDR content occupies in this frame.
    pub fn with_sdr_white(self, nits: f32) -> Self {
        self.try_with_sdr_white(nits).expect("valid SDR white")
    }

    /// Fallible SDR-white setter. Values below the reference white are raised
    /// to it; non-finite and non-positive values are rejected.
    pub fn try_with_sdr_white(mut self, nits: f32) -> Result<Self> {
        self.sdr_white_nits = checked_white(nits)?.max(self.white_nits);
        Ok(self)
    }

    /// Luminance of SDR white in nits; `reference_white_nits` when unset.
    pub fn sdr_white_nits(&self) -> f32 {
        self.sdr_white_nits
    }

    /// Luminance of `1.0` in nits.
    pub fn reference_white_nits(&self) -> f32 {
        self.white_nits
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Raw half-float RGB samples, `width * height * 6` bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.raw
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.raw
    }

    /// Read a pixel as linear scRGB `[r, g, b]`.
    pub fn pixel_f32(&self, x: u32, y: u32) -> [f32; 3] {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) out of bounds for {}x{}",
            self.width,
            self.height
        );
        let base = ((y as usize * self.width as usize) + x as usize) * 6;
        let raw = &self.raw;
        [
            f16_bits_to_f32(u16::from_le_bytes([raw[base], raw[base + 1]])),
            f16_bits_to_f32(u16::from_le_bytes([raw[base + 2], raw[base + 3]])),
            f16_bits_to_f32(u16::from_le_bytes([raw[base + 4], raw[base + 5]])),
        ]
    }

    /// Whether any sample rises above SDR white.
    pub fn has_highlights(&self) -> bool {
        let white = f64::from(self.sdr_white_nits) / f64::from(self.white_nits);
        let mut limit = f32_to_f16_bits(white as f32);
        if f64::from(f16_bits_to_f32(limit)) > white {
            limit -= 1;
        }
        self.raw.as_chunks::<2>().0.iter().any(|bits| {
            let value = u16::from_le_bytes(*bits);
            value & 0x8000 == 0 && value < 0x7c00 && value > limit
        })
    }

    /// Tone the frame down to an 8-bit RGBA image.
    pub fn to_sdr(&self) -> RgbaImage {
        let width = self.width as usize;
        let height = self.height as usize;
        let mut out = vec![0u8; width * height * 4];
        if width == 0 || height == 0 {
            return RgbaImage::from_raw(self.width, self.height, out)
                .expect("empty image has no pixels");
        }

        let scale = self.white_nits / self.sdr_white_nits;
        let table = srgb_encode_table();
        let convert_band = |band_out: &mut [u8], first_row: usize| {
            for (row, out_row) in band_out.chunks_mut(width * 4).enumerate() {
                let at = (first_row + row) * width * 6;
                let raw = &self.raw[at..at + width * 6];
                for (px, out) in raw
                    .as_chunks::<6>()
                    .0
                    .iter()
                    .zip(out_row.as_chunks_mut::<4>().0)
                {
                    out[0] = encode_sample(px[0], px[1], scale, table);
                    out[1] = encode_sample(px[2], px[3], scale, table);
                    out[2] = encode_sample(px[4], px[5], scale, table);
                    out[3] = 255;
                }
            }
        };

        #[cfg(not(target_family = "wasm"))]
        if width * height >= 65_536 && height >= 2 {
            let threads = std::thread::available_parallelism()
                .map(std::num::NonZeroUsize::get)
                .unwrap_or(4)
                .clamp(2, 8)
                .min(height);
            let band_rows = height.div_ceil(threads);
            std::thread::scope(|scope| {
                for (band, chunk) in out.chunks_mut(band_rows * width * 4).enumerate() {
                    let first_row = band * band_rows;
                    scope.spawn(move || convert_band(chunk, first_row));
                }
            });
            return RgbaImage::from_raw(self.width, self.height, out)
                .expect("RGBA buffer is the same size as the HDR frame");
        }

        convert_band(&mut out, 0);
        RgbaImage::from_raw(self.width, self.height, out)
            .expect("RGBA buffer is the same size as the HDR frame")
    }

    /// Crop a rectangle given in pixels, clamped to the image bounds.
    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Option<HdrImage> {
        let x = x.min(self.width);
        let y = y.min(self.height);
        let width = width.min(self.width - x);
        let height = height.min(self.height - y);
        if width == 0 || height == 0 {
            return None;
        }
        let row_bytes = width as usize * 6;
        let src_stride = self.width as usize * 6;
        let mut raw = Vec::with_capacity(row_bytes * height as usize);
        for row in 0..height as usize {
            let at = (y as usize + row) * src_stride + x as usize * 6;
            raw.extend_from_slice(&self.raw[at..at + row_bytes]);
        }
        Some(
            HdrImage::new(width, height, raw, self.white_nits)
                .with_sdr_white(self.sdr_white_nits),
        )
    }
}

fn checked_white(nits: f32) -> Result<f32> {
    if nits.is_finite() && nits > 0.0 {
        Ok(nits)
    } else {
        Err(anyhow!(
            "HDR white luminance must be finite and positive, got {nits}"
        ))
    }
}

fn srgb_encode_table() -> &'static [u8; 4096] {
    static TABLE: OnceLock<[u8; 4096]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u8; 4096];
        for (index, slot) in table.iter_mut().enumerate() {
            *slot = linear_to_srgb_u8(index as f32 / 4095.0);
        }
        table
    })
}

fn encode_sample(lo: u8, hi: u8, scale: f32, table: &[u8; 4096]) -> u8 {
    let linear = (f16_bits_to_f32(u16::from_le_bytes([lo, hi])) * scale).clamp(0.0, 1.0);
    table[(linear * 4095.0).round() as usize]
}

fn linear_to_srgb_u8(linear: f32) -> u8 {
    let srgb = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}
