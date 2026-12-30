//! Bounded drop-oldest frame queue and BGRA->RGBA helper shared by single-window
//! live capture backends.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use image::RgbaImage;
use xcap::FrameBufferPool;

use crate::{LiveFrame, LiveFrameData, LiveFrameWait};

pub(crate) struct RawWindowFrame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) raw: Vec<u8>,
    pub(crate) timestamp: Duration,
}

#[derive(Default)]
struct QueueState {
    frames: VecDeque<RawWindowFrame>,
    closed: bool,
    next_delivery_at: Option<Instant>,
}

/// Bounded drop-oldest queue with optional frame-rate pacing and buffer reuse.
pub(crate) struct WindowFrameQueue {
    state: Mutex<QueueState>,
    changed: Condvar,
    capacity: usize,
    interval: Duration,
    pool: Option<FrameBufferPool>,
}

impl WindowFrameQueue {
    pub(crate) fn new(
        capacity: usize,
        fps: u32,
        pool: Option<FrameBufferPool>,
    ) -> Arc<Self> {
        let interval = if fps == 0 {
            Duration::ZERO
        } else {
            Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(fps.clamp(1, 360))))
        };
        Arc::new(Self {
            state: Mutex::new(QueueState::default()),
            changed: Condvar::new(),
            capacity: capacity.clamp(1, 16),
            interval,
            pool,
        })
    }

    pub(crate) fn push(&self, frame: RawWindowFrame) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            if let Some(pool) = &self.pool {
                pool.recycle(frame.raw);
            }
            return;
        }
        if state.frames.len() >= self.capacity
            && let Some(old) = state.frames.pop_front()
            && let Some(pool) = &self.pool
        {
            pool.recycle(old.raw);
        }
        state.frames.push_back(frame);
        self.changed.notify_all();
    }

    pub(crate) fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        self.changed.notify_all();
    }

    pub(crate) fn clear_and_close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        while let Some(frame) = state.frames.pop_front() {
            if let Some(pool) = &self.pool {
                pool.recycle(frame.raw);
            }
        }
        self.changed.notify_all();
    }

    pub(crate) fn recv_timeout(&self, timeout: Duration) -> LiveFrameWait {
        let deadline = Instant::now().checked_add(timeout);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let now = Instant::now();
            let until_frame = if state.frames.is_empty() {
                None
            } else {
                let wait = self.delivery_wait(now, &mut state.next_delivery_at);
                if wait.is_zero() {
                    let raw = state.frames.pop_front().expect("checked non-empty");
                    return match RgbaImage::from_raw(raw.width, raw.height, raw.raw) {
                        Some(image) => LiveFrameWait::Frame(LiveFrame {
                            data: LiveFrameData::Sdr(image),
                            timestamp: raw.timestamp,
                        }),
                        None => {
                            log::warn!("window recorder delivered a frame with mismatched dimensions");
                            LiveFrameWait::Timeout
                        }
                    };
                }
                Some(wait)
            };
            if state.closed && state.frames.is_empty() {
                return LiveFrameWait::Disconnected;
            }
            let remaining = deadline.map(|d| d.saturating_duration_since(now));
            if remaining == Some(Duration::ZERO) {
                return LiveFrameWait::Timeout;
            }
            let wait = match (remaining, until_frame) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => {
                    state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
            };
            state = self
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn delivery_wait(&self, now: Instant, next_delivery_at: &mut Option<Instant>) -> Duration {
        if self.interval.is_zero() {
            return Duration::ZERO;
        }
        let Some(deadline) = *next_delivery_at else {
            *next_delivery_at = Some(now + self.interval);
            return Duration::ZERO;
        };
        if now < deadline {
            return deadline.duration_since(now);
        }
        let tolerance = Duration::from_millis(1).min(self.interval / 2);
        *next_delivery_at = Some((deadline + self.interval).max(now + (self.interval - tolerance)));
        Duration::ZERO
    }
}

/// Converts strided BGRA pixels (`bytes_per_row >= width * 4`) into tightly
/// packed RGBA bytes, reusing buffers from `pool` when supplied.
pub(crate) fn bgra_to_rgba_into(
    data: &[u8],
    width: usize,
    height: usize,
    bytes_per_row: usize,
    pool: Option<&FrameBufferPool>,
) -> Vec<u8> {
    let row_len = width * 4;
    let total_len = row_len * height;
    let mut buffer = pool.map_or_else(|| Vec::with_capacity(total_len), |p| p.take(total_len));
    debug_assert!(buffer.capacity() >= total_len);
    let dst = &mut buffer.spare_capacity_mut()[..total_len];
    for y in 0..height {
        let src_row = &data[y * bytes_per_row..y * bytes_per_row + row_len];
        let dst_row = &mut dst[y * row_len..(y + 1) * row_len];
        let mut offset = 0usize;
        #[cfg(target_arch = "aarch64")]
        {
            use std::arch::aarch64::{vld4q_u8, vst4q_u8};
            while offset + 64 <= row_len {
                // SAFETY: `offset + 64 <= row_len`, both `src_row` and `dst_row`
                // cover at least `row_len` bytes, and `vld4q_u8`/`vst4q_u8` accept
                // unaligned byte pointers.
                unsafe {
                    let mut px = vld4q_u8(src_row.as_ptr().add(offset));
                    std::mem::swap(&mut px.0, &mut px.2);
                    vst4q_u8(dst_row.as_mut_ptr().add(offset).cast::<u8>(), px);
                }
                offset += 64;
            }
        }
        while offset + 4 <= row_len {
            dst_row[offset].write(src_row[offset + 2]);
            dst_row[offset + 1].write(src_row[offset + 1]);
            dst_row[offset + 2].write(src_row[offset]);
            dst_row[offset + 3].write(src_row[offset + 3]);
            offset += 4;
        }
    }
    // SAFETY: Every byte in `0..total_len` was initialized row-by-row above.
    unsafe { buffer.set_len(total_len) };
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_drops_oldest_recycles_buffers_and_signals_disconnect() {
        let pool = FrameBufferPool::new(2);
        let queue = WindowFrameQueue::new(1, 0, Some(pool.clone()));

        let first_buf = vec![1u8; 16];
        let first_ptr = first_buf.as_ptr();
        queue.push(RawWindowFrame {
            width: 2,
            height: 2,
            raw: first_buf,
            timestamp: Duration::from_millis(10),
        });
        queue.push(RawWindowFrame {
            width: 2,
            height: 2,
            raw: vec![2u8; 16],
            timestamp: Duration::from_millis(20),
        });
        // Dropping the oldest frame must return its allocation to the pool.
        let recycled = pool.take(16);
        assert_eq!(recycled.as_ptr(), first_ptr);

        match queue.recv_timeout(Duration::from_millis(10)) {
            LiveFrameWait::Frame(frame) => {
                assert_eq!(frame.timestamp, Duration::from_millis(20));
                let LiveFrameData::Sdr(img) = frame.data else {
                    panic!("expected SDR frame");
                };
                assert_eq!(img.as_raw(), &vec![2u8; 16]);
            }
            _ => panic!("expected queued frame"),
        }

        assert!(matches!(
            queue.recv_timeout(Duration::ZERO),
            LiveFrameWait::Timeout
        ));
        queue.close();
        assert!(matches!(
            queue.recv_timeout(Duration::from_millis(10)),
            LiveFrameWait::Disconnected
        ));
    }

    #[test]
    fn bgra_to_rgba_converts_strided_rows_and_reuses_pool() {
        let pool = FrameBufferPool::new(2);
        for width in [1usize, 7, 16, 19] {
            let height = 3;
            let row_len = width * 4;
            let stride = row_len + 8;
            let mut src = vec![0xEEu8; stride * height];
            let mut expected = Vec::with_capacity(row_len * height);
            for y in 0..height {
                for x in 0..width {
                    let b = ((x * 5 + y * 11) & 0xff) as u8;
                    let g = ((x * 7 + y * 13 + 30) & 0xff) as u8;
                    let r = ((x * 17 + y * 3 + 70) & 0xff) as u8;
                    let a = 255u8;
                    let off = y * stride + x * 4;
                    src[off..off + 4].copy_from_slice(&[b, g, r, a]);
                    expected.extend_from_slice(&[r, g, b, a]);
                }
            }

            let out = bgra_to_rgba_into(&src, width, height, stride, Some(&pool));
            assert_eq!(out, expected);
            let ptr = out.as_ptr();
            pool.recycle(out);

            let reused = bgra_to_rgba_into(&src, width, height, stride, Some(&pool));
            assert_eq!(reused, expected);
            assert_eq!(reused.as_ptr(), ptr);
        }
    }
}
