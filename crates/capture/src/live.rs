//! Live region capture and hardware-paced video recording streams.

use std::{sync::mpsc::RecvTimeoutError, time::Duration};

use anyhow::{Result, anyhow};
use image::RgbaImage;
use xcap::{DynamicRange, FrameBufferPool, FrameReceiver, Monitor, OutputSize};

use crate::{HdrImage, Region, hdr_from_xcap};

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

/// Hardware-paced capture of a monitor region or an individual application window.
///
/// Unlike repeated [`RegionCapturer`] screenshots, the platform captures and
/// converts frames itself. The receiver blocks, so use [`Self::recv_timeout`]
/// when the caller also has to notice a stop request.
pub struct LiveRecorder {
    backend: RecorderBackend,
}

enum RecorderBackend {
    Monitor {
        recorder: xcap::VideoRecorder,
        frames: FrameReceiver,
    },
    #[cfg(target_os = "macos")]
    MacWindow(crate::window_live_macos::MacWindowRecorder),
    #[cfg(target_os = "windows")]
    WinWindow(crate::window_live_windows::WinWindowRecorder),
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
        if fps > 0 {
            options = options.fps(fps);
        }
        if let Some(capacity) = channel_capacity {
            options = options.channel_capacity(capacity);
        }
        if let Some(pool) = buffer_pool {
            options = options.buffer_pool(pool);
        }
        let (recorder, frames) = if fps == 0 {
            monitor.video_recorder_with_native_fps(options)?
        } else {
            monitor.video_recorder_with_options(options)?
        };
        recorder.start()?;
        Ok(Self {
            backend: RecorderBackend::Monitor { recorder, frames },
        })
    }

    /// Start capturing an individual application window (`window_id` from
    /// [`crate::WindowInfo::id`]), isolated from overlapping windows and
    /// tracking the window if it moves or resizes.
    #[allow(clippy::too_many_arguments)]
    pub fn start_window_with_tuning(
        window_id: u64,
        monitor_id: u32,
        fps: u32,
        captures_cursor: bool,
        output_size: OutputSize,
        _dynamic_range: DynamicRange,
        channel_capacity: Option<usize>,
        buffer_pool: Option<FrameBufferPool>,
    ) -> Result<Self> {
        #[cfg(target_os = "macos")]
        {
            let recorder = crate::window_live_macos::MacWindowRecorder::start(
                window_id,
                monitor_id,
                fps,
                captures_cursor,
                output_size,
                channel_capacity,
                buffer_pool,
            )?;
            Ok(Self {
                backend: RecorderBackend::MacWindow(recorder),
            })
        }
        #[cfg(target_os = "windows")]
        {
            let _ = (monitor_id, output_size);
            let recorder = crate::window_live_windows::WinWindowRecorder::start(
                window_id,
                fps,
                captures_cursor,
                channel_capacity,
                buffer_pool,
            )?;
            Ok(Self {
                backend: RecorderBackend::WinWindow(recorder),
            })
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = (
                window_id,
                monitor_id,
                fps,
                captures_cursor,
                output_size,
                channel_capacity,
                buffer_pool,
            );
            Err(anyhow!(
                "single-window recording is not supported on this platform"
            ))
        }
    }

    /// Whether the underlying platform stream already renders the mouse cursor
    /// into delivered frames.
    pub fn captures_cursor_natively(&self) -> bool {
        match &self.backend {
            RecorderBackend::Monitor { .. } => cfg!(target_os = "macos"),
            #[cfg(target_os = "macos")]
            RecorderBackend::MacWindow(_) => true,
            #[cfg(target_os = "windows")]
            RecorderBackend::WinWindow(recorder) => recorder.captures_cursor_natively(),
        }
    }

    pub fn recv_timeout(&self, timeout: Duration) -> LiveFrameWait {
        match &self.backend {
            RecorderBackend::Monitor { frames, .. } => match frames.recv_timeout(timeout) {
                Ok(frame) => {
                    let data = match frame.hdr {
                        Some(hdr) => LiveFrameData::Hdr(hdr_from_xcap(hdr)),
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
            },
            #[cfg(target_os = "macos")]
            RecorderBackend::MacWindow(recorder) => recorder.recv_timeout(timeout),
            #[cfg(target_os = "windows")]
            RecorderBackend::WinWindow(recorder) => recorder.recv_timeout(timeout),
        }
    }

    /// Stop the platform capture. Dropping the receiver also releases a
    /// producer blocked on the next frame.
    pub fn stop(self) -> Result<()> {
        match self.backend {
            RecorderBackend::Monitor { recorder, frames } => {
                // Wake a producer blocked on a full channel before asking the platform
                // to stop; stopCapture may wait for that producer's callback to return.
                drop(frames);
                recorder.stop()?;
                Ok(())
            }
            #[cfg(target_os = "macos")]
            RecorderBackend::MacWindow(recorder) => recorder.stop(),
            #[cfg(target_os = "windows")]
            RecorderBackend::WinWindow(recorder) => recorder.stop(),
        }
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


