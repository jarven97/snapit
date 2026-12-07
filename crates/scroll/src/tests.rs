use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::anyhow;
use snapit_capture::RgbaImage;

use crate::auto_scroll::{
    AUTO_SCROLL_WARNING_RETRIES, AutoScrollSettlement, AutoScrollState, FrameQueue,
    pace_pulse_for_queue,
};
use crate::capture_threads::publish_failure;
use crate::*;

fn auto() -> AutoScrollState {
    AutoScrollState::new((0.0, 0.0))
}

#[test]
fn background_failure_is_published_to_the_ui() {
    let slot = Arc::new(Mutex::new(Arc::new(ScrollSnapshot::default())));
    let stitcher = Stitcher::new(StitchConfig::default());
    let auto = auto();
    let error = anyhow!("disk full");

    publish_failure(&slot, &stitcher, &auto, false, (None, 0), &error);

    let snapshot = slot.lock().unwrap();
    assert_eq!(snapshot.status, ScrollStatus::Failed);
    assert_eq!(snapshot.error.as_deref(), Some("disk full"));
}

#[test]
fn manual_upward_motion_becomes_the_next_automatic_direction() {
    let mut state = auto();
    assert!(!state.observe_motion(-20, ScrollDirection::Up));
    assert_eq!(state.direction, ScrollDirection::Up);
}

#[test]
fn automatic_rollback_needs_sustained_reverse_motion() {
    let mut state = auto();
    state.enabled = true;
    assert!(!state.observe_motion(-8, ScrollDirection::Up));
    assert!(!state.observe_motion(6, ScrollDirection::Down));
    assert!(!state.observe_motion(-20, ScrollDirection::Up));
    assert!(state.observe_motion(-30, ScrollDirection::Up));
}

#[test]
fn motion_inside_the_existing_canvas_is_not_a_boundary_stall() {
    let mut state = auto();
    state.enabled = true;
    state.observe_motion(-20, ScrollDirection::Up);
    assert_eq!(
        state.settle(None, 500, 190.0),
        AutoScrollSettlement::Continue
    );
    state.observe_motion(-20, ScrollDirection::Up);
    assert_eq!(
        state.settle(None, 500, 190.0),
        AutoScrollSettlement::Continue
    );
    assert_eq!(state.stalls, 0);
}

#[test]
fn cancelling_pixel_jitter_does_not_hide_a_scroll_boundary() {
    let mut state = auto();
    state.enabled = true;
    for expected in 1..=AUTO_SCROLL_STALL_LIMIT {
        state.observe_motion(1, ScrollDirection::Down);
        state.observe_motion(-1, ScrollDirection::Up);
        let outcome = state.settle(None, 500, 190.0);
        assert_eq!(state.stalls, expected);
        if expected == AUTO_SCROLL_STALL_LIMIT {
            assert_eq!(outcome, AutoScrollSettlement::ReachedBoundary);
        } else {
            assert_eq!(outcome, AutoScrollSettlement::Continue);
        }
    }
}

#[test]
fn one_pixel_motion_is_below_the_boundary_noise_floor() {
    let mut state = auto();
    state.enabled = true;
    for expected in 1..=AUTO_SCROLL_STALL_LIMIT {
        state.begin_step();
        state.observe_motion(1, ScrollDirection::Down);
        let outcome = state.settle(None, 500, 190.0);
        assert_eq!(state.stalls, expected);
        if expected == AUTO_SCROLL_STALL_LIMIT {
            assert_eq!(outcome, AutoScrollSettlement::ReachedBoundary);
        } else {
            assert_eq!(outcome, AutoScrollSettlement::Continue);
        }
    }
}

#[test]
fn motion_is_measured_per_pulse_group() {
    let mut state = auto();
    state.enabled = true;
    state.observe_motion(100, ScrollDirection::Down);
    assert_eq!(
        state.settle(None, 500, 190.0),
        AutoScrollSettlement::Continue
    );
    state.begin_step();
    for expected in 1..=AUTO_SCROLL_STALL_LIMIT {
        let outcome = state.settle(None, 500, 190.0);
        if expected == AUTO_SCROLL_STALL_LIMIT {
            assert_eq!(outcome, AutoScrollSettlement::ReachedBoundary);
        } else {
            assert_eq!(outcome, AutoScrollSettlement::Continue);
        }
    }
}

#[test]
fn resumed_auto_scroll_gets_two_settle_grace_steps() {
    let mut state = auto();
    state.enabled = true;
    state.boundary_grace_steps = 2;
    assert_eq!(
        state.settle(None, 500, 190.0),
        AutoScrollSettlement::Continue
    );
    assert_eq!(
        state.settle(None, 500, 190.0),
        AutoScrollSettlement::Continue
    );
    for expected in 1..=AUTO_SCROLL_STALL_LIMIT {
        let outcome = state.settle(None, 500, 190.0);
        if expected == AUTO_SCROLL_STALL_LIMIT {
            assert_eq!(outcome, AutoScrollSettlement::ReachedBoundary);
        } else {
            assert_eq!(outcome, AutoScrollSettlement::Continue);
        }
    }
}

#[test]
fn recovered_motion_resets_warning_backoff() {
    let mut state = auto();
    state.enabled = true;
    state.settle(Some(ScrollWarning::LowTexture), 500, 190.0);
    assert_eq!(state.warning_retries, 1);
    state.observe_motion(190, ScrollDirection::Down);
    assert_eq!(
        state.settle(None, 500, 190.0),
        AutoScrollSettlement::Continue
    );
    assert_eq!(state.warning_retries, 0);
    assert!((state.gain - 0.6).abs() < 1e-4);
}

#[test]
fn warning_recovery_is_bounded_and_never_claims_a_boundary() {
    let mut state = auto();
    state.enabled = true;
    for expected in 1..=AUTO_SCROLL_WARNING_RETRIES {
        assert_eq!(
            state.settle(Some(ScrollWarning::LowTexture), 500, 190.0),
            AutoScrollSettlement::Continue
        );
        assert_eq!(state.warning_retries, expected);
    }
    assert_eq!(
        state.settle(Some(ScrollWarning::LowTexture), 500, 190.0),
        AutoScrollSettlement::StopWithoutBoundary
    );
}

#[test]
fn frame_queue_thins_interior_frames_with_minimum_gap() {
    let mut q = FrameQueue::new();
    // ~400 KiB per frame -> capacity clamps to MAX_FRAME_BUFFER_CAPACITY (64)
    let mk_img = |v: u8| {
        Arc::new(stitch::PooledImage::unpooled(RgbaImage::from_pixel(
            320,
            320,
            image::Rgba([v, 0, 0, 255]),
        )))
    };
    let dummy_profile = Arc::new(stitch::FrameProfile::from_image_with_grid(
        &mk_img(0),
        1.0,
        [0; 64],
    ));
    let t0 = Instant::now();
    for i in 0..80u8 {
        q.push(
            mk_img(i),
            dummy_profile.clone(),
            t0 + Duration::from_millis(u64::from(i) * 16),
        );
    }
    assert_eq!(q.frames.len(), MAX_FRAME_BUFFER_CAPACITY);
    assert_eq!(q.dropped, 16);
    assert_eq!(q.frames.front().unwrap().image.get_pixel(0, 0)[0], 0);
    assert_eq!(q.frames.back().unwrap().image.get_pixel(0, 0)[0], 79);
    // Check maximum gap between remaining frames stayed tightly bounded.
    let mut max_gap = Duration::ZERO;
    for pair in q.frames.make_contiguous().windows(2) {
        max_gap = max_gap.max(pair[1].captured_at - pair[0].captured_at);
    }
    assert!(max_gap <= Duration::from_millis(32), "max_gap={max_gap:?}");
}

#[test]
fn too_fast_triggers_bounded_rewind_and_reduces_gain() {
    let mut state = auto();
    state.enabled = true;
    assert_eq!(
        state.settle(Some(ScrollWarning::TooFast), 500, 190.0),
        AutoScrollSettlement::Continue
    );
    assert!(state.rewinding);
    assert_eq!(state.rewind_steps, 1);
    assert!(state.gain <= 0.5);
    for step in 2..=AUTO_SCROLL_REWIND_LIMIT {
        assert_eq!(
            state.settle(Some(ScrollWarning::TooFast), 500, 190.0),
            AutoScrollSettlement::Continue
        );
        assert!(state.rewinding);
        assert_eq!(state.rewind_steps, step);
    }
    assert_eq!(
        state.settle(Some(ScrollWarning::TooFast), 500, 190.0),
        AutoScrollSettlement::StopWithoutBoundary
    );
    assert!(!state.rewinding);
}

#[test]
fn rewind_recovery_does_not_trigger_manual_takeover_and_resumes_forward() {
    let mut state = auto();
    state.enabled = true;
    state.direction = ScrollDirection::Down;
    state.settle(Some(ScrollWarning::TooFast), 500, 190.0);
    assert!(state.rewinding);
    let gain_after_rewind = state.gain;

    // Recovering via upward motion while rewinding must NOT trigger manual takeover,
    // and same-direction inertia must not end rewind early.
    assert!(!state.observe_motion(60, ScrollDirection::Down));
    assert!(state.rewinding);
    assert!(!state.recovered_from_rewind);

    assert!(!state.observe_motion(-120, ScrollDirection::Up));
    assert!(!state.rewinding);
    assert!(state.recovered_from_rewind);
    assert_eq!(state.direction, ScrollDirection::Down);

    // Settle after rewind keeps the damped gain and continues forward.
    assert_eq!(
        state.settle(None, 500, 190.0),
        AutoScrollSettlement::Continue
    );
    assert!(!state.recovered_from_rewind);
    assert_eq!(state.gain, gain_after_rewind);
}

#[test]
fn repeated_too_fast_warnings_do_not_extend_eval_deadline() {
    let mut state = auto();
    let t0 = Instant::now();
    state.enabled = true;
    state.brake_for_too_fast(t0, false);
    assert_eq!(state.pause_pulses_until, t0 + Duration::from_millis(90));
    assert_eq!(state.next_eval_at, t0 + Duration::from_millis(90));

    state.brake_for_too_fast(t0 + Duration::from_millis(50), true);
    assert_eq!(state.pause_pulses_until, t0 + Duration::from_millis(90));
    assert_eq!(state.next_eval_at, t0 + Duration::from_millis(90));
}

#[test]
fn adaptive_gain_damps_on_overshoot_and_ramps_on_undershoot() {
    let mut state = auto();
    state.enabled = true;
    // Single-frame jump > 50% of active_h -> damps proactively before TooFast.
    state.observe_motion(280, ScrollDirection::Down);
    assert_eq!(
        state.settle(None, 500, 260.0),
        AutoScrollSettlement::Continue
    );
    assert!(state.gain < 0.7, "gain={}", state.gain);

    // Reset and test undershoot (60 px vs 260 px target) -> ramps up.
    state.reset_step();
    state.observe_motion(60, ScrollDirection::Down);
    assert_eq!(
        state.settle(None, 500, 260.0),
        AutoScrollSettlement::Continue
    );
    assert!(state.gain > 1.0, "gain={}", state.gain);
}

#[test]
fn pace_pulse_for_queue_slows_smoothly_and_pauses_before_overflow() {
    let base_interval = Duration::from_millis(16);
    for len in 0..=2 {
        assert_eq!(
            pace_pulse_for_queue(20, 2, base_interval, len, 8),
            Some((20, 2, base_interval))
        );
    }

    let (px3, notches3, iv3) = pace_pulse_for_queue(20, 2, base_interval, 3, 8).unwrap();
    assert_eq!(px3, 20);
    assert_eq!(notches3, 2);
    assert!(iv3 > base_interval);

    assert_eq!(pace_pulse_for_queue(20, 2, base_interval, 4, 8), None);
    assert_eq!(pace_pulse_for_queue(20, 2, base_interval, 6, 8), None);

    for capacity in [4, 5] {
        let (px2, notches2, iv2) =
            pace_pulse_for_queue(20, 2, base_interval, 2, capacity).unwrap();
        assert_eq!(px2, 20);
        assert_eq!(notches2, 2);
        assert!(iv2 > base_interval);
        assert_eq!(pace_pulse_for_queue(20, 2, base_interval, 3, capacity), None);
    }

    assert_eq!(
        pace_pulse_for_queue(20, 2, base_interval, 0, 3),
        Some((20, 2, base_interval))
    );
    let (px1, notches1, iv1) = pace_pulse_for_queue(20, 2, base_interval, 1, 3).unwrap();
    assert_eq!(px1, 20);
    assert_eq!(notches1, 2);
    assert!(iv1 > base_interval);
    assert_eq!(pace_pulse_for_queue(20, 2, base_interval, 2, 3), None);
}

#[test]
fn backpressure_prevents_gain_windup_on_undershoot() {
    let mut state = auto();
    state.enabled = true;
    state.note_backpressure();
    state.observe_motion(40, ScrollDirection::Down);
    assert_eq!(
        state.settle(None, 500, 260.0),
        AutoScrollSettlement::Continue
    );
    assert!(
        (state.gain - 1.0).abs() < 1e-4,
        "expected gain to hold steady under backpressure, got {}",
        state.gain
    );
}
