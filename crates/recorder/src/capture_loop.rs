//! Dedicated screen capture loop, frame deduplication, pointer compositing, and sink driving.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::SyncSender,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "windows")]
use anyhow::Context as _;
use anyhow::{Result, anyhow};
#[cfg(target_os = "windows")]
use crate::WINDOWS_FIRST_FRAME_GRACE;
#[cfg(target_os = "windows")]
use snapit_capture::RegionCapturer;
use snapit_capture::{
    DynamicRange, FrameBufferPool, LiveFrameData, LiveFrameWait, LiveRecorder, OutputSize,
    RasterLayer, RgbaImage,
};

use crate::{
    AnimationSink, FrameData, FrameSink, PauseClock, RecordFormat, RecordOptions, RecordTarget,
    StartReady, ms, pointer, recording_elapsed, resize, video,
};

/// A zero cap disables the automatic stop; otherwise the loop ends once the
/// elapsed time reaches it.
pub(crate) fn past_duration_limit(elapsed: Duration, max: Duration) -> bool {
    !max.is_zero() && elapsed >= max
}

pub(crate) fn open_sink(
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

pub(crate) fn open_first_sink(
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

pub(crate) struct CaptureJob {
    pub(crate) target: RecordTarget,
    pub(crate) output: PathBuf,
    pub(crate) options: RecordOptions,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) paused: Arc<PauseClock>,
    pub(crate) frames: Arc<AtomicUsize>,
    pub(crate) live_clicks: pointer::LiveClicks,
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

pub(crate) fn rasterize_recording_watermark(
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

pub(crate) fn capture_loop(
    job: CaptureJob,
    mut ready: Option<SyncSender<StartReady>>,
) -> Result<(Duration, Option<RgbaImage>)> {
    let CaptureJob {
        target,
        output,
        mut options,
        stop,
        paused,
        frames,
        live_clicks,
    } = job;
    let (monitor_id, region, window_id) = match target {
        RecordTarget::Region { monitor_id, region } => (monitor_id, region, None),
        RecordTarget::Window {
            window_id,
            monitor_id,
            region,
        } => (monitor_id, region, Some(window_id)),
    };
    let configured_click_effects = options.click_effects;
    options.click_effects = options.click_effects_enabled();
    log::info!(
        "pointer effects: target={target:?}, cursor={}, configured_clicks={configured_click_effects}, effective_clicks={}",
        options.captures_cursor,
        options.click_effects
    );
    #[cfg(target_os = "windows")]
    let started = Instant::now();
    // Single-window streams capture the full unclipped window even when part of
    // it extends off-screen, so measure logical watermark layout from the real
    // window bounds rather than the display-clipped selection box.
    let logical_region = window_id
        .and_then(snapit_capture::window_bounds)
        .unwrap_or(region);
    let logical_width = logical_region.width.round().max(1.0) as u32;
    let logical_height = logical_region.height.round().max(1.0) as u32;
    // Screenshots and recordings share the display's physical pixels. A caller
    // that explicitly sets `max_width` still gets the CPU box-mean fallback,
    // but the app never silently treats logical points as output pixels.
    let output_size = OutputSize::Native;
    // GIF/APNG and single-window capture always produce 8-bit SDR frames.
    let dynamic_range =
        if window_id.is_none() && options.hdr && matches!(options.format, RecordFormat::Mp4) {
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
    let live = match window_id {
        Some(window_id) => LiveRecorder::start_window_with_tuning(
            window_id,
            monitor_id,
            options.fps,
            options.captures_cursor,
            output_size,
            dynamic_range,
            None,
            Some(buffer_pool.clone()),
        ),
        None => LiveRecorder::start_with_tuning(
            monitor_id,
            region,
            options.fps,
            options.captures_cursor,
            output_size,
            dynamic_range,
            None,
            Some(buffer_pool.clone()),
        ),
    };
    let live = match live {
        Ok(live) => live,
        Err(err) => {
            signal_ready(&mut ready, Err(format!("{err:#}")));
            return Err(err);
        }
    };
    let native_cursor = live.captures_cursor_natively();
    let mut live = StopOnDrop(Some(live));
    let mut pointer = pointer::PointerState::new(
        monitor_id,
        region,
        window_id,
        options.captures_cursor,
        native_cursor,
        options.click_effects,
        options.click_effect,
        live_clicks,
    );
    // The encoder's size is fixed when it is created, so it is opened on the
    // first frame the platform recorder actually delivers.
    let mut sink: Option<Box<dyn FrameSink>> = None;
    let mut locked_dimensions: Option<(u32, u32)> = None;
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
                let image = match (window_id, locked_dimensions) {
                    (Some(_), Some(dims)) => match resize::fit_frame_data_ref(&image, dims) {
                        Some(fitted) => {
                            recycle_sdr(image, &buffer_pool);
                            fitted
                        }
                        None => image,
                    },
                    _ => image,
                };
                let pointer_elapsed = pointer_started.elapsed();
                if sink.is_none() {
                    let sink_started = Instant::now();
                    let (created, thumbnail, watermark) = initialize_sink(image.clone(), at)?;
                    let sink_elapsed = sink_started.elapsed();
                    locked_dimensions = Some(image.dimensions());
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
                    && window_id.is_none()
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
                    let image = match (window_id, locked_dimensions) {
                        (Some(_), Some(dims)) => match resize::fit_frame_data_ref(&image, dims) {
                            Some(fitted) => {
                                recycle_sdr(image, &buffer_pool);
                                fitted
                            }
                            None => image,
                        },
                        _ => image,
                    };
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

