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
        pack_strided_rows(raw, &mut pixels, row_bytes, height, stride);
        pixels
    };
    RgbaImage::from_raw(width as u32, height as u32, pixels)
        .ok_or_else(|| anyhow!("BGRA buffer is the wrong size"))
}

fn pack_strided_rows(src: &[u8], dst: &mut Vec<u8>, row_bytes: usize, height: usize, stride: usize) {
    for row in 0..height {
        let at = row * stride;
        dst.extend_from_slice(&src[at..at + row_bytes]);
    }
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

