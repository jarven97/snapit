//! Pure, cross-platform image, geometry, HDR, encoding, and watermark core for
//! SnapIt. Contains zero OS or display-server dependencies so both native
//! desktop crates and `wasm32` targets share identical types and algorithms.

use std::sync::{Arc, OnceLock};

pub use image::RgbaImage;
use image::imageops;

mod atomic;
mod bgra;
mod disk_image;
mod encode;
mod hdr_decode;
mod hdr_image;
mod image_source;
pub mod parallel;
mod watermark;

pub use atomic::atomic_write;
pub use bgra::{
    SharedBgra, bgra_bytes_to_rgba_image, bgra_to_rgba, bgra_to_rgba_image, bgra_to_rgba_in_place,
};
pub use disk_image::{DiskImage, cleanup_stale_disk_images};
pub use encode::{HdrPngCache, encode_png, encode_png_hdr, save_jpeg, save_png, save_png_hdr, save_webp};
use encode::HDR_CICP;
#[cfg(test)]
use encode::{BT2020_FROM_SRGB, pq_lut, pq_sample};
pub use hdr_decode::decode_hdr_png_preview;
pub use hdr_image::HdrImage;
pub use image_source::ImageSource;
pub use watermark::{
    ComposedStamp, ElementBounds, ImageWatermark, PixelRect, RasterLayer, RasterTile,
    TextWatermark, WatermarkElement, WatermarkElementKind, WatermarkPlacement, WatermarkSpec,
    blend_hdr_srgb, f16_bits_to_f32, f32_to_f16_bits, load_watermark_image,
    register_watermark_font,
};

/// A rectangle in monitor units, relative to the monitor's top-left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Region {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width < 1.0 || self.height < 1.0
    }

    pub fn scaled(&self, factor: f32) -> Self {
        Self::new(
            self.x * factor,
            self.y * factor,
            self.width * factor,
            self.height * factor,
        )
    }
}

/// Description of a physical or virtual display.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MonitorInfo {
    /// Platform display id (CGDirectDisplayID on macOS, HMONITOR on Windows).
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
}

impl MonitorInfo {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: u32,
        name: impl Into<String>,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        scale_factor: f32,
        is_primary: bool,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            x,
            y,
            width,
            height,
            scale_factor,
            is_primary,
        }
    }
}

/// An on-screen window snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct WindowInfo {
    /// Global monitor units, matching `MonitorInfo::{x,y}`.
    pub region: Region,
    /// Platform window id (CGWindowNumber or HWND).
    pub id: u64,
    /// Owning process id; 0 when the platform does not report one.
    pub pid: u32,
}

impl WindowInfo {
    pub fn new(region: Region, id: u64, pid: u32) -> Self {
        Self { region, id, pid }
    }
}

/// Clip global window rectangles to one monitor and make them monitor-relative.
pub fn clip_windows_to_monitor(windows: &[WindowInfo], monitor: &MonitorInfo) -> Vec<WindowInfo> {
    let mx = monitor.x as f32;
    let my = monitor.y as f32;
    let mw = monitor.width as f32;
    let mh = monitor.height as f32;
    windows
        .iter()
        .filter_map(|w| {
            let r = w.region;
            let x = r.x.max(mx);
            let y = r.y.max(my);
            let right = (r.x + r.width).min(mx + mw);
            let bottom = (r.y + r.height).min(my + mh);
            (right - x >= 1.0 && bottom - y >= 1.0).then(|| WindowInfo {
                region: Region::new(x - mx, y - my, right - x, bottom - y),
                ..*w
            })
        })
        .collect()
}

enum BgraBacking {
    Owned(RgbaImage),
    Shared(Arc<dyn SharedBgra>),
}

impl BgraBacking {
    fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Owned(image) => image.dimensions(),
            Self::Shared(shared) => shared.dimensions(),
        }
    }

    fn to_rgba(&self) -> RgbaImage {
        match self {
            Self::Owned(image) => bgra_to_rgba_image(image),
            Self::Shared(shared) => {
                let (width, height) = shared.dimensions();
                bgra_bytes_to_rgba_image(width, height, shared.as_bgra_bytes())
            }
        }
    }

    fn into_rgba(self) -> RgbaImage {
        match self {
            Self::Owned(image) => bgra_to_rgba_in_place(image),
            Self::Shared(shared) => {
                let (width, height) = shared.dimensions();
                bgra_bytes_to_rgba_image(width, height, shared.as_bgra_bytes())
            }
        }
    }
}

enum ScreenshotPixels {
    Rgba(Arc<RgbaImage>),
    LazyFromBgra {
        bgra: BgraBacking,
        rgba: OnceLock<Arc<RgbaImage>>,
    },
}

impl ScreenshotPixels {
    fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Rgba(image) => image.dimensions(),
            Self::LazyFromBgra { bgra, rgba } => {
                rgba.get().map_or_else(|| bgra.dimensions(), |img| img.dimensions())
            }
        }
    }

    fn rgba(&self) -> &RgbaImage {
        match self {
            Self::Rgba(image) => image,
            Self::LazyFromBgra { bgra, rgba } => rgba.get_or_init(|| Arc::new(bgra.to_rgba())),
        }
    }

    fn into_rgba(self) -> RgbaImage {
        match self {
            Self::Rgba(image) => Arc::try_unwrap(image).unwrap_or_else(|image| (*image).clone()),
            Self::LazyFromBgra { bgra, rgba } => {
                if let Some(image) = rgba.into_inner() {
                    Arc::try_unwrap(image).unwrap_or_else(|image| (*image).clone())
                } else {
                    bgra.into_rgba()
                }
            }
        }
    }
}

/// Background handle that pre-converts lazy BGRA screenshot pixels to RGBA.
pub struct RgbaWarmer(Arc<ScreenshotPixels>);

impl RgbaWarmer {
    pub fn run(self) {
        let _ = self.0.rgba();
    }
}

/// A frozen frame of one monitor.
pub struct Screenshot {
    monitor: MonitorInfo,
    pixels: Arc<ScreenshotPixels>,
    hdr: Option<Arc<HdrImage>>,
    bgra: Option<RgbaImage>,
    windows: Vec<WindowInfo>,
}

impl Screenshot {
    /// Construct a frozen frame from an externally captured RGBA buffer
    /// (for example, a Web OS canvas snapshot).
    pub fn from_rgba(monitor: MonitorInfo, image: RgbaImage, windows: Vec<WindowInfo>) -> Self {
        Self {
            monitor,
            pixels: Arc::new(ScreenshotPixels::Rgba(Arc::new(image))),
            hdr: None,
            bgra: None,
            windows,
        }
    }

    /// Construct a frozen frame with optional HDR and pre-converted BGRA buffers.
    pub fn from_captured(
        monitor: MonitorInfo,
        image: RgbaImage,
        hdr: Option<HdrImage>,
        bgra: Option<RgbaImage>,
        windows: Vec<WindowInfo>,
    ) -> Self {
        Self {
            monitor,
            pixels: Arc::new(ScreenshotPixels::Rgba(Arc::new(image))),
            hdr: hdr.map(Arc::new),
            bgra,
            windows,
        }
    }

    /// Construct a frozen frame backed by a BGRA buffer that converts lazily to
    /// RGBA on demand (used by fast native display capture paths).
    pub fn from_lazy_bgra(
        monitor: MonitorInfo,
        bgra: RgbaImage,
        hdr: Option<HdrImage>,
        windows: Vec<WindowInfo>,
    ) -> Self {
        Self {
            monitor,
            pixels: Arc::new(ScreenshotPixels::LazyFromBgra {
                bgra: BgraBacking::Owned(bgra),
                rgba: OnceLock::new(),
            }),
            hdr: hdr.map(Arc::new),
            bgra: None,
            windows,
        }
    }

    pub fn set_windows(&mut self, windows: Vec<WindowInfo>) {
        self.windows = windows;
    }

    pub fn monitor(&self) -> &MonitorInfo {
        &self.monitor
    }

    /// On-screen windows at freeze time, monitor-relative and ordered
    /// front-to-back.
    pub fn windows(&self) -> &[WindowInfo] {
        &self.windows
    }

    pub fn image(&self) -> &RgbaImage {
        self.pixels.rgba()
    }

    /// Returns a background task handle that pre-converts lazy BGRA pixels
    /// into RGBA once the freeze overlay is already visible.
    pub fn warm_rgba_task(&self) -> Option<RgbaWarmer> {
        match self.pixels.as_ref() {
            ScreenshotPixels::Rgba(_) => None,
            ScreenshotPixels::LazyFromBgra { rgba, .. } if rgba.get().is_some() => None,
            ScreenshotPixels::LazyFromBgra { .. } => Some(RgbaWarmer(Arc::clone(&self.pixels))),
        }
    }

    /// Move a GPUI-ready BGRA buffer into a caller-owned shared container `T`
    /// without cloning the pixel bytes, while keeping lazy BGRA->RGBA backing
    /// intact when this screenshot has not yet been converted to RGBA.
    pub fn share_bgra<T, F>(&mut self, wrap: F) -> Option<Arc<T>>
    where
        T: SharedBgra + 'static,
        F: FnOnce(RgbaImage) -> Arc<T>,
    {
        if let Some(bgra) = self.bgra.take() {
            return Some(wrap(bgra));
        }
        if let Some(ScreenshotPixels::LazyFromBgra { bgra, .. }) = Arc::get_mut(&mut self.pixels)
            && matches!(bgra, BgraBacking::Owned(_))
        {
            let BgraBacking::Owned(owned) =
                std::mem::replace(bgra, BgraBacking::Owned(RgbaImage::new(0, 0)))
            else {
                unreachable!()
            };
            let shared = wrap(owned);
            *bgra = BgraBacking::Shared(Arc::clone(&shared) as Arc<dyn SharedBgra>);
            return Some(shared);
        }
        None
    }

    /// The same frame as half-float scRGB, when the display is in HDR mode and
    /// the frame actually contains values above SDR white.
    pub fn hdr(&self) -> Option<&HdrImage> {
        self.hdr.as_deref()
    }

    pub fn into_image(self) -> RgbaImage {
        match Arc::try_unwrap(self.pixels) {
            Ok(pixels) => pixels.into_rgba(),
            Err(pixels) => pixels.rgba().clone(),
        }
    }

    /// Physical pixels per monitor unit.
    pub fn pixels_per_unit(&self) -> f32 {
        if self.monitor.width == 0 {
            return 1.0;
        }
        self.pixels.dimensions().0 as f32 / self.monitor.width as f32
    }

    /// Crop `region` (in monitor units) out of the frozen frame.
    pub fn crop(&self, region: Region) -> Option<RgbaImage> {
        crop_pixels(self.image(), region.scaled(self.pixels_per_unit()))
    }

    /// Physical pixel `(width, height)` that [`Self::crop`] would return for `region`.
    pub fn crop_dimensions(&self, region: Region) -> Option<(u32, u32)> {
        let (width_px, height_px) = self.pixels.dimensions();
        let (_, _, width, height) = pixel_rect(
            region.scaled(self.pixels_per_unit()),
            width_px,
            height_px,
        )?;
        Some((width, height))
    }

    /// Crop `region` (in monitor units) out of the HDR frame.
    pub fn crop_hdr(&self, region: Region) -> Option<HdrImage> {
        let hdr = self.hdr.as_ref()?;
        let (x, y, width, height) = pixel_rect(
            region.scaled(self.pixels_per_unit()),
            hdr.width(),
            hdr.height(),
        )?;
        hdr.crop(x, y, width, height)
    }
}

/// Crop a rectangle given in physical pixels, clamped to the image bounds.
pub fn crop_pixels(image: &RgbaImage, region: Region) -> Option<RgbaImage> {
    let (x, y, width, height) = pixel_rect(region, image.width(), image.height())?;
    Some(imageops::crop_imm(image, x, y, width, height).to_image())
}

/// `(x, y, width, height)` of `region` in pixels, clamped to the frame.
fn pixel_rect(region: Region, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let x = region.x.max(0.0).round() as u32;
    let y = region.y.max(0.0).round() as u32;
    let right = ((region.x + region.width).round() as u32).min(width);
    let bottom = ((region.y + region.height).round() as u32).min(height);
    (right > x && bottom > y).then_some((x, y, right - x, bottom - y))
}

#[cfg(test)]
mod tests;
