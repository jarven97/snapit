//! Screen capture for SnapIt, built on `xcap`.
//!
//! Geometry is expressed in *monitor units*: the coordinate space `xcap` reports
//! for a monitor (points on macOS, physical pixels on Windows). Captured
//! images are always in physical pixels; [`Screenshot::pixels_per_unit`] maps
//! between the two.

use std::{
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow};
pub use image::RgbaImage;
use image::imageops;
use xcap::Monitor;
pub use xcap::{DynamicRange, FrameBufferPool, HdrImage, OutputSize};

mod atomic;
mod disk_image;
mod elements;
mod encode;
#[cfg(target_os = "macos")]
mod freeze;
mod hdr_decode;
mod image_source;
mod watermark;
mod windows;

pub use atomic::atomic_write;
pub use disk_image::{DiskImage, cleanup_stale_disk_images};
pub use elements::{ElementHit, ElementRole, accessibility_available, request_accessibility};
pub use encode::{HdrPngCache, encode_png, encode_png_hdr, save_jpeg, save_png, save_png_hdr};
use encode::HDR_CICP;
#[cfg(test)]
use encode::{BT2020_FROM_SRGB, pq_lut, pq_sample};
pub use hdr_decode::decode_hdr_png_preview;
pub use image_source::ImageSource;
pub use watermark::{
    ComposedStamp, ElementBounds, ImageWatermark, PixelRect, RasterLayer, RasterTile,
    TextWatermark, WatermarkElement, WatermarkElementKind, WatermarkPlacement, WatermarkSpec,
    blend_hdr_srgb, f16_bits_to_f32, f32_to_f16_bits, load_watermark_image,
};
pub use windows::WindowInfo;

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

/// Description of a physical display as reported by the OS.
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
    fn from_monitor(monitor: &Monitor) -> Result<Self> {
        Ok(Self {
            id: monitor.id()?,
            name: monitor.name().unwrap_or_default(),
            x: monitor.x()?,
            y: monitor.y()?,
            width: monitor.width()?,
            height: monitor.height()?,
            scale_factor: monitor.scale_factor().unwrap_or(1.0),
            is_primary: monitor.is_primary().unwrap_or(false),
        })
    }
}

/// A frozen frame of one monitor.
pub struct Screenshot {
    monitor: MonitorInfo,
    image: Arc<RgbaImage>,
    hdr: Option<Arc<HdrImage>>,
    bgra: Option<Arc<RgbaImage>>,
    windows: Vec<WindowInfo>,
}

impl Screenshot {
    pub fn monitor(&self) -> &MonitorInfo {
        &self.monitor
    }

    /// On-screen windows at freeze time, monitor-relative and ordered
    /// front-to-back.
    pub fn windows(&self) -> &[WindowInfo] {
        &self.windows
    }

    pub fn image(&self) -> &RgbaImage {
        &self.image
    }

    /// Take the fused GPUI-ready BGRA preview when HDR capture produced one.
    pub fn take_bgra(&mut self) -> Option<RgbaImage> {
        self.bgra
            .take()
            .and_then(|image| Arc::try_unwrap(image).ok())
    }

    /// The same frame as half-float scRGB, when the display is in HDR mode and
    /// the frame actually contains values above SDR white.
    pub fn hdr(&self) -> Option<&HdrImage> {
        self.hdr.as_deref()
    }

    pub fn into_image(self) -> RgbaImage {
        match Arc::try_unwrap(self.image) {
            Ok(image) => image,
            Err(image) => (*image).clone(),
        }
    }

    /// Physical pixels per monitor unit.
    pub fn pixels_per_unit(&self) -> f32 {
        if self.monitor.width == 0 {
            return 1.0;
        }
        self.image.width() as f32 / self.monitor.width as f32
    }

    /// Crop `region` (in monitor units) out of the frozen frame.
    pub fn crop(&self, region: Region) -> Option<RgbaImage> {
        crop_pixels(&self.image, region.scaled(self.pixels_per_unit()))
    }

    /// Physical pixel `(width, height)` that [`Self::crop`] would return for `region`.
    pub fn crop_dimensions(&self, region: Region) -> Option<(u32, u32)> {
        let (_, _, width, height) = pixel_rect(
            region.scaled(self.pixels_per_unit()),
            self.image.width(),
            self.image.height(),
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

pub fn monitors() -> Result<Vec<MonitorInfo>> {
    Monitor::all()
        .context("failed to enumerate monitors")?
        .iter()
        .map(MonitorInfo::from_monitor)
        .collect()
}

/// Reported refresh rate (Hz) of the given display, when the OS provides a
/// finite positive value.
pub fn monitor_refresh_rate(monitor_id: u32) -> Option<f32> {
    Monitor::all()
        .ok()?
        .into_iter()
        .find(|monitor| monitor.id().ok() == Some(monitor_id))
        .and_then(|monitor| monitor.frequency().ok())
        .filter(|hz| hz.is_finite() && *hz > 0.0)
}

/// Monitors worth trying in HDR, by monitor id.
///
/// Use the display's *potential* EDR headroom, not the current one.
/// `maximumExtendedDynamicRangeColorComponentValue` is process-scoped: it is
/// 1.0 unless the process opts into EDR via `NSHighDynamicRangeEnabled`, which
/// SnapIt does not, even on a fully HDR desktop. ScreenCaptureKit's HDR
/// capture reads the display directly and needs no such opt-in, so the screen
/// capability (`maximumPotentialExtendedDynamicRangeColorComponentValue`) is
/// the right predicate. Call on the main thread (AppKit requirement). Displays
/// left out keep the ordinary 8-bit freeze; the list is empty on Intel Macs
/// and below macOS 15, where the system has no public HDR capture API.
#[cfg(target_os = "macos")]
pub fn hdr_candidates() -> Vec<u32> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSNumber, NSString};

    if !cfg!(target_arch = "aarch64") || !objc2::available!(macos = 15.0) {
        log::info!(
            "HDR candidates: gated out (aarch64={} macOS15={})",
            cfg!(target_arch = "aarch64"),
            objc2::available!(macos = 15.0)
        );
        return Vec::new();
    }
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("hdr_candidates must run on the main thread");
        return Vec::new();
    };
    let result: Vec<u32> = NSScreen::screens(mtm)
        .iter()
        .filter(|screen| {
            let potential = screen.maximumPotentialExtendedDynamicRangeColorComponentValue();
            let current = screen.maximumExtendedDynamicRangeColorComponentValue();
            let pass = potential > 1.0;
            log::info!(
                "HDR candidate display: potential_edr={potential:.3} current_edr={current:.3} pass={pass}"
            );
            pass
        })
        .filter_map(|screen| {
            let number = screen
                .deviceDescription()
                .objectForKey(&NSString::from_str("NSScreenNumber"))?;
            number
                .downcast::<NSNumber>()
                .ok()
                .map(|number| number.unsignedIntValue())
        })
        .collect();
    log::info!("HDR candidate displays: {result:?}");
    result
}

/// Windows decides for itself once it asks the output for its color space, so
/// every monitor is a candidate and an SDR output costs only that query.
#[cfg(target_os = "windows")]
pub fn hdr_candidates() -> Vec<u32> {
    let result = Monitor::all()
        .map(|monitors| {
            monitors
                .iter()
                .filter_map(|monitor| monitor.id().ok())
                .collect()
        })
        .unwrap_or_default();
    log::info!("HDR candidate displays (all, Windows probes colorspace): {result:?}");
    result
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn hdr_candidates() -> Vec<u32> {
    Vec::new()
}

/// Freeze every monitor. Monitors that fail to capture are skipped; an error is
/// returned only when nothing could be captured (usually a permission problem).
///
/// `hdr_monitors` is the [`hdr_candidates`] list: only those monitors are
/// tried with an extended-range capture before the ordinary SDR freeze.
pub fn capture_all(hdr_monitors: &[u32]) -> Result<Vec<Screenshot>> {
    let monitors = Monitor::all().context("failed to enumerate monitors")?;
    let (images, mut windows) = capture_monitors(&monitors, hdr_monitors);
    // Overlay windows can already exist during the freeze, so never let this
    // process's own windows become snap targets.
    let own_pid = std::process::id();
    windows.retain(|window| window.pid != own_pid);
    let mut shots = Vec::with_capacity(monitors.len());
    let mut last_error = None;
    for (monitor, image) in monitors.iter().zip(images) {
        let shot = MonitorInfo::from_monitor(monitor).and_then(|info| {
            let captured = image?;
            Ok(Screenshot {
                monitor: info,
                image: Arc::new(captured.image),
                hdr: captured.hdr.map(Arc::new),
                bgra: captured.bgra.map(Arc::new),
                windows: Vec::new(),
            })
        });
        match shot {
            Ok(shot) => shots.push(shot),
            Err(err) => {
                log::warn!("failed to capture monitor: {err:#}");
                last_error = Some(err);
            }
        }
    }
    if shots.is_empty() {
        return Err(last_error.unwrap_or_else(|| anyhow!("no monitors found")));
    }
    for shot in &mut shots {
        shot.windows = windows::clip_to_monitor(&windows, &shot.monitor);
    }
    Ok(shots)
}

/// Capture each monitor's pixels, returning results in monitor order.
#[cfg(target_os = "macos")]
fn capture_monitors(
    monitors: &[Monitor],
    hdr_monitors: &[u32],
) -> (Vec<Result<MonitorCapture>>, Vec<WindowInfo>) {
    // A 5K frame takes long enough that multi-monitor freezes should overlap;
    // the window list is independent and runs alongside them.
    std::thread::scope(|scope| {
        let windows = scope.spawn(windows::all);
        let captures: Vec<_> = monitors
            .iter()
            .map(|monitor| {
                let display = monitor.id().ok();
                let try_hdr = display.is_some_and(|id| hdr_monitors.contains(&id));
                let capture = scope.spawn(move || capture_one(monitor, try_hdr));
                (display, capture)
            })
            .collect();
        let images = captures
            .into_iter()
            .map(|(display, capture)| {
                capture.join().unwrap_or_else(|panic| {
                    let detail = panic
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| panic.downcast_ref::<&str>().copied())
                        .unwrap_or("unknown panic payload");
                    log::error!("monitor {display:?} capture panicked: {detail}");
                    Err(anyhow!("monitor {display:?} capture panicked: {detail}"))
                })
            })
            .collect();
        (images, windows.join().unwrap_or_default())
    })
}

/// Non-macOS platforms keep the serial freeze: their monitor handles are not
/// safe to move across threads.
#[cfg(not(target_os = "macos"))]
fn capture_monitors(
    monitors: &[Monitor],
    hdr_monitors: &[u32],
) -> (Vec<Result<MonitorCapture>>, Vec<WindowInfo>) {
    let images = monitors
        .iter()
        .map(|monitor| {
            let try_hdr = monitor.id().is_ok_and(|id| hdr_monitors.contains(&id));
            capture_one(monitor, try_hdr)
        })
        .collect();
    (images, windows::all())
}

/// One monitor's pixels, with the HDR frame when the display delivered one.
struct MonitorCapture {
    image: RgbaImage,
    hdr: Option<HdrImage>,
    bgra: Option<RgbaImage>,
}

impl MonitorCapture {
    /// Keep the HDR frame only when it actually carries highlights; otherwise
    /// the SDR view is the whole capture and a 16-bit file would only be larger.
    #[cfg(target_os = "windows")]
    fn from_hdr(hdr: HdrImage) -> Self {
        let highlights = hdr.has_highlights();
        log_hdr_frame(&hdr, highlights);
        let image = hdr.to_sdr();
        let hdr = highlights.then_some(hdr);
        Self {
            image,
            hdr,
            bgra: None,
        }
    }

    #[cfg(target_os = "macos")]
    fn from_hdr_capture(capture: xcap::HdrCapture) -> Self {
        log_hdr_frame(&capture.hdr, capture.has_highlights);
        Self {
            image: capture.rgba,
            hdr: capture.has_highlights.then_some(capture.hdr),
            bgra: Some(capture.bgra),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn log_hdr_frame(hdr: &HdrImage, highlights: bool) {
    log::info!(
        "HDR frame: {}x{} white={:.1}nit sdr_white={:.1}nit has_highlights={highlights}",
        hdr.width(),
        hdr.height(),
        hdr.reference_white_nits(),
        hdr.sdr_white_nits()
    );
}

fn capture_one(monitor: &Monitor, try_hdr: bool) -> Result<MonitorCapture> {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = try_hdr;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let display = monitor.id().unwrap_or(0);
        if try_hdr {
            #[cfg(target_os = "macos")]
            let captured = monitor
                .capture_image_hdr_with_preview()
                .map(MonitorCapture::from_hdr_capture);
            #[cfg(target_os = "windows")]
            let captured = monitor.capture_image_hdr().map(MonitorCapture::from_hdr);
            match captured {
                Ok(capture) => {
                    log::info!(
                        "display {display}: HDR capture OK {}x{}",
                        capture.image.width(),
                        capture.image.height()
                    );
                    return Ok(capture);
                }
                Err(xcap::XCapError::NotSupported) => {
                    log::info!(
                        "display {display}: HDR capture NotSupported (system/panel reported no HDR) -> SDR"
                    );
                }
                Err(err) => log::warn!(
                    "display {display}: HDR capture failed ({err:#}); falling back to SDR"
                ),
            }
        } else {
            log::info!("display {display}: not an HDR candidate -> SDR");
        }
    }
    capture_sdr(monitor)
}

#[cfg(target_os = "macos")]
fn capture_sdr(monitor: &Monitor) -> Result<MonitorCapture> {
    freeze::display(monitor)
        .or_else(|err| {
            log::warn!("fast freeze failed ({err:#}); falling back to xcap");
            monitor.capture_image().map_err(anyhow::Error::from)
        })
        .map(|image| MonitorCapture {
            image,
            hdr: None,
            bgra: None,
        })
}

#[cfg(not(target_os = "macos"))]
fn capture_sdr(monitor: &Monitor) -> Result<MonitorCapture> {
    monitor
        .capture_image()
        .map(|image| MonitorCapture {
            image,
            hdr: None,
            bgra: None,
        })
        .map_err(anyhow::Error::from)
}

/// Accessibility hit-test chain under a global point, the element under the
/// pointer first, in global monitor units. `window` is the window under the
/// cursor (see [`Screenshot::windows`]); platforms without an element API
/// return nothing.
pub fn elements_at(window: WindowInfo, x: f32, y: f32) -> Vec<ElementHit> {
    elements::at(window, x, y)
}

/// Cheap, non-prompting check for screen-recording permission. macOS answers
/// from TCC state without capturing a frame; other platforms have no separate
/// permission gate and always grant. Callers use this instead of a throwaway
/// full-screen capture, which costs ~10 ms and is only needed when a recorder
/// never receives a frame at all.
pub fn screen_recording_granted() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2_core_graphics::CGPreflightScreenCaptureAccess()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Live capture of a region (in monitor units) of one monitor.
pub struct RegionCapturer {
    monitor: Monitor,
    region: Region,
}

impl RegionCapturer {
    pub fn new(monitor_id: u32, region: Region) -> Result<Self> {
        let (monitor, region) = resolve_region(monitor_id, region)?;
        Ok(Self { monitor, region })
    }

    pub fn capture(&self) -> Result<RgbaImage> {
        let r = self.region;
        Ok(self
            .monitor
            .capture_region(r.x as u32, r.y as u32, r.width as u32, r.height as u32)?)
    }
}

/// A frame from [`LiveRecorder`], cropped to the recorded region.
pub struct LiveFrame {
    pub data: LiveFrameData,
    /// Time since the recorder was created, on the recorder's own clock.
    pub timestamp: Duration,
}

/// The pixel payload of a live frame. A recorder delivers one variant for its
/// whole session: HDR when the display and the platform support it and the
/// caller asked for it, SDR otherwise.
pub enum LiveFrameData {
    Sdr(RgbaImage),
    Hdr(HdrImage),
}

/// Outcome of waiting for the next frame.
pub enum LiveFrameWait {
    Frame(LiveFrame),
    Timeout,
    Disconnected,
}

/// Hardware-paced capture of a region, backed by xcap's platform recorder.
///
/// Unlike repeated [`RegionCapturer`] screenshots, the platform captures and
/// converts frames itself. The receiver blocks, so use [`Self::recv_timeout`]
/// when the caller also has to notice a stop request.
pub struct LiveRecorder {
    recorder: xcap::VideoRecorder,
    frames: Receiver<xcap::Frame>,
}

impl LiveRecorder {
    pub fn start(monitor_id: u32, region: Region, fps: u32) -> Result<Self> {
        Self::start_with(
            monitor_id,
            region,
            fps,
            false,
            OutputSize::Native,
            DynamicRange::Sdr,
        )
    }

    /// `output_size` states the intent, not a pixel number: `Logical` asks for
    /// frames at the selection's monitor-unit size (macOS compositor scaling),
    /// `Native` for physical pixels. It is best-effort — DXGI ignores it and
    /// the platform may still deliver native frames — so callers must keep
    /// their own downscale as a fallback.
    ///
    /// `fps` sets the frame-rate cap (`0` requests the monitor's native
    /// refresh rate).
    ///
    /// `dynamic_range` is best-effort the same way: `Hdr` asks for extended
    /// range frames where the display and platform support them, and the
    /// recorder silently delivers SDR frames otherwise.
    pub fn start_with(
        monitor_id: u32,
        region: Region,
        fps: u32,
        captures_cursor: bool,
        output_size: OutputSize,
        dynamic_range: DynamicRange,
    ) -> Result<Self> {
        Self::start_with_tuning(
            monitor_id,
            region,
            fps,
            captures_cursor,
            output_size,
            dynamic_range,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_with_tuning(
        monitor_id: u32,
        region: Region,
        fps: u32,
        captures_cursor: bool,
        output_size: OutputSize,
        dynamic_range: DynamicRange,
        channel_capacity: Option<usize>,
        buffer_pool: Option<FrameBufferPool>,
    ) -> Result<Self> {
        let (monitor, region) = resolve_region(monitor_id, region)?;
        let mut options = xcap::VideoRecorderOptions::default()
            .fps(fps)
            .region(xcap::CaptureRegion {
                x: region.x as u32,
                y: region.y as u32,
                width: region.width as u32,
                height: region.height as u32,
            })
            .captures_cursor(captures_cursor)
            // The overlay and the recording bar belong to this process; the
            // platform recorder must leave them out of the frames.
            .excludes_own_windows(true)
            .output_size(output_size)
            .dynamic_range(dynamic_range);
        if let Some(capacity) = channel_capacity {
            options = options.channel_capacity(capacity);
        }
        if let Some(pool) = buffer_pool {
            options = options.buffer_pool(pool);
        }
        let (recorder, frames) = monitor.video_recorder_with_options(options)?;
        recorder.start()?;
        Ok(Self { recorder, frames })
    }

    pub fn recv_timeout(&self, timeout: Duration) -> LiveFrameWait {
        match self.frames.recv_timeout(timeout) {
            Ok(frame) => {
                let data = match frame.hdr {
                    Some(hdr) => LiveFrameData::Hdr(hdr),
                    None => match RgbaImage::from_raw(frame.width, frame.height, frame.raw) {
                        Some(image) => LiveFrameData::Sdr(image),
                        None => {
                            log::warn!("recorder delivered a frame with mismatched dimensions");
                            return LiveFrameWait::Timeout;
                        }
                    },
                };
                LiveFrameWait::Frame(LiveFrame {
                    data,
                    timestamp: frame.timestamp,
                })
            }
            Err(RecvTimeoutError::Timeout) => LiveFrameWait::Timeout,
            Err(RecvTimeoutError::Disconnected) => LiveFrameWait::Disconnected,
        }
    }

    /// Stop the platform capture. Dropping the receiver also releases a
    /// producer blocked on the next frame.
    pub fn stop(self) -> Result<()> {
        let Self { recorder, frames } = self;
        // Wake a producer blocked on a full channel before asking the platform
        // to stop; stopCapture may wait for that producer's callback to return.
        drop(frames);
        recorder.stop()?;
        Ok(())
    }
}

fn resolve_region(monitor_id: u32, region: Region) -> Result<(Monitor, Region)> {
    let monitor = Monitor::all()?
        .into_iter()
        .find(|monitor| monitor.id().ok() == Some(monitor_id))
        .ok_or_else(|| anyhow!("monitor {monitor_id} not found"))?;
    let width = monitor.width()? as f32;
    let height = monitor.height()? as f32;
    let x = region.x.clamp(0.0, width - 1.0).floor();
    let y = region.y.clamp(0.0, height - 1.0).floor();
    let region = Region::new(
        x,
        y,
        region.width.min(width - x).floor().max(1.0),
        region.height.min(height - y).floor().max(1.0),
    );
    Ok((monitor, region))
}


#[cfg(test)]
mod tests;
