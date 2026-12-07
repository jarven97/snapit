//! Main scroll-capture coordination loop.

use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use snapit_capture::{DiskImage, Region, RgbaImage};

use crate::auto_scroll::{
    AutoScrollSettlement, AutoScrollState, FrameQueue, QueuePop, QueueStats, pop_frame,
    queue_stats, sync_pulser,
};
use crate::capture_threads::{
    PulseHandles, publish_failure, publish_snapshot, spawn_grab_thread, spawn_pulse_thread,
    wait_initial_frame,
};
use crate::{
    AUTO_SCROLL_REWIND_LIMIT, FeedOutcome, IDLE_FLUSH_DELAY, POLL_TIMEOUT,
    PREVIEW_REFRESH_INTERVAL, SETTLE_DRAIN_CAP, ScrollCommand, ScrollDirection, ScrollOptions,
    ScrollSnapshot, ScrollStatus, ScrollWarning, StitchConfig, Stitcher, scroller, stitch,
};

pub(crate) fn capture_loop(
    monitor_id: u32,
    region: Region,
    center: Option<(f32, f32)>,
    options: ScrollOptions,
    cmd_rx: Receiver<ScrollCommand>,
    snapshot_slot: Arc<Mutex<Arc<ScrollSnapshot>>>,
    ready_tx: std::sync::mpsc::SyncSender<std::result::Result<(), String>>,
) -> Result<Option<(DiskImage, u32)>> {
    let queue = Arc::new((Mutex::new(FrameQueue::new()), Condvar::new()));
    let paused_flag = Arc::new(AtomicBool::new(false));
    let mut grab = spawn_grab_thread(
        monitor_id,
        region,
        &options,
        &queue,
        &paused_flag,
        &ready_tx,
    )?;

    let stitch_cfg = StitchConfig::default().with_scale(options.scale);
    let mut stitcher = Stitcher::new(stitch_cfg);
    let mut warning: Option<ScrollWarning> = None;
    let mut paused = false;
    let mut auto = AutoScrollState::new(center.unwrap_or((0.0, 0.0)));
    let mut last_activity = Instant::now();
    let mut input_guard: Option<scroller::ScrollInputGuard> = None;

    if !wait_initial_frame(
        monitor_id,
        region,
        &options,
        &cmd_rx,
        &queue,
        &mut stitcher,
        &mut grab,
        &ready_tx,
    )? {
        return Ok(None);
    }

    let mut status = ScrollStatus::Capturing;
    let mut pause_frame: Option<(Arc<RgbaImage>, i64)> = None;
    let mut pause_revision = 0u64;
    stitcher.set_preview_range_with_follow(0, stitcher.total_height().saturating_mul(3), true);
    if let Err(err) = stitcher.refresh_preview() {
        grab.stop_and_join();
        let _ = ready_tx.send(Err(format!("{err:#}")));
        return Err(err);
    }
    publish_snapshot(
        &snapshot_slot,
        &stitcher,
        status,
        warning,
        &auto,
        paused,
        (pause_frame.as_ref(), pause_revision),
    );
    let _ = ready_tx.send(Ok(()));
    let display_hz = snapit_capture::monitor_refresh_rate(monitor_id);
    log::info!(
        "scroll capture started: {}x{} fps={} display_hz={:?} speed={:?}",
        stitcher.width(),
        stitcher.total_height(),
        options.fps,
        display_hz,
        options.auto_scroll_speed
    );

    let PulseHandles {
        state: pulse_state,
        failed: pulse_failed,
        intervened: pulse_intervened,
        backpressured: pulse_backpressured,
        guard: mut pulser,
    } = spawn_pulse_thread(center, &queue)?;

    macro_rules! capture_step {
        ($result:expr) => {
            match $result {
                Ok(value) => value,
                Err(error) => {
                    auto.stop();
                    pulser.stop_and_join();
                    if let Some(guard) = input_guard.as_mut() {
                        guard.restore();
                    }
                    grab.stop_and_join();
                    publish_failure(
                        &snapshot_slot,
                        &stitcher,
                        &auto,
                        paused,
                        (pause_frame.as_ref(), pause_revision),
                        &error,
                    );
                    return Err(error);
                }
            }
        };
    }

    let mut finish_requested = false;
    let mut discard_requested = false;
    let mut pending_preview_range: Option<(u32, u32, bool)> = None;
    let mut pending_annotation_origin: Option<i64> = None;
    let mut last_frame: Option<(Arc<stitch::PooledImage>, Arc<stitch::FrameProfile>)> = None;
    let mut last_preview_at = Instant::now();
    let mut consecutive_too_fast: u32 = 0;

    loop {
        let mut commands_open = true;
        while commands_open {
            match cmd_rx.try_recv() {
                Ok(cmd) => match cmd {
                    ScrollCommand::SetAutoScroll { enabled, direction } => {
                        if let Some(direction) = direction {
                            auto.direction = direction;
                        }
                        if enabled {
                            let guard =
                                input_guard.get_or_insert_with(scroller::ScrollInputGuard::new);
                            if let Some((cx, cy)) = center {
                                guard.move_to(cx, cy);
                                auto.anchor = scroller::cursor_position().unwrap_or((cx, cy));
                            } else if let Some(pos) = scroller::cursor_position() {
                                auto.anchor = pos;
                            }
                            auto.enabled = true;
                            auto.reset_step();
                            auto.boundary_grace_steps = 2;
                            let now = Instant::now();
                            let eval_window = options
                                .auto_scroll_speed
                                .plan_continuous(
                                    stitcher.active_height(),
                                    options.scale,
                                    auto.gain,
                                    false,
                                )
                                .eval_window;
                            auto.pause_pulses_until = now + Duration::from_millis(60);
                            auto.next_eval_at = now + Duration::from_millis(60) + eval_window;
                            auto.grace_until = now + Duration::from_millis(150);
                            warning = None;
                            consecutive_too_fast = 0;
                            paused = false;
                            paused_flag.store(false, Ordering::Relaxed);
                            status = ScrollStatus::AutoScrolling;
                            pulse_failed.store(false, Ordering::Relaxed);
                            pulse_intervened.store(false, Ordering::Relaxed);
                            pulse_backpressured.store(false, Ordering::Relaxed);
                            sync_pulser(
                                &pulse_state,
                                &auto,
                                stitcher.active_height(),
                                options.scale,
                                options.auto_scroll_speed,
                            );
                            log::info!(
                                "scroll auto-scroll enabled direction={:?} at {:?}",
                                auto.direction,
                                auto.anchor
                            );
                        } else {
                            auto.stop();
                            sync_pulser(
                                &pulse_state,
                                &auto,
                                stitcher.active_height(),
                                options.scale,
                                options.auto_scroll_speed,
                            );
                            if let Some(guard) = input_guard.as_mut() {
                                guard.restore();
                            }
                            if matches!(
                                status,
                                ScrollStatus::AutoScrolling | ScrollStatus::ReachedEnd
                            ) {
                                status = ScrollStatus::Capturing;
                            }
                            log::info!("scroll auto-scroll disabled");
                        }
                        publish_snapshot(
                            &snapshot_slot,
                            &stitcher,
                            status,
                            warning,
                            &auto,
                            paused,
                            (pause_frame.as_ref(), pause_revision),
                        );
                    }
                    ScrollCommand::SetPaused(p) => {
                        paused = p;
                        paused_flag.store(paused, Ordering::Relaxed);
                        if paused {
                            auto.stop();
                            sync_pulser(
                                &pulse_state,
                                &auto,
                                stitcher.active_height(),
                                options.scale,
                                options.auto_scroll_speed,
                            );
                            if let Some(guard) = input_guard.as_mut() {
                                guard.restore();
                            }
                            capture_step!(stitcher.flush_pending());
                            capture_step!(stitcher.refresh_preview());
                            last_preview_at = Instant::now();
                            pause_frame = capture_step!(stitcher.annotation_frame())
                                .map(|(image, origin)| (Arc::new(image), origin));
                            pause_revision = pause_revision.wrapping_add(1);
                            status = ScrollStatus::Paused;
                        } else {
                            pause_frame = None;
                            pending_annotation_origin = None;
                            status = ScrollStatus::Capturing;
                        }
                        publish_snapshot(
                            &snapshot_slot,
                            &stitcher,
                            status,
                            warning,
                            &auto,
                            paused,
                            (pause_frame.as_ref(), pause_revision),
                        );
                    }
                    ScrollCommand::SetPreviewRange {
                        start,
                        rows,
                        follow,
                    } => {
                        pending_preview_range = Some((start, rows, follow));
                    }
                    ScrollCommand::SetAnnotationOrigin(origin) => {
                        pending_annotation_origin = Some(origin);
                    }
                    ScrollCommand::Reset => {
                        pending_preview_range = None;
                        pending_annotation_origin = None;
                        auto.stop();
                        auto.direction = ScrollDirection::Down;
                        auto.reset_step();
                        pulse_backpressured.store(false, Ordering::Relaxed);
                        sync_pulser(
                            &pulse_state,
                            &auto,
                            stitcher.active_height(),
                            options.scale,
                            options.auto_scroll_speed,
                        );
                        if let Some(guard) = input_guard.as_mut() {
                            guard.restore();
                        }
                        warning = None;
                        consecutive_too_fast = 0;
                        paused = false;
                        paused_flag.store(false, Ordering::Relaxed);
                        pause_frame = None;
                        status = ScrollStatus::Capturing;
                        stitcher = Stitcher::new(stitch_cfg);
                        if let Some((frame, profile)) = last_frame.clone() {
                            stitcher.feed_profile(frame, profile, true);
                        }
                        stitcher.set_preview_range_with_follow(
                            0,
                            stitcher.total_height().saturating_mul(3),
                            true,
                        );
                        let _ = stitcher.refresh_preview();
                        last_preview_at = Instant::now();
                        publish_snapshot(
                            &snapshot_slot,
                            &stitcher,
                            status,
                            warning,
                            &auto,
                            false,
                            (None, pause_revision),
                        );
                        log::info!("scroll stitcher reset");
                    }
                    ScrollCommand::Finish => finish_requested = true,
                    ScrollCommand::Discard => discard_requested = true,
                },
                Err(std::sync::mpsc::TryRecvError::Disconnected) => commands_open = false,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }

        if let Some((start, rows, follow)) = pending_preview_range.take()
            && !finish_requested
            && !discard_requested
        {
            stitcher.set_preview_range_with_follow(start, rows, follow);
            if !follow || last_preview_at.elapsed() >= PREVIEW_REFRESH_INTERVAL {
                capture_step!(stitcher.refresh_preview());
                last_preview_at = Instant::now();
                publish_snapshot(
                    &snapshot_slot,
                    &stitcher,
                    status,
                    warning,
                    &auto,
                    paused,
                    (pause_frame.as_ref(), pause_revision),
                );
            }
        }

        if let Some(origin) = pending_annotation_origin.take()
            && paused
            && pause_frame.is_some()
            && !finish_requested
            && !discard_requested
        {
            pause_frame = capture_step!(stitcher.annotation_frame_at(origin))
                .map(|(image, origin)| (Arc::new(image), origin));
            pause_revision = pause_revision.wrapping_add(1);
            publish_snapshot(
                &snapshot_slot,
                &stitcher,
                status,
                warning,
                &auto,
                paused,
                (pause_frame.as_ref(), pause_revision),
            );
        }

        if !commands_open {
            auto.stop();
            pulser.stop_and_join();
            if let Some(guard) = input_guard.as_mut() {
                guard.restore();
            }
            finish_requested = true;
        }

        if discard_requested {
            auto.stop();
            pulser.stop_and_join();
            grab.stop_and_join();
            return Ok(None);
        }
        if finish_requested {
            auto.stop();
            pulser.stop_and_join();
            break;
        }

        if auto.enabled {
            let now = Instant::now();
            if pulse_intervened.swap(false, Ordering::Relaxed)
                || (now >= auto.grace_until && scroller::user_intervened(auto.anchor))
            {
                auto.stop();
                sync_pulser(
                    &pulse_state,
                    &auto,
                    stitcher.active_height(),
                    options.scale,
                    options.auto_scroll_speed,
                );
                if let Some(guard) = input_guard.as_mut() {
                    guard.restore();
                }
                status = ScrollStatus::StoppedByUser;
                log::info!("scroll auto-scroll stopped by user intervention");
                publish_snapshot(
                    &snapshot_slot,
                    &stitcher,
                    status,
                    warning,
                    &auto,
                    paused,
                    (pause_frame.as_ref(), pause_revision),
                );
            } else if pulse_failed.swap(false, Ordering::Relaxed) {
                auto.stop();
                sync_pulser(
                    &pulse_state,
                    &auto,
                    stitcher.active_height(),
                    options.scale,
                    options.auto_scroll_speed,
                );
                if let Some(guard) = input_guard.as_mut() {
                    guard.restore();
                }
                status = ScrollStatus::Capturing;
                publish_snapshot(
                    &snapshot_slot,
                    &stitcher,
                    status,
                    warning,
                    &auto,
                    paused,
                    (pause_frame.as_ref(), pause_revision),
                );
            } else {
                let stats = queue_stats(&queue);
                let queue_empty = stats.len == 0;
                if pulse_backpressured.swap(false, Ordering::Relaxed) {
                    auto.note_backpressure();
                }
                let step = options.auto_scroll_speed.plan_continuous(
                    stitcher.active_height(),
                    options.scale,
                    auto.gain,
                    auto.rewinding,
                );
                if now >= auto.next_eval_at
                    && (queue_empty || now >= auto.next_eval_at + SETTLE_DRAIN_CAP)
                {
                    if (warning.is_some() || auto.window_displacement.unsigned_abs() < 2)
                        && capture_step!(stitcher.flush_pending())
                    {
                        if last_preview_at.elapsed() >= PREVIEW_REFRESH_INTERVAL {
                            capture_step!(stitcher.refresh_preview());
                            last_preview_at = Instant::now();
                        }
                        publish_snapshot(
                            &snapshot_slot,
                            &stitcher,
                            status,
                            warning,
                            &auto,
                            paused,
                            (pause_frame.as_ref(), pause_revision),
                        );
                    }
                    let was_rewinding = auto.rewinding;
                    let target_px = stitcher.active_height() as f32
                        * options.auto_scroll_speed.target_viewports_per_sec()
                        * step.eval_window.as_secs_f32();
                    let settlement = auto.settle(warning, stitcher.active_height(), target_px);
                    match settlement {
                        AutoScrollSettlement::Continue => {
                            if !was_rewinding && auto.rewinding {
                                log::info!(
                                    "scroll auto-scroll entering rewind step {}/{} (gain={:.2})",
                                    auto.rewind_steps,
                                    AUTO_SCROLL_REWIND_LIMIT,
                                    auto.gain
                                );
                            }
                        }
                        AutoScrollSettlement::ReachedBoundary => {
                            auto.stop();
                            if let Some(guard) = input_guard.as_mut() {
                                guard.restore();
                            }
                            status = ScrollStatus::ReachedEnd;
                            log::info!(
                                "scroll auto-scroll reached {:?} boundary (height={})",
                                auto.direction,
                                stitcher.total_height()
                            );
                        }
                        AutoScrollSettlement::StopWithoutBoundary => {
                            auto.stop();
                            if let Some(guard) = input_guard.as_mut() {
                                guard.restore();
                            }
                            status = ScrollStatus::Capturing;
                            log::warn!(
                                "scroll auto-scroll stopped without a confirmed boundary: {:?} (rewinding={was_rewinding}, gain={:.2})",
                                warning,
                                auto.gain
                            );
                        }
                    }
                    if auto.enabled {
                        auto.begin_step();
                        let next_step = options.auto_scroll_speed.plan_continuous(
                            stitcher.active_height(),
                            options.scale,
                            auto.gain,
                            auto.rewinding,
                        );
                        auto.next_eval_at = now + next_step.eval_window;
                    }
                    sync_pulser(
                        &pulse_state,
                        &auto,
                        stitcher.active_height(),
                        options.scale,
                        options.auto_scroll_speed,
                    );
                    publish_snapshot(
                        &snapshot_slot,
                        &stitcher,
                        status,
                        warning,
                        &auto,
                        paused,
                        (pause_frame.as_ref(), pause_revision),
                    );
                }
            }
        }

        match pop_frame(&queue, POLL_TIMEOUT) {
            QueuePop::Frame {
                image,
                profile,
                queue_empty,
                dropped,
                max_depth,
            } => {
                last_frame = Some((image.clone(), profile.clone()));
                if paused {
                    continue;
                }
                let refresh_now =
                    queue_empty && last_preview_at.elapsed() >= PREVIEW_REFRESH_INTERVAL;
                match stitcher.feed_profile(image, profile, refresh_now) {
                    FeedOutcome::Initial | FeedOutcome::Unchanged => {}
                    FeedOutcome::Moved { dy } | FeedOutcome::Stitched { dy, .. } => {
                        if refresh_now {
                            last_preview_at = Instant::now();
                        }
                        last_activity = Instant::now();
                        let was_rewinding = auto.rewinding;
                        let took_over = auto.observe_motion(dy, stitcher.direction());
                        if took_over {
                            auto.stop();
                            sync_pulser(
                                &pulse_state,
                                &auto,
                                stitcher.active_height(),
                                options.scale,
                                options.auto_scroll_speed,
                            );
                            if let Some(guard) = input_guard.as_mut() {
                                guard.restore();
                            }
                            status = ScrollStatus::StoppedByUser;
                            log::info!("scroll auto-scroll taken over by manual reverse scrolling");
                        } else if was_rewinding && !auto.rewinding {
                            let resume = Instant::now() + Duration::from_millis(120);
                            auto.pause_pulses_until = resume;
                            let eval_window = options
                                .auto_scroll_speed
                                .plan_continuous(
                                    stitcher.active_height(),
                                    options.scale,
                                    auto.gain,
                                    false,
                                )
                                .eval_window;
                            auto.next_eval_at = resume + eval_window;
                            sync_pulser(
                                &pulse_state,
                                &auto,
                                stitcher.active_height(),
                                options.scale,
                                options.auto_scroll_speed,
                            );
                            log::info!(
                                "scroll auto-scroll recovered from rewind (dy={dy}, gain={:.2})",
                                auto.gain
                            );
                        } else if matches!(
                            status,
                            ScrollStatus::ReachedEnd | ScrollStatus::StoppedByUser
                        ) {
                            status = ScrollStatus::Capturing;
                        }
                        warning = None;
                        consecutive_too_fast = 0;
                        publish_snapshot(
                            &snapshot_slot,
                            &stitcher,
                            status,
                            warning,
                            &auto,
                            paused,
                            (pause_frame.as_ref(), pause_revision),
                        );
                    }
                    FeedOutcome::Warning(warn) => {
                        if warn == ScrollWarning::TooFast {
                            consecutive_too_fast = consecutive_too_fast.saturating_add(1);
                            if consecutive_too_fast >= 2 {
                                auto.brake_for_too_fast(
                                    Instant::now(),
                                    warning == Some(ScrollWarning::TooFast),
                                );
                                sync_pulser(
                                    &pulse_state,
                                    &auto,
                                    stitcher.active_height(),
                                    options.scale,
                                    options.auto_scroll_speed,
                                );
                            }
                        } else {
                            consecutive_too_fast = 0;
                        }
                        if warning != Some(warn) {
                            log::info!(
                                "scroll warning={warn:?} active_h={} queue_dropped={dropped} max_queue_depth={max_depth}",
                                stitcher.active_height()
                            );
                            warning = Some(warn);
                            publish_snapshot(
                                &snapshot_slot,
                                &stitcher,
                                status,
                                warning,
                                &auto,
                                paused,
                                (pause_frame.as_ref(), pause_revision),
                            );
                        }
                    }
                    FeedOutcome::DimensionsChanged { expected, actual } => {
                        let error = anyhow!(
                            "scroll frame dimensions changed from {}x{} to {}x{}",
                            expected.0,
                            expected.1,
                            actual.0,
                            actual.1
                        );
                        auto.stop();
                        pulser.stop_and_join();
                        if let Some(guard) = input_guard.as_mut() {
                            guard.restore();
                        }
                        grab.stop_and_join();
                        publish_failure(
                            &snapshot_slot,
                            &stitcher,
                            &auto,
                            paused,
                            (pause_frame.as_ref(), pause_revision),
                            &error,
                        );
                        return Err(error);
                    }
                    FeedOutcome::Failed(error) => {
                        let error = anyhow!("scroll canvas I/O failed: {error}");
                        auto.stop();
                        pulser.stop_and_join();
                        if let Some(guard) = input_guard.as_mut() {
                            guard.restore();
                        }
                        grab.stop_and_join();
                        publish_failure(
                            &snapshot_slot,
                            &stitcher,
                            &auto,
                            paused,
                            (pause_frame.as_ref(), pause_revision),
                            &error,
                        );
                        return Err(error);
                    }
                }
                if queue_empty
                    && stitcher.preview_dirty()
                    && last_preview_at.elapsed() >= PREVIEW_REFRESH_INTERVAL
                {
                    capture_step!(stitcher.refresh_preview());
                    last_preview_at = Instant::now();
                    publish_snapshot(
                        &snapshot_slot,
                        &stitcher,
                        status,
                        warning,
                        &auto,
                        paused,
                        (pause_frame.as_ref(), pause_revision),
                    );
                }
            }
            QueuePop::Timeout => {
                let mut changed = false;
                if !paused
                    && last_activity.elapsed() >= IDLE_FLUSH_DELAY
                    && capture_step!(stitcher.flush_pending())
                {
                    changed = true;
                }
                if !paused
                    && stitcher.preview_dirty()
                    && last_preview_at.elapsed() >= PREVIEW_REFRESH_INTERVAL
                {
                    capture_step!(stitcher.refresh_preview());
                    last_preview_at = Instant::now();
                    changed = true;
                }
                if changed {
                    publish_snapshot(
                        &snapshot_slot,
                        &stitcher,
                        status,
                        warning,
                        &auto,
                        paused,
                        (pause_frame.as_ref(), pause_revision),
                    );
                }
            }
            QueuePop::Disconnected => break,
        }
    }

    let QueueStats {
        dropped, max_depth, ..
    } = queue_stats(&queue);
    grab.stop_and_join();
    capture_step!(stitcher.flush_pending());
    let content_shift = stitcher.content_shift();
    let image = capture_step!(stitcher.assemble_disk());
    if let Some(img) = &image {
        log::info!(
            "scroll finished: {}x{} frames={} queue_dropped={dropped} max_queue_depth={max_depth}",
            img.width(),
            img.height(),
            stitcher.frames()
        );
    }
    Ok(image.map(|image| (image, content_shift)))
}

