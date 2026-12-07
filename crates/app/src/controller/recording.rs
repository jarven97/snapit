use super::*;

impl Controller {
    /// True while an encoder is flushing after stop / duration cap.
    pub fn is_encoding_recording(&self) -> bool {
        matches!(self.busy, Some(Busy::Encoding))
    }

    /// True while a recording session owns the control bar. The bar uses this
    /// to stop painting once its session is gone but its window removal is
    /// still pending (see `finish_recording_ui`).
    pub fn has_recording(&self) -> bool {
        self.recording.is_some()
    }

    /// Container the running (or finishing) recording is being written to.
    pub fn recording_format(&self) -> Option<RecordFormat> {
        self.recording.as_ref().map(|active| active.format)
    }

    /// `(elapsed, max)` while frames are still being captured. `None` while encoding.
    pub fn recording_progress(&self) -> Option<(Duration, Duration)> {
        self.recording
            .as_ref()?
            .recorder
            .as_ref()
            .map(|recorder| (recorder.elapsed(), recorder.max_duration()))
    }

    /// True between committing the region and the recorder's first live frame.
    pub fn is_starting_recording(&self) -> bool {
        self.recording
            .as_ref()
            .is_some_and(|active| !active.started)
    }

    /// Pausing is only possible once the platform recorder is producing frames.
    pub fn is_recording_paused(&self) -> bool {
        self.recording
            .as_ref()
            .and_then(|active| active.recorder.as_ref())
            .is_some_and(|recorder| recorder.is_paused())
    }

    pub fn can_pause_recording(&self) -> bool {
        self.recording
            .as_ref()
            .is_some_and(|active| active.started && active.recorder.is_some())
    }


    pub(super) fn start_recording(
        &mut self,
        (monitor_id, region, display_id, display_bounds, selection): (
            u32,
            snapit_capture::Region,
            Option<gpui_kit::DisplayId>,
            Bounds<Pixels>,
            Bounds<Pixels>,
        ),
        format: RecordFormat,
        cx: &mut Context<Self>,
    ) {
        self.log_operation = Some(crate::logging::begin_recording());
        log::info!("recording start: format={format:?} display={monitor_id} region={region:?}");
        self.busy = Some(Busy::Capturing);
        self.last_display_id = display_id;
        let recording = AppSettings::get(cx).recording.clone();
        let watermark_config = AppSettings::get(cx).watermark.clone();
        let (watermark_target, watermark_target_name) = match format {
            RecordFormat::Gif | RecordFormat::Apng => (WatermarkTarget::Animation, "animation"),
            RecordFormat::Mp4 => (WatermarkTarget::Video, "video"),
        };
        let watermark_target_enabled = watermark_config.target_enabled(watermark_target);
        let watermark = if watermark_target_enabled {
            match watermark_config
                .preset(watermark_target)
                .context("watermark template is unavailable")
                .and_then(|preset| {
                    crate::export::watermark_spec(preset, AppSettings::watermark_dir(cx))
                }) {
                Ok(spec) => {
                    log::info!("watermark: enabled for {watermark_target_name} recording");
                    spec
                }
                Err(err) => {
                    self.busy = None;
                    self.fail(
                        t!("controller.watermark_failed", error = err).to_string(),
                        cx,
                    );
                    return;
                }
            }
        } else {
            log::info!(
                "watermark: skipped for {watermark_target_name} recording (template={:?})",
                watermark_config.selected_template_id(watermark_target)
            );
            WatermarkSpec::default()
        };
        // GIF and APNG share the animation rate; MP4 can afford a smoother one.
        let fps = match format {
            RecordFormat::Gif | RecordFormat::Apng => recording.gif_fps,
            RecordFormat::Mp4 => recording.mp4_fps,
        };
        let (output, dest) = recording_paths(cx, format);
        // Keep the per-display gate used by still capture; this runs on the main
        // thread because macOS HDR capability comes from NSScreen.
        let hdr_requested = recording.hdr && snapit_capture::hdr_candidates().contains(&monitor_id);
        let options = RecordOptions::default()
            .with_fps(fps)
            .with_max_duration(Duration::from_secs(recording.max_duration_secs.into()))
            .with_format(format)
            .with_cursor(recording.captures_cursor)
            .with_click_effects(recording.click_effects)
            .with_click_effect(ClickEffect::parse(&recording.click_effect).unwrap_or_default())
            // The recorder ignores this for GIF/APNG, which have no extended range.
            .with_hdr(hdr_requested)
            .with_mp4_bitrate_kbps(recording.mp4_bitrate_kbps)
            .with_watermark(watermark);
        log::info!(
            "recording options: fps={fps} hdr_requested={hdr_requested} captures_cursor={} \
             click_effects={} click_effect={:?} mp4_bitrate_kbps={:?} watermark={}",
            recording.captures_cursor,
            recording.click_effects,
            options.click_effect,
            options.mp4_bitrate_kbps,
            options.watermark.is_enabled()
        );
        // Keep the overlay on screen as the region highlight: drop the frozen
        // frame and the toolbar, keep the dim mask and the selection border.
        // The bar opens right away in its "starting" state; the recorder joins
        // the same state once the live screen has replaced the frozen frame.
        let Some(overlay) = self.take_recording_overlay(display_id, cx) else {
            self.busy = None;
            self.fail(
                t!(
                    "controller.record_start_failed",
                    error = "overlay window is gone"
                )
                .to_string(),
                cx,
            );
            return;
        };
        self.workflow_serial = self.workflow_serial.wrapping_add(1);
        self.recording_serial = self.recording_serial.wrapping_add(1);
        let recording_id = self.recording_serial;
        self.recording = Some(ActiveRecording {
            id: recording_id,
            recorder: None,
            start: Some(RecorderStart::default()),
            bar: None,
            frame: Some(overlay.window),
            started: false,
            format,
            dest,
            part: output.clone(),
        });
        self.open_recording_bar(recording_id, display_id, display_bounds, selection, cx);
        let controller = cx.entity();
        let entered = overlay.window.update(cx, |_, window, cx| {
            overlay
                .view
                .update(cx, |view, cx| view.enter_recording(selection, window, cx));
            after_presented_frame(window, cx, move |_, cx| {
                controller.update(cx, |this, cx| {
                    if this
                        .recording
                        .as_ref()
                        .is_some_and(|active| active.id == recording_id)
                    {
                        let start = this
                            .recording
                            .as_ref()
                            .and_then(|active| active.start.clone())
                            .expect("current recording has a start token");
                        this.spawn_recorder(
                            recording_id,
                            (monitor_id, region),
                            options,
                            output,
                            start,
                            cx,
                        );
                    }
                });
            });
        });
        if entered.is_err() {
            self.busy = None;
            self.finish_recording_ui(cx);
            self.fail(
                t!("controller.record_start_failed", error = "overlay").to_string(),
                cx,
            );
        }
    }

    /// The recorded display's overlay becomes the live recording outline; every
    /// other overlay closes.
    pub(super) fn take_recording_overlay(
        &mut self,
        display_id: Option<gpui_kit::DisplayId>,
        cx: &mut Context<Self>,
    ) -> Option<OverlayWindow> {
        let active = self.selection.take()?;
        let slot = display_id.and_then(|id| {
            active
                .session
                .read(cx)
                .slots()
                .iter()
                .position(|slot| slot.display_id() == Some(id))
        });
        let keep = slot.unwrap_or(0);
        let mut kept = None;
        for overlay in active.overlays {
            if overlay.slot == keep {
                kept = Some(overlay);
            } else {
                overlay
                    .window
                    .update(cx, |_, window, _| crate::overlay::close_window(window))
                    .ok();
            }
        }
        kept
    }

    pub(super) fn spawn_recorder(
        &mut self,
        recording_id: u64,
        (monitor_id, region): (u32, snapit_capture::Region),
        options: RecordOptions,
        output: PathBuf,
        start: RecorderStart,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let path = output.clone();
            let recorder = cx
                .background_spawn(async move {
                    Recorder::start_with_cancel(monitor_id, region, options, output, start)
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(active) = this.recording.as_mut() else {
                    // Cancelled or superseded while the platform recorder warmed up.
                    discard_stale_recorder(recorder, path);
                    return;
                };
                if active.id != recording_id {
                    discard_stale_recorder(recorder, path);
                    return;
                }
                this.busy = None;
                match recorder {
                    Ok(recorder) => {
                        let Some(active) = this.recording.as_mut() else {
                            return;
                        };
                        active.start = None;
                        active.recorder = Some(recorder);
                        active.started = true;
                        cx.notify();
                        Self::tick_recording(cx);
                    }
                    Err(err) => {
                        if this.recording.is_none() {
                            return;
                        }
                        // A failed start can leave an empty `.part` behind in
                        // the save directory.
                        std::fs::remove_file(&path).ok();
                        this.finish_recording_ui(cx);
                        this.fail(
                            t!("controller.record_start_failed", error = format!("{err:#}"))
                                .to_string(),
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn open_recording_bar(
        &mut self,
        recording_id: u64,
        display_id: Option<gpui_kit::DisplayId>,
        display_bounds: Bounds<Pixels>,
        selection: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        // Window and visible bar are the same size: a transparent margin around
        // it exposes the system window's own border and shadow edge.
        let bar = size(px(BAR_SIZE.0), px(BAR_SIZE.1));
        let gap = px(8.);
        let display_size = display_bounds.size;
        let bottom = selection.origin.y + selection.size.height;
        let right = selection.origin.x + selection.size.width;
        let aligned_x = if right >= bar.width {
            right - bar.width
        } else {
            selection.origin.x
        }
        .max(px(0.))
        .min(display_size.width - bar.width);
        // Prefer placing the bar outside the captured area: below or above
        // first, then in free space beside a tall selection. It is safe to
        // overlap when a selection covers the whole display, since the bar is
        // excluded from the frames either way.
        let (x, y) = if bottom + gap + bar.height <= display_size.height {
            (aligned_x, bottom + gap)
        } else if selection.origin.y >= bar.height + gap {
            (aligned_x, selection.origin.y - gap - bar.height)
        } else if right + gap + bar.width <= display_size.width {
            (right + gap, (bottom - gap - bar.height).max(px(0.)))
        } else if selection.origin.x >= bar.width + gap {
            (
                selection.origin.x - gap - bar.width,
                (bottom - gap - bar.height).max(px(0.)),
            )
        } else {
            (aligned_x, bottom - gap - bar.height)
        };
        let origin = display_bounds.origin + point(x, y);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, bar))),
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            display_id,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let controller = cx.entity();
        // Deferred for the same reason as `open_panel`.
        cx.defer(move |cx| {
            let view_controller = controller.clone();
            // Plain window: `gpui_kit::open_window` would paint the theme
            // background behind the bar's rounded corners.
            let opened = cx
                .open_window(options, |window, cx| {
                    cx.new(|cx| RecordingBar::new(view_controller, window, cx))
                })
                .map(AnyWindowHandle::from)
                .inspect_err(|err| log::error!("failed to open recording bar: {err:#}"));
            let Ok(handle) = opened else {
                controller.update(cx, |this, cx| {
                    if this
                        .recording
                        .as_ref()
                        .is_some_and(|active| active.id == recording_id)
                    {
                        this.cancel_recording(cx);
                        this.fail(
                            t!("controller.record_start_failed", error = "recording bar")
                                .to_string(),
                            cx,
                        );
                    }
                });
                return;
            };
            let orphaned = controller.update(cx, |this, _| match this.recording.as_mut() {
                Some(active) if active.id == recording_id => {
                    active.bar = Some(handle);
                    false
                }
                _ => true,
            });
            if orphaned {
                handle
                    .update(cx, |_, window, _| crate::overlay::close_window(window))
                    .ok();
            }
        });
    }

    pub(super) fn tick_recording(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(RECORDING_TICK).await;
                let keep_ticking = this.update(cx, |this, cx| {
                    let Some(active) = this.recording.as_ref() else {
                        return false;
                    };
                    let Some(recorder) = active.recorder.as_ref() else {
                        // Stop already requested; encoding task owns the session.
                        return false;
                    };
                    if recorder.is_finished() {
                        this.stop_recording(cx);
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep_ticking, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Throw the current recording away. Nothing is saved, added to history or
    /// copied to the clipboard — the opposite of `stop_recording`.
    ///
    /// Esc and the bar's cancel button land here. A recorder that has not
    /// produced its first frame yet is discarded by `spawn_recorder` once it
    /// notices the session is gone; a running one is stopped on a worker
    /// thread, since joining the sinks of a long GIF can take seconds.
    pub fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.recording.as_mut() else {
            return;
        };
        // The encoder already owns the file and is about to publish it; there
        // is nothing left to cancel at that point.
        if matches!(self.busy, Some(Busy::Encoding)) {
            return;
        }
        if let Some(start) = active.start.take() {
            start.cancel();
        }
        if let Some(recorder) = active.recorder.take() {
            let discard = std::thread::Builder::new()
                .name("snapit-record-discard".into())
                .spawn(move || {
                    if let Err(err) = recorder.discard() {
                        log::warn!("failed to discard recording: {err:#}");
                    }
                });
            if let Err(err) = discard {
                log::warn!("failed to start the discard thread: {err:#}");
            }
        }
        self.busy = None;
        self.finish_recording_ui(cx);
        log::info!("recording discarded");
        self.resume_queued_capture(cx);
    }

    /// Pause/resume the running recorder. Frames captured while paused are
    /// drained but never encoded, and the paused time is left out of the file.
    pub fn toggle_recording_pause(&mut self, cx: &mut Context<Self>) {
        let Some(recorder) = self
            .recording
            .as_mut()
            .and_then(|active| active.recorder.as_ref())
        else {
            return;
        };
        recorder.set_paused(!recorder.is_paused());
        cx.notify();
    }

    pub fn stop_recording(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.recording.as_mut() else {
            return;
        };
        if active.recorder.is_none() {
            if matches!(self.busy, Some(Busy::Encoding)) {
                return;
            }
            // Still waiting for the platform recorder: cancel the start. The
            // task that owns the recorder discards it when it finds no session.
            if let Some(start) = active.start.take() {
                start.cancel();
            }
            self.busy = None;
            self.finish_recording_ui(cx);
            self.resume_queued_capture(cx);
            return;
        }
        let recorder = active.recorder.take().expect("checked above");
        let dest = active.dest.clone();
        let part = active.part.clone();
        let clicked = Instant::now();
        self.busy = Some(Busy::Encoding);
        cx.notify();

        // Keep the recording bar open with an "encoding…" label. The GIF flush
        // can take seconds; run it on a dedicated OS thread and signal via a
        // oneshot channel so neither the GPUI main thread nor the async
        // background pool is blocked, with zero polling overhead. Do not open
        // a modal save dialog afterwards (tray-only / no parent window hangs on
        // macOS).
        cx.spawn(async move |this, cx| {
            let (tx, rx) = futures::channel::oneshot::channel();
            if let Err(err) = std::thread::Builder::new()
                .name("snapit-gif-encode".into())
                .spawn(move || {
                    let _ = tx.send(recorder.stop());
                })
            {
                std::fs::remove_file(&part).ok();
                this.update(cx, |this, cx| {
                    this.finish_recording_ui(cx);
                    this.fail(
                        t!("controller.record_stop_failed", error = err).to_string(),
                        cx,
                    );
                })
                .ok();
                return;
            }
            let summary = match rx.await {
                Ok(Ok(summary)) => summary,
                Ok(Err(err)) => {
                    std::fs::remove_file(&part).ok();
                    this.update(cx, |this, cx| {
                        this.finish_recording_ui(cx);
                        this.fail(
                            t!("controller.record_failed", error = format!("{err:#}")).to_string(),
                            cx,
                        );
                    })
                    .ok();
                    return;
                }
                Err(_) => {
                    std::fs::remove_file(&part).ok();
                    this.update(cx, |this, cx| {
                        this.finish_recording_ui(cx);
                        this.fail(t!("controller.record_thread_crashed").to_string(), cx);
                    })
                    .ok();
                    return;
                }
            };

            let encoded = clicked.elapsed();
            let source = summary.path.clone();
            let format = summary.format;
            let publishing = Instant::now();
            let saved = cx
                .background_spawn(async move {
                    // The recorder wrote a `.part` file next to its final name,
                    // so publishing it is a same-directory rename.
                    let path = match move_file(&source, &dest) {
                        Ok(()) => dest,
                        Err(err) => {
                            std::fs::remove_file(&source).ok();
                            return Err(err);
                        }
                    };
                    // Read finished animation bytes off the main thread; large
                    // recordings would otherwise stall a frame while copying.
                    let image = matches!(format, RecordFormat::Gif | RecordFormat::Apng)
                        .then(|| std::fs::read(&path).ok())
                        .flatten();
                    Ok::<_, anyhow::Error>((path, image))
                })
                .await;
            let published = publishing.elapsed();

            let preview = summary.first_frame.clone();
            this.update(cx, |this, cx| {
                match saved {
                    Ok((path, image)) => {
                        // Fill the clipboard before the bar closes: a paste
                        // right after completion must find this recording, not
                        // whatever was copied last.
                        let filling = Instant::now();
                        let copied = match (summary.format, image) {
                            (RecordFormat::Gif, Some(bytes)) => {
                                cx.write_to_clipboard(ClipboardItem::new_image(
                                    &Image::from_bytes(ImageFormat::Gif, bytes),
                                ));
                                Ok(clipboard::FileCopy::File)
                            }
                            (RecordFormat::Apng, Some(bytes)) => {
                                cx.write_to_clipboard(ClipboardItem::new_image(
                                    &Image::from_bytes(ImageFormat::Png, bytes),
                                ));
                                Ok(clipboard::FileCopy::File)
                            }
                            (RecordFormat::Gif | RecordFormat::Apng, None) => {
                                Err(anyhow::anyhow!("cannot read {}", path.display()))
                            }
                            (RecordFormat::Mp4, _) => clipboard::copy_file_reference(&path, cx),
                        };
                        let clipboard_time = filling.elapsed();
                        this.finish_recording_ui(cx);
                        log::info!(
                            target: "timing",
                            "stop: encode {:.1} ms, publish+read {:.1} ms, clipboard {:.1} ms, UI closed {:.1} ms after the stop click",
                            ms(encoded),
                            ms(published),
                            ms(clipboard_time),
                            ms(clicked.elapsed())
                        );
                        this.inform(
                            t!(
                                "controller.record_saved",
                                format = format_label(summary.format),
                                path = path.display(),
                                frames = summary.frames,
                                seconds = format!("{:.1}", summary.duration.as_secs_f32())
                            )
                            .to_string(),
                            cx,
                        );
                        match copied {
                            Ok(clipboard::FileCopy::File) => this.inform(
                                t!(
                                    "controller.record_copied",
                                    format = format_label(summary.format)
                                )
                                .to_string(),
                                cx,
                            ),
                            Ok(clipboard::FileCopy::PathText) => this.inform(
                                t!(
                                    "controller.record_copied_path",
                                    format = format_label(summary.format)
                                )
                                .to_string(),
                                cx,
                            ),
                            Err(err) => this.fail(
                                t!("controller.record_copy_failed", error = format!("{err:#}"))
                                    .to_string(),
                                cx,
                            ),
                        }
                        // History copies the file and renders a thumbnail;
                        // neither has to finish before the recording is
                        // usable, so let it run after the bar is gone.
                        if let Some(preview) = preview {
                            let kind = entry_kind(summary.format);
                            HistoryStore::global(cx)
                                .update(cx, |history, cx| {
                                    history.add_recording(path, kind, preview, 1.0, cx)
                                })
                                .detach();
                        }
                    }
                    Err(err) => {
                        this.finish_recording_ui(cx);
                        this.fail(
                            t!(
                                "controller.record_save_failed",
                                format = format_label(summary.format),
                                error = format!("{err:#}")
                            )
                            .to_string(),
                            cx,
                        );
                    }
                }
                this.resume_queued_capture(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Close the recording bar and clear encoding busy after stop finishes.
    pub(super) fn finish_recording_ui(&mut self, cx: &mut Context<Self>) {
        // Esc / Enter / button clicks are dispatched *inside* the bar window's
        // update stack. GPUI takes a window out of `App::windows` while it is
        // being updated, so `handle.update(...)` on that same window returns
        // "window not found" and `remove_window()` is silently lost — the bar
        // then sits on screen forever showing its "Finishing…" fallback.
        // Defer the removals until the stack has unwound. The handles belong to
        // this closure, so a recording started in the meantime keeps its own
        // windows.
        self.restore_previous_app();
        let windows = self
            .recording
            .take()
            .map(|active| (active.bar, active.frame));
        if let Some((bar, frame)) = windows {
            let deferred_at = Instant::now();
            cx.defer(move |cx| {
                for handle in [bar, frame].into_iter().flatten() {
                    let removing = Instant::now();
                    handle
                        .update(cx, |_, window, _| crate::overlay::close_window(window))
                        .ok();
                    log::info!(
                        target: "timing",
                        "teardown: remove_window {:.1} ms, ran {:.1} ms after the deferred close",
                        ms(removing.elapsed()),
                        ms(deferred_at.elapsed())
                    );
                }
            });
        }
        if matches!(self.busy, Some(Busy::Encoding)) {
            self.busy = None;
        }
        self.retire_log_operation_after_update(cx);
        cx.notify();
    }

}

fn discard_stale_recorder(recorder: Result<Recorder>, path: PathBuf) {
    match recorder {
        Ok(recorder) => {
            if let Err(err) = std::thread::Builder::new()
                .name("snapit-stale-recorder".into())
                .spawn(move || {
                    if let Err(err) = recorder.discard() {
                        log::warn!("failed to discard stale recorder: {err:#}");
                    }
                })
            {
                log::warn!("failed to start stale-recorder cleanup: {err:#}");
            }
        }
        Err(_) => {
            let _ = std::fs::remove_file(path);
        }
    }
}


/// History kind for a finished recording, so GIFs and videos can sit side by
/// side in the list.
fn entry_kind(format: RecordFormat) -> EntryKind {
    match format {
        RecordFormat::Gif => EntryKind::Gif,
        RecordFormat::Apng => EntryKind::Apng,
        RecordFormat::Mp4 => EntryKind::Mp4,
    }
}


/// Where a recording is written while it runs, and the name it takes once the
/// encoder finishes. The `.part` file already sits in the final directory, so
/// publishing it is a rename instead of a copy out of the temp directory. A
/// save directory that cannot be written falls back to the temp directory.
static NEXT_RECORDING_FILE: AtomicU64 = AtomicU64::new(0);

fn recording_paths(cx: &App, format: RecordFormat) -> (PathBuf, PathBuf) {
    let extension = format.extension();
    let serial = NEXT_RECORDING_FILE.fetch_add(1, Ordering::Relaxed) + 1;
    let millis = chrono::Local::now().format("%Y-%m-%d %H.%M.%S%.3f");
    let name = format!(
        "SnapIt {millis}-{}-{serial}.{extension}",
        std::process::id()
    );
    let paths_in = |dir: PathBuf| {
        let dest = dir.join(&name);
        (dest.with_extension(format!("{extension}.part")), dest)
    };
    let (part, dest) = paths_in(save_dir(cx));
    // AVAssetWriter refuses to open an existing file, so probe writability
    // with a throwaway sibling instead of the recording path itself.
    let probe = part.with_extension("probe");
    let writable = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    std::fs::remove_file(&probe).ok();
    if writable {
        (part, dest)
    } else {
        log::warn!(
            "cannot record into {}; using the temporary directory",
            part.display()
        );
        paths_in(std::env::temp_dir())
    }
}

