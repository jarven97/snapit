//! HDR10 (10-bit PQ BT.2020 HEVC Main10) MP4 sink on macOS via AVAssetWriter.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread as _;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVFileTypeMPEG4,
    AVMediaTypeVideo, AVVideoAverageBitRateKey, AVVideoCodecKey, AVVideoCodecTypeHEVC,
    AVVideoColorPrimaries_ITU_R_2020, AVVideoColorPrimariesKey, AVVideoColorPropertiesKey,
    AVVideoCompressionPropertiesKey, AVVideoExpectedSourceFrameRateKey, AVVideoHeightKey,
    AVVideoProfileLevelKey, AVVideoTransferFunction_SMPTE_ST_2084_PQ, AVVideoTransferFunctionKey,
    AVVideoWidthKey, AVVideoYCbCrMatrix_ITU_R_2020, AVVideoYCbCrMatrixKey,
};
use objc2_core_media::CMTime;
use objc2_core_video::{
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetDataSize, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPlaneCount,
    kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
};
use objc2_foundation::{NSMutableDictionary, NSNumber, NSString, NSURL};
use snapit_capture::HdrImage;

use super::super::{bitrate, hdr};
use super::{
    PresentationTimes, TIMESCALE, any, lock_pixel_buffer, pooled_pixel_buffer,
    source_pixel_buffer_attributes, status, validate_plane_rows,
};
use crate::{FrameData, FrameSink, RecordOptions};

/// HDR10: PQ BT.2020 in 10-bit 4:2:0, encoded by the system HEVC encoder.
pub(crate) struct HdrMp4Sink {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    width: usize,
    height: usize,
    max_width: Option<u32>,
    reference_white_nits: f32,
    sdr_white_nits: f32,
    mixed_sdr_logged: bool,
    /// The converter's output buffers. They still hold the frame that was
    /// encoded last, which is what the closing still sample needs — so, unlike
    /// the SDR sink, nothing has to be kept per frame.
    y: Vec<u8>,
    uv: Vec<u8>,
    last_at: Option<Duration>,
    frames: usize,
    t_scale: Duration,
    t_convert: Duration,
    t_buffer: Duration,
    t_copy: Duration,
    t_wait: Duration,
    t_append: Duration,
    presentation: PresentationTimes,
}

/// Same serialized AVFoundation ownership as `Mp4Sink`.
unsafe impl Send for HdrMp4Sink {}

impl HdrMp4Sink {
    pub(super) fn new(path: &Path, options: &RecordOptions, probe: &HdrImage) -> Result<Self> {
        let first = hdr::prepare(probe, options.max_width);
        let (width, height) = (first.width(), first.height());
        let (y_len, uv_len) = hdr::plane_lens(width, height);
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
            // Without this the system encoder accepted the 10-bit buffers and
            // still wrote an 8-bit Main stream (profile_idc 1, both SPS bit
            // depths 0), which no player treats as HDR. The value is
            // `kVTProfileLevel_HEVC_Main10_AutoLevel` from
            // VideoToolbox/VTCompressionProperties.h, which AVFoundation
            // documents as usable for this key.
            compression.insert(
                AVVideoProfileLevelKey.ok_or_else(|| anyhow!("missing profile level key"))?,
                any(&*NSString::from_str("HEVC_Main10_AutoLevel")),
            );
            settings.insert(
                AVVideoCodecKey.ok_or_else(|| anyhow!("missing codec key"))?,
                any(AVVideoCodecTypeHEVC.ok_or_else(|| anyhow!("HEVC unavailable"))?),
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
            // Top-level colour signalling makes the muxer write the `colr` box
            // a player needs to switch the display to HDR mode.
            color.insert(
                AVVideoColorPrimariesKey.ok_or_else(|| anyhow!("missing primaries key"))?,
                any(AVVideoColorPrimaries_ITU_R_2020
                    .ok_or_else(|| anyhow!("BT.2020 unavailable"))?),
            );
            color.insert(
                AVVideoTransferFunctionKey.ok_or_else(|| anyhow!("missing transfer key"))?,
                any(AVVideoTransferFunction_SMPTE_ST_2084_PQ
                    .ok_or_else(|| anyhow!("PQ unavailable"))?),
            );
            color.insert(
                AVVideoYCbCrMatrixKey.ok_or_else(|| anyhow!("missing matrix key"))?,
                any(AVVideoYCbCrMatrix_ITU_R_2020
                    .ok_or_else(|| anyhow!("2020 matrix unavailable"))?),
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
        unsafe { input.setExpectsMediaDataInRealTime(true) };

        if !unsafe { writer.canAddInput(&input) } {
            bail!("the HEVC encoder rejected the {width}x{height} input");
        }
        unsafe { writer.addInput(&input) };

        let source_attrs = source_pixel_buffer_attributes(
            kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
            width,
            height,
        );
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
            reference_white_nits: probe.reference_white_nits(),
            sdr_white_nits: probe.sdr_white_nits(),
            mixed_sdr_logged: false,
            y: vec![0u8; y_len],
            uv: vec![0u8; uv_len],
            last_at: None,
            frames: 0,
            t_scale: Duration::ZERO,
            t_convert: Duration::ZERO,
            t_buffer: Duration::ZERO,
            t_copy: Duration::ZERO,
            t_wait: Duration::ZERO,
            t_append: Duration::ZERO,
            presentation: PresentationTimes::default(),
        })
    }

    /// Copy the planes into a pooled 10-bit buffer and hand it to the encoder.
    fn append_planes(&mut self, at: Duration) -> Result<()> {
        let buffer_started = Instant::now();
        let buffer = pooled_pixel_buffer(
            &self.adaptor,
            self.width,
            self.height,
            kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
        )?;
        self.t_buffer += buffer_started.elapsed();
        let copy_started = Instant::now();
        {
            let _lock = lock_pixel_buffer(&buffer)?;
            let row = self
                .width
                .checked_mul(2)
                .ok_or_else(|| anyhow!("10-bit row size overflow"))?;
            let data_size = CVPixelBufferGetDataSize(&buffer);
            // SAFETY: `_lock` holds the pixel buffer lock; each plane's base,
            // stride, height, and byte range are validated against `data_size`
            // before constructing the mutable row slice.
            unsafe {
                if CVPixelBufferGetPlaneCount(&buffer) != 2 {
                    bail!("the 10-bit pixel buffer does not have two planes");
                }
                let first_base = CVPixelBufferGetBaseAddressOfPlane(&buffer, 0) as usize;
                if first_base == 0 {
                    bail!("the 10-bit pixel buffer has no luma plane");
                }
                for (plane, source) in [(0usize, &self.y[..]), (1, &self.uv[..])] {
                    let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, plane) as *mut u8;
                    if base.is_null() {
                        bail!("the 10-bit pixel buffer has no plane {plane}");
                    }
                    let plane_height = CVPixelBufferGetHeightOfPlane(&buffer, plane);
                    let stride = CVPixelBufferGetBytesPerRowOfPlane(&buffer, plane);
                    let offset = (base as usize)
                        .checked_sub(first_base)
                        .ok_or_else(|| anyhow!("10-bit plane {plane} precedes the allocation"))?;
                    validate_plane_rows(offset, row, plane_height, stride, data_size)?;
                    let expected = row
                        .checked_mul(plane_height)
                        .ok_or_else(|| anyhow!("10-bit plane {plane} size overflow"))?;
                    if source.len() != expected {
                        bail!(
                            "10-bit plane {plane} has {} bytes, expected {expected}",
                            source.len()
                        );
                    }
                    for (y, line) in source.chunks_exact(row).enumerate() {
                        let dst = std::slice::from_raw_parts_mut(base.add(y * stride), stride);
                        dst[..row].copy_from_slice(line);
                        if stride > row {
                            dst[row..].fill(0);
                        }
                    }
                }
            }
        }
        self.t_copy += copy_started.elapsed();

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
        self.last_at = Some(at);
        Ok(())
    }
}

impl HdrMp4Sink {
    fn append_hdr(&mut self, hdr: &HdrImage, at: Duration) -> Result<()> {
        let scaled_started = Instant::now();
        let scaled = hdr::prepare(hdr, self.max_width);
        self.t_scale += scaled_started.elapsed();
        // The plane buffers are sized for the first frame; a mid-recording
        // resolution change must error like the SDR sink, not silently write a
        // partial frame into them.
        if scaled.width() as usize != self.width || scaled.height() as usize != self.height {
            bail!(
                "frame is {}x{}, encoder expects {}x{}",
                scaled.width(),
                scaled.height(),
                self.width,
                self.height
            );
        }
        let convert_started = Instant::now();
        hdr::convert_into(&scaled, &mut self.y, &mut self.uv);
        self.t_convert += convert_started.elapsed();
        self.append_planes(at)
    }
}

impl FrameSink for HdrMp4Sink {
    fn push(&mut self, frame: FrameData, at: Duration) -> Result<bool> {
        match frame {
            FrameData::Hdr(hdr) => self.append_hdr(&hdr, at)?,
            FrameData::Sdr(image) => {
                if !self.mixed_sdr_logged {
                    log::info!(
                        "HDR MP4 session received an SDR frame; lifting sRGB at {} nits (reference {} nits)",
                        self.sdr_white_nits,
                        self.reference_white_nits
                    );
                    self.mixed_sdr_logged = true;
                }
                // SCK can change its delivered pixel format when HDR mode is
                // toggled. Keep the Main10 session and preserve SDR white
                // instead of failing the whole recording mid-stream.
                let lifted =
                    hdr::promote_sdr(&image, self.reference_white_nits, self.sdr_white_nits)?;
                self.append_hdr(&lifted, at)?;
            }
        }
        Ok(true)
    }

    fn finish(mut self: Box<Self>, end: Duration) -> Result<()> {
        let closing_started = Instant::now();
        let mut closing = Duration::ZERO;
        if let Some(at) = self.last_at
            && end > at
        {
            // CMTime quantizes seconds to 1/600 s, so the closing sample has to
            // clear the last presentation time by more than a millisecond.
            let hold = end
                .saturating_sub(Duration::from_millis(1))
                .max(at + Duration::from_millis(2));
            self.append_planes(hold)?;
            closing = closing_started.elapsed();
        }
        unsafe { self.input.markAsFinished() };
        let finish_started = Instant::now();
        #[allow(deprecated)]
        let finished = unsafe { self.writer.finishWriting() };
        let finished_in = finish_started.elapsed();
        if !finished {
            bail!("failed to finish the video: {}", status(&self.writer));
        }
        log::info!("encoded {} HDR frames to MP4", self.frames);
        log::info!(
            target: "timing",
            "mp4 hdr sink: {} frames, scale {:.1} ms, convert {:.1} ms, buffer {:.1} ms, copy {:.1} ms, encoder wait {:.1} ms, append {:.1} ms; closing sample {:.1} ms, finishWriting {:.1} ms",
            self.frames,
            crate::ms(self.t_scale),
            crate::ms(self.t_convert),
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

