use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme, WindowExt as _};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, CursorStyle, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseExitEvent, ObjectFit, ParentElement as _, Styled as _, StyledImage as _,
    canvas, div, hsla, img, prelude::FluentBuilder as _, px, rgb,
};
use snapit_ocr::{QrCode, TextBlock};

use crate::controller::OcrState;

use super::geometry::{ViewRect, block_to_viewport, fit_image_rect};
use super::qr::{QrActionFn, confirm_open_qr_url, render_qr_hover_pill};
use super::{DragMode, OcrView, inline};

impl OcrView {
    fn render_scan_overlay(&self, fitted: ViewRect) -> AnyElement {
        let elapsed = self.scan_started.map_or(0.0, |t| t.elapsed().as_secs_f32());
        div()
            .absolute()
            .left(px(fitted.x))
            .top(px(fitted.y))
            .w(px(fitted.w))
            .h(px(fitted.h))
            .child(inline::render_scan_sweep(fitted.w, fitted.h, elapsed))
            .into_any_element()
    }

    fn render_block_overlays(
        &self,
        blocks: &[TextBlock],
        img_w: u32,
        img_h: u32,
        fitted: ViewRect,
    ) -> AnyElement {
        let mut layer = div().absolute().inset_0();
        for (idx, block) in blocks.iter().enumerate() {
            let rect = block_to_viewport(block.bounds, img_w, img_h, fitted);
            let (fill, border) = if self.selected_blocks.contains(&idx) {
                (hsla(0.59, 0.95, 0.55, 0.28), hsla(0.59, 0.95, 0.52, 0.95))
            } else if self.hovered_block == Some(idx) {
                (hsla(0.59, 0.90, 0.58, 0.16), hsla(0.59, 0.90, 0.55, 0.80))
            } else {
                (hsla(0.59, 0.85, 0.58, 0.08), hsla(0.59, 0.85, 0.55, 0.45))
            };
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(rect.x))
                    .top(px(rect.y))
                    .w(px(rect.w))
                    .h(px(rect.h))
                    .bg(fill)
                    .border_1()
                    .border_color(border)
                    .rounded(px(2.0)),
            );
        }
        if let Some(DragMode::Marquee {
            start_x,
            start_y,
            cur_x,
            cur_y,
        }) = self.drag
        {
            let m = ViewRect::from_points(start_x, start_y, cur_x, cur_y);
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(m.x))
                    .top(px(m.y))
                    .w(px(m.w))
                    .h(px(m.h))
                    .bg(hsla(0.59, 0.95, 0.58, 0.16))
                    .border_1()
                    .border_color(rgb(0x3B82F6)),
            );
        }
        layer.into_any_element()
    }

    fn render_crop_overlay(&self, fitted: ViewRect) -> AnyElement {
        let mask = hsla(0.0, 0.0, 0.0, 0.45);
        let mut layer = div().absolute().inset_0();
        if let Some(raw) = self.crop_rect {
            let c = raw.clamp_to(fitted);
            let bands = [
                (fitted.x, fitted.y, fitted.w, (c.y - fitted.y).max(0.0)),
                (
                    fitted.x,
                    c.bottom(),
                    fitted.w,
                    (fitted.bottom() - c.bottom()).max(0.0),
                ),
                (fitted.x, c.y, (c.x - fitted.x).max(0.0), c.h),
                (c.right(), c.y, (fitted.right() - c.right()).max(0.0), c.h),
            ];
            for (x, y, w, h) in bands {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .bg(mask),
                );
            }
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(c.x))
                    .top(px(c.y))
                    .w(px(c.w))
                    .h(px(c.h))
                    .border_2()
                    .border_color(rgb(0x38BDF8)),
            );
        } else {
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(fitted.x))
                    .top(px(fitted.y))
                    .w(px(fitted.w))
                    .h(px(fitted.h))
                    .bg(hsla(0.0, 0.0, 0.0, 0.20)),
            );
        }
        layer.into_any_element()
    }

    fn render_hovered_qr_pill(
        &self,
        qr_codes: &[QrCode],
        img_w: u32,
        img_h: u32,
        fitted: ViewRect,
        theme: &Theme,
    ) -> Option<AnyElement> {
        if self.crop_mode || self.drag.is_some() {
            return None;
        }
        let qr_ix = self.hovered_qr?;
        let qr = qr_codes.get(qr_ix)?;
        let on_copy: QrActionFn = Rc::new(|payload, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(payload));
            window.push_notification(t!("qr.copied").to_string(), cx);
        });
        let on_open_url: QrActionFn = Rc::new(|url, window, cx| {
            confirm_open_qr_url(url, None, window, cx);
        });
        Some(render_qr_hover_pill(
            qr,
            qr_ix,
            img_w,
            img_h,
            fitted,
            "ocr-view-qr",
            on_copy,
            on_open_url,
            theme,
        ))
    }

    pub(super) fn render_canvas(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let state = self.controller.read(cx).ocr().clone();
        let (image_opt, render_opt) = match &state {
            OcrState::Running { image, render }
            | OcrState::Done { image, render, .. }
            | OcrState::Failed { image, render, .. } => (image.clone(), render.clone()),
            OcrState::Idle => (None, None),
        };

        let (Some(image), Some(render)) = (image_opt, render_opt) else {
            return match &state {
                OcrState::Failed { error, .. } => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.danger)
                            .child(t!("ocr.failed").to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(error.clone()),
                    )
                    .into_any_element(),
                _ => div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t!("ocr.idle").to_string())
                    .into_any_element(),
            };
        };

        let bounds = self.canvas_bounds.get();
        let fitted = fit_image_rect(
            image.width(),
            image.height(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        );
        let bounds_cell = self.canvas_bounds.clone();
        let measure_layer = canvas(
            move |measured, _, _| {
                bounds_cell.set(measured);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        let overlay: Option<AnyElement> = match &state {
            OcrState::Running { .. } => Some(self.render_scan_overlay(fitted)),
            OcrState::Done { blocks, .. } => {
                if self.crop_mode {
                    Some(self.render_crop_overlay(fitted))
                } else {
                    Some(self.render_block_overlays(
                        blocks,
                        image.width(),
                        image.height(),
                        fitted,
                    ))
                }
            }
            OcrState::Failed { .. } => self.crop_mode.then(|| self.render_crop_overlay(fitted)),
            OcrState::Idle => None,
        };

        let qr_pill = match &state {
            OcrState::Done { qr_codes, .. } | OcrState::Failed { qr_codes, .. } => {
                self.render_hovered_qr_pill(qr_codes, image.width(), image.height(), fitted, theme)
            }
            _ => None,
        };

        let cursor = if self.crop_mode {
            CursorStyle::Crosshair
        } else if self.hovered_qr.is_some() {
            CursorStyle::Arrow
        } else if self.hovered_block.is_some() {
            CursorStyle::PointingHand
        } else {
            CursorStyle::Arrow
        };

        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_canvas_mouse_down))
            .on_mouse_move(cx.listener(Self::on_canvas_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_canvas_mouse_up))
            .on_mouse_exit(cx.listener(|this, _: &MouseExitEvent, _, cx| {
                let had_qr = this.hovered_qr.take().is_some();
                let had_block = this.hovered_block.take().is_some();
                if had_qr || had_block {
                    cx.notify();
                }
            }))
            .child(measure_layer)
            .child(
                div()
                    .absolute()
                    .left(px(fitted.x))
                    .top(px(fitted.y))
                    .w(px(fitted.w))
                    .h(px(fitted.h))
                    .child(img(render).size_full().object_fit(ObjectFit::Fill)),
            )
            .when_some(overlay, |el, overlay| el.child(overlay))
            .when_some(qr_pill, |el, pill| el.child(pill))
            .into_any_element()
    }
}
