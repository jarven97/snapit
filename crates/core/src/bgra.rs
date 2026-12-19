//! Shared BGRA pixel backing and fast BGRA <-> RGBA channel-swapping helpers.

use image::RgbaImage;

/// Read-only shared BGRA pixel buffer (such as a GPUI `RenderImage`) that lets
/// [`crate::Screenshot`] transfer ownership of its BGRA buffer without cloning
/// it, while still converting to RGBA lazily on demand.
pub trait SharedBgra: Send + Sync {
    fn dimensions(&self) -> (u32, u32);
    fn as_bgra_bytes(&self) -> &[u8];
}

pub fn bgra_bytes_to_rgba_image(width: u32, height: u32, src: &[u8]) -> RgbaImage {
    let mut pixels = vec![0u8; src.len()];
    bgra_to_rgba(
        src,
        &mut pixels,
        width as usize,
        height as usize,
        width as usize * 4,
    );
    RgbaImage::from_raw(width, height, pixels)
        .expect("RGBA buffer is the same length as the BGRA source")
}

pub fn bgra_to_rgba_image(bgra: &RgbaImage) -> RgbaImage {
    let (width, height) = bgra.dimensions();
    bgra_bytes_to_rgba_image(width, height, bgra.as_raw())
}

pub fn bgra_to_rgba_in_place(mut bgra: RgbaImage) -> RgbaImage {
    let len = bgra.as_raw().len();
    let buf = bgra.as_mut();
    #[cfg(not(target_family = "wasm"))]
    {
        let threads = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(4)
            .clamp(2, 8);
        if len >= 1024 * 1024 && threads > 1 {
            let chunk_bytes = len.div_ceil(threads * 16) * 16;
            std::thread::scope(|scope| {
                for chunk in buf.chunks_mut(chunk_bytes) {
                    scope.spawn(move || swap_row_in_place(chunk));
                }
            });
            return bgra;
        }
    }
    let _ = len;
    swap_row_in_place(buf);
    bgra
}

#[allow(unused_variables)]
pub fn bgra_to_rgba(src: &[u8], dst: &mut [u8], width: usize, height: usize, stride: usize) {
    let row_bytes = width * 4;
    #[cfg(not(target_family = "wasm"))]
    {
        let threads = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(4)
            .clamp(2, 8)
            .min(height);
        if threads > 1 && row_bytes * height >= 1024 * 1024 {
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
            return;
        }
    }
    for (row, out) in dst.chunks_mut(row_bytes).enumerate() {
        swap_row(&src[row * stride..][..row_bytes], out);
    }
}

fn swap_row(src: &[u8], dst: &mut [u8]) {
    let len = src.len().min(dst.len());
    #[allow(unused_mut)]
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
    #[allow(unused_mut)]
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
