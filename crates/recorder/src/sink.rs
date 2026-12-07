//! FrameSink abstraction, FrameData deduplication, and bounded animation writer sink.

use std::{
    fs::OpenOptions,
    path::Path,
    sync::{
        Arc,
        mpsc::{SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow};
use snapit_capture::{HdrImage, LiveFrameData, RasterLayer, RgbaImage};

use crate::{
    ANIMATION_QUEUE_BUDGET, FRAME_SAMPLE_GRID, RecordFormat, RecordOptions, apng, gif_encode, ms,
};

/// Where a captured frame goes. Both sinks are driven from the capture thread
/// and finish on it, so `stop` only has one thread left to join.
///
/// Frames are handed over as `Arc` because the capture loop keeps the previous
/// one for duplicate detection while the GIF sink holds it until the next
/// timestamp arrives; sharing the allocation avoids a full-frame copy per frame.
pub(crate) trait FrameSink: Send {
    /// Encode one frame, shown from `at` until the next one. Returns whether the
    /// new visual state was accepted; a full animation queue may skip it.
    fn push(&mut self, frame: FrameData, at: Duration) -> Result<bool>;

    /// Flush the container. `end` is the recording's total duration, which is
    /// how long the last frame stays on screen.
    fn finish(self: Box<Self>, end: Duration) -> Result<()>;
}

/// The pixels of one frame: 8-bit SDR, or the extended-range samples an HDR
/// display delivered. The first frame chooses the MP4 encoder, but the capture
/// platform may change dynamic range during the session. HDR sinks promote SDR
/// frames through linear scRGB without changing absolute SDR white; SDR sinks
/// tone-map any later HDR frames.
#[derive(Clone)]
pub(crate) enum FrameData {
    Sdr(Arc<RgbaImage>),
    Hdr(Arc<HdrImage>),
}

impl From<LiveFrameData> for FrameData {
    fn from(data: LiveFrameData) -> Self {
        match data {
            LiveFrameData::Sdr(image) => Self::Sdr(Arc::new(image)),
            LiveFrameData::Hdr(hdr) => Self::Hdr(Arc::new(hdr)),
        }
    }
}

impl FrameData {
    pub(crate) fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Sdr(image) => image.dimensions(),
            Self::Hdr(image) => (image.width(), image.height()),
        }
    }

    pub(crate) fn byte_len(&self) -> usize {
        match self {
            Self::Sdr(image) => image.as_raw().len(),
            Self::Hdr(image) => image.as_bytes().len(),
        }
    }

    pub(crate) fn apply_watermark(self, watermark: Option<&Arc<RasterLayer>>) -> Self {
        let Some(watermark) = watermark else {
            return self;
        };
        match self {
            Self::Sdr(image) => Self::Sdr(watermark.apply_sdr(image)),
            Self::Hdr(image) => Self::Hdr(watermark.apply_hdr(image)),
        }
    }

    /// Cheap rejection before the exact comparison. Equal frames necessarily
    /// have equal samples; a collision only costs the full byte comparison.
    pub(crate) fn likely_same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Sdr(a), Self::Sdr(b)) => {
                Arc::ptr_eq(a, b)
                    || sampled_pixels_equal(
                        a.dimensions(),
                        a.as_raw(),
                        b.dimensions(),
                        b.as_raw(),
                        4,
                    )
            }
            (Self::Hdr(a), Self::Hdr(b)) => {
                Arc::ptr_eq(a, b)
                    || sampled_pixels_equal(
                        (a.width(), a.height()),
                        a.as_bytes(),
                        (b.width(), b.height()),
                        b.as_bytes(),
                        6,
                    )
            }
            _ => false,
        }
    }

    /// Exact byte equality, the same rule the SDR path uses: a frame that only
    /// differs in the low bits of a half-float sample is not a duplicate.
    pub(crate) fn is_same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Sdr(a), Self::Sdr(b)) => {
                a.dimensions() == b.dimensions() && a.as_raw() == b.as_raw()
            }
            (Self::Hdr(a), Self::Hdr(b)) => {
                a.width() == b.width() && a.height() == b.height() && a.as_bytes() == b.as_bytes()
            }
            _ => false,
        }
    }

    /// 8-bit pixels, for the history thumbnail and for a container that has no
    /// HDR path.
    pub(crate) fn to_sdr(&self) -> RgbaImage {
        match self {
            Self::Sdr(image) => (**image).clone(),
            Self::Hdr(image) => image.to_sdr(),
        }
    }
}

fn sampled_pixels_equal(
    a_dimensions: (u32, u32),
    a: &[u8],
    b_dimensions: (u32, u32),
    b: &[u8],
    pixel_bytes: usize,
) -> bool {
    if a_dimensions != b_dimensions || a.len() != b.len() || a.is_empty() {
        return a == b;
    }
    let (width, height) = a_dimensions;
    (0..FRAME_SAMPLE_GRID).all(|row| {
        (0..FRAME_SAMPLE_GRID).all(|column| {
            let x = width * column / FRAME_SAMPLE_GRID;
            let y = height * row / FRAME_SAMPLE_GRID;
            let offset = ((y * width + x) as usize) * pixel_bytes;
            a[offset..offset + pixel_bytes] == b[offset..offset + pixel_bytes]
        })
    })
}

pub(crate) fn animation_queue_capacity(frame_bytes: usize) -> usize {
    (ANIMATION_QUEUE_BUDGET / frame_bytes.max(1)).clamp(1, 8)
}

pub(crate) fn validate_animation_frame_size(frame_bytes: usize) -> Result<()> {
    if frame_bytes > ANIMATION_QUEUE_BUDGET {
        anyhow::bail!(
            "first animation frame is {:.2} MiB, exceeding the {:.0} MiB queue budget; \
             recording was not downscaled",
            frame_bytes as f64 / (1024.0 * 1024.0),
            ANIMATION_QUEUE_BUDGET as f64 / (1024.0 * 1024.0)
        );
    }
    Ok(())
}

pub(crate) fn validate_animation_queue_frame(frame_bytes: usize, capacity: usize) -> Result<()> {
    let max_frame_bytes = ANIMATION_QUEUE_BUDGET / capacity.max(1);
    if frame_bytes > max_frame_bytes {
        anyhow::bail!(
            "animation frame is {:.2} MiB, exceeding the {:.2} MiB per-frame limit for a {capacity}-frame queue",
            frame_bytes as f64 / (1024.0 * 1024.0),
            max_frame_bytes as f64 / (1024.0 * 1024.0)
        );
    }
    Ok(())
}

/// A frame handed to the writer thread: the image plus how long it stays on
/// screen. GIF and APNG convert this to their respective delay units.
pub(crate) struct PendingFrame {
    pub(crate) image: Arc<RgbaImage>,
    pub(crate) duration: Duration,
}

/// Channel to the writer thread plus the frame shown last, which is queued only
/// once its duration is known (a frame ends when the next one starts).
pub(crate) struct AnimationSink {
    pub(crate) format: RecordFormat,
    pub(crate) sender: Option<SyncSender<PendingFrame>>,
    pub(crate) queue_capacity: usize,
    pub(crate) writer: Option<JoinHandle<Result<()>>>,
    pub(crate) pending: Option<Arc<RgbaImage>>,
    pub(crate) pending_at: Option<Duration>,
    pub(crate) dropped: usize,
}

impl AnimationSink {
    pub(crate) fn new(
        output: &Path,
        options: &RecordOptions,
        format: RecordFormat,
        first_frame_bytes: usize,
        watermark: Option<Arc<RasterLayer>>,
        source_dimensions: (u32, u32),
    ) -> Result<Self> {
        // Reject before creating the output so an impossible queue never leaves
        // an empty container behind. Native dimensions are never changed here.
        validate_animation_frame_size(first_frame_bytes)?;
        let capacity = animation_queue_capacity(first_frame_bytes);
        log::info!(
            "animation queue: capacity={capacity}, frame={:.2} MiB, queued budget={} MiB",
            first_frame_bytes as f64 / (1024.0 * 1024.0),
            ANIMATION_QUEUE_BUDGET / (1024 * 1024)
        );
        // Never truncate a previous recording if a stale path is reused.
        let (file, name) = match format {
            RecordFormat::Gif => (
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(output)
                    .with_context(|| format!("failed to create {}", output.display()))?,
                "snapit-gif-writer",
            ),
            RecordFormat::Apng => (apng::create(output)?, "snapit-apng-writer"),
            RecordFormat::Mp4 => unreachable!("MP4 uses the video sink"),
        };
        let max_width = options.max_width;
        let quality = options.quality;
        let click_effects = options.click_effects;
        let (sender, receiver) = sync_channel::<PendingFrame>(capacity);
        let writer = thread::Builder::new()
            .name(name.into())
            .spawn(move || match format {
                RecordFormat::Gif => gif_encode::encode_gif(
                    receiver,
                    file,
                    quality,
                    max_width,
                    click_effects,
                    watermark,
                    source_dimensions,
                ),
                RecordFormat::Apng => apng::encode(receiver, file, max_width),
                RecordFormat::Mp4 => unreachable!(),
            })?;
        Ok(Self {
            format,
            sender: Some(sender),
            queue_capacity: capacity,
            writer: Some(writer),
            pending: None,
            pending_at: None,
            dropped: 0,
        })
    }
}

impl FrameSink for AnimationSink {
    fn push(&mut self, frame: FrameData, at: Duration) -> Result<bool> {
        let frame = match frame {
            FrameData::Sdr(image) => image,
            // GIF and APNG have no extended range, so an HDR session
            // quantizes the tonemapped frames and loses only the highlights.
            FrameData::Hdr(hdr) => Arc::new(hdr.to_sdr()),
        };
        let sender = self
            .sender
            .as_ref()
            .ok_or_else(|| anyhow!("{:?} encoder already closed", self.format))?;
        validate_animation_queue_frame(frame.as_raw().len(), self.queue_capacity)?;
        if let (Some(image), Some(started)) = (self.pending.take(), self.pending_at) {
            let duration = at.saturating_sub(started).max(Duration::from_millis(1));
            match sender.try_send(PendingFrame { image, duration }) {
                Ok(()) => {}
                Err(TrySendError::Full(pending)) => {
                    self.dropped += 1;
                    self.pending = Some(pending.image);
                    self.pending_at = Some(started);
                    return Ok(false);
                }
                Err(TrySendError::Disconnected(_)) => {
                    anyhow::bail!(
                        "failed to queue frame: the {:?} writer stopped",
                        self.format
                    );
                }
            }
        }
        self.pending = Some(frame);
        self.pending_at = Some(at);
        Ok(true)
    }

    fn finish(mut self: Box<Self>, end: Duration) -> Result<()> {
        if let Some(sender) = self.sender.take()
            && let (Some(image), Some(started)) = (self.pending.take(), self.pending_at)
        {
            let duration = end.saturating_sub(started).max(Duration::from_millis(1));
            // Capture has already stopped, so flushing the final frame can wait
            // for queue space without delaying the stop signal.
            match sender.send(PendingFrame { image, duration }) {
                Ok(()) => {}
                Err(_) => {
                    anyhow::bail!("failed to flush the {:?}: the writer stopped", self.format)
                }
            }
        }
        let joined = Instant::now();
        if let Some(writer) = self.writer.take() {
            writer
                .join()
                .map_err(|_| anyhow!("{:?} writer thread panicked", self.format))??;
        }
        if self.dropped > 0 {
            log::warn!(
                "{:?} encoder fell behind; dropped {} frames",
                self.format,
                self.dropped
            );
        }
        log::info!(
            target: "timing",
            "{:?} sink: dropped {} queued frames, writer join {:.1} ms",
            self.format,
            self.dropped,
            ms(joined.elapsed())
        );
        Ok(())
    }
}

