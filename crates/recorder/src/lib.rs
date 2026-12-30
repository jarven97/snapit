//! Recording of a screen region to GIF, APNG or MP4.
//!
//! Frames are captured on a dedicated thread and handed to a [`FrameSink`].
//! All three formats see the same capture loop, the same duplicate-frame
//! dropping and the same duration cap; only the encoder differs, so a recording
//! behaves identically whichever container is picked.
//!
//! Pure cross-platform animation encoding (GIF/APNG), downscaling, and options
//! types live in `snapit-codec` and are re-exported here for callers.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow};
use snapit_capture::{Region, RgbaImage};

mod apng;
mod capture_loop;
use capture_loop::*;
mod gif_encode;
mod pointer;
mod resize;
mod sink;
pub(crate) use sink::{FrameData, FrameSink, PendingFrame};
use sink::*;
mod video;
#[cfg(test)]
use snapit_capture::RasterLayer;
#[cfg(test)]
mod tests;

pub use snapit_codec::{
    ActiveClick, CLICK_COLOR, CLICK_DURATION, CLICK_PALETTE, ClickEffect, ClickEffectGroup,
    RecordFormat, RecordOptions, RecordingSummary, encode_apng_bytes, encode_gif_bytes,
};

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
pub(crate) type StartReady = std::result::Result<Instant, String>;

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

/// Target captured by [`Recorder`]: either a fixed screen region or a single
/// tracked application window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RecordTarget {
    Region {
        monitor_id: u32,
        region: Region,
    },
    Window {
        window_id: u64,
        monitor_id: u32,
        region: Region,
    },
}

/// A running recording. Call [`Recorder::stop`] to finish and flush the file,
/// or [`Recorder::discard`] to throw it away.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    paused: Arc<PauseClock>,
    frames: Arc<AtomicUsize>,
    live_clicks: pointer::LiveClicks,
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
        Self::start_target_with_cancel(
            RecordTarget::Region { monitor_id, region },
            options,
            output,
            start,
        )
    }

    pub fn start_target_with_cancel(
        target: RecordTarget,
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
        if !snapit_capture::screen_recording_granted() {
            return Err(anyhow!("screen recording permission is not granted"));
        }

        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(PauseClock::default());
        let frames = Arc::new(AtomicUsize::new(0));
        let live_clicks: pointer::LiveClicks = Arc::new(Mutex::new(Vec::new()));
        let (ready_tx, ready_rx) = sync_channel::<StartReady>(1);
        let capture_thread = {
            let stop = stop.clone();
            let frames = frames.clone();
            let live_clicks = live_clicks.clone();
            let job = CaptureJob {
                target,
                output: output.clone(),
                options: options.clone(),
                stop,
                paused: paused.clone(),
                frames,
                live_clicks,
            };
            thread::Builder::new()
                .name("snapit-capture".into())
                .spawn(move || capture_loop(job, Some(ready_tx)))?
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
            live_clicks,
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

    /// Active click animations for a live on-screen overlay.
    pub fn active_clicks(&self) -> Vec<ActiveClick> {
        if self.is_paused() {
            return Vec::new();
        }
        pointer::snapshot_live_clicks(&self.live_clicks, Instant::now())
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
        Ok(RecordingSummary::new(
            self.output.clone(),
            self.format,
            self.frames.load(Ordering::Relaxed),
            duration,
            first_frame,
        ))
    }

    /// Stop capturing and delete the container. No summary, no history, no
    /// clipboard: this is what "cancel" means to the UI.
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
