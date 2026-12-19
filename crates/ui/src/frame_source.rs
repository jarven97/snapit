//! Cross-platform frame capture abstraction used by `snapit-ui` for still capture,
//! live scrolling screenshot stitching, and live GIF/APNG recording.

use std::sync::Arc;

use gpui_kit::{Bounds, Pixels};
use snapit_core::RgbaImage;

/// Callback supplied by the host shell (`apps/web` canvas grabber, `apps/desktop`
/// screen capture, or test fixture) returning the current full-viewport RGBA frame
/// and whether it came from a live pixel readback (`true`) or fallback (`false`).
pub type FrameGrabber = Arc<dyn Fn() -> Option<(RgbaImage, bool)> + Send + Sync>;

/// Crops a logical `region` (in GPUI logical pixels) out of a physical `full`
/// frame using the given `scale` (physical pixels per logical pixel).
pub fn crop_logical_region(
    full: &RgbaImage,
    region: Bounds<Pixels>,
    scale: f32,
) -> Option<RgbaImage> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let (img_w, img_h) = full.dimensions();
    if img_w == 0 || img_h == 0 {
        return None;
    }

    let x0 = ((region.origin.x.as_f32() * scale).round().max(0.0) as u32).min(img_w - 1);
    let y0 = ((region.origin.y.as_f32() * scale).round().max(0.0) as u32).min(img_h - 1);
    let w = ((region.size.width.as_f32() * scale).round().max(1.0) as u32)
        .min(img_w.saturating_sub(x0));
    let h = ((region.size.height.as_f32() * scale).round().max(1.0) as u32)
        .min(img_h.saturating_sub(y0));
    if w < 2 || h < 2 {
        return None;
    }

    Some(image::imageops::crop_imm(full, x0, y0, w, h).to_image())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};
    use image::Rgba;

    #[test]
    fn crop_logical_region_respects_scale_and_clamps_bounds() {
        let img = RgbaImage::from_pixel(200, 100, Rgba([10, 20, 30, 255]));
        let region = Bounds::new(point(px(10.0), px(5.0)), size(px(50.0), px(25.0)));
        let cropped = crop_logical_region(&img, region, 2.0).expect("crop should succeed");
        assert_eq!(cropped.dimensions(), (100, 50));
    }
}
