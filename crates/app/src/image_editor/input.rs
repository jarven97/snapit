//! Viewport zoom/pan, crop handle dragging, annotation pointer/keyboard input, and IME.

use std::ops::Range;

use gpui_kit::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollEvent, UTF16Selection, Window,
    px,
};

use crate::annotate;

use super::geometry::{
    CropDrag, CropHandle, PanDrag, apply_crop_drag, clamp_scroll_offset, editor_content_size,
    pinch_zoom, wheel_zoom, zoomed_scroll_offset,
};
use super::{ImageEditorView, MAX_ZOOM, MIN_ZOOM};

impl ImageEditorView {
    pub(super) fn logical_size(&self) -> (f32, f32) {
        let (img_w, img_h) = self.image.dimensions();
        (img_w as f32 / self.scale, img_h as f32 / self.scale)
    }

    pub(super) fn apply_zoom_at(
        &mut self,
        next_zoom: f32,
        anchor: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let next_zoom = next_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if !next_zoom.is_finite() || (next_zoom - self.zoom).abs() <= f32::EPSILON {
            return;
        }
        let viewport = self.scroll_handle.bounds();
        if viewport.size.width > px(0.) && viewport.size.height > px(0.) {
            let anchor = anchor.unwrap_or_else(|| viewport.center());
            let next_offset = zoomed_scroll_offset(
                self.scroll_handle.offset(),
                viewport,
                anchor,
                self.logical_size(),
                self.zoom,
                next_zoom,
            );
            self.scroll_handle.set_offset(next_offset);
        }
        self.zoom = next_zoom;
        self.requested_tile_range.set(None);
        cx.notify();
    }

    pub(super) fn on_viewport_pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.crop_drag.is_some()
            || self.pan_drag.is_some()
            || !event.delta.is_finite()
            || event.delta.abs() < 0.0001
        {
            return;
        }
        let next = pinch_zoom(self.zoom, event.delta);
        self.apply_zoom_at(next, Some(event.position), cx);
        cx.stop_propagation();
    }

    pub(super) fn on_viewport_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.modifiers.platform && !event.modifiers.control {
            return;
        }
        let delta_y = event.delta.pixel_delta(window.line_height()).y.as_f32();
        if delta_y.abs() < 0.01 {
            return;
        }
        let next = wheel_zoom(self.zoom, delta_y);
        self.apply_zoom_at(next, Some(event.position), cx);
        cx.stop_propagation();
    }

    pub(super) fn start_pan(
        &mut self,
        button: MouseButton,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.pan_drag = Some(PanDrag {
            button,
            start_pos: pos,
            start_offset: self.scroll_handle.offset(),
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn on_viewport_left_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        self.start_pan(MouseButton::Left, event.position, cx);
    }

    pub(super) fn on_viewport_middle_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        self.start_pan(MouseButton::Middle, event.position, cx);
    }

    pub(super) fn begin_crop_handle(
        &mut self,
        handle: CropHandle,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if self.space_panning {
            self.start_pan(event.button, event.position, cx);
            return;
        }
        let start_px = self.to_pixel_coords(event.position).unwrap_or([0, 0]);
        self.pan_mode = false;
        self.crop_mode = true;
        self.style_open = false;
        self.annotations.deselect();
        self.crop_drag = Some(CropDrag {
            handle,
            start_px,
            start_crop: self.crop,
            moved: false,
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn on_canvas_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        if self.pan_mode || self.space_panning {
            self.start_pan(MouseButton::Left, event.position, cx);
            return;
        }
        if self.inline_ocr_mouse_down(event.position, event.modifiers, cx) {
            cx.stop_propagation();
            return;
        }
        if self.crop_mode {
            if let Some(px_pt) = self.to_pixel_coords(event.position) {
                let (img_w, img_h) = self.image.dimensions();
                let handle = if self.crop.is_cropped(img_w, img_h)
                    && self
                        .crop
                        .contains(px_pt[0].max(0) as u32, px_pt[1].max(0) as u32)
                {
                    CropHandle::Move
                } else {
                    CropHandle::New
                };
                self.crop_drag = Some(CropDrag {
                    handle,
                    start_px: px_pt,
                    start_crop: self.crop,
                    moved: false,
                });
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        let Some(local) = self.to_logical(event.position) else {
            return;
        };
        if self.annotations.is_drawing_multi_arrow() {
            self.annotations.click_multi_arrow_constrained(
                local[0],
                local[1],
                event.click_count >= 2,
                event.modifiers.shift,
            );
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if event.click_count >= 2 && self.annotations.remove_bend_at(local[0], local[1]) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if event.click_count >= 2 && self.annotations.begin_text_edit(local[0], local[1]) {
            self.style_open = false;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.annotations.begin_edit(local[0], local[1]) != crate::annotate::EditStart::None {
            self.style_open = true;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        self.annotations.pointer_down(local[0], local[1]);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn on_canvas_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(drag) = self.pan_drag {
            if event.pressed_button != Some(drag.button) {
                self.pan_drag = None;
                cx.notify();
                return;
            }
            let delta = event.position - drag.start_pos;
            let (logical_w, logical_h) = self.logical_size();
            let content = editor_content_size(logical_w, logical_h, self.zoom);
            let next = clamp_scroll_offset(
                drag.start_offset + delta,
                self.scroll_handle.bounds().size,
                content,
            );
            self.scroll_handle.set_offset(next);
            cx.notify();
            return;
        }
        if self.inline_ocr_mouse_move(
            event.position,
            event.pressed_button == Some(MouseButton::Left),
            cx,
        ) {
            return;
        }
        if let Some(mut drag) = self.crop_drag {
            if event.pressed_button != Some(MouseButton::Left) {
                if !drag.moved && drag.handle == CropHandle::New {
                    self.crop = drag.start_crop;
                }
                self.crop_drag = None;
                cx.notify();
                return;
            }
            if let Some(curr_px) = self.to_pixel_coords(event.position) {
                let delta = (curr_px[0] - drag.start_px[0])
                    .abs()
                    .max((curr_px[1] - drag.start_px[1]).abs());
                if delta >= 3 {
                    drag.moved = true;
                }
                if drag.moved || !matches!(drag.handle, CropHandle::Move | CropHandle::New) {
                    let (img_w, img_h) = self.image.dimensions();
                    self.crop = apply_crop_drag(
                        drag.start_crop,
                        drag.handle,
                        drag.start_px,
                        curr_px,
                        img_w,
                        img_h,
                    );
                }
                self.crop_drag = Some(drag);
                cx.notify();
            }
            return;
        }
        let Some(local) = self.to_logical(event.position) else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            if self.annotations.is_drawing_multi_arrow()
                && self.annotations.pointer_hover_constrained(
                    local[0],
                    local[1],
                    event.modifiers.shift,
                )
            {
                cx.notify();
            }
            return;
        }
        let viewport = [
            self.image.width() as f32 / self.scale,
            self.image.height() as f32 / self.scale,
        ];
        if self.annotations.is_editing() {
            if self.annotations.drag_edit_constrained(
                local[0],
                local[1],
                viewport,
                event.modifiers.shift,
            ) {
                cx.notify();
            }
            return;
        }
        if self.annotations.is_dragging() {
            self.annotations
                .pointer_move_constrained(local[0], local[1], event.modifiers.shift);
            cx.notify();
        }
    }

    pub(super) fn on_canvas_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.pan_drag.take().is_some() {
            cx.notify();
            return;
        }
        if self.inline_ocr_mouse_up(cx) {
            return;
        }
        if let Some(drag) = self.crop_drag.take() {
            if !drag.moved && drag.handle == CropHandle::New {
                self.crop = drag.start_crop;
            }
            cx.notify();
            return;
        }
        if self.annotations.is_editing() {
            let _ = self.annotations.end_edit();
            cx.notify();
            return;
        }
        if self.annotations.is_dragging() {
            self.annotations.pointer_up();
            cx.notify();
        }
    }

    pub(super) fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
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
        if !self.annotations.is_typing() {
            if self.annotations.is_drawing_multi_arrow() && plain {
                let handled = match stroke.key.as_str() {
                    "backspace" | "delete" => {
                        self.annotations.backspace();
                        true
                    }
                    "enter" => {
                        self.annotations.commit();
                        true
                    }
                    "escape" => {
                        self.annotations.cancel_draft();
                        true
                    }
                    _ => false,
                };
                if handled {
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }
            if plain && stroke.key == "space" {
                if !self.space_panning {
                    self.space_panning = true;
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }
            if (stroke.modifiers.control || stroke.modifiers.platform)
                && !stroke.modifiers.alt
                && !stroke.modifiers.shift
                && stroke.key.as_str() == "d"
                && !self.annotations.is_drawing_multi_arrow()
            {
                let (w, h) = self.logical_size();
                if self.annotations.duplicate_selected([w, h]) {
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }
            if !stroke.modifiers.control
                && !stroke.modifiers.platform
                && !stroke.modifiers.function
                && !stroke.modifiers.alt
                && !self.annotations.is_drawing_multi_arrow()
            {
                let step = if stroke.modifiers.shift { 10.0 } else { 1.0 };
                let delta = match stroke.key.as_str() {
                    "left" => Some((-step, 0.0)),
                    "right" => Some((step, 0.0)),
                    "up" => Some((0.0, -step)),
                    "down" => Some((0.0, step)),
                    _ => None,
                };
                if let Some((dx, dy)) = delta {
                    let (w, h) = self.logical_size();
                    if self.annotations.nudge_selected(dx, dy, [w, h]) {
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                }
            }
            if plain
                && matches!(stroke.key.as_str(), "backspace" | "delete")
                && self.annotations.delete_selected()
            {
                self.style_open = false;
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        if stroke.modifiers.control || stroke.modifiers.platform || stroke.modifiers.function {
            return;
        }
        // Let printable keys and active IME composition flow to `EntityInputHandler`
        // so macOS/Windows IME candidate windows receive them.
        if self.annotations.marked_text_range().is_some() {
            return;
        }
        let handled = match stroke.key.as_str() {
            "backspace" | "delete" => {
                self.annotations.backspace();
                true
            }
            "enter" => {
                if stroke.modifiers.shift {
                    self.annotations.insert_newline();
                } else {
                    self.annotations.commit();
                }
                true
            }
            "escape" => {
                self.annotations.cancel_draft();
                true
            }
            _ => false,
        };
        if handled {
            cx.notify();
            cx.stop_propagation();
        }
    }

    pub(super) fn on_key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "space" && self.space_panning {
            self.space_panning = false;
            cx.notify();
        }
    }
}

impl EntityInputHandler for ImageEditorView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (text, range) = self.annotations.text_for_range(range_utf16)?;
        *actual_range = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.annotations.text_length_utf16()?;
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.annotations.marked_text_range()
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.annotations.unmark_text();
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
        self.annotations.replace_text(range_utf16, text);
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
        self.annotations
            .replace_and_mark_text(range_utf16, new_text);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        self.annotations.text_length_utf16()
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.annotations.is_typing()
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bounds = self.canvas_bounds.get()?;
        annotate::draft_text_bounds_for_range(
            &self.annotations,
            range_utf16,
            bounds.origin,
            self.zoom,
            window,
        )
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

