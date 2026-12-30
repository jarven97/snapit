use super::*;

impl Controller {
    /// Hotkey entry point: start a capture, or stop an ongoing recording.
    ///
    /// Any shortcut still stops a recording (it is the only global way out of
    /// fullscreen capture), but the pressed action is no longer swallowed: it
    /// runs once the encoder has flushed. Pressing the GIF shortcut while a GIF
    /// is recording therefore starts the next one instead of just stopping.
    pub fn on_hotkey(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        let intent = match action {
            HotkeyAction::Screenshot => CaptureIntent::Choose,
            HotkeyAction::Scroll => CaptureIntent::Scroll,
            HotkeyAction::Ocr => CaptureIntent::Recognize,
            HotkeyAction::Gif => CaptureIntent::Record(last_animation_format(cx)),
            HotkeyAction::Video => CaptureIntent::Record(RecordFormat::Mp4),
        };
        if self.recording.is_some() {
            self.queued_capture = Some(intent);
            self.stop_recording(cx);
            return;
        }
        if self.scroll.is_some() {
            if action != HotkeyAction::Scroll {
                self.queued_capture = Some(intent);
            }
            self.finish_scroll(ScrollFinishAction::Copy, cx);
            return;
        }
        self.start_capture(intent, cx);
    }


    pub fn start_capture(&mut self, intent: CaptureIntent, cx: &mut Context<Self>) {
        if self.is_busy() {
            self.hint_busy(cx);
            return;
        }
        let element_snap = AppSettings::get(cx).capture.element_snap_enabled();
        let missing = permissions::missing(element_snap);
        if missing.is_empty() {
            self.start_capture_now(intent, cx);
            return;
        }
        for permission in &missing {
            // Accessibility is non-blocking: avoid re-prompting once the user
            // chose to capture without element snapping.
            if *permission == Permission::Accessibility && self.element_permission_acknowledged {
                continue;
            }
            permissions::request(*permission);
        }
        let blocking = missing.contains(&Permission::ScreenRecording)
            || (missing.contains(&Permission::Accessibility)
                && !self.element_permission_acknowledged);
        if !blocking {
            self.start_capture_now(intent, cx);
            return;
        }
        self.pending_capture = Some(intent);
        self.open_panel(Panel::Permissions, cx);
    }

    /// A second capture request while one is running used to disappear without
    /// a trace. The selection overlay already has a toast, so use it; encoding
    /// and recording have no suitable surface and fall back to the log.
    pub(super) fn hint_busy(&mut self, cx: &mut Context<Self>) {
        let text = t!("controller.busy").to_string();
        let Some(overlay) = self
            .selection
            .as_ref()
            .and_then(|active| active.overlays.first())
        else {
            log::info!("{text}");
            return;
        };
        overlay
            .view
            .update(cx, |view, cx| view.show_toast(text, cx));
    }

    /// Run the action a hotkey asked for while a recording was encoding. Only
    /// called on the success path; `fail` clears the queue on any error.
    pub(super) fn resume_queued_capture(&mut self, cx: &mut Context<Self>) {
        // Copy/Save may still be encoding. Keep the request queued until that
        // operation releases its owned busy phase instead of consuming it with
        // a rejected start_capture call.
        if self.is_busy() || self.queued_capture.is_none() {
            return;
        }
        if let Some(intent) = self.queued_capture.take() {
            self.start_capture(intent, cx);
        }
    }

    /// Show the in-app permission guide on launch when required grants are
    /// missing, without firing OS prompts upfront so the user isn't hit with
    /// stacked system dialogs immediately after opening the app. `--background`
    /// launches stay silent in the tray and only get guided when a capture starts.
    pub fn check_permissions_on_launch(&mut self, show_panel: bool, cx: &mut Context<Self>) {
        if !show_panel {
            return;
        }
        let missing = permissions::missing(AppSettings::get(cx).capture.element_snap_enabled());
        if missing.is_empty() {
            return;
        }
        self.open_panel(Panel::Permissions, cx);
    }

    pub fn pending_capture(&self) -> Option<CaptureIntent> {
        self.pending_capture
    }

    pub fn clear_pending_capture(&mut self) {
        self.pending_capture = None;
    }

    /// Continue a capture paused by the permission panel. Screen Recording is
    /// required; Accessibility can be skipped for this run.
    pub fn continue_pending_capture(&mut self, cx: &mut Context<Self>) {
        if !permissions::screen_recording_granted() {
            permissions::request(Permission::ScreenRecording);
            cx.notify();
            return;
        }
        if !permissions::accessibility_granted() {
            self.element_permission_acknowledged = true;
        }
        let Some(intent) = self.pending_capture.take() else {
            return;
        };
        self.start_capture_now(intent, cx);
    }

    pub(super) fn start_capture_now(&mut self, intent: CaptureIntent, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        self.pending_restore_app = crate::overlay::frontmost_other_app();
        self.workflow_serial = self.workflow_serial.wrapping_add(1);
        self.log_operation = Some(crate::logging::begin_capture());
        log::info!("capture start: intent={intent:?}");
        let capture_busy = self.begin_busy(Busy::Capturing);
        cx.notify();

        // Start the freeze on a worker first: the BGRA conversion runs on the
        // same thread, so the overlay only waits for one background round trip
        // while window creation overlaps the capture.
        let started = Instant::now();
        let hdr_started = Instant::now();
        let hdr = snapit_capture::hdr_candidates();
        let hdr_ms = ms(hdr_started.elapsed());
        log::info!("HDR candidates: {:?} ({} ms)", hdr, hdr_ms);
        let capture = cx.background_spawn(async move {
            let capture_started = Instant::now();
            let shots = session::capture_shots(&hdr)?;
            let captured = capture_started.elapsed();
            let convert_started = Instant::now();
            let frames = shots
                .into_iter()
                .map(|mut shot| {
                    let image = session::render_shot(&mut shot);
                    session::CapturedFrame::new(shot, image)
                })
                .collect::<Vec<_>>();
            log::info!(
                target: "timing",
                "freeze: {} displays, capture {:.1} ms, BGRA {:.1} ms",
                frames.len(),
                ms(captured),
                ms(convert_started.elapsed())
            );
            Ok::<_, anyhow::Error>(frames)
        });
        // Only macOS can pre-place overlays without them reaching the screen:
        // the window stays hidden and is revealed after the first frozen frame.
        // A Windows window with `show: true` is visible before its first
        // (transparent) frame is presented, which flashes the desktop, so
        // Windows opens overlays once the freeze is ready instead.
        let placed = cfg!(target_os = "macos")
            .then(|| self.open_overlays(intent, None, cx))
            .flatten();
        let pre_placed = started.elapsed();

        cx.spawn(async move |this, cx| {
            let frames = capture.await;
            let frozen = started.elapsed();
            this.update(cx, |this, cx| {
                if !this.finish_busy(capture_busy) {
                    // A newer workflow owns the app now. Tear down only this
                    // capture's pre-placed overlays, never the new selection.
                    this.abort_capture(placed.as_ref(), cx);
                    this.finish_pending_close(cx);
                    return;
                }
                let frames = match frames {
                    Ok(frames) => frames,
                    Err(err) => {
                        this.abort_capture(placed.as_ref(), cx);
                        this.fail(
                            t!("controller.capture_failed", error = format!("{err:#}")).to_string(),
                            cx,
                        );
                        this.retire_log_operation();
                        return;
                    }
                };
                match placed {
                    Some(session) => {
                        log::info!(
                            target: "timing",
                            "capture: {:.1} ms to a frozen frame (hdr {hdr_ms:.1} ms on main, overlays pre-placed at {:.1} ms)",
                            ms(frozen),
                            ms(pre_placed)
                        );
                        this.reveal_overlays(&session, frames, cx);
                        let warmers: Vec<_> = this
                            .selection
                            .as_ref()
                            .filter(|active| active.session == session)
                            .map(|active| {
                                let sess = active.session.read(cx);
                                active
                                    .overlays
                                    .iter()
                                    .filter_map(|overlay| {
                                        sess.frame(overlay.slot)?.warm_rgba_task()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !warmers.is_empty() {
                            cx.background_spawn(async move {
                                for warm in warmers {
                                    warm.run();
                                }
                            })
                            .detach();
                        }
                    }
                    None => {
                        let opening = Instant::now();
                        if this.open_overlays(intent, Some(frames), cx).is_some() {
                            let opened = opening.elapsed();
                            log::info!(
                                target: "timing",
                                "capture: {:.1} ms to a frozen frame (hdr {hdr_ms:.1} ms), overlays opening in {:.1} ms",
                                ms(frozen),
                                ms(opened),
                            );
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn restore_previous_app(&mut self) {
        if let Some(pid) = self.pending_restore_app.take() {
            crate::overlay::restore_frontmost_app(pid);
        }
    }

    /// Drop a pre-placed capture session whose freeze failed.
    pub(super) fn abort_capture(&mut self, session: Option<&Entity<CaptureSession>>, cx: &mut Context<Self>) {
        if self
            .selection
            .as_ref()
            .is_some_and(|active| Some(&active.session) == session)
        {
            self.restore_previous_app();
            self.close_selection(cx);
            self.finish_pending_close(cx);
        }
    }

    /// Place one overlay window per display. `frames` is `None` when the
    /// freeze is still running; the windows stay empty and transparent until
    /// it lands.
    pub(super) fn open_overlays(
        &mut self,
        intent: CaptureIntent,
        frames: Option<Vec<session::CapturedFrame>>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<CaptureSession>> {
        let displays = cx.displays();
        if displays.is_empty() {
            self.busy = None;
            self.fail(t!("controller.overlay_failed").to_string(), cx);
            self.retire_log_operation();
            return None;
        }
        let slots: Vec<_> = displays
            .iter()
            .map(|display| SessionSlot::new(Some(display.id()), display.bounds()))
            .collect();
        let window_snap = AppSettings::get(cx).capture.window_snap;
        let element_snap = AppSettings::get(cx).capture.element_snap_enabled();
        let annotation_defaults = AppSettings::get(cx).annotations.clone();
        let session = cx.new(|_| {
            CaptureSession::new(
                slots,
                intent,
                window_snap,
                element_snap,
                annotation_defaults,
            )
        });
        // macOS keeps a window created with `show: false` hidden, so the
        // pre-placed overlays are ordered front at zero alpha once the window
        // exists: GPUI warms the surface during the freeze without exposing
        // the opaque default background AppKit paints before GPUI applies
        // `window_background`. Windows passes the frames up front and shows an
        // already-drawn window.
        #[cfg(target_os = "macos")]
        let warmed = frames.is_none();
        #[cfg(not(target_os = "macos"))]
        let warmed = false;
        if let Some(frames) = frames {
            session.update(cx, |session, cx| session.set_frames(frames, cx));
        }
        let subscription = cx.subscribe(&session, |this, _, command: &SessionCommand, cx| {
            this.handle_command(*command, cx)
        });

        let mut pending = Vec::with_capacity(displays.len());
        for (slot, placed) in session.read(cx).slots().to_vec().into_iter().enumerate() {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(placed.bounds())),
                titlebar: None,
                focus: false,
                show: !warmed,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: placed.display_id(),
                // Until the frozen frame is drawn, the live screen shows
                // through instead of a black or stale window.
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };
            let session_for_view = session.clone();
            pending.push((
                slot,
                gpui_kit::open_window(options, cx, move |window, cx| {
                    cx.new(|cx| OverlayView::new(session_for_view, slot, window, cx))
                }),
            ));
        }

        let slot_count = pending.len();
        self.selection = Some(ActiveSelection {
            session: session.clone(),
            overlays: Vec::new(),
            _subscription: subscription,
        });
        cx.notify();

        let watched = session.clone();
        cx.spawn(async move |this, cx| {
            let mut overlays = Vec::with_capacity(slot_count);
            for (slot, task) in pending {
                match task.await {
                    Ok((window, view)) => {
                        #[cfg(target_os = "macos")]
                        if warmed {
                            window
                                .update(cx, |_, window, cx| crate::overlay::pre_place(window, cx))
                                .ok();
                        }
                        overlays.push(OverlayWindow { slot, window, view });
                    }
                    Err(err) => log::error!("failed to open overlay window: {err:#}"),
                }
            }
            this.update(cx, |this, cx| {
                let still_active = this
                    .selection
                    .as_ref()
                    .is_some_and(|active| active.session == watched);
                if !still_active {
                    for overlay in overlays {
                        overlay
                            .window
                            .update(cx, |_, window, _| crate::overlay::close_window(window))
                            .ok();
                    }
                    return;
                }
                if overlays.is_empty() {
                    this.selection = None;
                    this.busy = None;
                    this.fail(t!("controller.overlay_failed").to_string(), cx);
                    this.retire_log_operation();
                    return;
                }
                if let Some(active) = this.selection.as_mut() {
                    active.overlays = overlays;
                }
                let has_frames = {
                    let sess = watched.read(cx);
                    (0..slot_count).any(|slot| sess.frame(slot).is_some())
                };
                if has_frames {
                    this.activate_overlays(&watched, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Some(session)
    }

    /// Fill a pre-placed session with the freeze, then show it.
    pub(super) fn reveal_overlays(
        &mut self,
        session: &Entity<CaptureSession>,
        frames: Vec<session::CapturedFrame>,
        cx: &mut Context<Self>,
    ) {
        let Some((session, ready)) = self
            .selection
            .as_ref()
            .filter(|active| &active.session == session)
            .map(|active| (active.session.clone(), !active.overlays.is_empty()))
        else {
            return;
        };
        let filling = Instant::now();
        session.update(cx, |session, cx| session.set_frames(frames, cx));
        let set_frames = filling.elapsed();
        let activating = Instant::now();
        if ready {
            self.activate_overlays(&session, cx);
        }
        log::info!(
            target: "timing",
            "overlays: set_frames {:.1} ms, activate call {:.1} ms",
            ms(set_frames),
            ms(activating.elapsed())
        );
    }

    /// Show and focus the overlays of the current session. A display that
    /// failed to freeze has no frame, so its window is closed instead.
    pub(super) fn activate_overlays(&mut self, session: &Entity<CaptureSession>, cx: &mut Context<Self>) {
        let Some(active) = self
            .selection
            .as_ref()
            .filter(|active| &active.session == session)
        else {
            return;
        };
        let overlays = active.overlays.clone();
        let mut kept = Vec::with_capacity(overlays.len());
        for overlay in overlays {
            if session.read(cx).frame(overlay.slot).is_none() {
                overlay
                    .window
                    .update(cx, |_, window, _| crate::overlay::close_window(window))
                    .ok();
                continue;
            }
            kept.push(overlay);
        }
        let key_slot = {
            let sess = session.read(cx);
            let mouse_display = crate::overlay::mouse_display_id();
            mouse_display
                .and_then(|display_id| {
                    kept.iter().find_map(|overlay| {
                        let frame = sess.frame(overlay.slot)?;
                        (frame.monitor_id() == display_id).then_some(overlay.slot)
                    })
                })
                .or_else(|| kept.first().map(|overlay| overlay.slot))
        };
        for overlay in &kept {
            let make_key = Some(overlay.slot) == key_slot;
            overlay
                .window
                .update(cx, |_, window, cx| {
                    overlay
                        .view
                        .update(cx, |view, cx| view.activate(make_key, window, cx));
                })
                .ok();
        }
        #[cfg(not(target_os = "macos"))]
        cx.activate(true);
        if kept.is_empty() {
            self.close_selection(cx);
            self.finish_pending_close(cx);
            self.fail(t!("controller.overlay_failed").to_string(), cx);
            self.retire_log_operation();
            return;
        }
        if let Some(active) = self.selection.as_mut() {
            active.overlays = kept;
        }
        cx.notify();
    }

    pub(super) fn handle_command(&mut self, command: SessionCommand, cx: &mut Context<Self>) {
        let started = Instant::now();
        let Some(active) = self.selection.as_ref() else {
            return;
        };
        let capture_busy = self.busy_owner;
        let wants_still = matches!(
            command,
            SessionCommand::Copy
                | SessionCommand::Save
                | SessionCommand::Pin
                | SessionCommand::Recognize
        );
        let watermark_config = AppSettings::get(cx).watermark.clone();
        let screenshot_target_enabled =
            watermark_config.target_enabled(WatermarkTarget::Screenshot);
        let watermark = if wants_still && screenshot_target_enabled {
            match watermark_config
                .preset(WatermarkTarget::Screenshot)
                .context("watermark template is unavailable")
                .and_then(|preset| {
                    crate::export::watermark_spec(preset, AppSettings::watermark_dir(cx))
                }) {
                Ok(spec) => {
                    log::info!("watermark: enabled for screenshot export");
                    spec
                }
                Err(err) => {
                    self.fail(
                        t!("controller.watermark_failed", error = format!("{err:#}")).to_string(),
                        cx,
                    );
                    return;
                }
            }
        } else {
            log::info!(
                "watermark: skipped for screenshot export (template={:?})",
                watermark_config.selected_template_id(WatermarkTarget::Screenshot)
            );
            WatermarkSpec::default()
        };
        let multi = active.session.read(cx).multi_selection();
        let composed = active.session.read(cx).is_composed();
        let bake = matches!(
            command,
            SessionCommand::Copy | SessionCommand::Save | SessionCommand::Pin
        );
        let edit_mode = matches!(command, SessionCommand::Edit);
        // Every durable export (Save, Copy, history via remember, and Pin) plus
        // OCR (which also indexes into history) and Crop & Edit must see the
        // same HDR frame so all outputs stay consistent. Cancel/Record need no
        // still HDR crop.
        let want_hdr = matches!(
            command,
            SessionCommand::Copy
                | SessionCommand::Save
                | SessionCommand::Pin
                | SessionCommand::Recognize
                | SessionCommand::Edit
        );
        let (image, record_target, record_window_id) = active.session.update(cx, |session, _| {
            if bake || edit_mode {
                session.finish_annotations();
            }
            let hdr = if want_hdr { session.export_hdr() } else { None };
            let image = session.crop_selections().map(|(image, _bounds, scale)| {
                let shapes = ((bake || edit_mode)
                    && !multi
                    && !session.annotations().committed().is_empty())
                .then(|| Arc::new(session.annotations().committed().to_vec()));
                Captured::new(image, hdr, scale, shapes, watermark.clone())
            });
            let record_target = session.selected_frame().map(|(frame, bounds)| {
                (
                    frame.monitor_id(),
                    frame.to_region(bounds),
                    frame.display_id(),
                    frame.display_bounds(),
                    bounds,
                )
            });
            let record_window_id = session.selected_window().map(|window| window.id);
            (image, record_target, record_window_id)
        });
        if let Some((_, _, display_id, _, _)) = record_target.as_ref() {
            self.last_display_id = *display_id;
        }
        let exported = started.elapsed();
        // A record or scroll command keeps the active overlay: it becomes the
        // live indicator outline instead of closing and opening another window.
        let record_now = matches!(command, SessionCommand::Record(_))
            && !composed
            && image.is_some()
            && record_target.is_some();
        let scroll_now = matches!(command, SessionCommand::Scroll)
            && !composed
            && !multi
            && image.is_some()
            && record_target.is_some();
        let inline_ocr_slot = (matches!(command, SessionCommand::Recognize)
            && !composed
            && !multi
            && image.is_some())
        .then(|| active.session.read(cx).toolbar_frame_ix())
        .flatten();
        let inline_ocr_now = inline_ocr_slot.is_some();
        if !record_now && !scroll_now && !inline_ocr_now {
            if matches!(
                command,
                SessionCommand::Cancel | SessionCommand::Copy | SessionCommand::Pin
            ) || image.is_none()
            {
                self.restore_previous_app();
            } else if matches!(command, SessionCommand::Recognize | SessionCommand::Edit) {
                self.pending_restore_app = None;
            }
            self.close_selection(cx);
        } else if !inline_ocr_now {
            // Recording/scrolling set their own busy phase synchronously.
            self.handoff_busy();
        }
        log::info!(
            target: "timing",
            "command {command:?}: bake+crop {:.1} ms, overlays closed at {:.1} ms",
            ms(exported),
            ms(started.elapsed())
        );

        let async_still =
            matches!(command, SessionCommand::Copy | SessionCommand::Save) && image.is_some();
        match (command, image) {
            (SessionCommand::Cancel, _) => {}
            (SessionCommand::Copy, Some(captured)) => self.remember_and_copy(captured, cx),
            (SessionCommand::Save, Some(captured)) => {
                self.remember(&captured, cx);
                self.save_image_after_close(captured, cx)
            }
            (SessionCommand::Pin, Some(captured)) => {
                self.remember(&captured, cx);
                // A cross-display collection is larger than the active region,
                // so center it instead of reusing that region's box.
                let placement = record_target.filter(|_| !multi).map(
                    |(_, _, display_id, display_bounds, bounds)| pin::Placement {
                        display_id,
                        bounds: Bounds::new(display_bounds.origin + bounds.origin, bounds.size),
                    },
                );
                // Open after the overlays are gone so the pin is not stacked beneath them.
                self.open_pin_async(captured, placement, cx);
            }
            (SessionCommand::Recognize, Some(captured)) => {
                if let Some(slot) = inline_ocr_slot
                    && let Some(overlay) = self
                        .selection
                        .as_ref()
                        .and_then(|active| active.overlays.iter().find(|o| o.slot == slot))
                {
                    let host_window = overlay.window;
                    let view = overlay.view.clone();
                    let (img_w, img_h) = captured.clean_sdr.dimensions();
                    let ocr_task = self.start_inline_ocr(
                        captured.clean_sdr,
                        Some((captured.composition, captured.scale)),
                        cx,
                    );
                    view.update(cx, |view, cx| {
                        view.start_inline_ocr(img_w, img_h, ocr_task, host_window, cx)
                    });
                } else {
                    self.recognize(captured, cx);
                }
            }
            (SessionCommand::Edit, Some(captured)) => {
                let display_id = record_target
                    .filter(|_| !multi)
                    .and_then(|(_, _, display_id, _, _)| display_id);
                let image = (*captured.clean_sdr).clone();
                let hdr = captured.composition.hdr_source().cloned();
                let shapes = captured.composition.shapes().clone();
                self.open_image_editor(image, hdr, captured.scale, display_id, shapes, true, cx);
            }
            (SessionCommand::Scroll, Some(captured)) => {
                if scroll_now && let Some(target) = record_target {
                    self.start_scroll(target, captured.scale, cx);
                }
            }
            (SessionCommand::Record(format), Some(_)) => {
                if record_now && let Some(target) = record_target {
                    self.start_recording(target, record_window_id, format, cx);
                }
            }
            (_, None) => self.fail(t!("controller.selection_empty").to_string(), cx),
        }
        // Copy/Save replace the capture owner with an Encoding owner. Cancel,
        // Pin, Recognize, and rejected commands explicitly release the capture
        // phase; closing the selection itself is not a state transition.
        if !record_now && !scroll_now && !inline_ocr_now {
            self.finish_selection_busy(capture_busy);
            if !async_still {
                self.retire_log_operation();
            }
        }
        // Copy and Save flush the hidden overlays from their async completion
        // (after the clipboard/file write). Every other command has no such
        // late work, so release the overlays now rather than leaking them.
        if !matches!(command, SessionCommand::Copy | SessionCommand::Save) && !inline_ocr_now {
            self.finish_pending_close(cx);
        }
        cx.notify();
    }

    pub(super) fn close_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.selection.take() {
            for overlay in active.overlays {
                #[cfg(target_os = "macos")]
                {
                    // Hide now so the selection disappears instantly, but keep
                    // the handle: tearing down a fullscreen GPUI layer on the
                    // main thread costs ~37 ms and would block the clipboard
                    // write. `finish_pending_close` runs once the command lands.
                    overlay
                        .window
                        .update(cx, |_, window, _| crate::overlay::hide(window))
                        .ok();
                    self.pending_close.push(overlay.window);
                }
                #[cfg(not(target_os = "macos"))]
                overlay
                    .window
                    .update(cx, |_, window, _| crate::overlay::close_window(window))
                    .ok();
            }
        }
    }

    /// Destroy overlays hidden by `close_selection`. Called after the
    /// clipboard/file write so the ~37 ms teardown no longer delays the user's
    /// command. Idempotent: the queue is drained on the first call.
    pub(super) fn finish_pending_close(&mut self, cx: &mut Context<Self>) {
        for handle in self.pending_close.drain(..) {
            handle
                .update(cx, |_, window, _| crate::overlay::close_window(window))
                .ok();
        }
    }

}
