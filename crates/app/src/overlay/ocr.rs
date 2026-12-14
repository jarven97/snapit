//! In-place visual OCR interaction directly inside the active capture
//! selection rectangle (`OverlayView`):
//! - Top-to-bottom luminous scan sweep over the selection while OCR runs
//!   (no top progress bar).
//! - Selectable `TextBlock` overlays (click / Cmd|Ctrl-click / Shift-click /
//!   drag marquee) + `Cmd|Ctrl+C` copy + `Cmd|Ctrl+A` select all + compact
//!   floating OCR action bar.

use gpui_kit::component::{
    Disableable as _, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    AnyElement, Bounds, ClipboardItem, Context, Div, IntoElement as _, KeyDownEvent, Modifiers,
    ParentElement as _, Pixels, Point, Styled as _, Task, WeakEntity, div,
    prelude::FluentBuilder as _,
};

use crate::capture_toolbar;
use crate::controller::InlineOcrResult;
use crate::ocr_view::inline::{SCAN_TICK, render_inline_ocr_layer};

use super::OverlayView;

impl OverlayView {
    /// Start in-place OCR directly over the current selection using a task
    /// already spawned by `Controller` (avoids re-entering `Controller`).
    pub fn start_inline_ocr(
        &mut self,
        img_w: u32,
        img_h: u32,
        ocr_task: Task<InlineOcrResult>,
        cx: &mut Context<Self>,
    ) {
        self.style_open = false;
        self.hover_handle = None;
        self.hover_shape = false;
        self.session
            .update(cx, |session, _| session.finish_annotations());

        let generation = self.ocr.start();
        let scan_task = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(SCAN_TICK).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.ocr.needs_animation_tick() && this.ocr.generation() == generation {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });
        self.ocr.set_scan_task(scan_task);
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let result = ocr_task.await;
            this.update(cx, |this, cx| {
                let empty = matches!(&result, Ok((blocks, text, _)) if blocks.is_empty() && text.is_empty());
                let err_msg = result.as_ref().err().cloned();
                if this.ocr.finish(generation, img_w, img_h, result) {
                    if let Some(err) = err_msg {
                        this.show_toast(format!("{}: {err}", t!("ocr.failed")), cx);
                    } else if empty {
                        this.show_toast(t!("ocr.empty").to_string(), cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn exit_inline_ocr(&mut self, cx: &mut Context<Self>) {
        if self.ocr.is_active() {
            self.ocr.clear();
            cx.notify();
        }
    }

    pub(super) fn copy_inline_ocr_text(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.ocr.copy_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast(t!("ocr.copied").to_string(), cx);
        true
    }

    fn committed_bounds_in_frame(&self, cx: &gpui_kit::App) -> Option<Bounds<Pixels>> {
        let session = self.session.read(cx);
        let selection = session.committed_selection()?;
        session.selection_bounds_in_frame(selection, self.frame_ix)
    }

    pub(super) fn inline_ocr_mouse_down(
        &mut self,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ocr.is_active() {
            return false;
        }
        let Some(bounds) = self.committed_bounds_in_frame(cx) else {
            return false;
        };
        if !bounds.contains(&position) {
            return false;
        }
        let lx = (position.x - bounds.origin.x).as_f32();
        let ly = (position.y - bounds.origin.y).as_f32();
        let additive = if cfg!(target_os = "macos") {
            modifiers.platform
        } else {
            modifiers.control
        };
        if self.ocr.pointer_down(
            lx,
            ly,
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
            additive,
            modifiers.shift,
        ) {
            cx.notify();
        }
        true
    }

    pub(super) fn inline_ocr_mouse_move(
        &mut self,
        position: Point<Pixels>,
        pressed: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ocr.is_active() {
            return false;
        }
        let Some(bounds) = self.committed_bounds_in_frame(cx) else {
            return false;
        };
        if !pressed && !bounds.contains(&position) && !self.ocr.is_dragging_marquee() {
            return false;
        }
        let lx = (position.x - bounds.origin.x).as_f32();
        let ly = (position.y - bounds.origin.y).as_f32();
        if self.ocr.pointer_move(
            lx,
            ly,
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
            pressed,
        ) {
            cx.notify();
        }
        self.ocr.is_dragging_marquee() || bounds.contains(&position)
    }

    pub(super) fn inline_ocr_mouse_up(&mut self, cx: &mut Context<Self>) -> bool {
        if self.ocr.pointer_up() {
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn inline_ocr_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.ocr.is_active() {
            return false;
        }
        let stroke = &event.keystroke;
        let primary = if cfg!(target_os = "macos") {
            stroke.modifiers.platform
        } else {
            stroke.modifiers.control
        };
        if primary && !stroke.modifiers.alt && !stroke.modifiers.shift && stroke.key.as_str() == "a"
        {
            if self.ocr.select_all() {
                cx.notify();
            }
            return true;
        }
        false
    }

    pub(super) fn render_inline_ocr_overlay(
        &self,
        bounds: Bounds<Pixels>,
        theme: &Theme,
    ) -> Option<Div> {
        let layer = render_inline_ocr_layer(
            &self.ocr,
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
            theme,
        )?;
        Some(
            div()
                .absolute()
                .left(bounds.origin.x)
                .top(bounds.origin.y)
                .w(bounds.size.width)
                .h(bounds.size.height)
                .overflow_hidden()
                .child(layer),
        )
    }

    /// Render the inline OCR secondary-row content (placed inside the
    /// annotation style bar slot below the main selection toolbar).
    pub(super) fn render_inline_ocr_bar_content(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = self.ocr.block_count();
        let selected = self.ocr.selected_count();
        let has_text = self.ocr.has_text();

        let status_label = if self.ocr.is_failed() {
            t!("ocr.failed").to_string()
        } else if total == 0 {
            t!("ocr.empty").to_string()
        } else if selected > 0 {
            t!("ocr.blocks_selected", selected = selected, total = total).to_string()
        } else {
            t!("ocr.blocks_count", count = total).to_string()
        };

        let copy_label = if selected > 0 {
            t!("ocr.copy_selected", count = selected).to_string()
        } else {
            t!("ocr.copy_all").to_string()
        };

        h_flex()
            .h_full()
            .items_center()
            .px_2()
            .gap_1p5()
            .child(
                div()
                    .text_xs()
                    .px_1()
                    .text_color(if self.ocr.is_failed() {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(status_label),
            )
            .child(capture_toolbar::toolbar_divider(theme))
            .when(has_text, |this| {
                this.child(
                    Button::new("overlay-ocr-copy")
                        .primary()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label(copy_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.copy_inline_ocr_text(cx);
                        })),
                )
            })
            .when(total > 0, |this| {
                this.child(
                    Button::new("overlay-ocr-select-all")
                        .ghost()
                        .xsmall()
                        .label(t!("ocr.select_all").to_string())
                        .disabled(selected == total)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.ocr.select_all() {
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                Button::new("overlay-ocr-exit")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(t!("ocr.exit").to_string())
                    .accessibility_label(t!("ocr.exit").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.exit_inline_ocr(cx);
                    })),
            )
            .into_any_element()
    }
}
