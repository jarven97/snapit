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
    let row_bytes = (width as usize)
        .checked_mul(4)
        .expect("image row size overflow");
    let expected = row_bytes
        .checked_mul(height as usize)
        .expect("image buffer size overflow");
    assert!(
        src.len() >= expected,
        "BGRA buffer too small: {} < {expected}",
        src.len()
    );
    let mut pixels = vec![0u8; expected];
    bgra_to_rgba(
        &src[..expected],
        &mut pixels,
        width as usize,
        height as usize,
        row_bytes,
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
    crate::parallel::for_each_aligned_chunk(buf, 16, len >= 1024 * 1024, swap_row_in_place);
    bgra
}

pub fn bgra_to_rgba(src: &[u8], dst: &mut [u8], width: usize, height: usize, stride: usize) {
    let Some(row_bytes) = width.checked_mul(4) else {
        return;
    };
    if height == 0 || row_bytes == 0 || stride < row_bytes {
        return;
    }
    let Some(dst_needed) = row_bytes.checked_mul(height) else {
        return;
    };
    let Some(last_row_off) = height.saturating_sub(1).checked_mul(stride) else {
        return;
    };
    let Some(src_needed) = last_row_off.checked_add(row_bytes) else {
        return;
    };
    if dst.len() < dst_needed || src.len() < src_needed {
        return;
    }
    crate::parallel::for_each_row_band(
        &mut dst[..dst_needed],
        height,
        row_bytes,
        dst_needed >= 1024 * 1024,
        |first_row, band| {
            for (row, out) in band.chunks_mut(row_bytes).enumerate() {
                let at = (first_row + row) * stride;
                swap_row(&src[at..][..row_bytes], out);
            }
        },
    );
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
    use super::{bgra_to_rgba, bgra_to_rgba_in_place};
    use image::RgbaImage;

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

    #[test]
    fn large_buffer_bgra_conversions_match_across_bands() {
        let width = 512u32;
        let height = 512u32;
        let mut raw = vec![0u8; (width * height * 4) as usize];
        for (idx, px) in raw.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = (idx & 0xff) as u8;
            px[1] = ((idx >> 4) & 0xff) as u8;
            px[2] = ((idx >> 8) & 0xff) as u8;
            px[3] = 255;
        }
        let mut expected = raw.clone();
        for px in expected.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }

        let mut dst = vec![0u8; raw.len()];
        bgra_to_rgba(
            &raw,
            &mut dst,
            width as usize,
            height as usize,
            width as usize * 4,
        );
        assert_eq!(dst, expected);

        let image = RgbaImage::from_raw(width, height, raw).unwrap();
        let converted = bgra_to_rgba_in_place(image);
        assert_eq!(converted.as_raw(), &expected);
    }
}
