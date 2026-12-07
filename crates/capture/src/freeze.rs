//! macOS freeze-frame capture.
//!
//! `xcap` copies the whole display image twice and swaps channels on one
//! thread. Asking CoreGraphics for the display directly lets the BGRA buffer it
//! returns be converted into RGBA in the same pass, which keeps the overlay
//! mapping sooner.

use anyhow::{Result, anyhow};
use image::RgbaImage;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGDataProvider, CGImage, CGWindowImageOption, CGWindowListOption};
use xcap::Monitor;

pub(crate) fn display_bgra(monitor: &Monitor) -> Result<RgbaImage> {
    let bounds = CGRect {
        origin: CGPoint {
            x: monitor.x()? as f64,
            y: monitor.y()? as f64,
        },
        size: CGSize {
            width: monitor.width()? as f64,
            height: monitor.height()? as f64,
        },
    };
    let width = bounds.size.width;
    let height = bounds.size.height;
    if width <= 0.0 || height <= 0.0 {
        return Err(anyhow!("display has an empty bounds"));
    }
    // A rotated display's bitmap can come back in its unrotated orientation;
    // the on-screen window list composite is always oriented like the screen.
    let aspect = width / height;
    let image = display_bitmap(monitor.id()?)
        .filter(|image| aspect_of(image).is_some_and(|it| (it - aspect).abs() < 0.01))
        .or_else(|| screen_bitmap(bounds))
        .ok_or_else(|| anyhow!("CoreGraphics returned no display image"))?;

    let width = CGImage::width(Some(&image));
    let height = CGImage::height(Some(&image));
    let stride = CGImage::bytes_per_row(Some(&image));
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| anyhow!("image width overflow: {width}"))?;
    let total_bytes = row_bytes
        .checked_mul(height)
        .ok_or_else(|| anyhow!("image size overflow: {width}x{height}"))?;
    if width == 0 || height == 0 || stride < row_bytes {
        return Err(anyhow!(
            "unexpected image layout {width}x{height} stride {stride}"
        ));
    }
    let provider = CGImage::data_provider(Some(&image))
        .ok_or_else(|| anyhow!("image has no data provider"))?;
    let data = CGDataProvider::data(Some(&provider)).ok_or_else(|| anyhow!("image has no data"))?;
    let len = usize::try_from(data.length())
        .map_err(|_| anyhow!("image data has negative length {}", data.length()))?;
    let min_len = (height - 1)
        .checked_mul(stride)
        .and_then(|offset| offset.checked_add(row_bytes))
        .ok_or_else(|| anyhow!("image stride overflow: {width}x{height} stride {stride}"))?;
    if len < min_len {
        return Err(anyhow!(
            "image data is {len} bytes, too short for {width}x{height}"
        ));
    }
    let ptr = data.byte_ptr();
    if ptr.is_null() {
        return Err(anyhow!("image data returned null byte pointer"));
    }
    // SAFETY: `ptr` is verified non-null and `data` owns at least `len` readable
    // bytes for the entire lifetime of `raw`.
    let raw = unsafe { std::slice::from_raw_parts(ptr, len) };

    let pixels = if stride == row_bytes {
        raw[..total_bytes].to_vec()
    } else {
        let mut pixels = Vec::with_capacity(total_bytes);
        // SAFETY: every byte in `0..total_bytes` is initialized row-by-row below.
        unsafe {
            pixels.set_len(total_bytes);
        }
        pack_strided_rows(raw, &mut pixels, row_bytes, height, stride);
        pixels
    };
    RgbaImage::from_raw(width as u32, height as u32, pixels)
        .ok_or_else(|| anyhow!("BGRA buffer is the wrong size"))
}

fn pack_strided_rows(src: &[u8], dst: &mut [u8], row_bytes: usize, height: usize, stride: usize) {
    for (row, out) in dst.chunks_exact_mut(row_bytes).enumerate().take(height) {
        let at = row * stride;
        out.copy_from_slice(&src[at..at + row_bytes]);
    }
}

pub(crate) fn bgra_to_rgba_image(bgra: &RgbaImage) -> RgbaImage {
    let (width, height) = bgra.dimensions();
    let src = bgra.as_raw();
    let mut pixels = vec![0u8; src.len()];
    bgra_to_rgba(src, &mut pixels, width as usize, height as usize, width as usize * 4);
    RgbaImage::from_raw(width, height, pixels)
        .expect("RGBA buffer is the same length as the BGRA source")
}

pub(crate) fn bgra_to_rgba_in_place(mut bgra: RgbaImage) -> RgbaImage {
    let len = bgra.as_raw().len();
    let buf = bgra.as_mut();
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4)
        .clamp(2, 8);
    if len < 1024 * 1024 || threads <= 1 {
        swap_row_in_place(buf);
    } else {
        let chunk_bytes = len.div_ceil(threads * 16) * 16;
        std::thread::scope(|scope| {
            for chunk in buf.chunks_mut(chunk_bytes) {
                scope.spawn(move || swap_row_in_place(chunk));
            }
        });
    }
    bgra
}

#[allow(dead_code)]
pub(crate) fn display(monitor: &Monitor) -> Result<RgbaImage> {
    display_bgra(monitor).map(bgra_to_rgba_in_place)
}

// ScreenCaptureKit is the supported replacement, but its first frame needs an
// async stream setup that costs more than this deprecated synchronous grab.
#[allow(deprecated)]
fn display_bitmap(id: u32) -> Option<CFRetained<CGImage>> {
    use objc2_core_graphics::CGDisplayCreateImage;
    CGDisplayCreateImage(id)
}

#[allow(deprecated)]
fn screen_bitmap(bounds: CGRect) -> Option<CFRetained<CGImage>> {
    use objc2_core_graphics::CGWindowListCreateImage;
    CGWindowListCreateImage(
        bounds,
        CGWindowListOption::OptionOnScreenOnly,
        0,
        CGWindowImageOption::Default,
    )
}

fn aspect_of(image: &CGImage) -> Option<f64> {
    let height = CGImage::height(Some(image));
    (height > 0).then(|| CGImage::width(Some(image)) as f64 / height as f64)
}

/// CoreGraphics hands back premultiplied BGRA rows; GPUI and the rest of the
/// app expect tightly packed RGBA. Bands of rows are converted in parallel so a
/// 5K frame stays cheap.
fn bgra_to_rgba(src: &[u8], dst: &mut [u8], width: usize, height: usize, stride: usize) {
    let row_bytes = width * 4;
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4)
        .clamp(2, 8)
        .min(height);
    if threads <= 1 || row_bytes * height < 1024 * 1024 {
        for (row, out) in dst.chunks_mut(row_bytes).enumerate() {
            swap_row(&src[row * stride..][..row_bytes], out);
        }
        return;
    }
    let band_rows = height.div_ceil(threads);
    std::thread::scope(|scope| {
        for (band, out) in dst.chunks_mut(band_rows * row_bytes).enumerate() {
            let first_row = band * band_rows;
            scope.spawn(move || {
                for (row, out) in out.chunks_mut(row_bytes).enumerate() {
                    let at = (first_row + row) * stride;
                    swap_row(&src[at..][..row_bytes], out);
                }
            });
        }
    });
}

fn swap_row(src: &[u8], dst: &mut [u8]) {
    let len = src.len().min(dst.len());
    let mut offset = 0usize;

    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::{uint8x16_t, vld1q_u8, vqtbl1q_u8, vst1q_u8};
        const SHUFFLE: [u8; 16] = [2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15];
        let simd_len = len & !15;
        // SAFETY: `aarch64` guarantees NEON; `offset + 16 <= simd_len <= len`.
        unsafe {
            let mask: uint8x16_t = vld1q_u8(SHUFFLE.as_ptr());
            let sp = src.as_ptr();
            let dp = dst.as_mut_ptr();
            while offset < simd_len {
                let px = vld1q_u8(sp.add(offset));
                vst1q_u8(dp.add(offset), vqtbl1q_u8(px, mask));
                offset += 16;
            }
        }
    }

    let (from, _) = src[offset..len].as_chunks::<4>();
    let (to, _) = dst[offset..len].as_chunks_mut::<4>();
    for (from, to) in from.iter().zip(to) {
        to[0] = from[2];
        to[1] = from[1];
        to[2] = from[0];
        to[3] = from[3];
    }
}

fn swap_row_in_place(buf: &mut [u8]) {
    let len = buf.len();
    let mut offset = 0usize;

    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::{uint8x16_t, vld1q_u8, vqtbl1q_u8, vst1q_u8};
        const SHUFFLE: [u8; 16] = [2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15];
        let simd_len = len & !15;
        // SAFETY: `aarch64` guarantees NEON; `offset + 16 <= simd_len <= len`.
        unsafe {
            let mask: uint8x16_t = vld1q_u8(SHUFFLE.as_ptr());
            let ptr = buf.as_mut_ptr();
            while offset < simd_len {
                let px = vld1q_u8(ptr.add(offset));
                vst1q_u8(ptr.add(offset), vqtbl1q_u8(px, mask));
                offset += 16;
            }
        }
    }

    let (pixels, _) = buf[offset..len].as_chunks_mut::<4>();
    for px in pixels {
        px.swap(0, 2);
    }
}

#[cfg(test)]
mod tests {
    use super::bgra_to_rgba;

    #[test]
    fn converts_strided_rows_and_swaps_channels() {
        // Two 2-pixel rows with 4 bytes of padding per row.
        let src = [
            1, 2, 3, 255, 4, 5, 6, 255, 0, 0, 0, 0, 0, 0, 0, 0, //
            7, 8, 9, 255, 10, 11, 12, 255, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut dst = vec![0u8; 16];
        bgra_to_rgba(&src, &mut dst, 2, 2, 16);
        assert_eq!(
            dst,
            [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
    }
}
