//! Live scrolling screenshot capture session built on `snapit-capture`.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use snapit_capture::{DiskImage, Region, RgbaImage};

mod auto_scroll;
mod capture;
mod capture_threads;
pub mod paged_rows;
pub mod scroller;
pub mod stitch;
#[cfg(test)]
mod tests;

pub use scroller::{AutoScrollError, ScrollSpeed, auto_scroll_available};
pub use stitch::{
    FeedOutcome, PreviewTile, ScrollDirection, ScrollWarning, StitchConfig, Stitcher,
};

use capture::capture_loop;

const CAPTURE_FPS: u32 = 60;
pub(crate) const POLL_TIMEOUT: Duration = Duration::from_millis(4);
pub(crate) const IDLE_FLUSH_DELAY: Duration = Duration::from_millis(120);
pub(crate) const PREVIEW_REFRESH_INTERVAL: Duration = Duration::from_millis(50);
pub(crate) const FRAME_BUFFER_BUDGET_BYTES: usize = 96 * 1024 * 1024;
pub(crate) const MIN_FRAME_BUFFER_CAPACITY: usize = 3;
pub(crate) const MAX_FRAME_BUFFER_CAPACITY: usize = 64;
pub(crate) const XCAP_SCROLL_CHANNEL_CAPACITY: usize = 2;
pub(crate) const XCAP_BUFFER_POOL_MAX: usize = 2;
pub(crate) const AUTO_SCROLL_STALL_LIMIT: u32 = 5;
pub(crate) const AUTO_SCROLL_QUEUE_BACKPRESSURE: usize = 6;
pub(crate) const AUTO_SCROLL_REWIND_LIMIT: u32 = 6;
pub(crate) const SETTLE_DRAIN_CAP: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollStatus {
    #[default]
    Starting,
    Capturing,
    AutoScrolling,
    Paused,
    ReachedEnd,
    StoppedByUser,
    Failed,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ScrollOptions {
    pub auto_scroll_speed: ScrollSpeed,
    pub fps: u32,
    pub scale: f32,
}

impl Default for ScrollOptions {
    fn default() -> Self {
        Self {
            auto_scroll_speed: ScrollSpeed::Medium,
            fps: CAPTURE_FPS,
            scale: 1.0,
        }
    }
}

impl ScrollOptions {
    pub fn with_auto_scroll_speed(mut self, speed: ScrollSpeed) -> Self {
        self.auto_scroll_speed = speed;
        self
    }

    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self
    }
}

#[derive(Clone, Default)]
pub struct ScrollStart {
    cancelled: Arc<AtomicBool>,
}

impl ScrollStart {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScrollSnapshot {
    pub width: u32,
    pub height: u32,
    pub frame_height: u32,
    pub frames: usize,
    pub started: bool,
    pub auto_scrolling: bool,
    pub paused: bool,
    pub status: ScrollStatus,
    pub error: Option<String>,
    pub warning: Option<ScrollWarning>,
    pub direction: ScrollDirection,
    pub auto_direction: ScrollDirection,
    pub content_shift: u32,
    pub preview_revision: u64,
    pub preview: Option<PreviewTile>,
    pub preview_range: (u32, u32),
    pub viewport_origin_y: i64,
    pub pause_frame: Option<Arc<RgbaImage>>,
    pub pause_revision: u64,
}

pub(crate) enum ScrollCommand {
    SetAutoScroll {
        enabled: bool,
        direction: Option<ScrollDirection>,
    },
    SetPaused(bool),
    SetPreviewRange {
        start: u32,
        rows: u32,
        follow: bool,
    },
    SetAnnotationOrigin(i64),
    Reset,
    Finish,
    Discard,
}

type ScrollResult = Result<Option<(DiskImage, u32)>>;

/// Running scrolling capture session.
pub struct ScrollSession {
    cmd_tx: Sender<ScrollCommand>,
    snapshot: Arc<Mutex<Arc<ScrollSnapshot>>>,
    thread: Option<JoinHandle<ScrollResult>>,
}

impl ScrollSession {
    pub fn start_with_cancel(
        monitor_id: u32,
        region: Region,
        options: ScrollOptions,
        start: ScrollStart,
    ) -> Result<Self> {
        if start.cancelled.load(Ordering::Relaxed) {
            anyhow::bail!("scroll capture cancelled");
        }
        if !snapit_capture::screen_recording_granted() {
            return Err(anyhow!("screen recording permission is not granted"));
        }

        let center = snapit_capture::monitors()
            .ok()
            .and_then(|monitors| monitors.into_iter().find(|m| m.id == monitor_id))
            .map(|m| {
                (
                    m.x as f32 + region.x + region.width * 0.5,
                    m.y as f32 + region.y + region.height * 0.5,
                )
            });

        let snapshot = Arc::new(Mutex::new(Arc::new(ScrollSnapshot::default())));
        let (cmd_tx, cmd_rx) = channel();
        let (ready_tx, ready_rx) = sync_channel::<std::result::Result<(), String>>(1);

        let snap_clone = snapshot.clone();
        let thread = thread::Builder::new()
            .name("snapit-scroll".into())
            .spawn(move || {
                capture_loop(
                    monitor_id, region, center, options, cmd_rx, snap_clone, ready_tx,
                )
            })?;

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if start.cancelled.load(Ordering::Relaxed) {
                let _ = cmd_tx.send(ScrollCommand::Discard);
                let _ = thread.join();
                anyhow::bail!("scroll capture cancelled");
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let _ = cmd_tx.send(ScrollCommand::Discard);
                let _ = thread.join();
                anyhow::bail!("the platform recorder delivered no frame within 5 s");
            }
            match ready_rx.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(Ok(())) => {
                    if start.cancelled.load(Ordering::Relaxed) {
                        let _ = cmd_tx.send(ScrollCommand::Discard);
                        let _ = thread.join();
                        anyhow::bail!("scroll capture cancelled");
                    }
                    break;
                }
                Ok(Err(err)) => {
                    let _ = thread.join();
                    return Err(anyhow!(err));
                }
                Err(_) => {}
            }
        }

        Ok(Self {
            cmd_tx,
            snapshot,
            thread: Some(thread),
        })
    }

    pub fn snapshot(&self) -> Arc<ScrollSnapshot> {
        self.snapshot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_auto_scroll(&self, enabled: bool) -> std::result::Result<(), AutoScrollError> {
        self.set_auto_scroll_direction(enabled, self.snapshot().auto_direction)
    }

    pub fn set_auto_scroll_direction(
        &self,
        enabled: bool,
        direction: ScrollDirection,
    ) -> std::result::Result<(), AutoScrollError> {
        if enabled && !scroller::auto_scroll_available() {
            return Err(AutoScrollError::NeedsAccessibility);
        }
        let _ = self.cmd_tx.send(ScrollCommand::SetAutoScroll {
            enabled,
            direction: Some(direction),
        });
        Ok(())
    }

    pub fn set_paused(&self, paused: bool) {
        let _ = self.cmd_tx.send(ScrollCommand::SetPaused(paused));
    }

    pub fn set_preview_range(&self, start: u32, rows: u32) {
        self.set_preview_range_with_follow(start, rows, false);
    }

    pub fn set_preview_range_with_follow(&self, start: u32, rows: u32, follow: bool) {
        let _ = self.cmd_tx.send(ScrollCommand::SetPreviewRange {
            start,
            rows,
            follow,
        });
    }

    pub fn set_annotation_origin(&self, origin: i64) {
        let _ = self.cmd_tx.send(ScrollCommand::SetAnnotationOrigin(origin));
    }

    pub fn reset(&self) {
        let _ = self.cmd_tx.send(ScrollCommand::Reset);
    }

    pub fn finish(mut self) -> Result<Option<(DiskImage, u32)>> {
        let _ = self.cmd_tx.send(ScrollCommand::Finish);
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| anyhow!("scroll capture thread crashed"))?
        } else {
            Ok(None)
        }
    }

    pub fn discard(mut self) {
        let _ = self.cmd_tx.send(ScrollCommand::Discard);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ScrollSession {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = self.cmd_tx.send(ScrollCommand::Discard);
            // Detach rather than blocking a caller on a platform capture stop.
            drop(thread);
        }
    }
}

