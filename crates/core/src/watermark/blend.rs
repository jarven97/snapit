//! Rasterized watermark tiles, SDR/HDR alpha compositing, and f16 conversion.

use std::sync::{Arc, OnceLock};

use image::RgbaImage;

use crate::HdrImage;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }
}

#[derive(Clone, Debug)]
pub struct RasterTile {
    pub bounds: PixelRect,
    /// Shared backing RGBA stamp so tiled watermarks reuse one allocation
    /// instead of duplicating pixels per tile.
    pub image: Arc<RgbaImage>,
    pub src_x: u32,
    pub src_y: u32,
}

impl RasterTile {
    pub fn from_image(bounds: PixelRect, image: Arc<RgbaImage>) -> Self {
        Self {
            bounds,
            image,
            src_x: 0,
            src_y: 0,
        }
    }

    pub fn row_pixels(&self, row: u32) -> &[[u8; 4]] {
        let width = self.image.width() as usize;
        let start = ((self.src_y + row) as usize * width + self.src_x as usize) * 4;
        let len = self.bounds.width as usize * 4;
        self.image.as_raw()[start..start + len].as_chunks::<4>().0
    }

    pub fn pixels(&self) -> impl Iterator<Item = [u8; 4]> + '_ {
        (0..self.bounds.height).flat_map(|row| self.row_pixels(row).iter().copied())
    }
}

#[derive(Clone, Debug, Default)]
pub struct RasterLayer {
    pub tiles: Vec<RasterTile>,
}

impl RasterLayer {
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Union bounding box of every tile in this layer.
    pub fn bounding_box(&self) -> Option<PixelRect> {
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        for tile in &self.tiles {
            if tile.bounds.width == 0 || tile.bounds.height == 0 {
                continue;
            }
            min_x = min_x.min(tile.bounds.x);
            min_y = min_y.min(tile.bounds.y);
            max_x = max_x.max(tile.bounds.right());
            max_y = max_y.max(tile.bounds.bottom());
        }
        (min_x < max_x && min_y < max_y).then_some(PixelRect {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        })
    }

    pub fn apply_sdr(self: &Arc<Self>, image: Arc<RgbaImage>) -> Arc<RgbaImage> {
        if self.is_empty() {
            return image;
        }
        if Arc::strong_count(&image) != 1 {
            let mut copy = (*image).clone();
            self.apply_sdr_mut(&mut copy);
            return Arc::new(copy);
        }
        let mut image = Arc::try_unwrap(image).expect("checked unique above");
        self.apply_sdr_mut(&mut image);
        Arc::new(image)
    }

    pub fn apply_sdr_mut(&self, image: &mut RgbaImage) {
        self.apply_sdr_mut_offset(image, 0, 0);
    }

    /// Blend tiles onto `image` whose top-left sits at `(offset_x, offset_y)`
    /// in the layer's coordinate space.
    pub fn apply_sdr_mut_offset(&self, image: &mut RgbaImage, offset_x: u32, offset_y: u32) {
        let canvas_w = image.width();
        let canvas_h = image.height();
        let stride = canvas_w as usize * 4;
        let raw = image.as_mut();
        for tile in &self.tiles {
            let dst_x0 = tile.bounds.x.saturating_sub(offset_x);
            let dst_y0 = tile.bounds.y.saturating_sub(offset_y);
            if dst_x0 >= canvas_w || dst_y0 >= canvas_h {
                continue;
            }
            let skip_x = offset_x.saturating_sub(tile.bounds.x);
            let skip_y = offset_y.saturating_sub(tile.bounds.y);
            if skip_x >= tile.bounds.width || skip_y >= tile.bounds.height {
                continue;
            }
            let copy_w = (tile.bounds.width - skip_x).min(canvas_w - dst_x0) as usize;
            let copy_h = (tile.bounds.height - skip_y).min(canvas_h - dst_y0);
            for row in 0..copy_h {
                let start = (dst_y0 + row) as usize * stride + dst_x0 as usize * 4;
                let dst = &mut raw[start..start + copy_w * 4];
                let src = &tile.row_pixels(skip_y + row)[skip_x as usize..][..copy_w];
                for (dst, src) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
                    blend_straight_rgba_pixel(dst, *src);
                }
            }
        }
    }

    pub fn apply_hdr(self: &Arc<Self>, image: Arc<HdrImage>) -> Arc<HdrImage> {
        if self.is_empty() {
            return image;
        }
        match Arc::try_unwrap(image) {
            Ok(image) => Arc::new(self.apply_hdr_owned(image)),
            Err(image) => Arc::new(self.apply_hdr_ref(&image)),
        }
    }

    pub fn apply_hdr_owned(&self, image: HdrImage) -> HdrImage {
        if self.is_empty() {
            return image;
        }
        let width = image.width();
        let height = image.height();
        let reference_white = image.reference_white_nits();
        let sdr_white = image.sdr_white_nits();
        let white_scale = sdr_white / reference_white.max(1.0);
        let mut raw = image.into_bytes();
        self.blend_hdr_raw(&mut raw, width, white_scale);
        HdrImage::new(width, height, raw, reference_white).with_sdr_white(sdr_white)
    }

    fn apply_hdr_ref(&self, image: &HdrImage) -> HdrImage {
        let width = image.width();
        let white_scale = image.sdr_white_nits() / image.reference_white_nits().max(1.0);
        let mut raw = image.as_bytes().to_vec();
        self.blend_hdr_raw(&mut raw, width, white_scale);
        HdrImage::new(width, image.height(), raw, image.reference_white_nits())
            .with_sdr_white(image.sdr_white_nits())
    }

    fn blend_hdr_raw(&self, raw: &mut [u8], width: u32, white_scale: f32) {
        for tile in &self.tiles {
            blend_hdr_pixels_raw(raw, width, white_scale, tile.bounds, tile.pixels());
        }
    }

    pub fn scaled_sample_regions(
        &self,
        source_width: u32,
        source_height: u32,
        target_width: u32,
        target_height: u32,
    ) -> Vec<PixelRect> {
        if source_width == 0 || source_height == 0 {
            return Vec::new();
        }
        self.tiles
            .iter()
            .map(|tile| {
                let x = tile.bounds.x * target_width / source_width;
                let y = tile.bounds.y * target_height / source_height;
                let right = tile.bounds.right() * target_width / source_width;
                let bottom = tile.bounds.bottom() * target_height / source_height;
                PixelRect {
                    x,
                    y,
                    width: right.saturating_sub(x).max(1),
                    height: bottom.saturating_sub(y).max(1),
                }
            })
            .collect()
    }
}

/// Composite straight-alpha sRGB pixels onto raw linear HDR samples.
pub fn blend_hdr_srgb<I>(
    raw: &mut [u8],
    image_width: u32,
    reference_white_nits: f32,
    sdr_white_nits: f32,
    bounds: PixelRect,
    pixels: I,
) where
    I: IntoIterator<Item = [u8; 4]>,
{
    let white_scale = sdr_white_nits / reference_white_nits.max(1.0);
    blend_hdr_pixels_raw(raw, image_width, white_scale, bounds, pixels);
}

fn blend_hdr_pixels_raw<I>(
    raw: &mut [u8],
    image_width: u32,
    white_scale: f32,
    bounds: PixelRect,
    pixels: I,
) where
    I: IntoIterator<Item = [u8; 4]>,
{
    if bounds.width == 0 || bounds.height == 0 {
        return;
    }
    let height = (raw.len() / (image_width as usize * 6)) as u32;
    let x = bounds.x.min(image_width);
    let y = bounds.y.min(height);
    let right = bounds.right().min(image_width);
    let bottom = bounds.bottom().min(height);
    if right <= x || bottom <= y {
        return;
    }
    let visible_width = (right - x) as usize;
    let visible_height = (bottom - y) as usize;
    let left_skip = bounds.x.saturating_sub(x) as usize;
    let right_skip = bounds.width as usize - left_skip - visible_width;
    let mut pixels = pixels.into_iter();
    for _ in 0..bounds.y.saturating_sub(y) {
        for _ in 0..bounds.width {
            if pixels.next().is_none() {
                return;
            }
        }
    }
    let linear = srgb_to_linear_table();
    for row in 0..visible_height {
        for _ in 0..left_skip {
            if pixels.next().is_none() {
                return;
            }
        }
        for col in 0..visible_width {
            let Some(src) = pixels.next() else {
                return;
            };
            let alpha = u32::from(src[3]);
            if alpha != 0 {
                blend_hdr_pixel(
                    raw,
                    image_width,
                    white_scale,
                    linear,
                    x + col as u32,
                    y + row as u32,
                    src,
                    alpha,
                );
            }
        }
        for _ in 0..right_skip {
            if pixels.next().is_none() {
                return;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_hdr_pixel(
    raw: &mut [u8],
    image_width: u32,
    white_scale: f32,
    linear: &[f32; 256],
    x: u32,
    y: u32,
    src: [u8; 4],
    alpha: u32,
) {
    let start = (y as usize * image_width as usize + x as usize) * 6;
    let alpha = alpha as f32 / 255.0;
    let inverse = 1.0 - alpha;
    for channel in 0..3 {
        let at = start + channel * 2;
        let old = f16_bits_to_f32(u16::from_le_bytes([raw[at], raw[at + 1]]));
        let source = linear[src[channel] as usize] * white_scale;
        let mixed = if alpha == 1.0 {
            source
        } else {
            source * alpha + old * inverse
        };
        let bits = f32_to_f16_bits(mixed);
        raw[at..at + 2].copy_from_slice(&bits.to_le_bytes());
    }
}


pub(super) fn blend_straight_rgba_pixel(dst: &mut [u8; 4], src: [u8; 4]) {
    let source_alpha = u32::from(src[3]);
    if source_alpha == 0 {
        return;
    }
    let destination_alpha = u32::from(dst[3]);
    if destination_alpha == 0 {
        dst.copy_from_slice(&src);
        return;
    }
    let inverse = 255 - source_alpha;
    let alpha = source_alpha * 255 + destination_alpha * inverse;
    for channel in 0..3 {
        let source = u32::from(src[channel]) * source_alpha * 255;
        let destination = u32::from(dst[channel]) * destination_alpha * inverse;
        dst[channel] = ((source + destination + alpha / 2) / alpha) as u8;
    }
    dst[3] = ((alpha + 127) / 255) as u8;
}

pub(super) fn composite_rgba_onto(canvas: &mut RgbaImage, overlay: &RgbaImage, dst_x: u32, dst_y: u32) {
    let canvas_w = canvas.width() as usize;
    let canvas_h = canvas.height() as usize;
    let overlay_w = overlay.width() as usize;
    let overlay_h = overlay.height() as usize;
    let x0 = dst_x as usize;
    let y0 = dst_y as usize;
    if x0 >= canvas_w || y0 >= canvas_h {
        return;
    }
    let copy_w = overlay_w.min(canvas_w - x0);
    let copy_h = overlay_h.min(canvas_h - y0);
    let dst_raw = canvas.as_mut();
    let src_raw = overlay.as_raw();
    for row in 0..copy_h {
        let dst_start = ((y0 + row) * canvas_w + x0) * 4;
        let src_start = row * overlay_w * 4;
        let dst_slice = &mut dst_raw[dst_start..dst_start + copy_w * 4];
        let src_slice = &src_raw[src_start..src_start + copy_w * 4];
        for (dst, src) in dst_slice
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_slice.as_chunks::<4>().0)
        {
            blend_straight_rgba_pixel(dst, *src);
        }
    }
}


fn srgb_to_linear_table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0.0; 256];
        for (value, slot) in table.iter_mut().enumerate() {
            let value = value as f32 / 255.0;
            *slot = if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            };
        }
        table
    })
}

pub fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = (bits >> 10) & 0x1f;
    let mantissa = u32::from(bits & 0x03ff);
    f32::from_bits(match exponent {
        0 if mantissa == 0 => sign,
        0 => {
            let mut exponent = 127 - 15 + 1;
            let mut mantissa = mantissa;
            while mantissa & 0x400 == 0 {
                mantissa <<= 1;
                exponent -= 1;
            }
            sign | (exponent << 23) | ((mantissa & 0x3ff) << 13)
        }
        31 => sign | 0x7f80_0000 | (mantissa << 13),
        _ => sign | ((u32::from(exponent) + 112) << 23) | (mantissa << 13),
    })
}

pub fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 255 {
        return if mantissa == 0 { sign | 0x7bff } else { 0 };
    }
    let half_exponent = exponent - 127 + 15;
    if half_exponent <= 0 {
        if half_exponent < -10 {
            return sign;
        }
        let mantissa = mantissa | 0x0080_0000;
        let shift = (14 - half_exponent) as u32;
        let truncated = mantissa >> shift;
        let remainder = mantissa & ((1u32 << shift) - 1);
        let halfway = 1u32 << (shift - 1);
        let rounded = truncated
            + u32::from(remainder > halfway || (remainder == halfway && truncated & 1 == 1));
        return sign | rounded as u16;
    }
    if half_exponent >= 31 {
        return sign | 0x7bff;
    }
    let mut rounded = sign | ((half_exponent as u16) << 10) | ((mantissa >> 13) as u16);
    let remainder = mantissa & 0x1fff;
    if remainder > 0x1000 || (remainder == 0x1000 && rounded & 1 == 1) {
        rounded += 1;
        if rounded & 0x7c00 == 0x7c00 {
            rounded = sign | 0x7bff;
        }
    }
    rounded
}

