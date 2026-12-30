//! Native OS screen capture for SnapIt, built on `xcap` and `snapit-core`.
//!
//! All cross-platform data types, HDR math, encoding, and watermarks live in
//! `snapit-core` and are re-exported here for native callers.

use anyhow::{Context as _, Result, anyhow};
use xcap::Monitor;
pub use xcap::{DynamicRange, FrameBufferPool, OutputSize};

pub use snapit_core::*;

mod elements;
#[cfg(target_os = "macos")]
mod freeze;
mod live;
#[cfg(target_os = "macos")]
mod window_live_macos;
#[cfg(target_os = "windows")]
mod window_live_windows;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod window_queue;
mod windows;

pub use elements::{ElementHit, ElementRole, accessibility_available, request_accessibility};
pub use live::{LiveFrame, LiveFrameData, LiveFrameWait, LiveRecorder, RegionCapturer};

pub(crate) fn hdr_from_xcap(hdr: xcap::HdrImage) -> HdrImage {
    let width = hdr.width();
    let height = hdr.height();
    let white = hdr.reference_white_nits();
    let sdr_white = hdr.sdr_white_nits();
    HdrImage::new(width, height, hdr.into_bytes(), white).with_sdr_white(sdr_white)
}

fn monitor_info_from_xcap(monitor: &Monitor) -> Result<MonitorInfo> {
    Ok(MonitorInfo::new(
        monitor.id()?,
        monitor.name().unwrap_or_default(),
        monitor.x()?,
        monitor.y()?,
        monitor.width()?,
        monitor.height()?,
        monitor.scale_factor().unwrap_or(1.0),
        monitor.is_primary().unwrap_or(false),
    ))
}

pub fn monitors() -> Result<Vec<MonitorInfo>> {
    Monitor::all()
        .context("failed to enumerate monitors")?
        .iter()
        .map(monitor_info_from_xcap)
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
pub fn capture_all(hdr_monitors: &[u32]) -> Result<Vec<Screenshot>> {
    let monitors = Monitor::all().context("failed to enumerate monitors")?;
    let (images, mut windows) = capture_monitors(&monitors, hdr_monitors);
    let own_pid = std::process::id();
    windows.retain(|window| window.pid != own_pid);
    let mut shots = Vec::with_capacity(monitors.len());
    let mut last_error = None;
    for (monitor, image) in monitors.iter().zip(images) {
        let shot = monitor_info_from_xcap(monitor).and_then(|info| {
            let captured = image?;
            let shot = match (captured.image, captured.bgra) {
                (Some(image), bgra) => {
                    Screenshot::from_captured(info, image, captured.hdr, bgra, Vec::new())
                }
                #[cfg(target_os = "macos")]
                (None, Some(bgra)) => {
                    Screenshot::from_lazy_bgra(info, bgra, captured.hdr, Vec::new())
                }
                #[cfg(not(target_os = "macos"))]
                (None, _) => unreachable!("non-macOS capture always yields RGBA"),
                #[cfg(target_os = "macos")]
                (None, None) => unreachable!("capture_sdr yields either RGBA or BGRA"),
            };
            Ok(shot)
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
        let clipped = clip_windows_to_monitor(&windows, shot.monitor());
        shot.set_windows(clipped);
    }
    Ok(shots)
}

#[cfg(target_os = "macos")]
fn capture_monitors(
    monitors: &[Monitor],
    hdr_monitors: &[u32],
) -> (Vec<Result<MonitorCapture>>, Vec<WindowInfo>) {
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

struct MonitorCapture {
    image: Option<RgbaImage>,
    hdr: Option<HdrImage>,
    bgra: Option<RgbaImage>,
}

impl MonitorCapture {
    #[cfg(target_os = "windows")]
    fn from_hdr(hdr: xcap::HdrImage) -> Self {
        let hdr = hdr_from_xcap(hdr);
        let highlights = hdr.has_highlights();
        log_hdr_frame(&hdr, highlights);
        let image = hdr.to_sdr();
        let hdr = highlights.then_some(hdr);
        Self {
            image: Some(image),
            hdr,
            bgra: None,
        }
    }

    #[cfg(target_os = "macos")]
    fn from_hdr_capture(capture: xcap::HdrCapture) -> Self {
        let hdr = hdr_from_xcap(capture.hdr);
        log_hdr_frame(&hdr, capture.has_highlights);
        let (width, height) = capture.rgba.dimensions();
        let bgra = RgbaImage::from_raw(width, height, capture.bgra);
        Self {
            image: Some(capture.rgba),
            hdr: capture.has_highlights.then_some(hdr),
            bgra,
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
                    if let Some(image) = capture.image.as_ref().or(capture.bgra.as_ref()) {
                        log::info!(
                            "display {display}: HDR capture OK {}x{}",
                            image.width(),
                            image.height()
                        );
                    }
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
    match freeze::display_bgra(monitor) {
        Ok(bgra) => Ok(MonitorCapture {
            image: None,
            hdr: None,
            bgra: Some(bgra),
        }),
        Err(err) => {
            log::warn!("fast freeze failed ({err:#}); falling back to xcap");
            monitor
                .capture_image()
                .map(|image| MonitorCapture {
                    image: Some(image),
                    hdr: None,
                    bgra: None,
                })
                .map_err(anyhow::Error::from)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn capture_sdr(monitor: &Monitor) -> Result<MonitorCapture> {
    monitor
        .capture_image()
        .map(|image| MonitorCapture {
            image: Some(image),
            hdr: None,
            bgra: None,
        })
        .map_err(anyhow::Error::from)
}

pub fn elements_at(window: WindowInfo, x: f32, y: f32) -> Vec<ElementHit> {
    elements::at(window, x, y)
}

/// Current bounds of an on-screen window in global monitor units, or `None`
/// if the window no longer exists, is hidden, or is minimized.
pub fn window_bounds(window_id: u64) -> Option<Region> {
    windows::bounds(window_id)
}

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
