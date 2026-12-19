//! IME `EntityInputHandler` implementation for text annotations on `OverlayView`.

use super::*;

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
