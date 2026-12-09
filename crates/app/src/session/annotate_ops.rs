//! Annotation picking, editing, drawing, and IME text delegation on `CaptureSession`.

use std::ops::Range;

use gpui_kit::{Bounds, Context, Pixels, Point};

use crate::annotate::{self, Layer, Tool};

use super::CaptureSession;

/// What a pointer press inside the captured region landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationPick {
    /// Empty space: the pick was cleared.
    None,
    /// A shape was picked and is now being dragged.
    Shape,
    /// A resize handle of the picked shape is being dragged.
    Handle,
    /// A text annotation was reopened for editing.
    Text,
}

impl CaptureSession {
    pub fn annotations(&self) -> &Layer {
        &self.annotations
    }

    pub fn set_annotation_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.annotations.set_tool(tool);
        cx.notify();
    }

    /// Clear the picked annotation, so a tool button's style panel edits that
    /// tool's defaults rather than the shape that was drawn or picked last.
    pub fn deselect_annotation(&mut self, cx: &mut Context<Self>) {
        if self.annotations.deselect() {
            cx.notify();
        }
    }

    pub fn set_annotation_color(&mut self, color: u32, cx: &mut Context<Self>) {
        self.annotations.set_color(color);
        cx.notify();
    }

    pub fn set_annotation_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.annotations.set_size(size);
        cx.notify();
    }

    pub fn set_annotation_rect_style(
        &mut self,
        rect_style: annotate::RectStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_rect_style(rect_style);
        cx.notify();
    }

    pub fn set_annotation_arrow_style(
        &mut self,
        arrow_style: annotate::ArrowStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_arrow_style(arrow_style);
        cx.notify();
    }

    pub fn set_annotation_line_style(
        &mut self,
        line_style: annotate::LineStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_line_style(line_style);
        cx.notify();
    }

    pub fn set_annotation_pen_style(
        &mut self,
        pen_style: annotate::PenStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_pen_style(pen_style);
        cx.notify();
    }

    pub fn set_annotation_mosaic_style(
        &mut self,
        mosaic_style: annotate::MosaicStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_mosaic_style(mosaic_style);
        cx.notify();
    }

    pub fn set_annotation_text_style(
        &mut self,
        text_style: annotate::TextStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_text_style(text_style);
        cx.notify();
    }

    pub fn set_annotation_text_font(
        &mut self,
        text_font: annotate::TextFont,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_text_font(text_font);
        cx.notify();
    }

    pub fn set_annotation_step_style(
        &mut self,
        step_style: annotate::StepStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_step_style(step_style);
        cx.notify();
    }

    pub fn reset_annotation_step_counter(&mut self, cx: &mut Context<Self>) {
        self.annotations.reset_step_counter();
        cx.notify();
    }

    pub fn set_annotation_spotlight_style(
        &mut self,
        spotlight_style: annotate::SpotlightStyle,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_spotlight_style(spotlight_style);
        cx.notify();
    }

    pub fn set_annotation_arrow_path(
        &mut self,
        arrow_path: annotate::ArrowPath,
        cx: &mut Context<Self>,
    ) {
        self.annotations.set_arrow_path(arrow_path);
        cx.notify();
    }

    pub fn hover_annotation(
        &mut self,
        position: Point<Pixels>,
        constrain: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(selection) = self.committed_selection() else {
            return false;
        };
        let local = local_point(selection.bounds(), position);
        if self
            .annotations
            .pointer_hover_constrained(local[0], local[1], constrain)
        {
            cx.notify();
            return true;
        }
        false
    }

    pub fn click_multi_arrow(
        &mut self,
        position: Point<Pixels>,
        double_click: bool,
        constrain: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(selection) = self.committed_selection() else {
            return false;
        };
        let local = local_point(selection.bounds(), position);
        if self
            .annotations
            .click_multi_arrow_constrained(local[0], local[1], double_click, constrain)
        {
            cx.notify();
            return true;
        }
        false
    }

    /// Only the remembered defaults are durable. A picked shape's style lives
    /// with this capture and is baked into the exported image: restyling a
    /// selection never touches `config()`, so this is safe even while a shape
    /// is selected. The overlay debounces this while a control is dragged.
    pub fn persist_annotation_defaults(&self, cx: &mut Context<Self>) {
        let defaults = self.annotations.config().clone();
        crate::settings::AppSettings::update(cx, |config| {
            config.annotations.apply_style_defaults(&defaults);
        });
    }

    /// Pick an annotation, grab one of its handles, or reopen a text
    /// annotation for editing. Picking is independent of the armed tool: any
    /// press inside the region tries this before drawing. Finishes any
    /// in-progress text draft first, and a picked shape starts moving right
    /// away, so press-and-drag works in one gesture.
    pub fn pick_annotation_at(
        &mut self,
        position: Point<Pixels>,
        double_click: bool,
        cx: &mut Context<Self>,
    ) -> AnnotationPick {
        let Some(bounds) = self
            .committed_selection()
            .map(|selection| selection.bounds())
        else {
            return AnnotationPick::None;
        };
        let local = local_point(bounds, position);
        let pick = if double_click && self.annotations.remove_bend_at(local[0], local[1]) {
            AnnotationPick::Handle
        } else if double_click && self.annotations.begin_text_edit(local[0], local[1]) {
            AnnotationPick::Text
        } else {
            match self.annotations.begin_edit(local[0], local[1]) {
                annotate::EditStart::Handle => AnnotationPick::Handle,
                annotate::EditStart::Shape => AnnotationPick::Shape,
                annotate::EditStart::None => AnnotationPick::None,
            }
        };
        cx.notify();
        pick
    }

    /// Whether an annotation sits under `position`. Read-only: used for the
    /// idle cursor, which turns into a hand over anything that can be grabbed.
    pub fn annotation_under(&self, position: Point<Pixels>) -> bool {
        let Some(bounds) = self
            .committed_selection()
            .map(|selection| selection.bounds())
        else {
            return false;
        };
        let local = local_point(bounds, position);
        self.annotations.hits_at(local[0], local[1])
    }

    /// Follow the pointer while a picked shape is being moved or resized.
    pub fn drag_annotation_edit(
        &mut self,
        position: Point<Pixels>,
        constrain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self
            .committed_selection()
            .map(|selection| selection.bounds())
        else {
            return;
        };
        let local = local_point(bounds, position);
        let viewport = [bounds.size.width.as_f32(), bounds.size.height.as_f32()];
        // A pointer pinned against the edge of the region moves nothing, and
        // the canvas is expensive to repaint, so only ask when it changed.
        if self
            .annotations
            .drag_edit_constrained(local[0], local[1], viewport, constrain)
        {
            cx.notify();
        }
    }

    pub fn end_annotation_edit(&mut self, cx: &mut Context<Self>) {
        if self.annotations.end_edit() {
            cx.notify();
        }
    }

    pub fn delete_selected_annotation(&mut self, cx: &mut Context<Self>) {
        if self.annotations.delete_selected() {
            cx.notify();
        }
    }

    pub fn nudge_selected_annotation(
        &mut self,
        dx: f32,
        dy: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(bounds) = self
            .committed_selection()
            .map(|selection| selection.bounds())
        else {
            return false;
        };
        let viewport = [bounds.size.width.as_f32(), bounds.size.height.as_f32()];
        if self.annotations.nudge_selected(dx, dy, viewport) {
            cx.notify();
            return true;
        }
        false
    }

    pub fn duplicate_selected_annotation(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(bounds) = self
            .committed_selection()
            .map(|selection| selection.bounds())
        else {
            return false;
        };
        let viewport = [bounds.size.width.as_f32(), bounds.size.height.as_f32()];
        if self.annotations.duplicate_selected(viewport) {
            cx.notify();
            return true;
        }
        false
    }

    /// Press inside a committed region with a drawing tool: start a new shape.
    /// Picking an existing annotation happens first (see `pick_annotation_at`),
    /// so this only ever sees empty canvas.
    pub fn begin_annotation(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.multi_selection() {
            return;
        }
        let Some(selection) = self.committed_selection() else {
            return;
        };
        let local = local_point(selection.bounds(), position);
        self.annotations.pointer_down(local[0], local[1]);
        cx.notify();
    }

    pub fn drag_annotation(
        &mut self,
        position: Point<Pixels>,
        constrain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(selection) = self.committed_selection() else {
            return;
        };
        if !self.annotations.is_dragging() {
            return;
        }
        let local = local_point(selection.bounds(), position);
        self.annotations
            .pointer_move_constrained(local[0], local[1], constrain);
        cx.notify();
    }

    pub fn end_annotation(&mut self, cx: &mut Context<Self>) {
        if !self.annotations.is_dragging() && !self.annotations.is_typing() {
            return;
        }
        self.annotations.pointer_up();
        cx.notify();
    }

    pub fn annotation_backspace(&mut self, cx: &mut Context<Self>) {
        self.annotations.backspace();
        cx.notify();
    }

    pub fn annotation_newline(&mut self, cx: &mut Context<Self>) {
        self.annotations.insert_newline();
        cx.notify();
    }

    pub fn annotation_replace_text(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        self.annotations.replace_text(range, text);
        cx.notify();
    }

    pub fn annotation_replace_and_mark_text(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        self.annotations.replace_and_mark_text(range, text);
        cx.notify();
    }

    pub fn annotation_unmark_text(&mut self, cx: &mut Context<Self>) {
        self.annotations.unmark_text();
        cx.notify();
    }

    pub fn undo_annotations(&mut self, cx: &mut Context<Self>) {
        self.annotations.undo();
        cx.notify();
    }

    pub fn redo_annotations(&mut self, cx: &mut Context<Self>) {
        if self.annotations.can_redo() {
            self.annotations.redo();
            cx.notify();
        }
    }

    pub fn clear_annotations(&mut self, cx: &mut Context<Self>) {
        self.annotations.clear();
        cx.notify();
    }

    pub fn finish_annotations(&mut self) {
        self.annotations.commit();
    }

    pub fn cancel_annotation_draft(&mut self, cx: &mut Context<Self>) {
        self.annotations.cancel_draft();
        cx.notify();
    }

}

fn local_point(bounds: Bounds<Pixels>, position: Point<Pixels>) -> [f32; 2] {
    [
        (position.x - bounds.origin.x)
            .as_f32()
            .clamp(0.0, bounds.size.width.as_f32()),
        (position.y - bounds.origin.y)
            .as_f32()
            .clamp(0.0, bounds.size.height.as_f32()),
    ]
}

