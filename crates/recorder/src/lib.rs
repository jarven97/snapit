//! Recording of a screen region to GIF, APNG or MP4.
//!
//! Frames are captured on a dedicated thread and handed to a [`FrameSink`],
//! All three formats see the same capture loop, the same duplicate-frame
//! dropping and the same duration cap; only the encoder differs, so a recording
//! behaves identically whichever container is picked.
//!
//! GIF and APNG stream frames to a writer thread through a bounded queue, so
//! memory stays bounded regardless of recording length. GIF quantizes with the
//! `gif` crate; APNG writes lossless RGBA8 with the `png` crate. Consecutive
//! identical frames are dropped; their time is folded into the previous frame,
//! which for video becomes the previous sample's duration.
//!
//! Three things keep the GIF writer ahead of the capture clock: one NeuQuant
//! palette trained on a sparse spatial sample (never per-frame
//! `Frame::from_rgba_speed`), a lazily filled 7-bit RGB lookup table that makes
//! mapping one array read per pixel, and partial frames — with `Keep` disposal,
//! LZW only encodes the rectangle that changed. A palette refresh forces one
//! full frame, since every index changes meaning. Ordered dithering softens the
//! 256-colour banding without a per-pixel nearest-colour search.
//!
//! Frames are captured at the display's physical pixel resolution, matching
//! still screenshots. `video::prepare` only downscales when a caller explicitly
//! sets `max_width`; `image::imageops::resize(Triangle)` is never used.

use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow};
#[cfg(target_os = "windows")]
use snapit_capture::RegionCapturer;
use snapit_capture::{
    DynamicRange, FrameBufferPool, HdrImage, LiveFrameData, LiveFrameWait, LiveRecorder,
    OutputSize, RasterLayer, Region, RgbaImage, WatermarkSpec,
};

mod apng;
mod gif_encode;
pub(crate) use gif_encode::{DirtyRect, dirty_rect};
mod pointer;
mod video;
#[cfg(test)]
mod tests;

pub use pointer::{CLICK_COLOR, CLICK_DURATION, CLICK_PALETTE};

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

/// Queued animation frames share this budget. The writer still needs its own
/// scratch buffers, and capture keeps the previous/current frames separately.
const ANIMATION_QUEUE_BUDGET: usize = 128 * 1024 * 1024;
/// DXGI only reports desktop changes. A static desktop therefore gets one
/// bounded grace period before a still seeds the encoder and the recording.
#[cfg(target_os = "windows")]
const WINDOWS_FIRST_FRAME_GRACE: Duration = Duration::from_millis(250);
const FRAME_SAMPLE_GRID: u32 = 4;

/// Container the frames are written to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecordFormat {
    #[default]
    Gif,
    Apng,
    Mp4,
}

impl RecordFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Apng => "png",
            Self::Mp4 => "mp4",
        }
    }

    pub fn config_name(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Apng => "apng",
            Self::Mp4 => "mp4",
        }
    }

    /// Config round-trip for the remembered format: `"gif"`, `"apng"` or `"mp4"`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "gif" => Some(Self::Gif),
            "apng" | "png" => Some(Self::Apng),
            "mp4" => Some(Self::Mp4),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickEffectGroup {
    Basic,
    Dynamic,
    Particles,
    Glow,
}

impl ClickEffectGroup {
    pub const ALL: [Self; 4] = [Self::Basic, Self::Dynamic, Self::Particles, Self::Glow];

    pub fn effects(self) -> &'static [ClickEffect] {
        match self {
            Self::Basic => &[
                ClickEffect::Ring,
                ClickEffect::Dot,
                ClickEffect::Outline,
                ClickEffect::Cross,
                ClickEffect::Diamond,
                ClickEffect::Corners,
            ],
            Self::Dynamic => &[
                ClickEffect::Burst,
                ClickEffect::Ripple,
                ClickEffect::Pulse,
                ClickEffect::Sparkle,
                ClickEffect::Orbit,
                ClickEffect::Radar,
            ],
            Self::Particles => &[
                ClickEffect::Firework,
                ClickEffect::Comet,
                ClickEffect::Confetti,
                ClickEffect::Stardust,
                ClickEffect::Rocket,
            ],
            Self::Glow => &[
                ClickEffect::Bloom,
                ClickEffect::Aurora,
                ClickEffect::Prism,
                ClickEffect::Nebula,
                ClickEffect::Rainbow,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClickEffect {
    #[default]
    Ring,
    Dot,
    Outline,
    Cross,
    Burst,
    Ripple,
    Pulse,
    Sparkle,
    Firework,
    Comet,
    Confetti,
    Bloom,
    Aurora,
    Prism,
    Diamond,
    Corners,
    Orbit,
    Radar,
    Stardust,
    Rocket,
    Nebula,
    Rainbow,
}

impl ClickEffect {
    pub const ALL: [Self; 22] = [
        Self::Ring,
        Self::Dot,
        Self::Outline,
        Self::Cross,
        Self::Diamond,
        Self::Corners,
        Self::Burst,
        Self::Ripple,
        Self::Pulse,
        Self::Sparkle,
        Self::Orbit,
        Self::Radar,
        Self::Firework,
        Self::Comet,
        Self::Confetti,
        Self::Stardust,
        Self::Rocket,
        Self::Bloom,
        Self::Aurora,
        Self::Prism,
        Self::Nebula,
        Self::Rainbow,
    ];

    pub fn group(self) -> ClickEffectGroup {
        match self {
            Self::Ring
            | Self::Dot
            | Self::Outline
            | Self::Cross
            | Self::Diamond
            | Self::Corners => ClickEffectGroup::Basic,
            Self::Burst
            | Self::Ripple
            | Self::Pulse
            | Self::Sparkle
            | Self::Orbit
            | Self::Radar => ClickEffectGroup::Dynamic,
            Self::Firework | Self::Comet | Self::Confetti | Self::Stardust | Self::Rocket => {
                ClickEffectGroup::Particles
            }
            Self::Bloom | Self::Aurora | Self::Prism | Self::Nebula | Self::Rainbow => {
                ClickEffectGroup::Glow
            }
        }
    }

    pub fn config_name(self) -> &'static str {
        match self {
            Self::Ring => "ring",
            Self::Dot => "dot",
            Self::Outline => "outline",
            Self::Cross => "cross",
            Self::Burst => "burst",
            Self::Ripple => "ripple",
            Self::Pulse => "pulse",
            Self::Sparkle => "sparkle",
            Self::Firework => "firework",
            Self::Comet => "comet",
            Self::Confetti => "confetti",
            Self::Bloom => "bloom",
            Self::Aurora => "aurora",
            Self::Prism => "prism",
            Self::Diamond => "diamond",
            Self::Corners => "corners",
            Self::Orbit => "orbit",
            Self::Radar => "radar",
            Self::Stardust => "stardust",
            Self::Rocket => "rocket",
            Self::Nebula => "nebula",
            Self::Rainbow => "rainbow",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|effect| effect.config_name() == value.trim().to_ascii_lowercase())
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RecordOptions {
    pub fps: u32,
    pub max_duration: Duration,
    /// GIF quantization quality, 1-100.
    pub quality: u8,
    /// Downscale frames to at most this width. `None` preserves physical pixels.
    pub max_width: Option<u32>,
    pub format: RecordFormat,
    /// Include the pointer. ScreenCaptureKit supplies it on macOS; Windows
    /// composites the current system cursor into DXGI frames.
    pub captures_cursor: bool,
    /// Draw a click effect when a mouse button is pressed.
    pub click_effects: bool,
    pub click_effect: ClickEffect,
    /// Capture and encode extended-range frames. MP4 only, and best-effort: a
    /// display without HDR support keeps recording 8-bit SDR as before.
    pub hdr: bool,
    /// MP4 target bitrate in Kbps. None or zero uses the automatic formula.
    pub mp4_bitrate_kbps: Option<u32>,
    /// Frozen for the whole recording and rasterized after the first frame's
    /// physical dimensions are known.
    pub watermark: WatermarkSpec,
}

impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            fps: 12,
            max_duration: Duration::ZERO,
            quality: 90,
            max_width: None,
            format: RecordFormat::default(),
            captures_cursor: true,
            click_effects: true,
            click_effect: ClickEffect::default(),
            hdr: false,
            mp4_bitrate_kbps: None,
            watermark: WatermarkSpec::default(),
        }
    }
}

impl RecordOptions {
    pub fn with_fps(mut self, fps: u32) -> Self {
        self.fps = fps.clamp(1, 30);
        self
    }

    /// A zero duration means "record until stopped".
    pub fn with_max_duration(mut self, max_duration: Duration) -> Self {
        self.max_duration = max_duration;
        self
    }

    pub fn with_quality(mut self, quality: u8) -> Self {
        self.quality = quality.clamp(1, 100);
        self
    }

    pub fn with_max_width(mut self, max_width: Option<u32>) -> Self {
        self.max_width = max_width;
        self
    }

    pub fn with_format(mut self, format: RecordFormat) -> Self {
        self.format = format;
        self
    }

    pub fn with_cursor(mut self, captures_cursor: bool) -> Self {
        self.captures_cursor = captures_cursor;
        self
    }

    pub fn with_click_effects(mut self, click_effects: bool) -> Self {
        self.click_effects = click_effects;
        self
    }

    pub fn with_click_effect(mut self, click_effect: ClickEffect) -> Self {
        self.click_effect = click_effect;
        self
    }

    pub fn click_effects_enabled(&self) -> bool {
        self.click_effects && self.captures_cursor
    }

    pub fn with_hdr(mut self, hdr: bool) -> Self {
        self.hdr = hdr;
        self
    }

    pub fn with_mp4_bitrate_kbps(mut self, kbps: Option<u32>) -> Self {
        self.mp4_bitrate_kbps = kbps.filter(|value| *value > 0);
        self
    }

    pub fn with_watermark(mut self, watermark: WatermarkSpec) -> Self {
        self.watermark = watermark;
        self
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RecordingSummary {
    pub path: PathBuf,
    pub format: RecordFormat,
    pub frames: usize,
    pub duration: Duration,
    /// The first captured frame, at capture resolution.
    pub first_frame: Option<RgbaImage>,
}

/// Pause bookkeeping shared by the UI thread and the capture thread.
///
/// Wall-clock time keeps flowing while a recording is paused, but neither the
/// encoder's timeline nor the duration cap should. `total` holds completed
/// pauses; `since` is the start of the current one, so the capture thread can
/// read the accumulated pause without waiting for the UI to resume it.
#[derive(Default)]
struct PauseClock {
    total: AtomicU64,
    since: Mutex<Option<Instant>>,
}

impl PauseClock {
    fn since(&self) -> MutexGuard<'_, Option<Instant>> {
        self.since
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_paused(&self) -> bool {
        self.since().is_some()
    }

    fn set_paused(&self, paused: bool) {
        let mut since = self.since();
        if paused {
            if since.is_none() {
                *since = Some(Instant::now());
            }
        } else if let Some(at) = since.take() {
            self.total
                .fetch_add(at.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }

    fn paused_duration(&self) -> Duration {
        let total = Duration::from_nanos(self.total.load(Ordering::Relaxed));
        let current = self
            .since()
            .as_ref()
            .map(|at| at.elapsed())
            .unwrap_or_default();
        total.saturating_add(current)
    }
}

/// Recording time starts when the first sample is accepted (or the Windows
/// static-desktop still is encoded), never at backend or encoder creation.
/// Warm-up and sink setup therefore cannot consume the cap or make the UI clock
/// run ahead of the encoded timeline.
fn recording_elapsed(origin: Option<Instant>, now: Instant, paused: Duration) -> Duration {
    origin
        .map(|origin| now.saturating_duration_since(origin))
        .unwrap_or_default()
        .saturating_sub(paused)
}

type CaptureResult = Result<(Duration, Option<RgbaImage>)>;
type StartReady = std::result::Result<Instant, String>;

/// Cancels a recorder that is still waiting for its platform's first frame.
#[derive(Clone, Default)]
pub struct RecorderStart {
    cancelled: Arc<AtomicBool>,
}

impl RecorderStart {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn remove_cancelled_start(output: &Path) {
    match std::fs::remove_file(output) {
        Ok(()) => log::info!("removed output from cancelled recording start"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => log::warn!("failed to remove cancelled recording output: {err}"),
    }
}

/// A running recording. Call [`Recorder::stop`] to finish and flush the file,
/// or [`Recorder::discard`] to throw it away.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    paused: Arc<PauseClock>,
    frames: Arc<AtomicUsize>,
    started: Instant,
    max_duration: Duration,
    output: PathBuf,
    format: RecordFormat,
    capture_thread: Option<JoinHandle<CaptureResult>>,
}

impl Recorder {
    /// Start recording `region` (monitor units) of `monitor_id` into `output`.
    pub fn start(
        monitor_id: u32,
        region: Region,
        options: RecordOptions,
        output: impl AsRef<Path>,
    ) -> Result<Self> {
        Self::start_with_cancel(
            monitor_id,
            region,
            options,
            output,
            RecorderStart::default(),
        )
    }

    pub fn start_with_cancel(
        monitor_id: u32,
        region: Region,
        options: RecordOptions,
        output: impl AsRef<Path>,
        start: RecorderStart,
    ) -> Result<Self> {
        if start.cancelled.load(Ordering::Relaxed) {
            anyhow::bail!("recording start cancelled");
        }
        let output = output.as_ref().to_path_buf();
        if output.exists() {
            anyhow::bail!("recording output already exists: {}", output.display());
        }
        let requested_at = Instant::now();
        // Surface a missing permission before threads spawn. A full-screen
        // capture was used here only for this check; on macOS TCC answers the
        // same question instantly, and the fall-back capture is now deferred
        // to the rare path where the recorder never receives a frame.
        if !snapit_capture::screen_recording_granted() {
            return Err(anyhow!("screen recording permission is not granted"));
        }

        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(PauseClock::default());
        let frames = Arc::new(AtomicUsize::new(0));
        // AVFoundation takes about a second to start delivering frames. Wait
        // for the first one so the UI timer and the saved clip share an origin
        // and the first second is not silently lost.
        let (ready_tx, ready_rx) = sync_channel::<StartReady>(1);
        let capture_thread = {
            let stop = stop.clone();
            let frames = frames.clone();
            let job = CaptureJob {
                monitor_id,
                region,
                output: output.clone(),
                options: options.clone(),
                stop,
                paused: paused.clone(),
                frames,
            };
            thread::Builder::new()
                .name("snapit-capture".into())
                .spawn(move || {
                    // Windows monitor handles are raw `HMONITOR` pointers and are
                    // not `Send`, so the recorder is built on the thread that uses it.
                    capture_loop(job, Some(ready_tx))
                })?
        };

        let deadline = Instant::now() + Duration::from_secs(5);
        let media_origin = loop {
            if start.cancelled.load(Ordering::Relaxed) {
                stop.store(true, Ordering::Relaxed);
                let _ = capture_thread.join();
                remove_cancelled_start(&output);
                anyhow::bail!("recording start cancelled");
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                stop.store(true, Ordering::Relaxed);
                let _ = capture_thread.join();
                remove_cancelled_start(&output);
                anyhow::bail!("the platform recorder delivered no frame within 5 s");
            }
            match ready_rx.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(Ok(origin)) => {
                    if start.cancelled.load(Ordering::Relaxed) {
                        stop.store(true, Ordering::Relaxed);
                        let _ = capture_thread.join();
                        remove_cancelled_start(&output);
                        anyhow::bail!("recording start cancelled");
                    }
                    log::info!(
                        target: "timing",
                        "recorder start: ready after {:.1} ms (permission preflight only, no probe capture)",
                        ms(requested_at.elapsed())
                    );
                    break origin;
                }
                Ok(Err(message)) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = capture_thread.join();
                    anyhow::bail!("{message}");
                }
                Err(RecvTimeoutError::Disconnected) => {
                    stop.store(true, Ordering::Relaxed);
                    let result = capture_thread.join();
                    remove_cancelled_start(&output);
                    return match result {
                        Ok(Err(err)) => Err(err.context("recorder stopped before its first frame")),
                        _ => Err(anyhow!(
                            "the platform recorder stopped before its first frame"
                        )),
                    };
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        };

        Ok(Self {
            stop,
            paused,
            frames,
            started: media_origin,
            max_duration: options.max_duration,
            output,
            format: options.format,
            capture_thread: Some(capture_thread),
        })
    }

    /// Time actually recorded, excluding paused stretches. This is what the UI
    /// shows and what the duration cap compares against.
    pub fn elapsed(&self) -> Duration {
        recording_elapsed(
            Some(self.started),
            Instant::now(),
            self.paused.paused_duration(),
        )
    }

    pub fn is_paused(&self) -> bool {
        self.paused.is_paused()
    }

    /// Pause or resume frame delivery to the encoder. The capture thread keeps
    /// draining the platform recorder so its queue cannot grow while paused.
    pub fn set_paused(&self, paused: bool) {
        self.paused.set_paused(paused);
    }

    pub fn max_duration(&self) -> Duration {
        self.max_duration
    }

    /// Container being written, so the UI can label the recording.
    pub fn format(&self) -> RecordFormat {
        self.format
    }

    /// Number of distinct frames encoded so far.
    pub fn frame_count(&self) -> usize {
        self.frames.load(Ordering::Relaxed)
    }

    /// True once the capture loop ended on its own (max duration or error).
    pub fn is_finished(&self) -> bool {
        self.capture_thread
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
    }

    /// Stop capturing and wait for the file to be fully written. Blocking.
    pub fn stop(mut self) -> Result<RecordingSummary> {
        let requested = Instant::now();
        // Freeze the pause clock so stopping while paused reports the effective
        // duration instead of one that keeps shrinking while the sinks flush.
        self.paused.set_paused(false);
        self.stop.store(true, Ordering::Relaxed);
        let capture_thread = self
            .capture_thread
            .take()
            .expect("recorder capture thread is joined only once");
        let (duration, first_frame) = capture_thread
            .join()
            .map_err(|_| anyhow!("capture thread panicked"))??;
        log::info!(
            target: "timing",
            "recorder stop: capture thread joined after {:.1} ms",
            ms(requested.elapsed())
        );
        Ok(RecordingSummary {
            path: self.output.clone(),
            format: self.format,
            frames: self.frames.load(Ordering::Relaxed),
            duration,
            first_frame,
        })
    }

    /// Stop capturing and delete the container. No summary, no history, no
    /// clipboard: this is what "cancel" means to the UI.
    ///
    /// `stop` joins the sinks first, so their file handles are closed before
    /// the temporary file is removed (Windows refuses to delete an open file).
    /// Blocking, like [`Recorder::stop`]; the caller must run it off the UI
    /// thread.
    pub fn discard(self) -> Result<()> {
        let path = self.output.clone();
        let stopped = self.stop();
        let removed = match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err).with_context(|| format!("failed to discard {}", path.display())),
        };
        stopped.map(|_| ())?;
        removed
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(capture_thread) = self.capture_thread.take()
            && let Err(err) = thread::Builder::new()
                .name("snapit-capture-cleanup".into())
                .spawn(move || {
                    let _ = capture_thread.join();
                })
        {
            log::warn!("failed to start capture cleanup thread: {err:#}");
        }
    }
}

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
    fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Sdr(image) => image.dimensions(),
            Self::Hdr(image) => (image.width(), image.height()),
        }
    }

    fn byte_len(&self) -> usize {
        match self {
            Self::Sdr(image) => image.as_raw().len(),
            Self::Hdr(image) => image.as_bytes().len(),
        }
    }

    fn apply_watermark(self, watermark: Option<&Arc<RasterLayer>>) -> Self {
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
    fn likely_same_as(&self, other: &Self) -> bool {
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
    fn is_same_as(&self, other: &Self) -> bool {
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
    fn to_sdr(&self) -> RgbaImage {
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

fn animation_queue_capacity(frame_bytes: usize) -> usize {
    (ANIMATION_QUEUE_BUDGET / frame_bytes.max(1)).clamp(1, 8)
}

fn validate_animation_frame_size(frame_bytes: usize) -> Result<()> {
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

fn validate_animation_queue_frame(frame_bytes: usize, capacity: usize) -> Result<()> {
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
struct AnimationSink {
    format: RecordFormat,
    sender: Option<SyncSender<PendingFrame>>,
    queue_capacity: usize,
    writer: Option<JoinHandle<Result<()>>>,
    pending: Option<Arc<RgbaImage>>,
    pending_at: Option<Duration>,
    dropped: usize,
}

impl AnimationSink {
    fn new(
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

/// A zero cap disables the automatic stop; otherwise the loop ends once the
/// elapsed time reaches it.
fn past_duration_limit(elapsed: Duration, max: Duration) -> bool {
    !max.is_zero() && elapsed >= max
}

fn open_sink(
    output: &Path,
    options: &RecordOptions,
    first_frame: &FrameData,
    watermark: Option<&Arc<RasterLayer>>,
) -> Result<Box<dyn FrameSink>> {
    Ok(match options.format {
        RecordFormat::Gif | RecordFormat::Apng => Box::new(AnimationSink::new(
            output,
            options,
            options.format,
            first_frame.byte_len(),
            watermark.cloned(),
            first_frame.dimensions(),
        )?),
        // The MP4 backend picks the container profile from the frames it is
        // handed: HEVC Main10 for extended range, H.264 otherwise.
        RecordFormat::Mp4 => video::open(output, options, first_frame)?,
    })
}

fn open_first_sink(
    output: &Path,
    options: &RecordOptions,
    first_frame: &FrameData,
    at: Duration,
    watermark: Option<&Arc<RasterLayer>>,
) -> Result<(Box<dyn FrameSink>, RgbaImage)> {
    let first_frame = first_frame.clone().apply_watermark(watermark);
    let thumbnail = first_frame.to_sdr();
    let mut sink = open_sink(output, options, &first_frame, watermark)?;
    if let Err(err) = sink.push(first_frame.clone(), at) {
        if matches!(options.format, RecordFormat::Mp4) && matches!(first_frame, FrameData::Hdr(_)) {
            log::warn!("HEVC Main10 rejected the first frame, recording SDR: {err:#}");
            drop(sink);
            if let Err(remove_err) = std::fs::remove_file(output)
                && remove_err.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("failed to remove the rejected HDR container: {remove_err}");
            }
            let sdr = FrameData::Sdr(Arc::new(thumbnail.clone()));
            let mut sink = open_sink(output, options, &sdr, watermark)?;
            sink.push(sdr, at)?;
            return Ok((sink, thumbnail));
        }
        return Err(err);
    }
    Ok((sink, thumbnail))
}

fn signal_ready(ready: &mut Option<SyncSender<StartReady>>, result: StartReady) {
    if let Some(ready) = ready.take() {
        let _ = ready.send(result);
    }
}

struct StopOnDrop(Option<LiveRecorder>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(live) = self.0.take()
            && let Err(err) = live.stop()
        {
            log::warn!("failed to stop the platform recorder during cleanup: {err:#}");
        }
    }
}

struct CaptureJob {
    monitor_id: u32,
    region: Region,
    output: PathBuf,
    options: RecordOptions,
    stop: Arc<AtomicBool>,
    paused: Arc<PauseClock>,
    frames: Arc<AtomicUsize>,
}

#[derive(Default)]
struct CaptureStageStats {
    frames: usize,
    duplicates: usize,
    pointer: Duration,
    pointer_max: Duration,
    duplicate: Duration,
    duplicate_max: Duration,
    sink: Duration,
    sink_max: Duration,
}

impl CaptureStageStats {
    fn record(
        &mut self,
        pointer: Duration,
        duplicate: Duration,
        sink: Duration,
        is_duplicate: bool,
    ) {
        self.frames += 1;
        self.duplicates += usize::from(is_duplicate);
        self.pointer += pointer;
        self.pointer_max = self.pointer_max.max(pointer);
        self.duplicate += duplicate;
        self.duplicate_max = self.duplicate_max.max(duplicate);
        self.sink += sink;
        self.sink_max = self.sink_max.max(sink);
    }

    fn log(&mut self) {
        if self.frames == 0 {
            return;
        }
        let frames = self.frames as f64;
        log::info!(
            target: "timing",
            "capture stages ({} frames, {} duplicates): pointer avg {:.2}/max {:.2} ms, \
             dedupe avg {:.2}/max {:.2} ms, sink push avg {:.2}/max {:.2} ms",
            self.frames,
            self.duplicates,
            ms(self.pointer) / frames,
            ms(self.pointer_max),
            ms(self.duplicate) / frames,
            ms(self.duplicate_max),
            ms(self.sink) / frames,
            ms(self.sink_max),
        );
        *self = Self::default();
    }
}

fn rasterize_recording_watermark(
    options: &RecordOptions,
    frame: &FrameData,
    logical_width: u32,
    logical_height: u32,
) -> Result<Option<Arc<RasterLayer>>> {
    if !options.watermark.is_enabled() {
        return Ok(None);
    }
    let (width, height) = frame.dimensions();
    let scale = (width as f32 / logical_width.max(1) as f32)
        .max(height as f32 / logical_height.max(1) as f32);
    let layer = Arc::new(options.watermark.rasterize(width, height, scale)?);
    log::info!(
        "recording watermark: enabled, canvas={width}x{height}, layout_scale={scale:.3}, tiles={}",
        layer.tiles.len()
    );
    Ok(Some(layer))
}

fn recycle_live_sdr(data: LiveFrameData, pool: &FrameBufferPool) {
    if let LiveFrameData::Sdr(image) = data {
        pool.recycle(image.into_raw());
    }
}

fn recycle_sdr(frame: FrameData, pool: &FrameBufferPool) {
    if let FrameData::Sdr(image) = frame
        && let Ok(image) = Arc::try_unwrap(image)
    {
        pool.recycle(image.into_raw());
    }
}

fn capture_loop(
    job: CaptureJob,
    mut ready: Option<SyncSender<StartReady>>,
) -> Result<(Duration, Option<RgbaImage>)> {
    let CaptureJob {
        monitor_id,
        region,
        output,
        mut options,
        stop,
        paused,
        frames,
    } = job;
    let configured_click_effects = options.click_effects;
    options.click_effects = options.click_effects_enabled();
    log::info!(
        "pointer effects: cursor={}, configured_clicks={configured_click_effects}, effective_clicks={}",
        options.captures_cursor,
        options.click_effects
    );
    #[cfg(target_os = "windows")]
    let started = Instant::now();
    let logical_width = region.width.round().max(1.0) as u32;
    let logical_height = region.height.round().max(1.0) as u32;
    // Screenshots and recordings share the display's physical pixels. A caller
    // that explicitly sets `max_width` still gets the CPU box-mean fallback,
    // but the app never silently treats logical points as output pixels.
    let output_size = OutputSize::Native;
    // A GIF or APNG has no extended range, so asking the compositor for
    // half-float frames would only add tonemapping work on the capture thread.
    let dynamic_range = if options.hdr && matches!(options.format, RecordFormat::Mp4) {
        DynamicRange::Hdr
    } else {
        DynamicRange::Sdr
    };
    log::info!(
        "recorder dynamic_range={dynamic_range:?} (hdr_option={} format={:?})",
        options.hdr,
        options.format
    );
    let buffer_pool = FrameBufferPool::new(4);
    let live = match LiveRecorder::start_with_tuning(
        monitor_id,
        region,
        options.fps,
        options.captures_cursor,
        output_size,
        dynamic_range,
        None,
        Some(buffer_pool.clone()),
    ) {
        Ok(live) => live,
        Err(err) => {
            signal_ready(&mut ready, Err(format!("{err:#}")));
            return Err(err);
        }
    };
    let mut live = StopOnDrop(Some(live));
    let mut pointer = pointer::PointerState::new(
        monitor_id,
        region,
        options.captures_cursor,
        options.click_effects,
        options.click_effect,
    );
    // The encoder's size is fixed when it is created, so it is opened on the
    // first frame the platform recorder actually delivers.
    let mut sink: Option<Box<dyn FrameSink>> = None;
    let mut origin: Option<Duration> = None;
    let mut first_received: Option<Instant> = None;
    // A Windows fallback still seeds timestamp zero. DXGI timestamps remain
    // relative to backend creation, so keep the offset that aligns the first
    // live frame with wall time and apply it to every later frame as well.
    let mut rebase_next_frame = false;
    let mut live_timestamp_offset = Duration::ZERO;
    let mut first: Option<RgbaImage> = None;
    let mut previous: Option<FrameData> = None;
    let mut pending_duplicate_at: Option<Duration> = None;
    let mut watermark_layer: Option<Arc<RasterLayer>> = None;
    // Presentation times must strictly increase: AVFoundation rejects two
    // samples sharing a time, and a resume can land a millisecond before the
    // pause clock has accumulated the whole stretch.
    let mut last_at = Duration::ZERO;
    let mut last_animation_at = Duration::ZERO;
    let animation_interval = Duration::from_secs_f64(1.0 / options.fps.max(1) as f64);
    let mut pushed = 0usize;
    let mut stage_stats = CaptureStageStats::default();

    let initialize_sink = |image: FrameData, at: Duration| -> Result<_> {
        // A/B evidence: the delivered size next to the selection's logical
        // size shows whether the compositor honoured the native-size hint.
        let (width, height) = image.dimensions();
        let range = match &image {
            FrameData::Hdr(_) => "hdr",
            FrameData::Sdr(_) => "sdr",
        };
        log::info!(
            "first capture frame {width}x{height} ({range}, output size hint \
             {output_size:?}, logical selection {logical_width}x{logical_height})"
        );
        let watermark =
            rasterize_recording_watermark(&options, &image, logical_width, logical_height)?;
        let (created, thumbnail) =
            open_first_sink(&output, &options, &image, at, watermark.as_ref())?;
        Ok((created, thumbnail, watermark))
    };

    let push = |sink: &mut Box<dyn FrameSink>,
                frames: &Arc<AtomicUsize>,
                pushed: &mut usize,
                image: FrameData,
                at: Duration,
                watermark: Option<&Arc<RasterLayer>>|
     -> Result<()> {
        let image = image.apply_watermark(watermark);
        if sink.push(image, at)? {
            *pushed += 1;
            frames.store(*pushed, Ordering::Relaxed);
        }
        Ok(())
    };

    while !stop.load(Ordering::Relaxed)
        && !past_duration_limit(
            recording_elapsed(first_received, Instant::now(), paused.paused_duration()),
            options.max_duration,
        )
    {
        // Bounds how long a stop request waits for this thread to notice it
        // without busy-waiting: 4 ms costs ~0.1% of a core, 0 ms pegs one.
        match live
            .0
            .as_ref()
            .expect("recorder is active")
            .recv_timeout(Duration::from_millis(4))
        {
            LiveFrameWait::Frame(frame) => {
                if stop.load(Ordering::Relaxed) {
                    // Leave the closing path intact: it writes the final held
                    // frame and finalizes the container before publishing it.
                    recycle_live_sdr(frame.data, &buffer_pool);
                    continue;
                }
                if paused.is_paused() {
                    // Keep draining the platform recorder and the button baseline,
                    // but do not encode these frames or advance the timeline.
                    recycle_live_sdr(frame.data, &buffer_pool);
                    pointer.sample_paused();
                    continue;
                }
                let first_frame = origin.is_none();
                let frame_origin = *origin.get_or_insert(frame.timestamp);
                let at = if rebase_next_frame {
                    rebase_next_frame = false;
                    let wall_time = first_received
                        .expect("fallback frame established the media origin")
                        .elapsed()
                        .saturating_sub(paused.paused_duration());
                    live_timestamp_offset = frame.timestamp.saturating_sub(wall_time);
                    wall_time
                } else if first_frame {
                    Duration::ZERO
                } else {
                    frame
                        .timestamp
                        .saturating_sub(frame_origin)
                        .saturating_sub(live_timestamp_offset)
                        .saturating_sub(paused.paused_duration())
                };
                let at = if at > last_at {
                    at
                } else {
                    last_at + Duration::from_millis(1)
                };
                last_at = at;
                pointer.sample(at);
                let pointer_started = Instant::now();
                let image = pointer.apply(FrameData::from(frame.data), at);
                let pointer_elapsed = pointer_started.elapsed();
                if sink.is_none() {
                    let sink_started = Instant::now();
                    let (created, thumbnail, watermark) = initialize_sink(image.clone(), at)?;
                    let sink_elapsed = sink_started.elapsed();
                    sink = Some(created);
                    watermark_layer = watermark;
                    pushed = 1;
                    frames.store(pushed, Ordering::Relaxed);
                    first = Some(thumbnail);
                    // Encoder setup is outside the media timeline. Start the
                    // UI clock only once the first sample has been accepted.
                    let received = Instant::now();
                    first_received = Some(received);
                    signal_ready(&mut ready, Ok(received));
                    previous = Some(image);
                    stage_stats.record(pointer_elapsed, Duration::ZERO, sink_elapsed, false);
                    continue;
                }
                let sink = sink.as_mut().expect("sink was created on the first frame");
                let duplicate_started = Instant::now();
                let duplicate = previous
                    .as_ref()
                    .is_some_and(|prev| prev.likely_same_as(&image) && prev.is_same_as(&image));
                let duplicate_elapsed = duplicate_started.elapsed();
                let sink_started = Instant::now();
                if duplicate {
                    pending_duplicate_at = Some(at);
                    recycle_sdr(image, &buffer_pool);
                } else {
                    push(
                        sink,
                        &frames,
                        &mut pushed,
                        image.clone(),
                        at,
                        watermark_layer.as_ref(),
                    )?;
                    pending_duplicate_at = None;
                    if let Some(old) = previous.replace(image) {
                        recycle_sdr(old, &buffer_pool);
                    }
                }
                let sink_elapsed = sink_started.elapsed();
                stage_stats.record(pointer_elapsed, duplicate_elapsed, sink_elapsed, duplicate);
                if stage_stats.frames >= 120 {
                    stage_stats.log();
                }
            }
            LiveFrameWait::Timeout => {
                if paused.is_paused() {
                    pointer.sample_paused();
                    continue;
                }
                #[cfg(target_os = "windows")]
                if sink.is_none()
                    && first_received.is_none()
                    && !stop.load(Ordering::Relaxed)
                    && started.elapsed() >= WINDOWS_FIRST_FRAME_GRACE
                {
                    // DXGI only reports changes. Give the stream a short chance
                    // to deliver, then seed a static desktop from one still. A
                    // cancellation that lands during this capture still takes
                    // the discard-only path and never opens an output file.
                    log::info!(
                        "no live frame after {:.1} ms; capturing Windows fallback still",
                        ms(started.elapsed())
                    );
                    let capture_started = Instant::now();
                    let probe = match RegionCapturer::new(monitor_id, region).and_then(|capturer| {
                        capturer
                            .capture()
                            .context("failed to capture Windows fallback still")
                    }) {
                        Ok(image) => FrameData::Sdr(Arc::new(image)),
                        Err(err) => {
                            signal_ready(&mut ready, Err(format!("{err:#}")));
                            return Err(err);
                        }
                    };
                    if stop.load(Ordering::Relaxed) {
                        return Ok((Duration::ZERO, None));
                    }
                    let still_elapsed = capture_started.elapsed();
                    origin = Some(Duration::ZERO);
                    pointer.sample(Duration::ZERO);
                    let pointer_started = Instant::now();
                    let image = pointer.apply(probe, Duration::ZERO);
                    let pointer_elapsed = pointer_started.elapsed();
                    let sink_started = Instant::now();
                    let (created, thumbnail, watermark) =
                        initialize_sink(image.clone(), Duration::ZERO)?;
                    let sink_elapsed = sink_started.elapsed();
                    sink = Some(created);
                    watermark_layer = watermark;
                    rebase_next_frame = true;
                    pushed = 1;
                    frames.store(pushed, Ordering::Relaxed);
                    first = Some(thumbnail);
                    previous = Some(image);
                    stage_stats.record(pointer_elapsed, Duration::ZERO, sink_elapsed, false);
                    let received = Instant::now();
                    first_received = Some(received);
                    signal_ready(&mut ready, Ok(received));
                    log::info!(
                        "Windows fallback first frame ready after {:.1} ms (still {:.1} ms, sink {:.1} ms); HDR request falls back to SDR when no HDR frame arrived",
                        ms(started.elapsed()),
                        ms(still_elapsed),
                        ms(sink_elapsed)
                    );
                    continue;
                }
                let at = first_received
                    .map(|received| received.elapsed())
                    .unwrap_or_default()
                    .saturating_sub(paused.paused_duration());
                pointer.sample(at);
                let pointer_started = Instant::now();
                if sink.is_some()
                    && at.saturating_sub(last_animation_at) >= animation_interval
                    && let Some(image) = pointer.apply_timeout(at)
                {
                    let pointer_elapsed = pointer_started.elapsed();
                    let at = at.max(last_at + Duration::from_millis(1));
                    last_at = at;
                    last_animation_at = at;
                    let sink_started = Instant::now();
                    push(
                        sink.as_mut().expect("sink was created on the first frame"),
                        &frames,
                        &mut pushed,
                        image.clone(),
                        at,
                        watermark_layer.as_ref(),
                    )?;
                    let sink_elapsed = sink_started.elapsed();
                    stage_stats.record(pointer_elapsed, Duration::ZERO, sink_elapsed, false);
                    if stage_stats.frames >= 120 {
                        stage_stats.log();
                    }
                    pending_duplicate_at = None;
                    if let Some(old) = previous.replace(image) {
                        recycle_sdr(old, &buffer_pool);
                    }
                }
            }
            LiveFrameWait::Disconnected => {
                signal_ready(
                    &mut ready,
                    Err("the platform recorder stopped before delivering a frame".into()),
                );
                break;
            }
        }
    }

    stage_stats.log();
    let closing = Instant::now();
    if sink.is_none() {
        // The Windows static-desktop fallback runs inside the timeout branch.
        // Reaching here means cancellation or a disconnected backend: neither
        // may create a file after start has failed or been cancelled.
        return Ok((Duration::ZERO, None));
    }
    if let (Some(image), Some(timestamp), Some(created)) =
        (&previous, pending_duplicate_at, sink.as_mut())
    {
        // Keep the final still stretch visible for its real duration.
        push(
            created,
            &frames,
            &mut pushed,
            image.clone(),
            timestamp,
            watermark_layer.as_ref(),
        )?;
    }
    let last_frame = closing.elapsed();

    let duration = recording_elapsed(first_received, closing, paused.paused_duration());
    // Platform stop and container finalisation are independent: the capture
    // loop has already pushed its last frame, so the sink only has to flush
    // what it holds, and stopping the stream talks to SCK/DXGI. Overlap them.
    // Only the sink crosses threads (`FrameSink: Send`); `LiveRecorder` holds
    // Objective-C objects and stays on this thread.
    let (stop_error, platform, finish, finish_ms) = thread::scope(move |scope| {
        let finisher = sink.map(|sink| {
            scope.spawn(move || {
                let begun = Instant::now();
                let result = sink.finish(duration);
                (result, begun.elapsed())
            })
        });
        let flushing = Instant::now();
        let stop_error = live
            .0
            .take()
            .expect("recorder is still active")
            .stop()
            .err();
        let platform = flushing.elapsed();
        let mut finish = Ok(());
        let mut finish_ms = Duration::ZERO;
        if let Some(finisher) = finisher {
            match finisher.join() {
                Ok((result, elapsed)) => {
                    finish = result;
                    finish_ms = elapsed;
                }
                Err(_) => finish = Err(anyhow!("sink finish thread panicked")),
            }
        }
        (stop_error, platform, finish, finish_ms)
    });
    if let Some(err) = stop_error {
        log::warn!("failed to stop the platform recorder: {err:#}");
    }
    finish?;
    log::info!(
        target: "timing",
        "recording flush: platform stop {:.1} ms (parallel with sink finish), final frame {:.1} ms, sink finish {:.1} ms (duration {:.1} s)",
        ms(platform),
        ms(last_frame),
        ms(finish_ms),
        duration.as_secs_f64()
    );
    Ok((duration, first))
}

