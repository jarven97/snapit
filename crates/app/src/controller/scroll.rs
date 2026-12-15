use super::*;

impl Controller {
    pub fn has_scroll(&self) -> bool {
        self.scroll.is_some()
    }

    pub fn is_finishing_scroll(&self) -> bool {
        self.scroll.as_ref().is_some_and(|active| active.finishing)
    }

    pub fn can_finish_scroll(&self) -> bool {
        self.scroll.as_ref().is_some_and(|active| {
            !active.finishing && active.snapshot.status != ScrollStatus::Failed
        })
    }

    pub fn is_scroll_preview_visible(&self) -> bool {
        self.scroll
            .as_ref()
            .is_some_and(|active| active.preview_visible)
    }

    pub fn scroll_snapshot(&self) -> Option<Arc<ScrollSnapshot>> {
        self.scroll.as_ref().map(|active| active.snapshot.clone())
    }

    pub fn set_scroll_preview_range_with_follow(&mut self, start: u32, rows: u32, follow: bool) {
        if let Some(session) = self
            .scroll
            .as_ref()
            .and_then(|active| active.session.as_ref())
        {
            session.set_preview_range_with_follow(start, rows, follow);
        }
    }


    pub(super) fn start_scroll(
        &mut self,
        (monitor_id, region, display_id, display_bounds, selection): (
            u32,
            snapit_capture::Region,
            Option<gpui_kit::DisplayId>,
            Bounds<Pixels>,
            Bounds<Pixels>,
        ),
        scale: f32,
        cx: &mut Context<Self>,
    ) {
        self.log_operation = Some(crate::logging::begin_scroll());
        log::info!("scroll start: display={monitor_id} region={region:?} scale={scale}");
        self.busy = Some(Busy::Capturing);
        self.last_display_id = display_id;
        let options = ScrollOptions::default().with_scale(scale);
        let Some(overlay) = self.take_recording_overlay(display_id, cx) else {
            self.busy = None;
            self.fail(
                t!(
                    "controller.scroll_start_failed",
                    error = "overlay window is gone"
                )
                .to_string(),
                cx,
            );
            self.retire_log_operation();
            return;
        };
        self.workflow_serial = self.workflow_serial.wrapping_add(1);
        self.scroll_serial = self.scroll_serial.wrapping_add(1);
        let scroll_id = self.scroll_serial;
        let overlay_handle = overlay.window;
        let overlay_view = overlay.view.clone();
        self.scroll = Some(ActiveScroll {
            id: scroll_id,
            session: None,
            start: Some(ScrollStart::default()),
            bar: None,
            saved_bar_bounds: None,
            preview: None,
            frame: Some(overlay),
            display_id,
            display_bounds,
            selection,
            scale,
            snapshot: Arc::new(ScrollSnapshot::default()),
            annotations: Layer::new(AppSettings::get(cx).annotations.clone()),
            annotation_content_shift: 0,
            annotation_reset_pending: false,
            annotation_auto_resume: false,
            auto_scroll_intent: None,
            annotation_mode: None,
            preview_visible: true,
            finishing: false,
            pending_finish: None,
            last_warning: false,
        });
        self.open_scroll_bar(scroll_id, display_id, display_bounds, selection, None, cx);
        self.open_scroll_preview(scroll_id, display_id, display_bounds, selection, cx);
        let controller = cx.entity();
        let entered = overlay_handle.update(cx, |_, window, cx| {
            overlay_view.update(cx, |view, cx| view.enter_recording(selection, window, cx));
            after_presented_frame(window, cx, move |_, cx| {
                controller.update(cx, |this, cx| {
                    if this
                        .scroll
                        .as_ref()
                        .is_some_and(|active| active.id == scroll_id)
                    {
                        let start = this
                            .scroll
                            .as_ref()
                            .and_then(|active| active.start.clone())
                            .expect("current scroll capture has a start token");
                        this.spawn_scroll(scroll_id, (monitor_id, region), options, start, cx);
                    }
                });
            });
        });
        if entered.is_err() {
            self.busy = None;
            self.finish_scroll_ui(true, cx);
            self.fail(
                t!("controller.scroll_start_failed", error = "overlay").to_string(),
                cx,
            );
            self.retire_log_operation();
        }
    }

    pub(super) fn spawn_scroll(
        &mut self,
        scroll_id: u64,
        (monitor_id, region): (u32, snapit_capture::Region),
        options: ScrollOptions,
        start: ScrollStart,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let session = cx
                .background_spawn(async move {
                    ScrollSession::start_with_cancel(monitor_id, region, options, start)
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(active) = this.scroll.as_mut() else {
                    if let Ok(session) = session {
                        discard_stale_scroll(session);
                    }
                    return;
                };
                if active.id != scroll_id {
                    if let Ok(session) = session {
                        discard_stale_scroll(session);
                    }
                    return;
                }
                this.busy = None;
                match session {
                    Ok(session) => {
                        let snap = session.snapshot();
                        active.start = None;
                        active.snapshot = snap;
                        active.session = Some(session);
                        let pending_finish = active.pending_finish.take();
                        cx.notify();
                        Self::tick_scroll(scroll_id, cx);
                        if let Some(action) = pending_finish {
                            this.finish_scroll(action, cx);
                        }
                    }
                    Err(err) => {
                        this.finish_scroll_ui(true, cx);
                        this.fail(
                            t!("controller.scroll_start_failed", error = format!("{err:#}"))
                                .to_string(),
                            cx,
                        );
                        this.retire_log_operation();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn tick_scroll(scroll_id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(SCROLL_TICK).await;
                let keep_ticking = this.update(cx, |this, cx| {
                    let (changed, warn_changed, warn_now, frame, snap) = {
                        let Some(active) = this.scroll.as_mut() else {
                            return false;
                        };
                        if active.id != scroll_id || active.finishing {
                            return false;
                        }
                        let Some(session) = active.session.as_ref() else {
                            return false;
                        };
                        let snap = session.snapshot();
                        let warn_now = snap.warning.is_some();
                        let changed = snap.preview_revision != active.snapshot.preview_revision
                            || snap.status != active.snapshot.status
                            || snap.warning != active.snapshot.warning
                            || snap.auto_scrolling != active.snapshot.auto_scrolling
                            || snap.direction != active.snapshot.direction
                            || snap.auto_direction != active.snapshot.auto_direction
                            || snap.paused != active.snapshot.paused
                            || snap.height != active.snapshot.height
                            || snap.frame_height != active.snapshot.frame_height
                            || snap.preview_range != active.snapshot.preview_range
                            || snap.content_shift != active.snapshot.content_shift
                            || snap.viewport_origin_y != active.snapshot.viewport_origin_y
                            || snap.pause_revision != active.snapshot.pause_revision
                            || snap.pause_frame.is_some() != active.snapshot.pause_frame.is_some()
                            || snap.started != active.snapshot.started;
                        let warn_changed = warn_now != active.last_warning;
                        active.last_warning = warn_now;
                        if snap.auto_scrolling {
                            active.auto_scroll_intent = Some(snap.auto_direction);
                        } else if snap.status == ScrollStatus::ReachedEnd {
                            active.auto_scroll_intent = None;
                        }
                        active.snapshot = snap.clone();
                        if let Some(mode) = active.annotation_mode.as_mut()
                            && snap.paused
                            && snap.pause_frame.is_some()
                        {
                            mode.origin_y = snap.viewport_origin_y;
                        }
                        let frame = active.frame.clone();
                        (changed, warn_changed, warn_now, frame, snap)
                    };
                    this.sync_scroll_annotation_content(&snap);
                    if warn_changed && let Some(frame) = frame {
                        let view = frame.view.clone();
                        frame
                            .window
                            .update(cx, |_, _, cx| {
                                view.update(cx, |view, cx| view.set_live_warning(warn_now, cx));
                            })
                            .ok();
                    }
                    if changed {
                        cx.notify();
                    }
                    if snap.status == ScrollStatus::Failed {
                        let error = snap
                            .error
                            .clone()
                            .unwrap_or_else(|| "scroll capture failed".to_string());
                        this.cancel_scroll(cx);
                        this.fail(
                            t!("controller.scroll_failed", error = error).to_string(),
                            cx,
                        );
                        this.retire_log_operation();
                        return false;
                    }
                    true
                });
                if !matches!(keep_ticking, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn open_scroll_bar(
        &mut self,
        scroll_id: u64,
        display_id: Option<gpui_kit::DisplayId>,
        display_bounds: Bounds<Pixels>,
        selection: Bounds<Pixels>,
        override_bounds: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let mut bar = scroll_bar_bounds(display_bounds, selection);
        if let Some(saved) = override_bounds {
            let min_x = display_bounds.origin.x;
            let max_x =
                (display_bounds.origin.x + display_bounds.size.width - bar.size.width).max(min_x);
            let min_y = display_bounds.origin.y;
            let max_y = (display_bounds.origin.y + display_bounds.size.height
                - px(crate::scroll_bar::SCROLL_BAR_EXPANDED_HEIGHT))
            .max(min_y);
            bar.origin = gpui_kit::point(
                saved.origin.x.max(min_x).min(max_x),
                saved.origin.y.max(min_y).min(max_y),
            );
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bar)),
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
        cx.defer(move |cx| {
            let view_controller = controller.clone();
            let task = cx.open_window(options, |window, cx| {
                cx.new(|cx| ScrollBar::new(view_controller, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = task
                    .await
                    .map(AnyWindowHandle::from)
                    .inspect_err(|err| log::error!("failed to open scroll bar: {err:#}"));
                cx.update(|cx| {
                    let Ok(handle) = opened else {
                        controller.update(cx, |this, cx| {
                            if this.scroll.as_ref().is_some_and(|a| a.id == scroll_id) {
                                this.cancel_scroll(cx);
                                this.fail(
                                    t!("controller.scroll_start_failed", error = "scroll bar")
                                        .to_string(),
                                    cx,
                                );
                            }
                        });
                        return;
                    };
                    let orphaned = controller.update(cx, |this, _| match this.scroll.as_mut() {
                        Some(active)
                            if active.id == scroll_id && active.annotation_mode.is_none() =>
                        {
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
            })
            .detach();
        });
    }

    pub(super) fn open_scroll_preview(
        &mut self,
        scroll_id: u64,
        display_id: Option<gpui_kit::DisplayId>,
        display_bounds: Bounds<Pixels>,
        selection: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let controller = cx.entity();
        cx.defer(move |cx| {
            let (bar_handle, saved_bar_bounds) = {
                let this = controller.read(cx);
                let Some(active) = this
                    .scroll
                    .as_ref()
                    .filter(|active| active.id == scroll_id && active.preview_visible)
                else {
                    return;
                };
                (active.bar, active.saved_bar_bounds)
            };
            let live_bar_bounds = bar_handle
                .and_then(|handle| handle.update(cx, |_, window, _| window.bounds()).ok());
            let bar_bounds = live_bar_bounds
                .or(saved_bar_bounds)
                .unwrap_or_else(|| scroll_bar_bounds(display_bounds, selection));
            let bounds = scroll_preview_bounds(display_bounds, selection, bar_bounds);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: false,
                show: true,
                kind: WindowKind::PopUp,
                is_movable: true,
                is_resizable: false,
                is_minimizable: false,
                display_id,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };
            let view_controller = controller.clone();
            let task = cx.open_window(options, |window, cx| {
                cx.new(|cx| ScrollPreview::new(view_controller, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = task
                    .await
                    .map(AnyWindowHandle::from)
                    .inspect_err(|err| log::error!("failed to open scroll preview: {err:#}"));
                cx.update(|cx| {
                    let Ok(handle) = opened else {
                        return;
                    };
                    let orphaned = controller.update(cx, |this, _| match this.scroll.as_mut() {
                        Some(active) if active.id == scroll_id && active.preview_visible => {
                            active.preview = Some(handle);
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
            })
            .detach();
        });
    }

    pub fn toggle_scroll_auto(&mut self, cx: &mut Context<Self>) {
        if self.is_scroll_annotating() {
            return;
        }
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        let Some(session) = active.session.as_ref() else {
            return;
        };
        let next = !active.snapshot.auto_scrolling;
        match session.set_auto_scroll(next) {
            Ok(()) => {
                active.auto_scroll_intent = next.then_some(active.snapshot.auto_direction);
                active.snapshot = session.snapshot();
                cx.notify();
            }
            Err(AutoScrollError::NeedsAccessibility) => {
                log::warn!("auto-scroll requested without accessibility permission");
                permissions::request(Permission::Accessibility);
                self.open_panel(Panel::Permissions, cx);
                self.inform(t!("scroll.accessibility_needed").to_string(), cx);
            }
            Err(err) => {
                self.fail(format!("{err}"), cx);
            }
        }
    }

    pub fn set_scroll_auto_direction(
        &mut self,
        direction: ScrollDirection,
        cx: &mut Context<Self>,
    ) {
        if let Some(active) = self.scroll.as_mut()
            && let Some(mode) = active.annotation_mode.as_mut()
        {
            mode.resume_auto = true;
            mode.direction = direction;
            self.leave_scroll_annotation(true, true, cx);
            return;
        }
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        let Some(session) = active.session.as_ref() else {
            return;
        };
        let enabled =
            !active.snapshot.auto_scrolling || active.snapshot.auto_direction != direction;
        match session.set_auto_scroll_direction(enabled, direction) {
            Ok(()) => {
                active.auto_scroll_intent = enabled.then_some(direction);
                active.snapshot = session.snapshot();
                cx.notify();
            }
            Err(AutoScrollError::NeedsAccessibility) => {
                log::warn!("auto-scroll requested without accessibility permission");
                permissions::request(Permission::Accessibility);
                self.open_panel(Panel::Permissions, cx);
                self.inform(t!("scroll.accessibility_needed").to_string(), cx);
            }
            Err(err) => {
                self.fail(format!("{err}"), cx);
            }
        }
    }

    pub fn scroll_bar_local_origin(&self) -> Option<gpui_kit::Point<Pixels>> {
        let active = self.scroll.as_ref()?;
        let bounds = active
            .saved_bar_bounds
            .unwrap_or_else(|| scroll_bar_bounds(active.display_bounds, active.selection));
        Some(bounds.origin - active.display_bounds.origin)
    }

    pub fn set_scroll_bar_local_origin(&mut self, local: gpui_kit::Point<Pixels>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.saved_bar_bounds = Some(Bounds::new(
            active.display_bounds.origin + local,
            gpui_kit::size(
                px(crate::scroll_bar::SCROLL_BAR_SIZE.0),
                px(crate::scroll_bar::SCROLL_BAR_SIZE.1),
            ),
        ));
    }

    pub fn toggle_scroll_preview(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.preview_visible = !active.preview_visible;
        if active.preview_visible {
            let id = active.id;
            let display_id = active.display_id;
            let display_bounds = active.display_bounds;
            let selection = active.selection;
            if active.preview.is_none() {
                self.open_scroll_preview(id, display_id, display_bounds, selection, cx);
            }
        } else if let Some(handle) = active.preview.take() {
            cx.defer(move |cx| {
                handle
                    .update(cx, |_, window, _| crate::overlay::close_window(window))
                    .ok();
            });
        }
        cx.notify();
    }

    pub fn reset_scroll(&mut self, cx: &mut Context<Self>) {
        self.leave_scroll_annotation(false, true, cx);
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if let Some(session) = active.session.as_ref() {
            session.reset();
            active.annotations.clear();
            active.annotation_content_shift = 0;
            active.annotation_reset_pending = true;
            active.annotation_auto_resume = false;
            active.auto_scroll_intent = None;
            active.snapshot = session.snapshot();
            cx.notify();
        }
    }

    pub fn cancel_scroll(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.finishing {
            return;
        }
        if let Some(start) = active.start.take() {
            start.cancel();
        }
        if let Some(session) = active.session.take() {
            discard_stale_scroll(session);
        }
        self.busy = None;
        self.finish_scroll_ui(true, cx);
        log::info!("scroll capture discarded");
        self.retire_log_operation();
        self.resume_queued_capture(cx);
    }

    pub fn finish_scroll(&mut self, action: ScrollFinishAction, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.finishing {
            return;
        }
        self.leave_scroll_annotation(false, false, cx);
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.session.is_none() {
            if active.start.is_some() {
                active.pending_finish = Some(action);
                cx.notify();
            } else {
                self.cancel_scroll(cx);
            }
            return;
        }
        let needs_watermark = matches!(
            action,
            ScrollFinishAction::Copy | ScrollFinishAction::Save | ScrollFinishAction::Pin
        );
        let watermark = if needs_watermark {
            let watermark_config = AppSettings::get(cx).watermark.clone();
            if watermark_config.target_enabled(WatermarkTarget::Screenshot) {
                let resolved = watermark_config
                    .preset(WatermarkTarget::Screenshot)
                    .ok_or_else(|| anyhow::anyhow!("watermark template is unavailable"))
                    .and_then(|preset| {
                        crate::export::watermark_spec(preset, AppSettings::watermark_dir(cx))
                    });
                match resolved {
                    Ok(spec) => spec,
                    Err(err) => {
                        if let Some(session) = active.session.take() {
                            discard_stale_scroll(session);
                        }
                        self.finish_scroll_ui(true, cx);
                        self.fail(
                            t!("controller.watermark_failed", error = format!("{err:#}"))
                                .to_string(),
                            cx,
                        );
                        self.retire_log_operation();
                        self.resume_queued_capture(cx);
                        return;
                    }
                }
            } else {
                WatermarkSpec::default()
            }
        } else {
            WatermarkSpec::default()
        };
        let session = active.session.take().expect("checked above");
        let mut annotations = active.annotations.clone();
        let mut annotation_content_shift = active.annotation_content_shift;
        let mut annotation_reset_pending = active.annotation_reset_pending;
        let scale = active.scale;
        let display_id = active.display_id;
        active.finishing = true;
        self.busy = Some(Busy::Encoding);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = futures::channel::oneshot::channel();
            let spawned = std::thread::Builder::new()
                .name("snapit-scroll-finish".into())
                .spawn(move || {
                    let res = session.finish().map(|result| {
                        result.map(|(image, content_shift)| {
                            Self::sync_scroll_annotation_shapes(
                                &mut annotations,
                                &mut annotation_content_shift,
                                &mut annotation_reset_pending,
                                scale,
                                content_shift,
                            );
                            annotations.commit();
                            (image, Arc::new(annotations.committed().to_vec()))
                        })
                    });
                    let _ = tx.send(res);
                });
            let image = match spawned {
                Ok(_) => match rx.await {
                    Ok(res) => res,
                    Err(_) => Err(anyhow::anyhow!("scroll finish thread crashed")),
                },
                Err(err) => Err(err.into()),
            };
            this.update(cx, |this, cx| {
                let restore_app = !matches!(&image, Ok(Some(_)))
                    || matches!(action, ScrollFinishAction::Copy | ScrollFinishAction::Pin);
                this.finish_scroll_ui(restore_app, cx);
                let hands_off_export = matches!(&image, Ok(Some(_)))
                    && matches!(action, ScrollFinishAction::Copy | ScrollFinishAction::Save);
                match image {
                    Ok(Some((image, shapes))) => {
                        if action == ScrollFinishAction::Edit {
                            this.open_image_editor(
                                ImageSource::from(image),
                                None,
                                scale,
                                display_id,
                                shapes,
                                false,
                                cx,
                            );
                        } else {
                            let captured =
                                Captured::new(image, None, scale, Some(shapes), watermark);
                            match action {
                                ScrollFinishAction::Copy => {
                                    this.remember_and_copy(captured, cx);
                                }
                                ScrollFinishAction::Save => {
                                    this.remember(&captured, cx);
                                    this.save_image_after_close(captured, cx);
                                }
                                ScrollFinishAction::Pin => {
                                    this.remember(&captured, cx);
                                    this.open_pin_async(captured, None, cx);
                                }
                                ScrollFinishAction::Recognize => this.recognize(captured, cx),
                                ScrollFinishAction::Edit => unreachable!(),
                            }
                        }
                    }
                    Ok(None) => {
                        this.fail(t!("controller.scroll_empty").to_string(), cx);
                    }
                    Err(err) => {
                        this.fail(
                            t!("controller.scroll_failed", error = format!("{err:#}")).to_string(),
                            cx,
                        );
                    }
                }
                if !hands_off_export {
                    this.retire_log_operation();
                }
                this.resume_queued_capture(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn finish_scroll_ui(&mut self, restore_app: bool, cx: &mut Context<Self>) {
        self.leave_scroll_annotation(false, false, cx);
        if restore_app {
            self.restore_previous_app();
        } else {
            self.pending_restore_app = None;
        }
        let windows = self
            .scroll
            .take()
            .map(|active| (active.bar, active.preview, active.frame.map(|f| f.window)));
        if let Some((bar, preview, frame)) = windows {
            cx.defer(move |cx| {
                for handle in [bar, preview, frame].into_iter().flatten() {
                    handle
                        .update(cx, |_, window, _| crate::overlay::close_window(window))
                        .ok();
                }
            });
        }
        if matches!(self.busy, Some(Busy::Encoding)) && self.busy_owner.is_none() {
            self.busy = None;
        }
        cx.notify();
    }

}

fn discard_stale_scroll(session: ScrollSession) {
    if let Err(err) = std::thread::Builder::new()
        .name("snapit-scroll-discard".into())
        .spawn(move || session.discard())
    {
        log::warn!("failed to start scroll-discard thread: {err:#}");
    }
}

