use super::*;

pub(super) fn annotation_auto_direction(
    snapshot: &ScrollSnapshot,
    intent: Option<ScrollDirection>,
) -> Option<ScrollDirection> {
    if snapshot.paused || snapshot.status == ScrollStatus::ReachedEnd {
        None
    } else if snapshot.auto_scrolling {
        Some(snapshot.auto_direction)
    } else {
        intent
    }
}


impl Controller {
    pub fn scroll_annotations(&self) -> Option<&Layer> {
        self.scroll.as_ref().map(|active| &active.annotations)
    }

    pub fn is_scroll_annotating(&self) -> bool {
        self.scroll
            .as_ref()
            .is_some_and(|active| active.annotation_mode.is_some())
    }

    pub fn scroll_annotation_state(&self) -> Option<(i64, f32, Arc<RgbaImage>, u64)> {
        let active = self.scroll.as_ref()?;
        let mode = active.annotation_mode.as_ref()?;
        Some((
            mode.origin_y,
            active.scale,
            active.snapshot.pause_frame.clone()?,
            active.snapshot.pause_revision,
        ))
    }

    pub fn start_scroll_annotation_with_tool(
        &mut self,
        tool: crate::annotate::Tool,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.finishing || !active.snapshot.started {
            return;
        }
        active.annotations.deselect();
        active.annotations.set_tool(tool);
        self.start_scroll_annotation(cx);
    }

    pub fn start_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        let Some((scroll_id, frame, selection)) = self
            .scroll
            .as_ref()
            .map(|active| (active.id, active.frame.clone(), active.selection))
        else {
            return;
        };
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.annotation_mode.is_some() || active.finishing || !active.snapshot.started {
            return;
        }
        let direction = annotation_auto_direction(&active.snapshot, active.auto_scroll_intent);
        if direction.is_none() {
            active.auto_scroll_intent = None;
        }
        active.annotation_auto_resume = false;
        active.annotation_mode = Some(ScrollAnnotationMode {
            origin_y: active.snapshot.viewport_origin_y,
            resume_auto: direction.is_some(),
            was_paused: active.snapshot.paused,
            direction: direction.unwrap_or(active.snapshot.auto_direction),
            requested_origin: None,
        });
        active.annotations.commit();
        if let Some(session) = active.session.as_ref() {
            session.set_paused(true);
        }
        Arc::make_mut(&mut active.snapshot).paused = true;
        Arc::make_mut(&mut active.snapshot).auto_scrolling = false;
        let bar_handle = active.bar.take();
        let controller = cx.entity();
        cx.defer(move |cx| {
            if let Some(bar_handle) = bar_handle
                && let Ok(bounds) = bar_handle.update(cx, |_, window, _| {
                    let bounds = window.bounds();
                    crate::overlay::close_window(window);
                    bounds
                })
            {
                controller.update(cx, |this, _| {
                    if let Some(active) = this.scroll.as_mut()
                        && active.id == scroll_id
                    {
                        active.saved_bar_bounds = Some(bounds);
                    }
                });
            }
            let bar_origin = {
                let this = controller.read(cx);
                let still_annotating = this.scroll.as_ref().is_some_and(|active| {
                    active.id == scroll_id && active.annotation_mode.is_some()
                });
                if !still_annotating {
                    return;
                }
                this.scroll_bar_local_origin()
            };
            if let Some(frame) = frame {
                frame
                    .window
                    .update(cx, |_, window, cx| {
                        frame.view.update(cx, |view, cx| {
                            view.enter_scroll_annotation(
                                controller.clone(),
                                selection,
                                bar_origin,
                                window,
                                cx,
                            )
                        });
                    })
                    .ok();
            }
        });
        cx.notify();
    }

    pub fn finish_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        self.leave_scroll_annotation(true, true, cx);
    }

    pub(super) fn leave_scroll_annotation(&mut self, resume: bool, reopen_bar: bool, cx: &mut Context<Self>) {
        let Some((id, frame, bar, mode)) = self.scroll.as_mut().and_then(|active| {
            let mode = active.annotation_mode.take()?;
            active.annotations.commit();
            Some((active.id, active.frame.clone(), active.bar, mode))
        }) else {
            return;
        };
        let keep_paused = resume && !mode.resume_auto && mode.was_paused;
        if !keep_paused && let Some(active) = self.scroll.as_mut() {
            Arc::make_mut(&mut active.snapshot).paused = false;
        }
        let controller = cx.entity();
        cx.defer(move |cx| {
            controller.update(cx, |this, cx| {
                let Some(active) = this.scroll.as_mut() else {
                    return;
                };
                if active.id != id || active.annotation_mode.is_some() {
                    return;
                }
                if let Some(frame) = frame {
                    frame
                        .window
                        .update(cx, |_, window, cx| {
                            frame
                                .view
                                .update(cx, |view, cx| view.exit_scroll_annotation(window, cx));
                        })
                        .ok();
                }
                let reopen_params = (reopen_bar && active.bar.is_none() && !active.finishing)
                    .then_some((
                        active.id,
                        active.display_id,
                        active.display_bounds,
                        active.selection,
                        active.saved_bar_bounds,
                    ));
                if let Some(bar) = bar {
                    bar.update(cx, |_, window, _| window.activate_window()).ok();
                }
                let mut resume_auto_error = None;
                if !keep_paused && let Some(session) = active.session.as_ref() {
                    session.set_paused(false);
                    if resume && mode.resume_auto {
                        match session.set_auto_scroll_direction(true, mode.direction) {
                            Ok(()) => {
                                active.auto_scroll_intent = Some(mode.direction);
                                let snap = Arc::make_mut(&mut active.snapshot);
                                snap.auto_direction = mode.direction;
                                snap.auto_scrolling = true;
                            }
                            Err(err) => {
                                active.auto_scroll_intent = None;
                                Arc::make_mut(&mut active.snapshot).auto_scrolling = false;
                                resume_auto_error = Some(err);
                            }
                        }
                    }
                }
                if let Some((scroll_id, display_id, display_bounds, selection, saved_bar_bounds)) =
                    reopen_params
                {
                    this.open_scroll_bar(
                        scroll_id,
                        display_id,
                        display_bounds,
                        selection,
                        saved_bar_bounds,
                        cx,
                    );
                }
                match resume_auto_error {
                    Some(AutoScrollError::NeedsAccessibility) => {
                        log::warn!("auto-scroll resume requested without accessibility permission");
                        permissions::request(Permission::Accessibility);
                        this.open_panel(Panel::Permissions, cx);
                        this.inform(t!("scroll.accessibility_needed").to_string(), cx);
                    }
                    Some(err) => {
                        this.fail(format!("{err}"), cx);
                    }
                    None => {}
                }
                log::info!(
                    "scroll annotation finished: resume_auto={} direction={:?} keep_paused={}",
                    resume && mode.resume_auto,
                    mode.direction,
                    keep_paused
                );
                cx.notify();
            });
        });
        cx.notify();
    }

    pub fn begin_scroll_annotation(
        &mut self,
        x: f32,
        y: f32,
        double_click: bool,
        constrain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.finishing
            || (active.annotation_mode.is_some() && active.snapshot.pause_frame.is_none())
        {
            return;
        }
        if active.annotation_mode.is_none()
            && active.snapshot.auto_scrolling
            && !active.annotation_auto_resume
        {
            active.annotation_auto_resume = true;
            if let Some(session) = active.session.as_ref() {
                let _ = session.set_auto_scroll(false);
            }
            Arc::make_mut(&mut active.snapshot).auto_scrolling = false;
        }
        if active.annotations.is_drawing_multi_arrow() {
            active
                .annotations
                .click_multi_arrow_constrained(x, y, double_click, constrain);
            if !active.annotations.is_drawing_multi_arrow() {
                Self::resume_scroll_annotation_auto(active);
            }
            cx.notify();
            return;
        }
        if double_click && active.annotations.remove_bend_at(x, y) {
            cx.notify();
            return;
        }
        if double_click && active.annotations.begin_text_edit(x, y) {
            cx.notify();
            return;
        }
        if active.annotations.begin_edit(x, y) == crate::annotate::EditStart::None {
            active.annotations.pointer_down(x, y);
        }
        cx.notify();
    }

    pub fn move_scroll_annotation(
        &mut self,
        x: f32,
        y: f32,
        constrain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        let viewport = if let Some(mode) = active.annotation_mode.as_ref() {
            [
                active.snapshot.width as f32 / active.scale,
                mode.origin_y as f32 / active.scale + active.selection.size.height.as_f32(),
            ]
        } else {
            [
                active.snapshot.width as f32 / active.scale,
                active.snapshot.height as f32 / active.scale,
            ]
        };
        let changed = if active.annotations.is_editing() {
            active
                .annotations
                .drag_edit_constrained(x, y, viewport, constrain)
        } else if active.annotations.is_dragging() {
            active
                .annotations
                .pointer_move_constrained(x, y, constrain);
            true
        } else {
            false
        };
        if changed {
            cx.notify();
        }
    }

    pub fn end_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.annotations.is_editing() {
            active.annotations.end_edit();
        } else if active.annotations.is_dragging() {
            active.annotations.pointer_up();
        }
        if !active.annotations.is_typing() && !active.annotations.is_drawing_multi_arrow() {
            Self::resume_scroll_annotation_auto(active);
        }
        cx.notify();
    }

    pub fn hover_scroll_annotation(
        &mut self,
        x: f32,
        y: f32,
        constrain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active
            .annotations
            .pointer_hover_constrained(x, y, constrain)
        {
            cx.notify();
        }
    }

    pub fn shift_scroll_annotation_origin(&mut self, delta: i64, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if delta == 0 {
            return;
        }
        let Some(mode) = active.annotation_mode.as_mut() else {
            return;
        };
        let Some(frame) = active.snapshot.pause_frame.as_ref() else {
            return;
        };
        let max_origin = (active.snapshot.height as i64 - frame.height() as i64).max(0);
        let base = mode
            .requested_origin
            .unwrap_or(active.snapshot.viewport_origin_y);
        let origin = (base + delta).clamp(0, max_origin);
        if origin == base {
            return;
        }
        mode.requested_origin = Some(origin);
        if let Some(session) = active.session.as_ref() {
            session.set_annotation_origin(origin);
        }
        cx.notify();
    }

    pub fn set_scroll_annotation_tool(
        &mut self,
        tool: crate::annotate::Tool,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.deselect();
        active.annotations.set_tool(tool);
        Self::resume_scroll_annotation_auto(active);
        cx.notify();
    }

    pub fn undo_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.undo();
        Self::resume_scroll_annotation_auto(active);
        cx.notify();
    }

    pub fn redo_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.redo();
        Self::resume_scroll_annotation_auto(active);
        cx.notify();
    }

    pub fn clear_scroll_annotations(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.clear();
        Self::resume_scroll_annotation_auto(active);
        cx.notify();
    }

    pub fn delete_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        if active.annotations.delete_selected() {
            cx.notify();
        }
    }

    pub fn nudge_scroll_annotation(
        &mut self,
        dx: f32,
        dy: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(active) = self.scroll.as_mut() else {
            return false;
        };
        let viewport = if let Some(mode) = active.annotation_mode.as_ref() {
            [
                active.snapshot.width as f32 / active.scale,
                mode.origin_y as f32 / active.scale + active.selection.size.height.as_f32(),
            ]
        } else {
            [
                active.snapshot.width as f32 / active.scale,
                active.snapshot.height as f32 / active.scale,
            ]
        };
        if active.annotations.nudge_selected(dx, dy, viewport) {
            cx.notify();
            return true;
        }
        false
    }

    pub fn duplicate_scroll_annotation(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(active) = self.scroll.as_mut() else {
            return false;
        };
        let viewport = if let Some(mode) = active.annotation_mode.as_ref() {
            [
                active.snapshot.width as f32 / active.scale,
                mode.origin_y as f32 / active.scale + active.selection.size.height.as_f32(),
            ]
        } else {
            [
                active.snapshot.width as f32 / active.scale,
                active.snapshot.height as f32 / active.scale,
            ]
        };
        if active.annotations.duplicate_selected(viewport) {
            cx.notify();
            return true;
        }
        false
    }

    pub fn set_scroll_annotation_color(&mut self, color: u32, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_color(color);
        cx.notify();
    }

    pub fn set_scroll_annotation_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_size(size);
        cx.notify();
    }

    pub fn set_scroll_annotation_rect_style(
        &mut self,
        rect_style: crate::annotate::RectStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_rect_style(rect_style);
        cx.notify();
    }

    pub fn set_scroll_annotation_arrow_style(
        &mut self,
        arrow_style: crate::annotate::ArrowStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_arrow_style(arrow_style);
        cx.notify();
    }

    pub fn set_scroll_annotation_line_style(
        &mut self,
        line_style: crate::annotate::LineStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_line_style(line_style);
        cx.notify();
    }

    pub fn set_scroll_annotation_pen_style(
        &mut self,
        pen_style: crate::annotate::PenStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_pen_style(pen_style);
        cx.notify();
    }

    pub fn set_scroll_annotation_mosaic_style(
        &mut self,
        mosaic_style: crate::annotate::MosaicStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_mosaic_style(mosaic_style);
        cx.notify();
    }

    pub fn set_scroll_annotation_text_style(
        &mut self,
        text_style: crate::annotate::TextStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_text_style(text_style);
        cx.notify();
    }

    pub fn set_scroll_annotation_text_font(
        &mut self,
        text_font: crate::annotate::TextFont,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_text_font(text_font);
        cx.notify();
    }

    pub fn set_scroll_annotation_step_style(
        &mut self,
        step_style: crate::annotate::StepStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_step_style(step_style);
        cx.notify();
    }

    pub fn reset_scroll_annotation_step_counter(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.scroll.as_mut() {
            active.annotations.reset_step_counter();
            cx.notify();
        }
    }

    pub fn set_scroll_annotation_spotlight_style(
        &mut self,
        spotlight_style: crate::annotate::SpotlightStyle,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_spotlight_style(spotlight_style);
        cx.notify();
    }

    pub fn set_scroll_annotation_arrow_path(
        &mut self,
        arrow_path: crate::annotate::ArrowPath,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.set_arrow_path(arrow_path);
        cx.notify();
    }

    pub fn persist_scroll_annotation_defaults(&self, cx: &mut Context<Self>) {
        if let Some(defaults) = self.scroll_annotations().map(Layer::config).cloned() {
            AppSettings::update(cx, |config| {
                config.annotations.apply_style_defaults(&defaults);
            });
        }
    }

    pub fn commit_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.commit();
        Self::resume_scroll_annotation_auto(active);
        cx.notify();
    }

    pub fn cancel_scroll_annotation_draft(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        active.annotations.cancel_draft();
        Self::resume_scroll_annotation_auto(active);
        cx.notify();
    }

    pub fn backspace_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.scroll.as_mut() {
            active.annotations.backspace();
            cx.notify();
        }
    }

    pub fn newline_scroll_annotation(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.scroll.as_mut() {
            active.annotations.insert_newline();
            cx.notify();
        }
    }

    pub fn replace_scroll_annotation_text(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(active) = self.scroll.as_mut() {
            active.annotations.replace_text(range, text);
            cx.notify();
        }
    }

    pub fn replace_and_mark_scroll_annotation_text(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(active) = self.scroll.as_mut() {
            active.annotations.replace_and_mark_text(range, text);
            cx.notify();
        }
    }

    pub fn unmark_scroll_annotation_text(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.scroll.as_mut() {
            active.annotations.unmark_text();
            cx.notify();
        }
    }

    pub fn scroll_annotation_scale(&self) -> Option<f32> {
        self.scroll.as_ref().map(|active| active.scale)
    }

    pub(super) fn resume_scroll_annotation_auto(active: &mut ActiveScroll) {
        if active.annotation_mode.is_some() || !active.annotation_auto_resume {
            return;
        }
        active.annotation_auto_resume = false;
        if let Some(session) = active.session.as_ref()
            && session.set_auto_scroll(true).is_ok()
        {
            active.auto_scroll_intent = Some(active.snapshot.auto_direction);
            Arc::make_mut(&mut active.snapshot).auto_scrolling = true;
        }
    }

    pub(super) fn sync_scroll_annotation_content(&mut self, snap: &ScrollSnapshot) {
        let Some(active) = self.scroll.as_mut() else {
            return;
        };
        Self::sync_scroll_annotation_shapes(
            &mut active.annotations,
            &mut active.annotation_content_shift,
            &mut active.annotation_reset_pending,
            active.scale,
            snap.content_shift,
        );
    }

    pub(super) fn sync_scroll_annotation_shapes(
        annotations: &mut Layer,
        content_shift: &mut u32,
        reset_pending: &mut bool,
        scale: f32,
        shift: u32,
    ) {
        if *reset_pending {
            if shift == 0 {
                *reset_pending = false;
                *content_shift = 0;
            }
            return;
        }
        let delta = i64::from(shift) - i64::from(*content_shift);
        if delta != 0 {
            let scale = if scale.is_finite() && scale > 0.1 {
                scale
            } else {
                1.0
            };
            annotations.translate(0.0, delta as f32 / scale);
            *content_shift = shift;
        }
    }

}
