//! macOS single-window live recording via `ScreenCaptureKit`.
//!
//! Uses `SCContentFilter::initWithDesktopIndependentWindow` so the recorded
//! stream isolates the chosen application window regardless of other windows
//! overlapping it, window movement across displays, or resize.

use std::{
    ffi::c_void,
    slice,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_core_foundation::{
    CFDictionary, CFGetTypeID, CFNumber, CFNumberType, CGRect, CFType, ConcreteType as _,
};
use objc2_core_graphics::CGRectMakeWithDictionaryRepresentation;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetDataSize, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA as PIXEL_FORMAT_32BGRA,
};
use objc2_foundation::{NSError, NSObject, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamFrameInfoContentRect, SCStreamFrameInfoScaleFactor, SCStreamOutput, SCStreamOutputType,
};
use xcap::{FrameBufferPool, Monitor, OutputSize};

use crate::{
    LiveFrameWait,
    window_queue::{RawWindowFrame, WindowFrameQueue, bgra_to_rgba_into},
};

const START_TIMEOUT: Duration = Duration::from_secs(5);

struct PixelBufferLock<'a>(&'a CVPixelBuffer);

impl Drop for PixelBufferLock<'_> {
    fn drop(&mut self) {
        // SAFETY: Matching unlock for a successful `CVPixelBufferLockBaseAddress`.
        unsafe {
            CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly);
        }
    }
}

fn error_message(error: &NSError) -> String {
    error.localizedDescription().to_string()
}

fn shareable_content() -> Result<Retained<SCShareableContent>> {
    let (tx, rx) = sync_channel::<std::result::Result<Retained<SCShareableContent>, String>>(1);
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let result = if !error.is_null() {
                // SAFETY: ScreenCaptureKit guarantees `error` is a valid `NSError` when non-null.
                Err(error_message(unsafe { &*error }))
            } else if content.is_null() {
                Err("ScreenCaptureKit returned no shareable content".into())
            } else {
                // SAFETY: `content` is a valid non-null `SCShareableContent` passed to the block.
                unsafe { Retained::retain(content) }
                    .ok_or_else(|| "failed to retain ScreenCaptureKit content".into())
            };
            let _ = tx.send(result);
        },
    );
    // SAFETY: `handler` is a valid ObjC block; we wait for it before returning.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true,
            false,
            &handler,
        );
    }
    match rx.recv_timeout(START_TIMEOUT) {
        Ok(Ok(content)) => Ok(content),
        Ok(Err(message)) => Err(anyhow!("{message}")),
        Err(_) => Err(anyhow!(
            "ScreenCaptureKit did not return shareable content in time"
        )),
    }
}

fn display_scale_factor(monitor_id: u32) -> f64 {
    Monitor::all()
        .ok()
        .and_then(|monitors| {
            monitors
                .into_iter()
                .find(|m| m.id().ok() == Some(monitor_id))
                .and_then(|m| m.scale_factor().ok())
        })
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .map(f64::from)
        .unwrap_or(1.0)
}

/// Extract the active window content rectangle `(x, y, w, h)` in surface pixels
/// from `CMSampleBuffer` attachments when ScreenCaptureKit letterboxes a resized
/// window inside its fixed output buffer.
fn content_pixel_rect(
    sample_buffer: &CMSampleBuffer,
    buf_width: usize,
    buf_height: usize,
) -> (usize, usize, usize, usize) {
    let full = (0, 0, buf_width, buf_height);
    // SAFETY: `sample_buffer` is a live `CMSampleBuffer` passed to the output callback.
    let Some(attachments) = (unsafe { sample_buffer.sample_attachments_array(false) }) else {
        return full;
    };
    if attachments.count() == 0 {
        return full;
    }
    // SAFETY: `attachments.count() > 0`, so index 0 is in bounds.
    let entry = unsafe { attachments.value_at_index(0) };
    if entry.is_null() {
        return full;
    }
    // SAFETY: CoreFoundation attachment entries are CFType objects owned by `attachments`.
    let cf_type = unsafe { &*(entry as *const CFType) };
    if CFGetTypeID(Some(cf_type)) != CFDictionary::type_id() {
        return full;
    }
    // SAFETY: Verified `CFDictionary` by `CFGetTypeID`.
    let dict = unsafe { &*(entry as *const CFDictionary) };

    let content_key: *const c_void =
        (unsafe { SCStreamFrameInfoContentRect } as *const NSString).cast();
    // SAFETY: `dict` is a valid `CFDictionary` and `SCStreamFrameInfoContentRect` is a static NSString/CFString.
    let rect_ptr = unsafe { dict.value(content_key) };
    if rect_ptr.is_null() {
        return full;
    }
    // SAFETY: `rect_ptr` is a non-null CFType borrowed from `dict`.
    let rect_cf = unsafe { &*(rect_ptr as *const CFType) };
    if CFGetTypeID(Some(rect_cf)) != CFDictionary::type_id() {
        return full;
    }
    // SAFETY: Verified `CFDictionary` by `CFGetTypeID`.
    let rect_dict = unsafe { &*(rect_ptr as *const CFDictionary) };
    let mut rect = CGRect::default();
    // SAFETY: `rect_dict` is a verified `CFDictionary` and `rect` is a valid out-pointer.
    if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(rect_dict), &mut rect) } {
        return full;
    }
    if rect.size.width < 1.0 || rect.size.height < 1.0 {
        return full;
    }

    let scale_key: *const c_void =
        (unsafe { SCStreamFrameInfoScaleFactor } as *const NSString).cast();
    // SAFETY: `dict` is valid and `SCStreamFrameInfoScaleFactor` is a static NSString/CFString.
    let scale_ptr = unsafe { dict.value(scale_key) };
    let reported_scale = if !scale_ptr.is_null() {
        // SAFETY: `scale_ptr` is a non-null CFType borrowed from `dict`.
        let scale_cf = unsafe { &*(scale_ptr as *const CFType) };
        if CFGetTypeID(Some(scale_cf)) == CFNumber::type_id() {
            // SAFETY: Verified `CFNumber` by `CFGetTypeID`.
            let num = unsafe { &*(scale_ptr as *const CFNumber) };
            let mut val = 0.0f64;
            // SAFETY: `val` matches `CFNumberType::Float64Type`.
            unsafe { num.value(CFNumberType::Float64Type, (&mut val as *mut f64).cast()) }
                .then_some(val)
                .filter(|v| v.is_finite() && *v > 0.0)
        } else {
            None
        }
    } else {
        None
    };

    let right_pt = rect.origin.x + rect.size.width;
    let bottom_pt = rect.origin.y + rect.size.height;
    let scale = match reported_scale {
        Some(s)
            if right_pt * s <= buf_width as f64 + 1.5
                && bottom_pt * s <= buf_height as f64 + 1.5 =>
        {
            s
        }
        _ if right_pt <= buf_width as f64 + 1.5 && bottom_pt <= buf_height as f64 + 1.5 => 1.0,
        _ => return full,
    };

    let cx = ((rect.origin.x * scale).round().max(0.0) as usize).min(buf_width.saturating_sub(1));
    let cy = ((rect.origin.y * scale).round().max(0.0) as usize).min(buf_height.saturating_sub(1));
    let cw = ((rect.size.width * scale).round().max(0.0) as usize).min(buf_width - cx);
    let ch = ((rect.size.height * scale).round().max(0.0) as usize).min(buf_height - cy);
    if cw < 2 || ch < 2 {
        return full;
    }
    (cx, cy, cw, ch)
}

struct WindowStreamVars {
    running: Arc<AtomicBool>,
    stopped_by_system: Arc<AtomicBool>,
    queue: Arc<WindowFrameQueue>,
    created: Instant,
    buffer_pool: Option<FrameBufferPool>,
    unsupported_format_logged: AtomicU32,
}

impl WindowStreamVars {
    unsafe fn capture(&self, sample_buffer: &CMSampleBuffer) {
        if !self.running.load(Ordering::Acquire) {
            return;
        }
        let timestamp = self.created.elapsed();
        // SAFETY: `sample_buffer` is a valid `CMSampleBuffer` delivered by ScreenCaptureKit.
        let Some(pixel_buffer) = (unsafe { CMSampleBuffer::image_buffer(sample_buffer) }) else {
            return;
        };
        // SAFETY: `pixel_buffer` is a valid retained `CVPixelBuffer`.
        if unsafe { CVPixelBufferLockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly) }
            != 0
        {
            return;
        }
        let _lock = PixelBufferLock(&pixel_buffer);

        let format_type = CVPixelBufferGetPixelFormatType(&pixel_buffer);
        if format_type != PIXEL_FORMAT_32BGRA {
            if self
                .unsupported_format_logged
                .compare_exchange(0, format_type, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                log::error!(
                    "unexpected ScreenCaptureKit window pixel format 0x{format_type:08X}, expected BGRA"
                );
            }
            return;
        }
        let width = CVPixelBufferGetWidth(&pixel_buffer);
        let height = CVPixelBufferGetHeight(&pixel_buffer);
        if width == 0 || height == 0 {
            return;
        }
        let bytes_per_row = CVPixelBufferGetBytesPerRow(&pixel_buffer);
        let size = CVPixelBufferGetDataSize(&pixel_buffer);
        let base_address = CVPixelBufferGetBaseAddress(&pixel_buffer);
        let Some(row_len) = width.checked_mul(4) else {
            return;
        };
        let Some(min_size) = (height - 1)
            .checked_mul(bytes_per_row)
            .and_then(|offset| offset.checked_add(row_len))
        else {
            return;
        };
        if base_address.is_null() || bytes_per_row < row_len || size < min_size {
            return;
        }
        // SAFETY: `pixel_buffer` is read-locked for the lifetime of `_lock`,
        // `base_address` is non-null, and `size >= min_size`.
        let data = unsafe { slice::from_raw_parts(base_address.cast::<u8>(), size) };
        let (cx, cy, cw, ch) = content_pixel_rect(sample_buffer, width, height);
        let (Ok(out_w), Ok(out_h)) = (u32::try_from(cw), u32::try_from(ch)) else {
            return;
        };
        let start_offset = cy * bytes_per_row + cx * 4;
        let raw = bgra_to_rgba_into(
            &data[start_offset..],
            cw,
            ch,
            bytes_per_row,
            self.buffer_pool.as_ref(),
        );
        self.queue.push(RawWindowFrame {
            width: out_w,
            height: out_h,
            raw,
            timestamp,
        });
    }

    fn on_stopped(&self, error: &NSError) {
        log::info!(
            "ScreenCaptureKit window stream stopped by system: {}",
            error_message(error)
        );
        self.running.store(false, Ordering::Release);
        self.stopped_by_system.store(true, Ordering::Release);
        self.queue.close();
    }

    fn on_inactive(&self) {
        log::info!("ScreenCaptureKit window stream became inactive (window closed)");
        self.running.store(false, Ordering::Release);
        self.queue.close();
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SnapItWindowStreamHandler"]
    #[ivars = WindowStreamVars]
    struct WindowStreamHandler;

    unsafe impl NSObjectProtocol for WindowStreamHandler {}

    unsafe impl SCStreamOutput for WindowStreamHandler {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        #[allow(non_snake_case)]
        unsafe fn stream_didOutputSampleBuffer_ofType(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            of_type: SCStreamOutputType,
        ) {
            if of_type == SCStreamOutputType::Screen {
                // SAFETY: ScreenCaptureKit passes a valid `CMSampleBuffer` for screen output.
                unsafe { self.ivars().capture(sample_buffer) };
            }
        }
    }

    unsafe impl SCStreamDelegate for WindowStreamHandler {
        #[unsafe(method(stream:didStopWithError:))]
        #[allow(non_snake_case)]
        unsafe fn stream_didStopWithError(&self, _stream: &SCStream, error: &NSError) {
            self.ivars().on_stopped(error);
        }

        #[unsafe(method(streamDidBecomeInactive:))]
        #[allow(non_snake_case)]
        unsafe fn streamDidBecomeInactive(&self, _stream: &SCStream) {
            self.ivars().on_inactive();
        }
    }
);

impl WindowStreamHandler {
    fn new(
        running: Arc<AtomicBool>,
        stopped_by_system: Arc<AtomicBool>,
        queue: Arc<WindowFrameQueue>,
        created: Instant,
        buffer_pool: Option<FrameBufferPool>,
    ) -> Retained<Self> {
        let this = Self::alloc().set_ivars(WindowStreamVars {
            running,
            stopped_by_system,
            queue,
            created,
            buffer_pool,
            unsupported_format_logged: AtomicU32::new(0),
        });
        // SAFETY: `NSObject`'s designated initializer `init` is safe on an allocated subclass.
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) struct MacWindowRecorder {
    stream: Retained<SCStream>,
    handler: Retained<WindowStreamHandler>,
    _dispatch_queue: Retained<DispatchQueue>,
    running: Arc<AtomicBool>,
    stopped_by_system: Arc<AtomicBool>,
    queue: Arc<WindowFrameQueue>,
    stopped: bool,
}

impl MacWindowRecorder {
    pub(crate) fn start(
        window_id: u64,
        monitor_id: u32,
        fps: u32,
        captures_cursor: bool,
        output_size: OutputSize,
        channel_capacity: Option<usize>,
        buffer_pool: Option<FrameBufferPool>,
    ) -> Result<Self> {
        let target_id = u32::try_from(window_id)
            .ok()
            .filter(|&id| id != 0)
            .ok_or_else(|| anyhow!("invalid macOS window id {window_id}"))?;
        let content = shareable_content()?;
        // SAFETY: `content` is a valid `SCShareableContent` returned by ScreenCaptureKit.
        let sc_window = unsafe {
            content
                .windows()
                .iter()
                .find(|window| window.windowID() == target_id)
        }
        .ok_or_else(|| anyhow!("window {window_id} is no longer available for capture"))?;

        // SAFETY: `sc_window` is a valid retained `SCWindow`.
        if !unsafe { sc_window.isOnScreen() } {
            anyhow::bail!("window {window_id} is minimized or off-screen");
        }
        let frame = unsafe { sc_window.frame() };
        if frame.size.width < 1.0 || frame.size.height < 1.0 {
            anyhow::bail!("window {window_id} has empty dimensions");
        }
        let scale = match output_size {
            OutputSize::Logical => 1.0,
            OutputSize::Native => display_scale_factor(monitor_id),
        };
        let output_width = ((frame.size.width * scale).round() as usize).max(2);
        let output_height = ((frame.size.height * scale).round() as usize).max(2);

        let created = Instant::now();
        let queue = WindowFrameQueue::new(channel_capacity.unwrap_or(2), fps, buffer_pool.clone());
        let running = Arc::new(AtomicBool::new(false));
        let stopped_by_system = Arc::new(AtomicBool::new(false));
        let handler = WindowStreamHandler::new(
            running.clone(),
            stopped_by_system.clone(),
            queue.clone(),
            created,
            buffer_pool,
        );
        let dispatch_queue =
            DispatchQueue::new("SnapItWindowStreamOutput", DispatchQueueAttr::SERIAL);

        // SAFETY: ScreenCaptureKit APIs are called with valid retained objects
        // and checked before starting the stream.
        let stream = unsafe {
            let filter = SCContentFilter::initWithDesktopIndependentWindow(
                SCContentFilter::alloc(),
                &sc_window,
            );
            let config = SCStreamConfiguration::new();
            config.setWidth(output_width);
            config.setHeight(output_height);
            config.setPixelFormat(PIXEL_FORMAT_32BGRA);
            config.setScalesToFit(true);
            config.setShowsCursor(captures_cursor);
            config.setQueueDepth(4);
            if fps > 0 {
                config.setMinimumFrameInterval(CMTime::new(1, fps.clamp(1, 360) as i32));
            }
            if objc2::available!(macos = 14.0) {
                config.setIgnoreShadowsSingleWindow(true);
                config.setPreservesAspectRatio(true);
            }
            let delegate: &ProtocolObject<dyn SCStreamDelegate> =
                ProtocolObject::from_ref(&*handler);
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(delegate),
            );
            let output: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*handler);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    output,
                    SCStreamOutputType::Screen,
                    Some(&dispatch_queue),
                )
                .map_err(|err| anyhow!("failed to attach window stream output: {}", error_message(&err)))?;
            stream
        };

        running.store(true, Ordering::Release);
        let (tx, rx) = sync_channel::<std::result::Result<(), String>>(1);
        let completion = RcBlock::new(move |error: *mut NSError| {
            let result = if error.is_null() {
                Ok(())
            } else {
                // SAFETY: Non-null `error` is a valid `NSError` supplied by ScreenCaptureKit.
                Err(error_message(unsafe { &*error }))
            };
            let _ = tx.send(result);
        });
        // SAFETY: `stream` and `completion` are valid for the async start call.
        unsafe {
            stream.startCaptureWithCompletionHandler(Some(&completion));
        }
        drop(completion);

        match rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => {
                log::info!(
                    "macOS window capture started: window_id={window_id} output={output_width}x{output_height} scale={scale:.2}"
                );
                Ok(Self {
                    stream,
                    handler,
                    _dispatch_queue: dispatch_queue.into(),
                    running,
                    stopped_by_system,
                    queue,
                    stopped: false,
                })
            }
            Ok(Err(message)) => {
                running.store(false, Ordering::Release);
                queue.clear_and_close();
                let output: &ProtocolObject<dyn SCStreamOutput> =
                    ProtocolObject::from_ref(&*handler);
                // SAFETY: Cleaning up the output attached above after a failed start.
                let _ = unsafe {
                    stream.removeStreamOutput_type_error(output, SCStreamOutputType::Screen)
                };
                Err(anyhow!("failed to start window capture: {message}"))
            }
            Err(RecvTimeoutError::Timeout) => {
                running.store(false, Ordering::Release);
                queue.clear_and_close();
                let output: &ProtocolObject<dyn SCStreamOutput> =
                    ProtocolObject::from_ref(&*handler);
                // SAFETY: Best-effort cleanup so a late-completing start cannot
                // leave an orphaned stream active in the background.
                unsafe {
                    stream.stopCaptureWithCompletionHandler(None);
                    let _ = stream.removeStreamOutput_type_error(output, SCStreamOutputType::Screen);
                }
                Err(anyhow!("ScreenCaptureKit window start timed out"))
            }
            Err(RecvTimeoutError::Disconnected) => {
                running.store(false, Ordering::Release);
                queue.clear_and_close();
                let output: &ProtocolObject<dyn SCStreamOutput> =
                    ProtocolObject::from_ref(&*handler);
                // SAFETY: Best-effort cleanup after a dropped completion block.
                unsafe {
                    stream.stopCaptureWithCompletionHandler(None);
                    let _ = stream.removeStreamOutput_type_error(output, SCStreamOutputType::Screen);
                }
                Err(anyhow!(
                    "ScreenCaptureKit window start completion disconnected"
                ))
            }
        }
    }

    pub(crate) fn recv_timeout(&self, timeout: Duration) -> LiveFrameWait {
        self.queue.recv_timeout(timeout)
    }

    pub(crate) fn stop(mut self) -> Result<()> {
        self.stop_inner()
    }

    fn stop_inner(&mut self) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
        self.running.store(false, Ordering::Release);
        self.queue.clear_and_close();

        let mut stop_err = None;
        if !self.stopped_by_system.load(Ordering::Acquire) {
            let (tx, rx) = sync_channel::<std::result::Result<(), String>>(1);
            let completion = RcBlock::new(move |error: *mut NSError| {
                let result = if error.is_null() {
                    Ok(())
                } else {
                    // SAFETY: Non-null `error` is a valid `NSError` supplied by ScreenCaptureKit.
                    Err(error_message(unsafe { &*error }))
                };
                let _ = tx.send(result);
            });
            // SAFETY: `self.stream` is a live `SCStream`.
            unsafe {
                self.stream
                    .stopCaptureWithCompletionHandler(Some(&completion));
            }
            drop(completion);
            match rx.recv_timeout(START_TIMEOUT) {
                Ok(Ok(())) => {}
                Ok(Err(message)) => {
                    if !self.stopped_by_system.load(Ordering::Acquire) {
                        stop_err = Some(anyhow!("failed to stop window stream: {message}"));
                    }
                }
                Err(_) => {
                    stop_err = Some(anyhow!("timed out waiting for window stream to stop"));
                }
            }
        }

        let output: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*self.handler);
        // SAFETY: Removing the output registered in `start`.
        let _ = unsafe {
            self.stream
                .removeStreamOutput_type_error(output, SCStreamOutputType::Screen)
        };
        if let Some(err) = stop_err {
            return Err(err);
        }
        Ok(())
    }
}

impl Drop for MacWindowRecorder {
    fn drop(&mut self) {
        if !self.stopped
            && let Err(err) = self.stop_inner()
        {
            log::warn!("failed to stop macOS window recorder on drop: {err:#}");
        }
    }
}
