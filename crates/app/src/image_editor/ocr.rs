//! In-place visual OCR interaction inside `ImageEditorView` (the Crop & Edit
//! popup window):
//! - Runs OCR directly on the current image (or active crop rectangle) with a
//!   top-to-bottom luminous scan sweep (no top progress bar).
//! - Overlays selectable `TextBlock` boxes aligned to zoom/scroll/crop.
//! - Supports click / Cmd|Ctrl-click / Shift-click / drag-marquee selection,
//!   `Cmd|Ctrl+C` copy, `Cmd|Ctrl+A` select all, and a compact bottom-left
//!   floating OCR bar.

use gpui_kit::component::{
    Disableable as _, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Div, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, Modifiers, MouseButton, ParentElement as _, Pixels, Point, Styled as _,
    WeakEntity, div, prelude::FluentBuilder as _, px,
};

use crate::capture_toolbar;
use crate::controller::Controller;
use crate::ocr_view::inline::{SCAN_TICK, render_inline_ocr_layer};

use super::ImageEditorView;

impl ImageEditorView {
    /// Toggle in-place OCR on the active crop/image region.
    pub(super) fn toggle_inline_ocr(&mut self, cx: &mut Context<Self>) {
        if self.ocr.is_active() {
            self.exit_inline_ocr(cx);
            return;
        }
        self.crop_mode = false;
        self.pan_mode = false;
        self.style_open = false;
        self.annotations.deselect();
        self.annotations.commit();

        let captured = match self.export_captured(cx) {
            Ok(captured) => captured,
            Err(err) => {
                self.show_toast(format!("{err:#}"), cx);
                return;
            }
        };

        let (img_w, img_h) = captured.clean_sdr.dimensions();
        self.ocr_crop = Some(self.crop);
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

        let ocr_task = Controller::global(cx).update(cx, |controller, cx| {
            controller.start_inline_ocr(captured.clean_sdr, None, cx)
        });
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
        if self.ocr.is_active() || self.ocr_crop.is_some() {
            self.ocr.clear();
            self.ocr_crop = None;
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

    /// Display-coordinate rectangle `(x, y, w, h)` relative to the canvas
    /// origin for the active OCR target crop.
    fn ocr_crop_disp_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let crop = self.ocr_crop?;
        let px_to_disp = |v: u32| (v as f32 / self.scale) * self.zoom;
        let x = px_to_disp(crop.left);
        let y = px_to_disp(crop.top);
        let w = (px_to_disp(crop.right) - x).max(1.0);
        let h = (px_to_disp(crop.bottom) - y).max(1.0);
        Some((x, y, w, h))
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
        let Some(bounds) = self.canvas_bounds.get() else {
            return false;
        };
        let Some((rx, ry, rw, rh)) = self.ocr_crop_disp_rect() else {
            return false;
        };
        let lx = (position.x - bounds.origin.x).as_f32() - rx;
        let ly = (position.y - bounds.origin.y).as_f32() - ry;
        if lx < 0.0 || ly < 0.0 || lx > rw || ly > rh {
            return false;
        }
        let additive = if cfg!(target_os = "macos") {
            modifiers.platform
        } else {
            modifiers.control
        };
        if self.ocr.pointer_down(lx, ly, rw, rh, additive, modifiers.shift) {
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
        let Some(bounds) = self.canvas_bounds.get() else {
            return false;
        };
        let Some((rx, ry, rw, rh)) = self.ocr_crop_disp_rect() else {
            return false;
        };
        let lx = (position.x - bounds.origin.x).as_f32() - rx;
        let ly = (position.y - bounds.origin.y).as_f32() - ry;
        let inside = lx >= 0.0 && ly >= 0.0 && lx <= rw && ly <= rh;
        if !pressed && !inside && !self.ocr.is_dragging_marquee() {
            return false;
        }
        if self.ocr.pointer_move(lx, ly, rw, rh, pressed) {
            cx.notify();
        }
        self.ocr.is_dragging_marquee() || inside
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

    pub(super) fn render_inline_ocr_overlay(&self, theme: &Theme) -> Option<Div> {
        let (x, y, w, h) = self.ocr_crop_disp_rect()?;
        let layer = render_inline_ocr_layer(&self.ocr, w, h, theme)?;
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .overflow_hidden()
                .child(layer),
        )
    }

    pub(super) fn render_inline_ocr_bar(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.ocr.is_done() && !self.ocr.is_failed() {
            return None;
        }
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

        Some(
            div()
                .id("image-editor-inline-ocr-bar")
                .absolute()
                .top_2()
                .right_4()
                .child(
                    capture_toolbar::toolbar_card(theme)
                        .occlude()
                        .cursor_default()
                        .px_2()
                        .py_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .items_center()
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
                                        Button::new("ed-ocr-copy")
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
                                        Button::new("ed-ocr-select-all")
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
                                    Button::new("ed-ocr-exit")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .tooltip(t!("ocr.exit").to_string())
                                        .accessibility_label(t!("ocr.exit").to_string())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.exit_inline_ocr(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
