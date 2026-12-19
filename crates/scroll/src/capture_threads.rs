//! Background grab/pulse worker threads, initial frame wait, and UI snapshot publishing.

use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use snapit_capture::{
    DynamicRange, LiveFrameData, LiveFrameWait, LiveRecorder, OutputSize, Region, RegionCapturer,
    RgbaImage,
};

use crate::auto_scroll::{
    AutoScrollState, FrameQueue, GrabGuard, PulseConfig, PulseGuard, QueuePop, pace_pulse_for_queue,
    pop_frame, queue_stats,
};
use crate::{
    FeedOutcome, ScrollCommand, ScrollOptions, ScrollSnapshot, ScrollStatus, ScrollWarning,
    Stitcher, XCAP_BUFFER_POOL_MAX, XCAP_SCROLL_CHANNEL_CAPACITY, scroller, stitch,
};

pub(crate) fn spawn_grab_thread(
    monitor_id: u32,
    region: Region,
    options: &ScrollOptions,
    queue: &Arc<(Mutex<FrameQueue>, Condvar)>,
    paused_flag: &Arc<AtomicBool>,
    ready_tx: &SyncSender<std::result::Result<(), String>>,
) -> Result<GrabGuard> {
    let (grab_ready_tx, grab_ready_rx) = sync_channel::<std::result::Result<(), String>>(1);
    let grab_queue = queue.clone();
    let grab_paused = paused_flag.clone();
    let grab_fps = options.fps;
    let grab_scale = options.scale;
    let grab_thread = thread::Builder::new()
        .name("snapit-scroll-grab".into())
        .spawn(move || {
            struct CapturePoolRecycler(snapit_capture::FrameBufferPool);
            impl stitch::FrameBufferRecycler for CapturePoolRecycler {
                fn recycle(&self, buffer: Vec<u8>) {
                    self.0.recycle(buffer);
                }
            }
            let pool = snapit_capture::FrameBufferPool::new(XCAP_BUFFER_POOL_MAX);
            let recycler: Arc<dyn stitch::FrameBufferRecycler> =
                Arc::new(CapturePoolRecycler(pool.clone()));
            let live = match LiveRecorder::start_with_tuning(
                monitor_id,
                region,
                grab_fps,
                false,
                OutputSize::Native,
                DynamicRange::Sdr,
                Some(XCAP_SCROLL_CHANNEL_CAPACITY),
                Some(pool.clone()),
            ) {
                Ok(live) => {
                    let _ = grab_ready_tx.send(Ok(()));
                    live
                }
                Err(err) => {
                    let _ = grab_ready_tx.send(Err(format!("{err:#}")));
                    let mut guard = grab_queue.0.lock().unwrap_or_else(|p| p.into_inner());
                    guard.disconnected = true;
                    grab_queue.1.notify_all();
                    return;
                }
            };
            let mut last_grid: Option<[u32; 64]> = None;
            let mut last_image: Option<Arc<stitch::PooledImage>> = None;
            loop {
                if grab_queue.0.lock().unwrap_or_else(|p| p.into_inner()).stop {
                    break;
                }
                match live.recv_timeout(Duration::from_millis(8)) {
                    LiveFrameWait::Frame(frame) => {
                        let LiveFrameData::Sdr(img) = frame.data else {
                            continue;
                        };
                        let (w, h) = img.dimensions();
                        if w == 0 || h == 0 {
                            continue;
                        }
                        let pooled = stitch::PooledImage::new(img, Some(recycler.clone()));
                        if grab_paused.load(Ordering::Relaxed) {
                            continue;
                        }
                        let grid = stitch::sample_grid(pooled.as_raw(), w as usize, h as usize);
                        if last_grid == Some(grid)
                            && last_image
                                .as_ref()
                                .is_some_and(|prev| prev.as_raw() == pooled.as_raw())
                        {
                            continue;
                        }
                        let shared = Arc::new(pooled);
                        let profile = Arc::new(stitch::FrameProfile::from_image_with_grid(
                            &shared, grab_scale, grid,
                        ));
                        last_grid = Some(grid);
                        last_image = Some(shared.clone());
                        let mut guard = grab_queue.0.lock().unwrap_or_else(|p| p.into_inner());
                        if guard.stop {
                            break;
                        }
                        guard.push(shared, profile, Instant::now());
                        grab_queue.1.notify_one();
                    }
                    LiveFrameWait::Timeout => {}
                    LiveFrameWait::Disconnected => {
                        let mut guard = grab_queue.0.lock().unwrap_or_else(|p| p.into_inner());
                        guard.disconnected = true;
                        grab_queue.1.notify_all();
                        break;
                    }
                }
            }
            let _ = live.stop();
        })?;

    let mut grab = GrabGuard {
        queue: queue.clone(),
        thread: Some(grab_thread),
    };

    match grab_ready_rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(msg)) => {
            grab.stop_and_join();
            let _ = ready_tx.send(Err(msg.clone()));
            return Err(anyhow!(msg));
        }
        Err(_) => {
            grab.stop_and_join();
            let msg = "scroll grab thread stopped before initialization".to_string();
            let _ = ready_tx.send(Err(msg.clone()));
            return Err(anyhow!(msg));
        }
    }

    Ok(grab)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn wait_initial_frame(
    monitor_id: u32,
    region: Region,
    options: &ScrollOptions,
    cmd_rx: &Receiver<ScrollCommand>,
    queue: &Arc<(Mutex<FrameQueue>, Condvar)>,
    stitcher: &mut Stitcher,
    grab: &mut GrabGuard,
    ready_tx: &SyncSender<std::result::Result<(), String>>,
) -> Result<bool> {
    let mut first_frame_ready = false;
    // Wait briefly for the first live frame; on Windows DXGI an idle screen
    // may not deliver a frame immediately, so fall back once to RegionCapturer.
    let initial_wait_deadline = Instant::now() + Duration::from_millis(250);
    let mut next_fallback_at = initial_wait_deadline;
    let mut fallback_delay = Duration::from_millis(50);
    while !first_frame_ready {
        if let Ok(cmd) = cmd_rx.try_recv()
            && matches!(cmd, ScrollCommand::Discard | ScrollCommand::Finish)
        {
            grab.stop_and_join();
            let _ = ready_tx.send(Ok(()));
            return Ok(false);
        }
        match pop_frame(queue, Duration::from_millis(16)) {
            QueuePop::Frame { image, profile, .. } => {
                if let Err(err) = accept_initial_frame(stitcher, image, profile) {
                    grab.stop_and_join();
                    let _ = ready_tx.send(Err(format!("{err:#}")));
                    return Err(err);
                }
                first_frame_ready = true;
            }
            QueuePop::Timeout => {
                let now = Instant::now();
                if now >= initial_wait_deadline && now >= next_fallback_at {
                    match RegionCapturer::new(monitor_id, region)
                        .and_then(|capturer| capturer.capture())
                    {
                        Ok(img) => {
                            let pooled = Arc::new(stitch::PooledImage::unpooled(img));
                            let (w, h) = pooled.dimensions();
                            let grid =
                                stitch::sample_grid(pooled.as_raw(), w as usize, h as usize);
                            let profile = Arc::new(stitch::FrameProfile::from_image_with_grid(
                                &pooled,
                                options.scale,
                                grid,
                            ));
                            if let Err(err) = accept_initial_frame(stitcher, pooled, profile) {
                                grab.stop_and_join();
                                let _ = ready_tx.send(Err(format!("{err:#}")));
                                return Err(err);
                            }
                            first_frame_ready = true;
                        }
                        Err(err) => {
                            log::warn!("scroll initial fallback capture failed: {err:#}");
                            fallback_delay = (fallback_delay * 2).min(Duration::from_secs(1));
                            next_fallback_at = now + fallback_delay;
                        }
                    }
                }
            }
            QueuePop::Disconnected => break,
        }
    }

    if !first_frame_ready {
        grab.stop_and_join();
        let msg = "scroll capture received no initial frame".to_string();
        let _ = ready_tx.send(Err(msg.clone()));
        return Err(anyhow!(msg));
    }

    Ok(true)
}

pub(crate) struct PulseHandles {
    pub(crate) state: Arc<(Mutex<PulseConfig>, Condvar)>,
    pub(crate) failed: Arc<AtomicBool>,
    pub(crate) intervened: Arc<AtomicBool>,
    pub(crate) backpressured: Arc<AtomicBool>,
    pub(crate) guard: PulseGuard,
}

pub(crate) fn spawn_pulse_thread(
    center: Option<(f32, f32)>,
    queue: &Arc<(Mutex<FrameQueue>, Condvar)>,
) -> Result<PulseHandles> {
    let initial_center = center.unwrap_or((0.0, 0.0));
    let pulse_state = Arc::new((Mutex::new(PulseConfig::new(initial_center)), Condvar::new()));
    let pulse_failed = Arc::new(AtomicBool::new(false));
    let pulse_intervened = Arc::new(AtomicBool::new(false));
    let pulse_backpressured = Arc::new(AtomicBool::new(false));
    let pulse_thread = {
        let pulse_state = pulse_state.clone();
        let pulse_queue = queue.clone();
        let pulse_failed = pulse_failed.clone();
        let pulse_intervened = pulse_intervened.clone();
        let pulse_backpressured = pulse_backpressured.clone();
        thread::Builder::new()
            .name("snapit-scroll-pulse".into())
            .spawn(move || {
                let mut was_enabled = false;
                let mut next_pulse_at = Instant::now();
                let mut last_pause_until = Instant::now();
                loop {
                    let snapshot_cfg = {
                        let mut guard = pulse_state.0.lock().unwrap_or_else(|p| p.into_inner());
                        loop {
                            if guard.stop {
                                return;
                            }
                            if !guard.enabled {
                                was_enabled = false;
                                guard =
                                    pulse_state.1.wait(guard).unwrap_or_else(|p| p.into_inner());
                                continue;
                            }
                            let now = Instant::now();
                            if !was_enabled {
                                was_enabled = true;
                                last_pause_until = guard.pause_until;
                                next_pulse_at = now.max(guard.pause_until);
                            } else if guard.pause_until > last_pause_until {
                                last_pause_until = guard.pause_until;
                                next_pulse_at = next_pulse_at.max(guard.pause_until);
                            }
                            let due = next_pulse_at.max(guard.pause_until);
                            if now >= due {
                                break (
                                    guard.direction,
                                    guard.anchor,
                                    guard.mac_px,
                                    guard.win_notches,
                                    guard.interval,
                                    guard.grace_until,
                                );
                            }
                            let (next_guard, _) = pulse_state
                                .1
                                .wait_timeout(guard, due.saturating_duration_since(now))
                                .unwrap_or_else(|p| p.into_inner());
                            guard = next_guard;
                        }
                    };
                    let (direction, anchor, mac_px, win_notches, interval, grace_until) =
                        snapshot_cfg;
                    let stats = queue_stats(&pulse_queue);
                    let Some((eff_mac_px, eff_win_notches, eff_interval)) =
                        pace_pulse_for_queue(mac_px, win_notches, interval, stats.len, stats.capacity)
                    else {
                        pulse_backpressured.store(true, Ordering::Relaxed);
                        next_pulse_at = Instant::now() + interval.max(Duration::from_millis(20));
                        continue;
                    };
                    let now = Instant::now();
                    if now >= grace_until && scroller::user_intervened(anchor) {
                        pulse_intervened.store(true, Ordering::Relaxed);
                        let mut guard = pulse_state.0.lock().unwrap_or_else(|p| p.into_inner());
                        guard.enabled = false;
                        continue;
                    }
                    if !scroller::post_scroll_at(
                        direction,
                        anchor.0,
                        anchor.1,
                        eff_mac_px,
                        eff_win_notches,
                    ) {
                        pulse_failed.store(true, Ordering::Relaxed);
                        let mut guard = pulse_state.0.lock().unwrap_or_else(|p| p.into_inner());
                        guard.enabled = false;
                        continue;
                    }
                    next_pulse_at = Instant::now() + eff_interval;
                }
            })?
    };
    let pulser = PulseGuard {
        state: pulse_state.clone(),
        thread: Some(pulse_thread),
    };

    Ok(PulseHandles {
        state: pulse_state,
        failed: pulse_failed,
        intervened: pulse_intervened,
        backpressured: pulse_backpressured,
        guard: pulser,
    })
}

pub(crate) fn accept_initial_frame(
    stitcher: &mut Stitcher,
    image: Arc<stitch::PooledImage>,
    profile: Arc<stitch::FrameProfile>,
) -> Result<()> {
    match stitcher.feed_profile(image, profile, true) {
        FeedOutcome::Initial => Ok(()),
        FeedOutcome::Failed(error) => Err(anyhow!("scroll canvas I/O failed: {error}")),
        outcome => Err(anyhow!("unexpected initial frame outcome: {outcome:?}")),
    }
}

pub(crate) fn publish_snapshot(
    slot: &Arc<Mutex<Arc<ScrollSnapshot>>>,
    stitcher: &Stitcher,
    status: ScrollStatus,
    warning: Option<ScrollWarning>,
    auto: &AutoScrollState,
    paused: bool,
    pause: (Option<&(Arc<RgbaImage>, i64)>, u64),
) {
    let (pause_frame, pause_revision) = pause;
    let snap = Arc::new(ScrollSnapshot {
        width: stitcher.width(),
        height: stitcher.total_height(),
        frame_height: stitcher.frame_height(),
        frames: stitcher.frames(),
        started: true,
        auto_scrolling: auto.enabled,
        paused,
        status,
        error: None,
        warning,
        direction: stitcher.direction(),
        auto_direction: auto.direction,
        content_shift: stitcher.content_shift(),
        preview_revision: stitcher.preview_revision(),
        preview: stitcher.preview_tile(),
        preview_range: stitcher.preview_range(),
        viewport_origin_y: pause_frame.map_or(stitcher.viewport_origin_y(), |frame| frame.1),
        pause_frame: pause_frame.map(|frame| frame.0.clone()),
        pause_revision,
    });
    if let Ok(mut guard) = slot.lock() {
        *guard = snap;
    }
}

pub(crate) fn publish_failure(
    slot: &Arc<Mutex<Arc<ScrollSnapshot>>>,
    stitcher: &Stitcher,
    auto: &AutoScrollState,
    paused: bool,
    pause: (Option<&(Arc<RgbaImage>, i64)>, u64),
    error: &anyhow::Error,
) {
    publish_snapshot(
        slot,
        stitcher,
        ScrollStatus::Failed,
        None,
        auto,
        paused,
        pause,
    );
    if let Ok(mut guard) = slot.lock() {
        Arc::make_mut(&mut guard).error = Some(format!("{error:#}"));
    }
}

