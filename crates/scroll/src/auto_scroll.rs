//! Frame queue, backpressure pacing, pulse guards, and adaptive auto-scroll state machine.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crate::{
    AUTO_SCROLL_QUEUE_BACKPRESSURE, AUTO_SCROLL_REWIND_LIMIT, AUTO_SCROLL_STALL_LIMIT,
    FRAME_BUFFER_BUDGET_BYTES, MAX_FRAME_BUFFER_CAPACITY, MIN_FRAME_BUFFER_CAPACITY,
    ScrollDirection, ScrollSpeed, ScrollWarning, stitch,
};

pub(crate) const AUTO_SCROLL_WARNING_RETRIES: u32 = 3;
const AUTO_SCROLL_REVERSE_DISTANCE: u32 = 48;
const AUTO_SCROLL_REVERSE_FRAMES: u32 = 2;

pub(crate) struct QueuedFrame {
    pub(crate) image: Arc<stitch::PooledImage>,
    pub(crate) profile: Arc<stitch::FrameProfile>,
    pub(crate) captured_at: Instant,
}

pub(crate) struct FrameQueue {
    pub(crate) frames: VecDeque<QueuedFrame>,
    pub(crate) capacity: usize,
    pub(crate) disconnected: bool,
    pub(crate) stop: bool,
    pub(crate) dropped: u64,
    pub(crate) max_depth: usize,
}

impl FrameQueue {
    pub(crate) fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(MIN_FRAME_BUFFER_CAPACITY),
            capacity: MIN_FRAME_BUFFER_CAPACITY,
            disconnected: false,
            stop: false,
            dropped: 0,
            max_depth: 0,
        }
    }

    pub(crate) fn push(
        &mut self,
        image: Arc<stitch::PooledImage>,
        profile: Arc<stitch::FrameProfile>,
        captured_at: Instant,
    ) {
        let frame_bytes = image.as_raw().len().max(1);
        self.capacity = (FRAME_BUFFER_BUDGET_BYTES / frame_bytes)
            .clamp(MIN_FRAME_BUFFER_CAPACITY, MAX_FRAME_BUFFER_CAPACITY);
        self.frames.push_back(QueuedFrame {
            image,
            profile,
            captured_at,
        });
        while self.frames.len() > self.capacity {
            let len = self.frames.len();
            let mut drop_idx = 1usize;
            let mut min_span = Duration::MAX;
            for i in 1..len - 1 {
                let span = self.frames[i + 1]
                    .captured_at
                    .saturating_duration_since(self.frames[i - 1].captured_at);
                if span < min_span {
                    min_span = span;
                    drop_idx = i;
                }
            }
            self.frames.remove(drop_idx);
            self.dropped += 1;
        }
        self.max_depth = self.max_depth.max(self.frames.len());
    }
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum QueuePop {
    Frame {
        image: Arc<stitch::PooledImage>,
        profile: Arc<stitch::FrameProfile>,
        queue_empty: bool,
        dropped: u64,
        max_depth: usize,
    },
    Timeout,
    Disconnected,
}

pub(crate) fn pop_frame(queue: &(Mutex<FrameQueue>, Condvar), timeout: Duration) -> QueuePop {
    let mut guard = queue.0.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(item) = guard.frames.pop_front() {
        return QueuePop::Frame {
            image: item.image,
            profile: item.profile,
            queue_empty: guard.frames.is_empty(),
            dropped: guard.dropped,
            max_depth: guard.max_depth,
        };
    }
    if guard.disconnected {
        return QueuePop::Disconnected;
    }
    let (mut guard, _) = queue
        .1
        .wait_timeout(guard, timeout)
        .unwrap_or_else(|p| p.into_inner());
    if let Some(item) = guard.frames.pop_front() {
        QueuePop::Frame {
            image: item.image,
            profile: item.profile,
            queue_empty: guard.frames.is_empty(),
            dropped: guard.dropped,
            max_depth: guard.max_depth,
        }
    } else if guard.disconnected {
        QueuePop::Disconnected
    } else {
        QueuePop::Timeout
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct QueueStats {
    pub(crate) len: usize,
    pub(crate) capacity: usize,
    pub(crate) dropped: u64,
    pub(crate) max_depth: usize,
}

pub(crate) fn queue_stats(queue: &(Mutex<FrameQueue>, Condvar)) -> QueueStats {
    let guard = queue.0.lock().unwrap_or_else(|p| p.into_inner());
    QueueStats {
        len: guard.frames.len(),
        capacity: guard.capacity,
        dropped: guard.dropped,
        max_depth: guard.max_depth,
    }
}

pub(crate) fn pace_pulse_for_queue(
    mac_px: i32,
    win_notches: i32,
    interval: Duration,
    queue_len: usize,
    queue_capacity: usize,
) -> Option<(i32, i32, Duration)> {
    let pause_at = (queue_capacity / 2)
        .clamp(3, AUTO_SCROLL_QUEUE_BACKPRESSURE)
        .min(queue_capacity.saturating_sub(1).max(1));
    if queue_len >= pause_at {
        return None;
    }
    if queue_len + 1 == pause_at {
        return Some((mac_px, win_notches, interval.mul_f32(1.35)));
    }
    Some((mac_px, win_notches, interval))
}

pub(crate) struct GrabGuard {
    pub(crate) queue: Arc<(Mutex<FrameQueue>, Condvar)>,
    pub(crate) thread: Option<JoinHandle<()>>,
}

impl GrabGuard {
    pub(crate) fn stop_and_join(&mut self) {
        {
            let mut guard = self.queue.0.lock().unwrap_or_else(|p| p.into_inner());
            guard.stop = true;
            self.queue.1.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for GrabGuard {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

pub(crate) struct PulseConfig {
    pub(crate) enabled: bool,
    pub(crate) direction: ScrollDirection,
    pub(crate) anchor: (f32, f32),
    pub(crate) mac_px: i32,
    pub(crate) win_notches: i32,
    pub(crate) interval: Duration,
    pub(crate) pause_until: Instant,
    pub(crate) grace_until: Instant,
    pub(crate) stop: bool,
}

impl PulseConfig {
    pub(crate) fn new(center: (f32, f32)) -> Self {
        let now = Instant::now();
        Self {
            enabled: false,
            direction: ScrollDirection::Down,
            anchor: center,
            mac_px: 8,
            win_notches: 1,
            interval: Duration::from_millis(12),
            pause_until: now,
            grace_until: now,
            stop: false,
        }
    }
}

pub(crate) struct PulseGuard {
    pub(crate) state: Arc<(Mutex<PulseConfig>, Condvar)>,
    pub(crate) thread: Option<JoinHandle<()>>,
}

impl PulseGuard {
    pub(crate) fn stop_and_join(&mut self) {
        {
            let mut guard = self.state.0.lock().unwrap_or_else(|p| p.into_inner());
            guard.stop = true;
            guard.enabled = false;
            self.state.1.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PulseGuard {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

pub(crate) fn sync_pulser(
    pulse_state: &(Mutex<PulseConfig>, Condvar),
    auto: &AutoScrollState,
    active_h: u32,
    scale: f32,
    speed: ScrollSpeed,
) {
    let step = speed.plan_continuous(active_h, scale, auto.gain, auto.rewinding);
    let direction = if auto.rewinding {
        auto.direction.opposite()
    } else {
        auto.direction
    };
    let mut guard = pulse_state.0.lock().unwrap_or_else(|p| p.into_inner());
    guard.enabled = auto.enabled;
    guard.direction = direction;
    guard.anchor = auto.anchor;
    guard.mac_px = step.mac_px;
    guard.win_notches = step.win_notches;
    guard.interval = step.platform_interval();
    guard.pause_until = auto.pause_pulses_until;
    guard.grace_until = auto.grace_until;
    pulse_state.1.notify_all();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoScrollSettlement {
    Continue,
    ReachedBoundary,
    StopWithoutBoundary,
}

pub(crate) struct AutoScrollState {
    pub(crate) enabled: bool,
    pub(crate) direction: ScrollDirection,
    pub(crate) anchor: (f32, f32),
    pub(crate) next_eval_at: Instant,
    pub(crate) pause_pulses_until: Instant,
    pub(crate) grace_until: Instant,
    pub(crate) gain: f32,
    pub(crate) rewinding: bool,
    pub(crate) rewind_steps: u32,
    pub(crate) recovered_from_rewind: bool,
    pub(crate) stalls: u32,
    pub(crate) warning_retries: u32,
    pub(crate) window_displacement: i32,
    window_max_frame_dy: u32,
    reverse_distance: u32,
    reverse_frames: u32,
    pub(crate) boundary_grace_steps: u32,
    window_backpressured: bool,
}

impl AutoScrollState {
    pub(crate) fn new(center: (f32, f32)) -> Self {
        let now = Instant::now();
        Self {
            enabled: false,
            direction: ScrollDirection::Down,
            anchor: center,
            next_eval_at: now,
            pause_pulses_until: now,
            grace_until: now,
            gain: 1.0,
            rewinding: false,
            rewind_steps: 0,
            recovered_from_rewind: false,
            stalls: 0,
            warning_retries: 0,
            window_displacement: 0,
            window_max_frame_dy: 0,
            reverse_distance: 0,
            reverse_frames: 0,
            boundary_grace_steps: 0,
            window_backpressured: false,
        }
    }

    pub(crate) fn reset_step(&mut self) {
        self.stalls = 0;
        self.warning_retries = 0;
        self.gain = 1.0;
        self.rewinding = false;
        self.rewind_steps = 0;
        self.recovered_from_rewind = false;
        self.boundary_grace_steps = 0;
        self.begin_step();
    }

    pub(crate) fn begin_step(&mut self) {
        self.window_displacement = 0;
        self.window_max_frame_dy = 0;
        self.reverse_distance = 0;
        self.reverse_frames = 0;
        self.window_backpressured = false;
    }

    pub(crate) fn note_backpressure(&mut self) {
        self.window_backpressured = true;
    }

    pub(crate) fn observe_motion(&mut self, dy: i32, observed: ScrollDirection) -> bool {
        self.window_displacement = self.window_displacement.saturating_add(dy);
        self.window_max_frame_dy = self.window_max_frame_dy.max(dy.unsigned_abs());
        if !self.enabled {
            self.direction = observed;
            return false;
        }
        if self.rewinding {
            // Same-direction momentum can still arrive right after entering
            // rewind; wait for actual reverse motion before recovering.
            if observed == self.direction {
                return false;
            }
            self.rewinding = false;
            self.rewind_steps = 0;
            self.warning_retries = 0;
            self.recovered_from_rewind = true;
            self.reverse_distance = 0;
            self.reverse_frames = 0;
            return false;
        }
        if observed == self.direction {
            self.reverse_distance = 0;
            self.reverse_frames = 0;
            return false;
        }
        self.reverse_distance = self.reverse_distance.saturating_add(dy.unsigned_abs());
        self.reverse_frames = self.reverse_frames.saturating_add(1);
        self.reverse_distance >= AUTO_SCROLL_REVERSE_DISTANCE
            && self.reverse_frames >= AUTO_SCROLL_REVERSE_FRAMES
    }

    pub(crate) fn settle(
        &mut self,
        warning: Option<ScrollWarning>,
        active_h: u32,
        target_px: f32,
    ) -> AutoScrollSettlement {
        if self.recovered_from_rewind {
            self.recovered_from_rewind = false;
            self.stalls = 0;
            return AutoScrollSettlement::Continue;
        }
        if warning.is_none() && self.boundary_grace_steps > 0 {
            self.boundary_grace_steps -= 1;
            self.stalls = 0;
            return AutoScrollSettlement::Continue;
        }
        if !self.rewinding && self.window_displacement.unsigned_abs() >= 2 {
            self.stalls = 0;
            self.warning_retries = 0;
            if active_h > 0 {
                if self.window_max_frame_dy as f32 > active_h as f32 * 0.40 {
                    let prev_gain = self.gain;
                    self.gain = (self.gain * 0.65).clamp(0.10, 2.5);
                    log::debug!(
                        "scroll auto-scroll damped for overshoot (max_dy={}, active_h={active_h}, gain={prev_gain:.2}->{:.2})",
                        self.window_max_frame_dy,
                        self.gain
                    );
                } else if self.window_backpressured {
                    log::debug!(
                        "scroll auto-scroll holding gain under queue backpressure (gain={:.2})",
                        self.gain
                    );
                } else {
                    let actual = self.window_displacement.unsigned_abs() as f32;
                    let ratio = target_px.max(32.0) / actual;
                    self.gain =
                        (self.gain * (0.55 + 0.45 * ratio.clamp(0.5, 1.5))).clamp(0.10, 2.5);
                }
            }
            return AutoScrollSettlement::Continue;
        }
        self.stalls = self.stalls.saturating_add(1);
        match warning {
            Some(ScrollWarning::TooFast) => {
                if !self.rewinding {
                    self.gain = (self.gain * 0.5).max(0.10);
                    self.rewinding = true;
                    self.rewind_steps = 1;
                    AutoScrollSettlement::Continue
                } else if self.rewind_steps < AUTO_SCROLL_REWIND_LIMIT {
                    self.rewind_steps += 1;
                    AutoScrollSettlement::Continue
                } else {
                    self.rewinding = false;
                    AutoScrollSettlement::StopWithoutBoundary
                }
            }
            Some(ScrollWarning::LowTexture) => {
                if self.warning_retries < AUTO_SCROLL_WARNING_RETRIES {
                    self.warning_retries += 1;
                    self.gain = (self.gain * 0.6).max(0.10);
                    AutoScrollSettlement::Continue
                } else {
                    AutoScrollSettlement::StopWithoutBoundary
                }
            }
            None if self.stalls >= AUTO_SCROLL_STALL_LIMIT => AutoScrollSettlement::ReachedBoundary,
            None => AutoScrollSettlement::Continue,
        }
    }

    pub(crate) fn brake_for_too_fast(&mut self, now: Instant, already_too_fast: bool) {
        if self.enabled && !self.rewinding && !already_too_fast {
            let brake = now + Duration::from_millis(90);
            self.pause_pulses_until = brake;
            self.next_eval_at = brake;
        }
    }

    pub(crate) fn stop(&mut self) {
        self.enabled = false;
        self.rewinding = false;
        self.rewind_steps = 0;
        self.recovered_from_rewind = false;
    }
}

