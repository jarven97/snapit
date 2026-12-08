use super::toolbar::clamp_toolbar_origin_with_size;
use super::*;

impl OverlayView {
    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        self.pointer = Some(event.position);
        cx.notify();
        if self.scroll_annotation.is_some() {
            if let Some(local) = self.scroll_local(event.position, cx)
                && let Some(controller) = self.scroll_controller()
            {
                controller.update(cx, |controller, cx| {
                    controller.begin_scroll_annotation(
                        local[0],
                        local[1],
                        event.click_count >= 2,
                        event.modifiers.shift,
                        cx,
                    )
                });
            }
            return;
        }
        let frame_ix = self.frame_ix;
        if self.session.read(cx).collecting() {
            // Shift-click toggles regions instead of switching to resize or
            // annotation; a drag still adds one more rectangle.
            self.hover_handle = None;
            self.style_open = false;
            if self.session.update(cx, |session, cx| {
                session.remove_selection_at(frame_ix, event.position, cx)
            }) {
                return;
            }
            self.session.update(cx, |session, cx| {
                session.begin_selection(frame_ix, event.position, true, cx)
            });
            return;
        }
        // Picking is tool-independent: any press on an annotation selects it
        // (and starts a move or a handle drag) instead of drawing over it.
        // Picking wins over the resize band and over double-click-to-copy,
        // both of which would otherwise swallow a click near the shapes.
        if self.session.read(cx).annotations().is_drawing_multi_arrow() {
            self.hover_handle = None;
            self.session.update(cx, |session, cx| {
                session.click_multi_arrow(
                    event.position,
                    event.click_count >= 2,
                    event.modifiers.shift,
                    cx,
                );
            });
            return;
        }
        let picking = !self.session.read(cx).multi_selection()
            && self
                .session
                .read(cx)
                .committed_selection()
                .is_some_and(|selection| selection.frame_ix() == frame_ix);
        if picking {
            let picked = self.session.update(cx, |session, cx| {
                session.pick_annotation_at(event.position, event.click_count >= 2, cx)
            });
            match picked {
                AnnotationPick::Shape | AnnotationPick::Handle => {
                    self.hover_handle = None;
                    return;
                }
                // The text box and caret replace the style row while typing.
                AnnotationPick::Text => {
                    self.hover_handle = None;
                    self.style_open = false;
                    return;
                }
                AnnotationPick::None => {}
            }
        }
        let handle = self
            .session
            .read(cx)
            .committed_selection()
            .filter(|selection| selection.frame_ix() == frame_ix)
            .and_then(|selection| ResizeHandle::at(selection.bounds(), event.position));
        if let Some(handle) = handle {
            self.hover_handle = Some(handle);
            self.session.update(cx, |session, cx| {
                session.begin_resize(frame_ix, handle, cx);
            });
            return;
        }
        self.hover_handle = None;
        let inside_selection = self.session.update(cx, |session, cx| {
            session.activate_selection_at(frame_ix, event.position, cx)
        });
        if inside_selection {
            if event.click_count >= 2 {
                self.request(SessionCommand::Copy, cx);
                return;
            }
            // Annotations belong to one region; multi-region captures are
            // copied/saved/pinned as one combined image instead. Anything
            // pickable was already taken (and cleared) above, so this is a
            // press on empty canvas: draw with the armed tool.
            self.session.update(cx, |session, cx| {
                session.begin_annotation(event.position, cx)
            });
            return;
        }
        let (add, committed) = {
            let session = self.session.read(cx);
            (
                // Shift extends a collection only before anything is
                // committed; once the region is determined Shift adds nothing.
                event.modifiers.shift
                    && session.intent() == CaptureIntent::Choose
                    && session.selection().is_none(),
                session.committed_selection().is_some(),
            )
        };
        // Once a region is locked, a click outside no longer starts a new
        // selection — that used to wipe the annotations by accident.
        if committed {
            return;
        }
        // A new region gets the toolbar back at its automatic spot; a dragged
        // position only sticks for the region it was chosen for.
        self.toolbar_position = None;
        self.toolbar_bounds.set(None);
        self.style_bounds.set(None);
        self.style_open = false;
        self.session.update(cx, |session, cx| {
            session.begin_selection(frame_ix, event.position, add, cx)
        });
    }

    /// Track what the idle cursor is over: a resize handle on the region edge,
    /// or an annotation that a press would pick. Both change the cursor.
    pub(super) fn update_hover_handle(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let frame_ix = self.frame_ix;
        let next = self
            .session
            .read(cx)
            .committed_selection()
            .filter(|_| {
                let session = self.session.read(cx);
                !session.collecting() && !session.is_composed()
            })
            .filter(|selection| selection.frame_ix() == frame_ix)
            .and_then(|selection| ResizeHandle::at(selection.bounds(), position));
        let over_shape = next.is_none()
            && !self.session.read(cx).multi_selection()
            && self.session.read(cx).annotation_under(position);
        if next != self.hover_handle || over_shape != self.hover_shape {
            self.hover_handle = next;
            self.hover_shape = over_shape;
            cx.notify();
        }
    }

    pub(super) fn handle_toolbar_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut drag) = self.toolbar_drag else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.toolbar_drag = None;
            cx.notify();
            return true;
        }
        if !drag.active {
            // A press without movement stays a button click.
            let dx = (event.position.x - drag.press.x).as_f32().abs();
            let dy = (event.position.y - drag.press.y).as_f32().abs();
            if dx < 2.0 && dy < 2.0 {
                return true;
            }
            drag.active = true;
            self.style_open = false;
        }
        let bar_size = if self.scroll_annotation.is_some() {
            size(
                px(crate::scroll_bar::SCROLL_BAR_SIZE.0),
                px(crate::scroll_bar::SCROLL_BAR_SIZE.1),
            )
        } else {
            let width = self
                .toolbar_bounds
                .get()
                .map_or(px(TOOLBAR_WIDTH), |bounds| bounds.size.width);
            size(width, px(TOOLBAR_HEIGHT))
        };
        let pos = clamp_toolbar_origin_with_size(
            event.position - drag.grab,
            window.viewport_size(),
            bar_size,
        );
        self.toolbar_position = Some(pos);
        if let Some(controller) = self.scroll_controller() {
            controller.update(cx, |controller, _| {
                controller.set_scroll_bar_local_origin(pos)
            });
        }
        self.toolbar_drag = Some(drag);
        cx.notify();
        true
    }

    pub(super) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The magnifier follows every move, even while a range is being dragged.
        self.pointer = Some(event.position);
        if self.handle_toolbar_drag_move(event, window, cx) {
            return;
        }
        if self.scroll_annotation.is_some() {
            if let Some(local) = self.scroll_local(event.position, cx)
                && let Some(controller) = self.scroll_controller()
            {
                if event.pressed_button == Some(MouseButton::Left) {
                    controller.update(cx, |controller, cx| {
                        controller.move_scroll_annotation(
                            local[0],
                            local[1],
                            event.modifiers.shift,
                            cx,
                        )
                    });
                } else if controller
                    .read(cx)
                    .scroll_annotations()
                    .is_some_and(Layer::is_drawing_multi_arrow)
                {
                    controller.update(cx, |controller, cx| {
                        controller.hover_scroll_annotation(
                            local[0],
                            local[1],
                            event.modifiers.shift,
                            cx,
                        )
                    });
                }
            }
            return;
        }
        // Only the pre-selection loupe and the Shift-collect preview put the
        // pointer on screen. Once a region is locked, a move changes nothing
        // unless it enters/leaves an annotation or a drag is running, and both
        // of those notify on their own.
        if !self.selection_committed(cx) || self.session.read(cx).collecting() {
            cx.notify();
        }
        let frame_ix = self.frame_ix;
        if event.pressed_button != Some(MouseButton::Left) {
            if self.session.read(cx).annotations().is_drawing_multi_arrow() {
                self.session.update(cx, |session, cx| {
                    session.hover_annotation(event.position, event.modifiers.shift, cx);
                });
                return;
            }
            self.update_hover_handle(event.position, cx);
            self.session.update(cx, |session, cx| {
                session.set_hover(frame_ix, event.position, cx)
            });
            return;
        }
        if self.session.read(cx).is_resizing() {
            self.session.update(cx, |session, cx| {
                session.resize_to(frame_ix, event.position, cx)
            });
            return;
        }
        if self.session.read(cx).annotations().is_editing() {
            self.session.update(cx, |session, cx| {
                session.drag_annotation_edit(event.position, event.modifiers.shift, cx)
            });
            return;
        }
        if self.session.read(cx).annotations().is_dragging() {
            self.session.update(cx, |session, cx| {
                session.drag_annotation(event.position, event.modifiers.shift, cx)
            });
            return;
        }
        self.session.update(cx, |session, cx| {
            session.drag_to(frame_ix, event.position, cx)
        });
    }

    pub(super) fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pointer = Some(event.position);
        cx.notify();
        if self.toolbar_drag.take().is_some() {
            return;
        }
        if self.scroll_annotation.is_some() {
            if let Some(controller) = self.scroll_controller() {
                controller.update(cx, |controller, cx| controller.end_scroll_annotation(cx));
            }
            return;
        }
        if self.session.read(cx).is_resizing() {
            self.session
                .update(cx, |session, cx| session.end_resize(cx));
            self.update_hover_handle(event.position, cx);
            return;
        }
        if self.session.read(cx).annotations().is_editing() {
            self.session
                .update(cx, |session, cx| session.end_annotation_edit(cx));
            return;
        }
        if self.session.read(cx).annotations().is_dragging() {
            self.session
                .update(cx, |session, cx| session.end_annotation(cx));
            return;
        }
        self.session
            .update(cx, |session, cx| session.end_selection(cx));
    }

    /// The ctrl+left rewrite is a macOS thing, so only macOS reads the event
    /// and the window.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub(super) fn on_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scroll_annotation.is_some() {
            if let Some(controller) = self.scroll_controller()
                && controller
                    .read(cx)
                    .scroll_annotations()
                    .is_some_and(Layer::is_drawing_multi_arrow)
            {
                controller.update(cx, |controller, cx| {
                    controller.cancel_scroll_annotation_draft(cx)
                });
            }
            cx.stop_propagation();
            return;
        }
        #[cfg(target_os = "macos")]
        if control_key_held() && !event.modifiers.control {
            // GPUI rewrites ctrl+left down into a right down and clears the
            // event's `control` flag. When a Ctrl-based capture hotkey (e.g.
            // Ctrl+Cmd+A) is still held, the press that should start a
            // selection drag arrives here instead of `on_mouse_down`, and the
            // rewrite also forces click_count to 1. Hand it back to the left
            // press path so dragging works without releasing the hotkey.
            // A genuine right-click keeps `event.modifiers.control` when Ctrl
            // is physically down, so it still takes the cancel path below.
            self.on_mouse_down(event, window, cx);
            return;
        }
        self.hover_handle = None;
        self.style_open = false;
        if self.session.read(cx).annotations().is_drawing_multi_arrow() {
            self.session
                .update(cx, |session, cx| session.cancel_annotation_draft(cx));
            return;
        }
        if self.session.read(cx).selection().is_some() {
            self.session
                .update(cx, |session, cx| session.clear_selection(cx));
        } else {
            self.request(SessionCommand::Cancel, cx);
        }
    }

    /// macOS GPUI also rewrites ctrl+left *up* into a right up, so the regular
    /// `on_mouse_up(Left)` never closes a drag whose hotkey is still held.
    /// Nothing to rewrite anywhere else, which leaves the parameters unread.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub(super) fn on_right_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "macos")]
        if control_key_held() && !event.modifiers.control {
            self.on_mouse_up(event, window, cx);
        }
    }

    /// The wheel widens the preview step by step, ending at the whole display.
    /// It works in either direction: the first scroll picks the direction and
    /// reversing it picks the smaller element again.
    pub(super) fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.scroll_annotation.is_some() {
            cx.stop_propagation();
            let delta = event.delta.pixel_delta(window.line_height()).y.as_f32();
            if delta != 0.0
                && let Some(controller) = self.scroll_controller()
            {
                let scale = controller.read(cx).scroll_annotation_scale().unwrap_or(1.0);
                controller.update(cx, |controller, cx| {
                    controller.shift_scroll_annotation_origin(-(delta * scale) as i64, cx);
                });
            }
            return;
        }
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y,
        };
        if delta == 0.0 {
            return;
        }
        let frame_ix = self.frame_ix;
        if self
            .session
            .update(cx, |session, cx| session.cycle_hover(frame_ix, delta, cx))
        {
            cx.stop_propagation();
        }
    }

    pub(super) fn on_annotation_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll_annotation.is_some() {
            let Some(controller) = self.scroll_controller() else {
                return;
            };
            let (typing, multi_arrow) = controller
                .read(cx)
                .scroll_annotations()
                .map_or((false, false), |layer| {
                    (layer.is_typing(), layer.is_drawing_multi_arrow())
                });
            let stroke = &event.keystroke;
            if stroke.modifiers.control || stroke.modifiers.platform {
                if stroke.key.as_str() == "z" {
                    controller.update(cx, |controller, cx| controller.undo_scroll_annotation(cx));
                    cx.stop_propagation();
                }
                return;
            }
            if multi_arrow {
                let handled = match stroke.key.as_str() {
                    "backspace" | "delete" => {
                        controller.update(cx, |controller, cx| {
                            controller.backspace_scroll_annotation(cx)
                        });
                        true
                    }
                    "enter" => {
                        controller.update(cx, |controller, cx| {
                            controller.commit_scroll_annotation(cx)
                        });
                        true
                    }
                    "escape" => {
                        controller.update(cx, |controller, cx| {
                            controller.cancel_scroll_annotation_draft(cx)
                        });
                        true
                    }
                    _ => false,
                };
                if handled {
                    cx.stop_propagation();
                }
                return;
            }
            if !typing {
                if !stroke.modifiers.function
                    && !stroke.modifiers.alt
                    && !stroke.modifiers.shift
                    && matches!(stroke.key.as_str(), "backspace" | "delete")
                {
                    controller.update(cx, |controller, cx| controller.delete_scroll_annotation(cx));
                    cx.stop_propagation();
                }
                return;
            }
            // Printable characters and active IME composition must pass through
            // to `EntityInputHandler` so the system IME candidate window works.
            let composing = controller
                .read(cx)
                .scroll_annotations()
                .and_then(Layer::marked_text_range)
                .is_some();
            if composing {
                return;
            }
            let handled = match stroke.key.as_str() {
                "backspace" | "delete" => {
                    controller.update(cx, |controller, cx| {
                        controller.backspace_scroll_annotation(cx)
                    });
                    true
                }
                "enter" => {
                    controller.update(cx, |controller, cx| controller.commit_scroll_annotation(cx));
                    true
                }
                "escape" => {
                    controller.update(cx, |controller, cx| {
                        controller.cancel_scroll_annotation_draft(cx)
                    });
                    true
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
            }
            return;
        }
        let stroke = &event.keystroke;
        let plain = !stroke.modifiers.control
            && !stroke.modifiers.platform
            && !stroke.modifiers.function
            && !stroke.modifiers.alt
            && !stroke.modifiers.shift;
        if !self.typing(cx) {
            if plain
                && matches!(stroke.key.as_str(), "backspace" | "delete")
                && self.session.read(cx).annotations().is_drawing_multi_arrow()
            {
                self.session
                    .update(cx, |session, cx| session.annotation_backspace(cx));
                cx.stop_propagation();
                return;
            }
            // Delete removes the picked annotation; typing keeps backspace.
            if plain
                && matches!(stroke.key.as_str(), "backspace" | "delete")
                && self.session.read(cx).annotations().selected().is_some()
            {
                self.style_open = false;
                self.session
                    .update(cx, |session, cx| session.delete_selected_annotation(cx));
                cx.stop_propagation();
            }
            return;
        }
        if stroke.modifiers.control || stroke.modifiers.platform || stroke.modifiers.function {
            return;
        }
        // Let printable keys and active IME composition flow to `EntityInputHandler`
        // so macOS/Windows IME candidate windows receive them.
        if self
            .session
            .read(cx)
            .annotations()
            .marked_text_range()
            .is_some()
        {
            return;
        }
        let handled = match stroke.key.as_str() {
            "backspace" | "delete" => {
                self.session
                    .update(cx, |session, cx| session.annotation_backspace(cx));
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

}

/// 文字标注的输入法支持：草稿即文本缓冲，接收键位置于 `draft_origin`。
impl EntityInputHandler for OverlayView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if let Some(controller) = self.scroll_controller() {
            let (text, range) = controller
                .read(cx)
                .scroll_annotations()?
                .text_for_range(range_utf16)?;
            *actual_range = Some(range);
            return Some(text);
        }
        let (text, range) = self
            .session
            .read(cx)
            .annotations()
            .text_for_range(range_utf16)?;
        *actual_range = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if let Some(controller) = self.scroll_controller() {
            let end = controller
                .read(cx)
                .scroll_annotations()?
                .text_length_utf16()?;
            return Some(UTF16Selection {
                range: end..end,
                reversed: false,
            });
        }
        let end = self.session.read(cx).annotations().text_length_utf16()?;
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        if let Some(controller) = self.scroll_controller() {
            return controller
                .read(cx)
                .scroll_annotations()?
                .marked_text_range();
        }
        self.session.read(cx).annotations().marked_text_range()
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(controller) = self.scroll_controller() {
            controller.update(cx, |controller, cx| {
                controller.unmark_scroll_annotation_text(cx)
            });
        } else {
            self.session
                .update(cx, |session, cx| session.annotation_unmark_text(cx));
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(controller) = self.scroll_controller() {
            controller.update(cx, |controller, cx| {
                controller.replace_scroll_annotation_text(range_utf16, text, cx)
            });
        } else {
            self.session.update(cx, |session, cx| {
                session.annotation_replace_text(range_utf16, text, cx)
            });
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(controller) = self.scroll_controller() {
            controller.update(cx, |controller, cx| {
                controller.replace_and_mark_scroll_annotation_text(range_utf16, new_text, cx)
            });
        } else {
            self.session.update(cx, |session, cx| {
                session.annotation_replace_and_mark_text(range_utf16, new_text, cx)
            });
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        if let Some(controller) = self.scroll_controller() {
            return controller
                .read(cx)
                .scroll_annotations()?
                .text_length_utf16();
        }
        self.session.read(cx).annotations().text_length_utf16()
    }

    fn accepts_text_input(&self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        self.typing(cx)
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if let Some(controller) = self.scroll_controller() {
            let (origin_y, scale, _, _) = controller.read(cx).scroll_annotation_state()?;
            let annotations = controller.read(cx).scroll_annotations()?;
            let origin = point(
                element_bounds.origin.x,
                element_bounds.origin.y - px(origin_y as f32 / scale),
            );
            return annotate::draft_text_bounds_for_range(
                annotations,
                range_utf16,
                origin,
                1.0,
                window,
            );
        }
        let session = self.session.read(cx);
        annotate::draft_text_bounds_for_range(
            session.annotations(),
            range_utf16,
            element_bounds.origin,
            1.0,
            window,
        )
    }

    fn character_index_for_point(
        &mut self,
        _: gpui_kit::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

