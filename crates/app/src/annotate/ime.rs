//! Text draft and IME composition methods on `Layer`.

use std::ops::Range;

use super::shape::{Shape, Style};
use super::Layer;

impl Layer {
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
                Some(Shape::Arrow { bends, .. } | Shape::Line { bends, .. }) => {
                    bends.pop().is_none()
                }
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
