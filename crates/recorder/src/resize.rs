//! Aspect-preserving frame fitting for single-window recordings whose target
//! window changes dimensions mid-session.
//!
//! All video/animation encoders lock their output dimensions on frame 0. When a
//! recorded window stays the same size (the common case), [`fit_frame_data`] is
//! an O(1) pass-through with zero allocation or pixel copies.

use std::sync::Arc;

use image::imageops::{FilterType, resize};
use snapit_capture::RgbaImage;

use crate::FrameData;

/// Compute `(offset_x, offset_y, scaled_w, scaled_h)` to fit a `src` frame into
/// `target` while preserving aspect ratio.
pub(crate) fn fitted_rect(src: (u32, u32), target: (u32, u32)) -> (u32, u32, u32, u32) {
    let (src_w, src_h) = (src.0.max(1), src.1.max(1));
    let (dst_w, dst_h) = (target.0.max(1), target.1.max(1));
    let scale = (f64::from(dst_w) / f64::from(src_w)).min(f64::from(dst_h) / f64::from(src_h));
    let scaled_w = ((f64::from(src_w) * scale).round() as u32).clamp(1, dst_w);
    let scaled_h = ((f64::from(src_h) * scale).round() as u32).clamp(1, dst_h);
    let offset_x = (dst_w - scaled_w) / 2;
    let offset_y = (dst_h - scaled_h) / 2;
    (offset_x, offset_y, scaled_w, scaled_h)
}

/// Scale `src` into `(target_w, target_h)`, preserving aspect ratio and
/// centering on an opaque black canvas when the aspect ratio differs.
pub(crate) fn fit_sdr_image(src: &RgbaImage, target_w: u32, target_h: u32) -> RgbaImage {
    let (src_w, src_h) = src.dimensions();
    if src_w == target_w && src_h == target_h {
        return src.clone();
    }
    let (offset_x, offset_y, scaled_w, scaled_h) = fitted_rect((src_w, src_h), (target_w, target_h));
    let scaled = if scaled_w == src_w && scaled_h == src_h {
        src.clone()
    } else {
        resize(src, scaled_w, scaled_h, FilterType::Triangle)
    };
    if scaled_w == target_w && scaled_h == target_h {
        return scaled;
    }
    let mut canvas = RgbaImage::from_pixel(target_w, target_h, image::Rgba([0, 0, 0, 255]));
    let row_bytes = (scaled_w as usize) * 4;
    let dst_stride = (target_w as usize) * 4;
    let dst_x_off = (offset_x as usize) * 4;
    let src_raw = scaled.as_raw();
    let dst_raw = canvas.as_mut();
    for y in 0..(scaled_h as usize) {
        let src_start = y * row_bytes;
        let dst_start = ((offset_y as usize) + y) * dst_stride + dst_x_off;
        dst_raw[dst_start..dst_start + row_bytes]
            .copy_from_slice(&src_raw[src_start..src_start + row_bytes]);
    }
    canvas
}

/// Ensure `frame` matches `target` dimensions. Returns `None` when dimensions
/// already match (zero allocation), or `Some(fitted)` when scaled/padded.
pub(crate) fn fit_frame_data_ref(frame: &FrameData, target: (u32, u32)) -> Option<FrameData> {
    if frame.dimensions() == target {
        return None;
    }
    let (target_w, target_h) = target;
    let fitted = match frame {
        FrameData::Sdr(image) => fit_sdr_image(image, target_w, target_h),
        FrameData::Hdr(hdr) => fit_sdr_image(&hdr.to_sdr(), target_w, target_h),
    };
    Some(FrameData::Sdr(Arc::new(fitted)))
}

#[cfg(test)]
fn fit_frame_data(frame: FrameData, target: (u32, u32)) -> FrameData {
    fit_frame_data_ref(&frame, target).unwrap_or(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_dimensions_pass_through_without_copy() {
        let src = Arc::new(RgbaImage::from_pixel(80, 60, image::Rgba([10, 20, 30, 255])));
        let out = fit_frame_data(FrameData::Sdr(src.clone()), (80, 60));
        assert!(matches!(out, FrameData::Sdr(ref img) if Arc::ptr_eq(img, &src)));
    }

    #[test]
    fn resized_window_letterboxes_and_pillarboxes_with_opaque_black() {
        // Wider 100x50 frame fitted into 80x80 -> 80x40 centered at y=20..60.
        let wide = RgbaImage::from_pixel(100, 50, image::Rgba([200, 100, 50, 255]));
        let letterboxed = fit_sdr_image(&wide, 80, 80);
        assert_eq!(letterboxed.dimensions(), (80, 80));
        assert_eq!(letterboxed.get_pixel(40, 5).0, [0, 0, 0, 255]);
        assert_eq!(letterboxed.get_pixel(40, 40).0, [200, 100, 50, 255]);
        assert_eq!(letterboxed.get_pixel(40, 75).0, [0, 0, 0, 255]);

        // Taller 40x100 frame fitted into 80x80 -> 32x80 centered at x=24..56.
        let tall = RgbaImage::from_pixel(40, 100, image::Rgba([30, 180, 90, 255]));
        let pillarboxed = fit_sdr_image(&tall, 80, 80);
        assert_eq!(pillarboxed.dimensions(), (80, 80));
        assert_eq!(pillarboxed.get_pixel(5, 40).0, [0, 0, 0, 255]);
        assert_eq!(pillarboxed.get_pixel(40, 40).0, [30, 180, 90, 255]);
        assert_eq!(pillarboxed.get_pixel(75, 40).0, [0, 0, 0, 255]);
    }

    #[test]
    fn same_aspect_resize_fills_target_without_bars() {
        let src = RgbaImage::from_pixel(40, 20, image::Rgba([12, 34, 56, 255]));
        let scaled = fit_sdr_image(&src, 80, 40);
        assert_eq!(scaled.dimensions(), (80, 40));
        assert_eq!(scaled.get_pixel(0, 0).0, [12, 34, 56, 255]);
        assert_eq!(scaled.get_pixel(79, 39).0, [12, 34, 56, 255]);
    }
}
