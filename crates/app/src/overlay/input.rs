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
        let mapped_pos = self
            .session
            .read(cx)
            .map_point_to_selection_frame(frame_ix, event.position);
        if self.session.read(cx).annotations().is_drawing_multi_arrow() {
            self.hover_handle = None;
            self.session.update(cx, |session, cx| {
                session.click_multi_arrow(
                    mapped_pos,
                    event.click_count >= 2,
                    event.modifiers.shift,
                    cx,
                );
            });
            return;
        }
        let picking = !self.session.read(cx).multi_selection()
            && self.session.read(cx).committed_selection().is_some_and(|selection| {
                self.session
                    .read(cx)
                    .selection_bounds_in_frame(selection, frame_ix)
                    .is_some()
            });
        if picking {
            let picked = self.session.update(cx, |session, cx| {
                session.pick_annotation_at(mapped_pos, event.click_count >= 2, cx)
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
            .and_then(|selection| {
                self.session
                    .read(cx)
                    .selection_bounds_in_frame(selection, frame_ix)
            })
            .and_then(|bounds| ResizeHandle::at(bounds, event.position));
        if let Some(handle) = handle {
            self.ocr.clear();
            self.hover_handle = Some(handle);
            self.session.update(cx, |session, cx| {
                session.begin_resize(frame_ix, handle, cx);
            });
            return;
        }
        self.hover_handle = None;
        if self.inline_ocr_mouse_down(event.position, event.modifiers, cx) {
            return;
        }
        let inside_selection = self.session.update(cx, |session, cx| {
            session.activate_selection_at(frame_ix, event.position, cx)
        });
        if inside_selection {
            if event.click_count >= 2 {
                self.request(SessionCommand::Copy, cx);
                return;
            }
            let mapped = self
                .session
                .read(cx)
                .map_point_to_selection_frame(frame_ix, event.position);
            self.session.update(cx, |session, cx| {
                session.begin_annotation(mapped, cx)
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
            .and_then(|selection| {
                self.session
                    .read(cx)
                    .selection_bounds_in_frame(selection, frame_ix)
            })
            .and_then(|bounds| ResizeHandle::at(bounds, position));
        let mapped = self
            .session
            .read(cx)
            .map_point_to_selection_frame(frame_ix, position);
        let over_shape = next.is_none()
            && !self.session.read(cx).multi_selection()
            && self.session.read(cx).annotation_under(mapped);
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
            self.toolbar_bounds.get().map_or(
                size(
                    px(crate::scroll_bar::SCROLL_BAR_SIZE.0),
                    px(crate::scroll_bar::SCROLL_BAR_SIZE.1),
                ),
                |bounds| bounds.size,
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
        if self.inline_ocr_mouse_move(
            event.position,
            event.pressed_button == Some(MouseButton::Left),
            cx,
        ) {
            return;
        }
        let frame_ix = self.frame_ix;
        let mapped = self
            .session
            .read(cx)
            .map_point_to_selection_frame(frame_ix, event.position);
        if event.pressed_button != Some(MouseButton::Left) {
            if self.session.read(cx).annotations().is_drawing_multi_arrow() {
                self.session.update(cx, |session, cx| {
                    session.hover_annotation(mapped, event.modifiers.shift, cx);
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
                session.drag_annotation_edit(mapped, event.modifiers.shift, cx)
            });
            return;
        }
        if self.session.read(cx).annotations().is_dragging() {
            self.session.update(cx, |session, cx| {
                session.drag_annotation(mapped, event.modifiers.shift, cx)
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
        if self.inline_ocr_mouse_up(cx) {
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
        if self.ocr.is_active() {
            self.exit_inline_ocr(cx);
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
                    if stroke.modifiers.shift {
                        controller.update(cx, |controller, cx| controller.redo_scroll_annotation(cx));
                    } else {
                        controller.update(cx, |controller, cx| controller.undo_scroll_annotation(cx));
                    }
                    cx.stop_propagation();
                } else if !typing
                    && !multi_arrow
                    && !stroke.modifiers.alt
                    && !stroke.modifiers.shift
                    && stroke.key.as_str() == "d"
                    && controller.update(cx, |controller, cx| {
                        controller.duplicate_scroll_annotation(cx)
                    })
                {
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
                if !stroke.modifiers.function && !stroke.modifiers.alt {
                    if !stroke.modifiers.shift
                        && matches!(stroke.key.as_str(), "backspace" | "delete")
                    {
                        controller
                            .update(cx, |controller, cx| controller.delete_scroll_annotation(cx));
                        cx.stop_propagation();
                    } else if let Some((dx, dy)) = nudge_delta(stroke.key.as_str(), stroke.modifiers.shift)
                        && controller.update(cx, |controller, cx| {
                            controller.nudge_scroll_annotation(dx, dy, cx)
                        })
                    {
                        cx.stop_propagation();
                    }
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
                    if stroke.modifiers.shift {
                        controller.update(cx, |controller, cx| {
                            controller.newline_scroll_annotation(cx)
                        });
                    } else {
                        controller.update(cx, |controller, cx| {
                            controller.commit_scroll_annotation(cx)
                        });
                    }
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
        if self.inline_ocr_key_down(event, cx) {
            cx.stop_propagation();
            return;
        }
        let stroke = &event.keystroke;
        let plain = !stroke.modifiers.control
            && !stroke.modifiers.platform
            && !stroke.modifiers.function
            && !stroke.modifiers.alt
            && !stroke.modifiers.shift;
        if !self.typing(cx) {
            if (stroke.modifiers.control || stroke.modifiers.platform)
                && !stroke.modifiers.alt
                && !stroke.modifiers.shift
                && stroke.key.as_str() == "d"
                && !self.session.read(cx).annotations().is_drawing_multi_arrow()
                && self
                    .session
                    .update(cx, |session, cx| session.duplicate_selected_annotation(cx))
            {
                cx.stop_propagation();
                return;
            }
            if plain
                && matches!(stroke.key.as_str(), "backspace" | "delete")
                && self.session.read(cx).annotations().is_drawing_multi_arrow()
            {
                self.session
                    .update(cx, |session, cx| session.annotation_backspace(cx));
                cx.stop_propagation();
                return;
            }
            if !stroke.modifiers.control
                && !stroke.modifiers.platform
                && !stroke.modifiers.function
                && !stroke.modifiers.alt
                && !self.session.read(cx).annotations().is_drawing_multi_arrow()
                && let Some((dx, dy)) = nudge_delta(stroke.key.as_str(), stroke.modifiers.shift)
                && self.session.update(cx, |session, cx| {
                    session.nudge_selected_annotation(dx, dy, cx)
                })
            {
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
            "enter" if stroke.modifiers.shift => {
                self.session
                    .update(cx, |session, cx| session.annotation_newline(cx));
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

}

fn nudge_delta(key: &str, shift: bool) -> Option<(f32, f32)> {
    let step = if shift { 10.0 } else { 1.0 };
    match key {
        "left" => Some((-step, 0.0)),
        "right" => Some((step, 0.0)),
        "up" => Some((0.0, -step)),
        "down" => Some((0.0, step)),
        _ => None,
    }
}

