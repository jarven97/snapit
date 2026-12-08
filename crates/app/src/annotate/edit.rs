//! Selection, handle editing, style updates, undo snapshots, and IME text editing on `Layer`.

use std::{ops::Range, sync::Arc};

use snapit_store::{ArrowPath, ArrowStyle, LineStyle, MosaicStyle, PenStyle, RectStyle, TextStyle};

use super::shape::{EditStart, Handle, Handles, Shape, Style, clamp_shift, rebuild_shifted};
use super::{HISTORY_LIMIT, Layer, ShapeShift};

impl Layer {
    pub fn set_color(&mut self, color: u32) {
        if !self.active_tool().uses_color() {
            return;
        }
        let color = color & 0x00FF_FFFF;
        if self.selected.is_some() {
            if self.style().color == color {
                return;
            }
            self.push_style_undo();
            if let Some(shape) = self.selected_mut() {
                shape.style_mut().color = color;
            }
        } else {
            let key = self.tool.key();
            let mut style = self.defaults.get(key);
            style.color = color;
            self.defaults.set(key, style);
        }
    }

    pub fn set_size(&mut self, size: f32) {
        let (min, max) = self.size_range();
        let clamped = size.round().clamp(min as f32, max as f32);
        if self.selected.is_some() {
            if self.style().size == clamped {
                return;
            }
            self.push_style_undo();
            if let Some(shape) = self.selected_mut() {
                shape.style_mut().size = clamped;
            }
        } else {
            let key = self.tool.key();
            let mut style = self.defaults.get(key);
            style.size = clamped as u32;
            self.defaults.set(key, style);
        }
    }

    pub fn rect_style(&self) -> RectStyle {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Rect { rect_style, .. }) => *rect_style,
            _ => self.defaults.rect_style,
        }
    }

    pub fn set_rect_style(&mut self, rect_style: RectStyle) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Rect {
                rect_style: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == rect_style {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Rect {
                    rect_style: slot, ..
                }) = self.selected_mut()
                {
                    *slot = rect_style;
                }
            }
        } else {
            self.defaults.rect_style = rect_style;
            if let Some(Shape::Rect {
                rect_style: slot, ..
            }) = self.draft.as_mut()
            {
                *slot = rect_style;
            }
        }
    }

    pub fn arrow_style(&self) -> ArrowStyle {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Arrow { arrow_style, .. }) => *arrow_style,
            _ => self.defaults.arrow_style,
        }
    }

    pub fn set_arrow_style(&mut self, arrow_style: ArrowStyle) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Arrow {
                arrow_style: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == arrow_style {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Arrow {
                    arrow_style: slot, ..
                }) = self.selected_mut()
                {
                    *slot = arrow_style;
                }
            }
        } else {
            self.defaults.arrow_style = arrow_style;
        }
    }

    pub fn line_style(&self) -> LineStyle {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Line { line_style, .. }) => *line_style,
            _ => self.defaults.line_style,
        }
    }

    pub fn set_line_style(&mut self, line_style: LineStyle) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Line {
                line_style: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == line_style {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Line {
                    line_style: slot, ..
                }) = self.selected_mut()
                {
                    *slot = line_style;
                }
            }
        } else {
            self.defaults.line_style = line_style;
            if let Some(Shape::Line {
                line_style: slot, ..
            }) = self.draft.as_mut()
            {
                *slot = line_style;
            }
        }
    }

    pub fn pen_style(&self) -> PenStyle {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Pen { pen_style, .. }) => *pen_style,
            _ => self.defaults.pen_style,
        }
    }

    pub fn set_pen_style(&mut self, pen_style: PenStyle) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Pen {
                pen_style: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == pen_style {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Pen {
                    pen_style: slot, ..
                }) = self.selected_mut()
                {
                    *slot = pen_style;
                }
            }
        } else {
            self.defaults.pen_style = pen_style;
            if let Some(Shape::Pen {
                pen_style: slot, ..
            }) = self.draft.as_mut()
            {
                *slot = pen_style;
            }
        }
    }

    pub fn mosaic_style(&self) -> MosaicStyle {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Mosaic { mosaic_style, .. }) => *mosaic_style,
            _ => self.defaults.mosaic_style,
        }
    }

    pub fn set_mosaic_style(&mut self, mosaic_style: MosaicStyle) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Mosaic {
                mosaic_style: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == mosaic_style {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Mosaic {
                    from,
                    to,
                    points,
                    mosaic_style: slot,
                    ..
                }) = self.selected_mut()
                {
                    if mosaic_style.is_brush() && points.is_empty() {
                        points.push(*from);
                        points.push(*to);
                    } else if !mosaic_style.is_brush() && !points.is_empty() {
                        let (x, y, w, h) = super::arrow::points_aabb(points);
                        *from = [x, y];
                        *to = [x + w, y + h];
                        points.clear();
                    }
                    *slot = mosaic_style;
                }
            }
        } else {
            self.defaults.mosaic_style = mosaic_style;
            if let Some(Shape::Mosaic {
                mosaic_style: slot,
                ..
            }) = self.draft.as_mut()
            {
                *slot = mosaic_style;
            }
        }
    }

    pub fn text_style(&self) -> TextStyle {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Text { text_style, .. }) => *text_style,
            _ => self.defaults.text_style,
        }
    }

    pub fn set_text_style(&mut self, text_style: TextStyle) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Text {
                text_style: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == text_style {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Text {
                    text_style: slot, ..
                }) = self.selected_mut()
                {
                    *slot = text_style;
                }
            }
        } else {
            self.defaults.text_style = text_style;
            if let Some(Shape::Text {
                text_style: slot, ..
            }) = self.draft.as_mut()
            {
                *slot = text_style;
            }
        }
    }

    pub fn arrow_path(&self) -> ArrowPath {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Arrow { arrow_path, .. } | Shape::Line { arrow_path, .. }) => *arrow_path,
            _ => self.defaults.arrow_path,
        }
    }

    pub fn set_arrow_path(&mut self, arrow_path: ArrowPath) {
        if let Some(ix) = self.selected {
            if let Some(
                Shape::Arrow {
                    arrow_path: current,
                    ..
                }
                | Shape::Line {
                    arrow_path: current,
                    ..
                },
            ) = self.shapes.get(ix)
            {
                if *current == arrow_path {
                    return;
                }
                self.push_style_undo();
                if let Some(
                    Shape::Arrow {
                        arrow_path: slot, ..
                    }
                    | Shape::Line {
                        arrow_path: slot, ..
                    },
                ) = self.selected_mut()
                {
                    *slot = arrow_path;
                }
            }
        } else {
            self.defaults.arrow_path = arrow_path;
            if let Some(
                Shape::Arrow {
                    arrow_path: slot, ..
                }
                | Shape::Line {
                    arrow_path: slot, ..
                },
            ) = self.draft.as_mut()
            {
                *slot = arrow_path;
            }
        }
    }

    /// Double-clicking a bend waypoint handle removes that bend.
    pub fn remove_bend_at(&mut self, x: f32, y: f32) -> bool {
        let Some(ix) = self.selected else {
            return false;
        };
        let Some(Handle::Bend(bend_ix)) = self.shapes.get(ix).and_then(|s| s.handle_at(x, y)) else {
            return false;
        };
        self.snapshot();
        if let Some(Shape::Arrow { bends, .. } | Shape::Line { bends, .. }) = Arc::make_mut(&mut self.shapes).get_mut(ix)
            && bend_ix < bends.len()
        {
            bends.remove(bend_ix);
            log::debug!("annotate: removed arrow bend {bend_ix} on shape {ix}");
            return true;
        }
        self.discard_snapshot();
        false
    }

    /// One undo step per style gesture. A palette click and every tick of a
    /// slider drag arrive as separate changes; without this, undoing a restyle
    /// would walk back through the drag a pixel at a time, and the history
    /// would be full of steps that only differ in colour.
    fn push_style_undo(&mut self) {
        let Some(ix) = self.selected else {
            return;
        };
        if self.style_run == Some(ix) {
            return;
        }
        self.push_history();
        self.style_run = Some(ix);
    }

    pub fn size_range(&self) -> (u32, u32) {
        self.active_tool().size_range()
    }

    fn selected_mut(&mut self) -> Option<&mut Shape> {
        let ix = self.selected?;
        Arc::make_mut(&mut self.shapes).get_mut(ix)
    }

    /// Whether an annotation sits under the point, without changing the pick.
    pub fn hits_at(&self, x: f32, y: f32) -> bool {
        self.shapes.iter().rev().any(|shape| shape.hits(x, y))
    }

    /// Pick the topmost annotation under the cursor. Returns whether one was hit.
    pub fn select_at(&mut self, x: f32, y: f32) -> bool {
        let picked = self
            .shapes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, shape)| shape.hits(x, y))
            .map(|(ix, _)| ix);
        if picked != self.selected {
            // A style run's snapshot belongs to the shape it started on.
            self.style_run = None;
        }
        self.selected = picked;
        self.selected.is_some()
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(ix) = self.selected.take() else {
            return false;
        };
        if ix < self.shapes.len() {
            self.snapshot();
            Arc::make_mut(&mut self.shapes).remove(ix);
            self.editing = None;
            // A press that deleted mid-drag must not keep dragging the slot
            // this shape used to occupy, which now holds its neighbour.
            self.shift = None;
            return true;
        }
        false
    }

    /// Moves the picked annotation by `(dx, dy)` inside `viewport`. Consecutive
    /// arrow-key nudges share one undo step via `push_style_undo`.
    pub fn nudge_selected(&mut self, dx: f32, dy: f32, viewport: [f32; 2]) -> bool {
        let Some(ix) = self.selected else {
            return false;
        };
        let Some(shape) = self.shapes.get(ix) else {
            return false;
        };
        let (ex, ey, ew, eh) = shape.extents();
        let dx = clamp_shift(dx, ex, viewport[0] - ew);
        let dy = clamp_shift(dy, ey, viewport[1] - eh);
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        self.push_style_undo();
        if let Some(shape) = self.selected_mut() {
            shape.shift(dx, dy);
            return true;
        }
        false
    }

    /// Clones the picked annotation with a small offset inside `viewport` and
    /// selects the copy. Step badges advance to the next number automatically.
    pub fn duplicate_selected(&mut self, viewport: [f32; 2]) -> bool {
        let Some(ix) = self.selected else {
            return false;
        };
        let Some(mut copy) = self.shapes.get(ix).cloned() else {
            return false;
        };
        if let Shape::Step { number, .. } = &mut copy {
            *number = self.next_step();
        }
        let (ex, ey, ew, eh) = copy.extents();
        let offset = 14.0;
        let dx = clamp_shift(offset, ex, viewport[0] - ew);
        let dy = clamp_shift(offset, ey, viewport[1] - eh);
        let (dx, dy) = if dx == 0.0 && dy == 0.0 {
            (
                clamp_shift(-offset, ex, viewport[0] - ew),
                clamp_shift(-offset, ey, viewport[1] - eh),
            )
        } else {
            (dx, dy)
        };
        copy.shift(dx, dy);
        self.snapshot();
        Arc::make_mut(&mut self.shapes).push(copy);
        self.selected = Some(self.shapes.len() - 1);
        true
    }

    /// Remember the current shapes so the next mutation can be undone.
    pub(super) fn snapshot(&mut self) {
        self.push_history();
        // Anything else ends a style run: the next style edit is a new step.
        self.style_run = None;
    }

    pub(super) fn push_history(&mut self) {
        self.redo_stack.clear();
        if self.history.len() >= HISTORY_LIMIT {
            self.history.remove(0);
        }
        self.history.push(Arc::clone(&self.shapes));
    }

    pub(super) fn discard_snapshot(&mut self) {
        self.history.pop();
    }

    pub fn is_editing(&self) -> bool {
        self.shift.is_some()
    }

    /// Handles drawn on the picked shape (live preview only).
    pub fn selected_handles(&self) -> Handles {
        self.selected
            .and_then(|ix| self.shapes.get(ix))
            .map(Shape::handles)
            .unwrap_or_else(Handles::new)
    }

    /// Start moving the picked shape, or the shape under the pointer. Handles
    /// take priority so a corner can be grabbed without reselecting.
    pub fn begin_edit(&mut self, x: f32, y: f32) -> EditStart {
        // A lost mouse-up would otherwise leave a stale drag behind.
        self.end_edit();
        self.commit();
        // A handle of the picked shape wins: its corner sticks out past the
        // shape and is often the only thing under the pointer.
        if let Some(ix) = self.selected
            && let Some(handle) = self.shapes.get(ix).and_then(|shape| shape.handle_at(x, y))
        {
            let original = self.shapes[ix].clone();
            self.snapshot();
            self.shift = Some(ShapeShift {
                index: ix,
                handle: Some(handle),
                origin: [x, y],
                original,
                applied: [0.0, 0.0],
                moved: false,
            });
            return EditStart::Handle;
        }
        // Otherwise take the topmost shape under the pointer, which is the one
        // the user sees. Preferring the picked shape here meant an overlap
        // dragged whichever was selected, even when another sat on top of it.
        if !self.select_at(x, y) {
            return EditStart::None;
        }
        let ix = self.selected.expect("select_at just set the pick");
        let original = self.shapes[ix].clone();
        self.snapshot();
        self.shift = Some(ShapeShift {
            index: ix,
            handle: None,
            origin: [x, y],
            original,
            applied: [0.0, 0.0],
            moved: false,
        });
        EditStart::Shape
    }

    /// Follow the pointer. `viewport` is the captured region in the same
    /// local coordinates, so a shape can never be dragged out of the image.
    /// Returns whether the shape actually moved: a pointer clamped against the
    /// edge must not repaint the canvas for nothing.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn drag_edit(&mut self, x: f32, y: f32, viewport: [f32; 2]) -> bool {
        self.drag_edit_constrained(x, y, viewport, false)
    }

    pub fn drag_edit_constrained(
        &mut self,
        x: f32,
        y: f32,
        viewport: [f32; 2],
        constrain: bool,
    ) -> bool {
        let Some(shift) = self.shift.as_mut() else {
            return false;
        };
        let index = shift.index;
        if index >= self.shapes.len() {
            return false;
        }
        match shift.handle {
            Some(handle) => {
                let x = x.clamp(0.0, viewport[0]);
                let y = y.clamp(0.0, viewport[1]);
                let mut shape = shift.original.clone();
                shape.drag_handle(handle, x, y, constrain);
                Arc::make_mut(&mut self.shapes)[index] = shape;
                shift.moved = true;
                true
            }
            None => {
                let (ex, ey, ew, eh) = shift.original.extents();
                let dx = clamp_shift(x - shift.origin[0], ex, viewport[0] - ew);
                let dy = clamp_shift(y - shift.origin[1], ey, viewport[1] - eh);
                // The clamp pins the shape at the edge: past that point every
                // pointer move yields the offset already applied.
                if dx == shift.applied[0] && dy == shift.applied[1] {
                    return false;
                }
                shift.applied = [dx, dy];
                rebuild_shifted(
                    &mut Arc::make_mut(&mut self.shapes)[index],
                    &shift.original,
                    dx,
                    dy,
                );
                shift.moved = true;
                true
            }
        }
    }

    pub fn end_edit(&mut self) -> bool {
        let Some(shift) = self.shift.take() else {
            return false;
        };
        if !shift.moved {
            // A plain click on the picked shape must not add a history entry.
            self.discard_snapshot();
        }
        shift.moved
    }

    /// Double-clicking a text annotation reopens it in place. The original
    /// stays in `shapes` (hidden while typing) so cancelling restores it.
    pub fn begin_text_edit(&mut self, x: f32, y: f32) -> bool {
        if self.typing {
            // The first click of a double click may already have opened an
            // empty draft on top of the text the user wants to edit.
            let empty = matches!(
                self.draft,
                Some(Shape::Text { ref text, .. }) if text.is_empty()
            );
            if !empty {
                return false;
            }
            self.cancel_draft();
        }
        self.end_edit();
        self.commit();
        let Some(ix) = self
            .shapes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, shape)| shape.hits(x, y))
            .map(|(ix, _)| ix)
        else {
            return false;
        };
        if !matches!(self.shapes[ix], Shape::Text { .. }) {
            return false;
        }
        self.snapshot();
        self.draft = Some(self.shapes[ix].clone());
        self.editing = Some(ix);
        self.selected = None;
        self.shift = None;
        self.typing = true;
        self.marked = None;
        true
    }


    #[cfg(test)]
    pub fn insert_text(&mut self, text: &str) {
        if !self.typing {
            return;
        }
        if let Some(Shape::Text { text: buffer, .. }) = self.draft.as_mut() {
            buffer.push_str(text);
            self.marked = None;
        }
    }

    pub fn insert_newline(&mut self) {
        if !self.typing {
            return;
        }
        if let Some(Shape::Text { text: buffer, .. }) = self.draft.as_mut() {
            buffer.push('\n');
            self.marked = None;
        }
    }

    pub fn backspace(&mut self) {
        if self.multi_arrow {
            let empty = match self.draft.as_mut() {
                Some(Shape::Arrow { bends, .. } | Shape::Line { bends, .. }) => bends.pop().is_none(),
                _ => true,
            };
            if empty {
                self.cancel_draft();
            }
            return;
        }
        if !self.typing {
            return;
        }
        if let Some(Shape::Text { text, .. }) = self.draft.as_mut() {
            text.pop();
            self.marked = None;
        }
    }

    /// 正在输入的文本草稿。
    pub fn draft_text(&self) -> Option<&str> {
        if !self.typing {
            return None;
        }
        match self.draft.as_ref()? {
            Shape::Text { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Style snapshot of the in-progress draft, for the IME caret.
    pub fn draft_style(&self) -> Option<Style> {
        self.draft.as_ref().map(Shape::style)
    }

    /// 正在输入的文本草稿的插入点，选区局部坐标。
    pub fn draft_origin(&self) -> Option<[f32; 2]> {
        if !self.typing {
            return None;
        }
        match self.draft.as_ref()? {
            Shape::Text { at, .. } => Some(*at),
            _ => None,
        }
    }

    pub fn text_length_utf16(&self) -> Option<usize> {
        Some(self.draft_text()?.encode_utf16().count())
    }

    /// 取 UTF-16 范围的文本，并返回按字符边界调整后的范围。
    pub fn text_for_range(&self, range: Range<usize>) -> Option<(String, Range<usize>)> {
        let text = self.draft_text()?;
        let range = utf16_range_to_byte(text, range);
        Some((
            text[range.clone()].to_string(),
            byte_to_utf16(text, range.start)..byte_to_utf16(text, range.end),
        ))
    }

    pub fn marked_text_range(&self) -> Option<Range<usize>> {
        let text = self.draft_text()?;
        let marked = self.marked.as_ref()?;
        Some(byte_to_utf16(text, marked.start)..byte_to_utf16(text, marked.end))
    }

    pub(crate) fn marked_byte_range(&self) -> Option<Range<usize>> {
        let text = self.draft_text()?;
        let marked = self.marked.as_ref()?;
        let start = marked.start.min(text.len());
        let end = marked.end.min(text.len());
        (start < end && text.is_char_boundary(start) && text.is_char_boundary(end))
            .then_some(start..end)
    }

    /// 输入法提交或直接输入：替换 `range`（缺省为预编辑区，再缺省为末尾）。
    pub fn replace_text(&mut self, range: Option<Range<usize>>, new_text: &str) {
        self.splice_text(range, new_text, false);
    }

    /// 输入法组合中：替换预编辑区并标记新文本。
    pub fn replace_and_mark_text(&mut self, range: Option<Range<usize>>, new_text: &str) {
        self.splice_text(range, new_text, true);
    }

    pub fn unmark_text(&mut self) {
        self.marked = None;
    }

    fn splice_text(&mut self, range: Option<Range<usize>>, new_text: &str, mark: bool) {
        if !self.typing {
            return;
        }
        let marked = self.marked.clone();
        let Some(Shape::Text { text, .. }) = self.draft.as_mut() else {
            return;
        };
        let range = range
            .map(|range| utf16_range_to_byte(text, range))
            .or_else(|| marked.map(|range| range.start.min(text.len())..range.end.min(text.len())))
            .unwrap_or(text.len()..text.len());
        text.replace_range(range.clone(), new_text);
        self.marked =
            (mark && !new_text.is_empty()).then(|| range.start..range.start + new_text.len());
    }

}

fn utf16_to_byte(text: &str, offset: usize) -> usize {
    let mut used = 0;
    for (ix, ch) in text.char_indices() {
        if used >= offset {
            return ix;
        }
        used += ch.len_utf16();
    }
    text.len()
}

fn byte_to_utf16(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].encode_utf16().count()
}

pub(super) fn utf16_range_to_byte(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf16_to_byte(text, range.start);
    start..utf16_to_byte(text, range.end).max(start)
}


