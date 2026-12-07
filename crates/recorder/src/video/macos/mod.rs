//! MP4 writing through `AVAssetWriter`, which drives the system H.264 encoder
//! (VideoToolbox) and muxes the container. Frames are handed over as BGRA
//! `CVPixelBuffer`s, the format the encoder converts most cheaply.
//! Extended-range frames go to HEVC instead, as HDR10: 10-bit PQ BT.2020 in
//! `kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange` buffers, with the colour
//! signalling the container needs to tell a player to switch the display.

use std::{
    path::Path,
    ptr::NonNull,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread as _, Message};
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVFileTypeMPEG4,
    AVMediaTypeVideo, AVVideoAverageBitRateKey, AVVideoCodecKey, AVVideoCodecTypeH264,
AVVideoColorPrimaries_ITU_R_709_2,
    AVVideoColorPrimariesKey, AVVideoColorPropertiesKey, AVVideoCompressionPropertiesKey,
    AVVideoExpectedSourceFrameRateKey, AVVideoHeightKey,
    AVVideoTransferFunction_ITU_R_709_2,
    AVVideoTransferFunctionKey, AVVideoWidthKey, AVVideoYCbCrMatrix_ITU_R_709_2,
    AVVideoYCbCrMatrixKey,
};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::CMTime;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetDataSize, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferPool, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSError, NSMutableDictionary, NSNumber, NSString, NSURL};
use snapit_capture::RgbaImage;

use super::{bitrate, prepare_video};

mod hdr_sink;
use hdr_sink::HdrMp4Sink;
use crate::{FrameData, FrameSink, RecordOptions};

/// The timescale presentation timestamps are expressed in; 600 is what
/// AVFoundation uses for the movie itself.
const TIMESCALE: i32 = 600;

#[derive(Default)]
struct PresentationTimes {
    last_tick: Option<i64>,
}

impl PresentationTimes {
    fn next(&mut self, at: Duration) -> i64 {
        let tick = (at.as_secs_f64() * f64::from(TIMESCALE)).round() as i64;
        let tick = tick.max(self.last_tick.map_or(0, |last| last + 1));
        self.last_tick = Some(tick);
        tick
    }
}

pub(crate) struct Mp4Sink {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    /// Output dimensions after the optional width limit and even-size crop.
    width: usize,
    height: usize,
    max_width: Option<u32>,
    /// Last encoded frame and its timestamp: a still tail is only visible in
    /// the file if something is written after it.
    last: Option<(Arc<RgbaImage>, Duration)>,
    frames: usize,
    t_scale: Duration,
    t_buffer: Duration,
    t_copy: Duration,
    t_wait: Duration,
    t_append: Duration,
    presentation: PresentationTimes,
}

impl Mp4Sink {
    pub(crate) fn new(path: &Path, options: &RecordOptions, probe: &RgbaImage) -> Result<Self> {
        let first = prepare_video(probe, options.max_width);
        let (width, height) = first.dimensions();
        let (width_usize, height_usize) = (width as usize, height as usize);

        let url = NSString::from_str(&path.to_string_lossy());
        let url = NSURL::fileURLWithPath(&url);
        let writer = unsafe {
            AVAssetWriter::initWithURL_fileType_error(
                AVAssetWriter::alloc(),
                &url,
                AVFileTypeMPEG4.ok_or_else(|| anyhow!("MPEG-4 file type unavailable"))?,
            )
        }
        .map_err(|err| anyhow!("failed to open {}: {err}", path.display()))?;

        let settings = NSMutableDictionary::<NSString, AnyObject>::new();
        let compression = NSMutableDictionary::<NSString, AnyObject>::new();
        let color = NSMutableDictionary::<NSString, AnyObject>::new();
        unsafe {
            compression.insert(
                AVVideoAverageBitRateKey.ok_or_else(|| anyhow!("missing bit rate key"))?,
                any(&*NSNumber::new_u32(bitrate(width, height, options))),
            );
            compression.insert(
                AVVideoExpectedSourceFrameRateKey
                    .ok_or_else(|| anyhow!("missing frame rate key"))?,
                any(&*NSNumber::new_u32(options.fps.max(1))),
            );
            settings.insert(
                AVVideoCodecKey.ok_or_else(|| anyhow!("missing codec key"))?,
                any(AVVideoCodecTypeH264.ok_or_else(|| anyhow!("H.264 unavailable"))?),
            );
            settings.insert(
                AVVideoWidthKey.ok_or_else(|| anyhow!("missing width key"))?,
                any(&*NSNumber::new_u32(width)),
            );
            settings.insert(
                AVVideoHeightKey.ok_or_else(|| anyhow!("missing height key"))?,
                any(&*NSNumber::new_u32(height)),
            );
            settings.insert(
                AVVideoCompressionPropertiesKey
                    .ok_or_else(|| anyhow!("missing compression key"))?,
                any(&*compression),
            );
            color.insert(
                AVVideoColorPrimariesKey.ok_or_else(|| anyhow!("missing primaries key"))?,
                any(AVVideoColorPrimaries_ITU_R_709_2
                    .ok_or_else(|| anyhow!("BT.709 unavailable"))?),
            );
            color.insert(
                AVVideoTransferFunctionKey.ok_or_else(|| anyhow!("missing transfer key"))?,
                any(AVVideoTransferFunction_ITU_R_709_2
                    .ok_or_else(|| anyhow!("BT.709 transfer unavailable"))?),
            );
            color.insert(
                AVVideoYCbCrMatrixKey.ok_or_else(|| anyhow!("missing matrix key"))?,
                any(AVVideoYCbCrMatrix_ITU_R_709_2
                    .ok_or_else(|| anyhow!("BT.709 matrix unavailable"))?),
            );
            settings.insert(
                AVVideoColorPropertiesKey.ok_or_else(|| anyhow!("missing color key"))?,
                any(&*color),
            );
        }

        let input = unsafe {
            AVAssetWriterInput::initWithMediaType_outputSettings_sourceFormatHint(
                AVAssetWriterInput::alloc(),
                AVMediaTypeVideo.ok_or_else(|| anyhow!("video media type unavailable"))?,
                Some(&settings),
                None,
            )
        };
        // Screen captures are produced as fast as they are captured; telling the
        // encoder so keeps it from buffering frames it will never be asked for.
        unsafe { input.setExpectsMediaDataInRealTime(true) };

        if !unsafe { writer.canAddInput(&input) } {
            bail!("the H.264 encoder rejected the {width}x{height} input");
        }
        unsafe { writer.addInput(&input) };

        let source_attrs = source_pixel_buffer_attributes(kCVPixelFormatType_32BGRA, width, height);
        let adaptor = unsafe {
            AVAssetWriterInputPixelBufferAdaptor::initWithAssetWriterInput_sourcePixelBufferAttributes(
                AVAssetWriterInputPixelBufferAdaptor::alloc(),
                &input,
                Some(&source_attrs),
            )
        };

        if !unsafe { writer.startWriting() } {
            bail!("failed to start writing: {}", status(&writer));
        }
        unsafe { writer.startSessionAtSourceTime(CMTime::with_seconds(0.0, TIMESCALE)) };

        Ok(Self {
            writer,
            input,
            adaptor,
            width: width_usize,
            height: height_usize,
            max_width: options.max_width,
            last: None,
            frames: 0,
            t_scale: Duration::ZERO,
            t_buffer: Duration::ZERO,
            t_copy: Duration::ZERO,
            t_wait: Duration::ZERO,
            t_append: Duration::ZERO,
            presentation: PresentationTimes::default(),
        })
    }

    fn append_scaled(&mut self, frame: &RgbaImage, at: Duration) -> Result<()> {
        let (width, height) = frame.dimensions();
        if width as usize != self.width || height as usize != self.height {
            bail!(
                "frame is {width}x{height}, encoder expects {}x{}",
                self.width,
                self.height
            );
        }

        let buffer_started = Instant::now();
        let buffer = pooled_pixel_buffer(&self.adaptor, self.width, self.height, kCVPixelFormatType_32BGRA)?;
        self.t_buffer += buffer_started.elapsed();
        let copy_started = Instant::now();
        {
            let _lock = lock_pixel_buffer(&buffer)?;
            let base = CVPixelBufferGetBaseAddress(&buffer) as *mut u8;
            if base.is_null() {
                bail!("the BGRA pixel buffer has a null base address");
            }
            let stride = CVPixelBufferGetBytesPerRow(&buffer);
            let data_size = CVPixelBufferGetDataSize(&buffer);
            validate_bgra_rows(width as usize, height as usize, stride, data_size)?;
            // RGBA in, BGRA out: the encoder's native layout. Writing whole
            // pixels at once lets the compiler emit one 32-bit store instead of
            // four byte stores with a bounds check each.
            // SAFETY: `base` is non-null, `_lock` holds the pixel buffer lock,
            // `validate_bgra_rows` verified every row fits within `data_size`,
            // and `[u8; 4]` has alignment 1.
            unsafe {
                for y in 0..height as usize {
                    let (src, _) = frame.as_raw()
                        [y * width as usize * 4..(y + 1) * width as usize * 4]
                        .as_chunks::<4>();
                    let dst = std::slice::from_raw_parts_mut(
                        base.add(y * stride) as *mut [u8; 4],
                        width as usize,
                    );
                    copy_rgba_row_to_bgra(src, dst);
                }
            }
        }
        self.t_copy += copy_started.elapsed();

        // The hardware encoder drains on the capture thread, so waiting for
        // room costs at most a frame's encode time.
        let wait_started = Instant::now();
        let mut spins = 0;
        while !unsafe { self.input.isReadyForMoreMediaData() } {
            if spins > 2_000 {
                bail!("the encoder stopped accepting frames");
            }
            std::thread::sleep(Duration::from_millis(1));
            spins += 1;
        }
        self.t_wait += wait_started.elapsed();

        let append_started = Instant::now();
        let tick = self.presentation.next(at);
        let time = unsafe { CMTime::new(tick, TIMESCALE) };
        let appended = unsafe {
            self.adaptor
                .appendPixelBuffer_withPresentationTime(&buffer, time)
        };
        self.t_append += append_started.elapsed();
        if !appended {
            bail!(
                "failed to append frame {} at {:.3} ms (tick {tick}/{TIMESCALE}): {}",
                self.frames + 1,
                at.as_secs_f64() * 1000.0,
                status(&self.writer)
            );
        }
        self.frames += 1;
        Ok(())
    }
}

/// AVFoundation access is serialized: capture-thread pushes stop before
/// `finish` runs on the scoped finisher thread. No callback retains Rust state.
unsafe impl Send for Mp4Sink {}

impl FrameSink for Mp4Sink {
    fn push(&mut self, frame: FrameData, at: Duration) -> Result<bool> {
        // `open` only routes SDR frames here; tonemapping keeps the sink
        // correct for a caller that hands it an extended-range frame.
        let frame = match frame {
            FrameData::Sdr(image) => image,
            FrameData::Hdr(hdr) => Arc::new(hdr.to_sdr()),
        };
        // Keep the scaled frame, not the full-resolution capture: finish()
        // needs one more sample, and cloning the capture (or scaling it again)
        // would mean another pass over four times as many pixels.
        let scaled_started = Instant::now();
        let scaled = prepare_video(&frame, self.max_width);
        self.t_scale += scaled_started.elapsed();
        self.append_scaled(&scaled, at)?;
        self.last = Some((
            match scaled {
                std::borrow::Cow::Borrowed(_) => Arc::clone(&frame),
                std::borrow::Cow::Owned(image) => Arc::new(image),
            },
            at,
        ));
        Ok(true)
    }

    fn finish(mut self: Box<Self>, end: Duration) -> Result<()> {
        let closing_started = Instant::now();
        let mut closing = Duration::ZERO;
        // A container ends at its last sample, so the closing still stretch
        // needs a frame of its own or the video looks cut short.
        if let Some((frame, at)) = self.last.take()
            && end > at
        {
            // CMTime quantizes seconds to 1/600 s, so a one-millisecond nudge
            // can land on the same tick as the last sample. A duplicate
            // presentation time makes AVAssetWriter fail at finishWriting on
            // very short recordings.
            let hold = end
                .saturating_sub(Duration::from_millis(1))
                .max(at + Duration::from_millis(2));
            self.append_scaled(&frame, hold)?;
            closing = closing_started.elapsed();
        }
        unsafe { self.input.markAsFinished() };
        // The completion-handler variant needs a block and a semaphore for the
        // same result; this thread has nothing else to do anyway.
        let finish_started = Instant::now();
        #[allow(deprecated)]
        let finished = unsafe { self.writer.finishWriting() };
        let finished_in = finish_started.elapsed();
        if !finished {
            bail!("failed to finish the video: {}", status(&self.writer));
        }
        log::info!("encoded {} frames to MP4", self.frames);
        log::info!(
            target: "timing",
            "mp4 sink: {} frames, scale {:.1} ms, buffer {:.1} ms, copy {:.1} ms, encoder wait {:.1} ms, append {:.1} ms; closing sample {:.1} ms, finishWriting {:.1} ms",
            self.frames,
            crate::ms(self.t_scale),
            crate::ms(self.t_buffer),
            crate::ms(self.t_copy),
            crate::ms(self.t_wait),
            crate::ms(self.t_append),
            crate::ms(closing),
            crate::ms(finished_in)
        );
        Ok(())
    }
}

/// The MP4 backend for these frames: HEVC Main10 for extended range, H.264 for
/// 8-bit. A Mac without a working 10-bit HEVC encoder gets the SDR recording it
/// would have got without the HDR option, from a file recreated from scratch.
pub(crate) fn open(
    output: &Path,
    options: &RecordOptions,
    first: &FrameData,
) -> Result<Box<dyn FrameSink>> {
    match first {
        FrameData::Sdr(image) => Ok(Box::new(Mp4Sink::new(output, options, image)?)),
        FrameData::Hdr(hdr) => match HdrMp4Sink::new(output, options, hdr) {
            Ok(sink) => Ok(Box::new(sink)),
            Err(err) => {
                log::warn!("HEVC Main10 encoder unavailable, recording SDR: {err:#}");
                let _ = std::fs::remove_file(output);
                Ok(Box::new(Mp4Sink::new(output, options, &hdr.to_sdr())?))
            }
        },
    }
}


/// A 10-bit 4:2:0 video-range buffer, the layout `hdr::convert` produces.
#[cfg(test)]
use objc2_core_video::kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange;

#[cfg(test)]
fn planar_pixel_buffer(width: usize, height: usize) -> Result<CFRetained<CVPixelBuffer>> {
    let mut raw: *mut CVPixelBuffer = std::ptr::null_mut();
    // SAFETY: `raw` is a valid out-pointer receiving a +1 retained `CVPixelBuffer` on status 0.
    let status = unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
            None,
            NonNull::from(&mut raw),
        )
    };
    if status != 0 {
        bail!("CVPixelBufferCreate failed with {status}");
    }
    let raw = NonNull::new(raw).ok_or_else(|| anyhow!("CVPixelBufferCreate returned null"))?;
    // SAFETY: `CVPixelBufferCreate` succeeded and returned a +1 owned reference.
    Ok(unsafe { CFRetained::from_raw(raw) })
}

struct LockedPixelBuffer<'a> {
    buffer: &'a CVPixelBuffer,
}

impl Drop for LockedPixelBuffer<'_> {
    fn drop(&mut self) {
        // SAFETY: Balances the matching `CVPixelBufferLockBaseAddress` call.
        unsafe { CVPixelBufferUnlockBaseAddress(self.buffer, CVPixelBufferLockFlags(0)) };
    }
}

fn lock_pixel_buffer(buffer: &CVPixelBuffer) -> Result<LockedPixelBuffer<'_>> {
    // SAFETY: `buffer` is a live `CVPixelBuffer`; unlocked by `LockedPixelBuffer::drop`.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags(0)) } != 0 {
        bail!("failed to lock the pixel buffer");
    }
    Ok(LockedPixelBuffer { buffer })
}

fn validate_bgra_rows(width: usize, height: usize, stride: usize, data_size: usize) -> Result<()> {
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| anyhow!("BGRA row size overflow"))?;
    if width == 0 || height == 0 || stride < row_bytes {
        bail!("invalid BGRA layout: {width}x{height}, stride={stride}, data_size={data_size}");
    }
    let last_end = (height - 1)
        .checked_mul(stride)
        .and_then(|offset| offset.checked_add(row_bytes))
        .ok_or_else(|| anyhow!("BGRA row range overflow"))?;
    if last_end > data_size {
        bail!(
            "BGRA rows exceed the pixel buffer: last_end={last_end}, data_size={data_size}, \
             width={width}, height={height}, stride={stride}"
        );
    }
    Ok(())
}

fn validate_plane_rows(
    plane_offset: usize,
    row_bytes: usize,
    height: usize,
    stride: usize,
    data_size: usize,
) -> Result<()> {
    if row_bytes == 0 || height == 0 || stride < row_bytes {
        bail!(
            "invalid 10-bit plane layout: offset={plane_offset}, height={height}, \
             stride={stride}, row_bytes={row_bytes}, data_size={data_size}"
        );
    }
    let last_end = height
        .checked_mul(stride)
        .and_then(|end| plane_offset.checked_add(end))
        .ok_or_else(|| anyhow!("10-bit plane row range overflow"))?;
    if last_end > data_size {
        bail!(
            "10-bit plane rows exceed the pixel buffer: last_end={last_end}, data_size={data_size}"
        );
    }
    Ok(())
}

fn cf_as_ns_string(key: &CFString) -> &NSString {
    // SAFETY: `CFString` and `NSString` are toll-free bridged.
    unsafe { &*(key as *const CFString as *const NSString) }
}

fn source_pixel_buffer_attributes(
    pixel_format: u32,
    width: u32,
    height: u32,
) -> Retained<NSMutableDictionary<NSString, AnyObject>> {
    let attrs = NSMutableDictionary::<NSString, AnyObject>::new();
    let (fmt_key, width_key, height_key) = unsafe {
        (
            cf_as_ns_string(kCVPixelBufferPixelFormatTypeKey),
            cf_as_ns_string(kCVPixelBufferWidthKey),
            cf_as_ns_string(kCVPixelBufferHeightKey),
        )
    };
    attrs.insert(fmt_key, any(&*NSNumber::new_u32(pixel_format)));
    attrs.insert(width_key, any(&*NSNumber::new_u32(width)));
    attrs.insert(height_key, any(&*NSNumber::new_u32(height)));
    attrs
}

fn pooled_pixel_buffer(
    adaptor: &AVAssetWriterInputPixelBufferAdaptor,
    width: usize,
    height: usize,
    pixel_format: u32,
) -> Result<CFRetained<CVPixelBuffer>> {
    if let Some(pool) = unsafe { adaptor.pixelBufferPool() } {
        let mut raw: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: `pool` is retained by the adaptor and `raw` receives a +1 `CVPixelBuffer`.
        let status = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut raw))
        };
        if status == 0
            && let Some(raw) = NonNull::new(raw)
        {
            // SAFETY: `CVPixelBufferPoolCreatePixelBuffer` succeeded and returned a +1 owned reference.
            return Ok(unsafe { CFRetained::from_raw(raw) });
        }
    }
    let mut raw: *mut CVPixelBuffer = std::ptr::null_mut();
    // SAFETY: `raw` is a valid out-pointer receiving a +1 retained `CVPixelBuffer` on status 0.
    let status = unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            pixel_format,
            None,
            NonNull::from(&mut raw),
        )
    };
    if status != 0 {
        bail!("CVPixelBufferCreate failed with {status}");
    }
    let raw = NonNull::new(raw).ok_or_else(|| anyhow!("CVPixelBufferCreate returned null"))?;
    // SAFETY: `CVPixelBufferCreate` succeeded and returned a +1 owned reference.
    Ok(unsafe { CFRetained::from_raw(raw) })
}

fn status(writer: &AVAssetWriter) -> String {
    unsafe {
        match writer.status().0 {
            0 => "cancelled".to_string(),
            2 => "completed".to_string(),
            3 => match writer.error() {
                Some(err) => format!("failed: {}", error_description(&err)),
                None => "failed".to_string(),
            },
            _ => format!("status {}", writer.status().0),
        }
    }
}

fn error_description(error: &NSError) -> String {
    let domain = error.domain().to_string();
    let description = error.localizedDescription().to_string();
    let underlying = error.underlyingErrors();
    if underlying.count() == 0 {
        format!("{description} ({domain}, code {})", error.code())
    } else {
        let nested = underlying.objectAtIndex(0);
        format!(
            "{} ({}, code {}); underlying {} ({}, code {})",
            description,
            domain,
            error.code(),
            nested.localizedDescription(),
            nested.domain(),
            nested.code()
        )
    }
}

/// Borrow any object as `AnyObject` for the dictionary APIs. Every Objective-C
/// object shares the layout of an opaque pointer, so the cast is a no-op.
fn any<T: Message>(object: &T) -> &AnyObject {
    // SAFETY: `T: Message` guarantees `T` is a valid Objective-C object layout
    // compatible with `AnyObject` for the same lifetime.
    unsafe { &*(object as *const T as *const AnyObject) }
}


#[cfg(test)]
mod tests;

#[inline]
fn copy_rgba_row_to_bgra(src: &[[u8; 4]], dst: &mut [[u8; 4]]) {
    let len = src.len().min(dst.len());
    let mut offset = 0usize;

    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::{uint8x16_t, vld1q_u8, vqtbl1q_u8, vst1q_u8};
        const SHUFFLE_BGRA: [u8; 16] = [2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15];
        let simd_len = len & !3;
        // SAFETY: `aarch64` guarantees NEON; `offset + 4 <= simd_len <= len`.
        unsafe {
            let mask: uint8x16_t = vld1q_u8(SHUFFLE_BGRA.as_ptr());
            let sp = src.as_ptr() as *const u8;
            let dp = dst.as_mut_ptr() as *mut u8;
            while offset < simd_len {
                let byte_off = offset * 4;
                let rgba = vld1q_u8(sp.add(byte_off));
                let bgra = vqtbl1q_u8(rgba, mask);
                vst1q_u8(dp.add(byte_off), bgra);
                offset += 4;
            }
        }
    }

    for (into, from) in dst[offset..len].iter_mut().zip(&src[offset..len]) {
        *into = [from[2], from[1], from[0], from[3]];
    }
}
