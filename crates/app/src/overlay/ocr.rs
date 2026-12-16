//! In-place visual OCR interaction directly inside the active capture
//! selection rectangle (`OverlayView`):
//! - Top-to-bottom luminous scan sweep over the selection while OCR runs
//!   (no top progress bar).
//! - Selectable `TextBlock` overlays (click / Cmd|Ctrl-click / Shift-click /
//!   drag marquee) + `Cmd|Ctrl+C` copy + `Cmd|Ctrl+A` select all + compact
//!   floating OCR action bar.

use std::rc::Rc;

use gpui_kit::component::{
    Disableable as _, IconName, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    AnyElement, Bounds, ClipboardItem, Context, Div, IntoElement as _, KeyDownEvent, Modifiers,
    ParentElement as _, Pixels, Point, Styled as _, Task, WeakEntity, Window, div,
    prelude::FluentBuilder as _,
};

use crate::capture_toolbar;
use crate::controller::InlineOcrResult;
use crate::ocr_models::{self, RapidOcrRecovery};
use crate::ocr_view::geometry::ViewRect;
use crate::ocr_view::inline::{SCAN_TICK, render_inline_ocr_layer};
use crate::ocr_view::qr::{AfterOpenUrlFn, QrActionFn, confirm_open_qr_url, render_qr_hover_pill};
use crate::ocr_view::text_panel::{PanelActionFn, PanelDragFn, render_floating_ocr_text_panel};
use crate::session::SessionCommand;

use super::OverlayView;

impl OverlayView {
    /// Start in-place OCR directly over the current selection using a task
    /// already spawned by `Controller` (avoids re-entering `Controller`).
    pub fn start_inline_ocr(
        &mut self,
        img_w: u32,
        img_h: u32,
        ocr_task: Task<InlineOcrResult>,
        host_window: gpui_kit::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.style_open = false;
        self.hover_handle = None;
        self.hover_shape = false;
        self.session
            .update(cx, |session, _| session.finish_annotations());
        self.ocr_text_panel.reset();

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
            let auto_open = this
                .update(cx, |this, cx| {
                    let empty = matches!(
                        &result,
                        Ok(out) if out.blocks.is_empty() && out.text.is_empty() && out.qr_codes.is_empty()
                    );
                    let err_toast = result.as_ref().err().map(|err| match err.recovery {
                        Some(rec) => format!("{} · {}", t!("ocr.failed"), rec.hint_text()),
                        None => format!("{}: {}", t!("ocr.failed"), err.message),
                    });
                    if this.ocr.finish(generation, img_w, img_h, result) {
                        if let Some(msg) = err_toast {
                            this.show_toast(msg, cx);
                        } else if empty {
                            this.show_toast(t!("ocr.empty").to_string(), cx);
                        }
                        cx.notify();
                        return this.ocr.has_text()
                            && !this.ocr_text_panel.is_open()
                            && crate::settings::AppSettings::get(cx).ocr.auto_open_text_panel;
                    }
                    false
                })
                .unwrap_or(false);
            if auto_open {
                let _ = host_window.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if this.ocr.generation() == generation
                            && this.ocr.has_text()
                            && !this.ocr_text_panel.is_open()
                        {
                            this.ocr_text_panel.open_with_session(&this.ocr, window, cx);
                            cx.notify();
                        }
                    });
                });
            }
        })
        .detach();
    }

    pub(super) fn exit_inline_ocr(&mut self, cx: &mut Context<Self>) {
        self.ocr_text_panel.reset();
        if self.ocr.is_active() {
            self.ocr.clear();
            cx.notify();
        }
    }

    pub(super) fn toggle_ocr_text_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ocr.has_text() {
            return;
        }
        let opened = self.ocr_text_panel.toggle(&self.ocr, window, cx);
        if !opened {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_ocr_text_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ocr_text_panel.is_open() {
            self.ocr_text_panel.close();
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn copy_ocr_text_panel(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self
            .ocr_text_panel
            .current_text(cx)
            .or_else(|| self.ocr.copy_text())
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast(t!("ocr.copied").to_string(), cx);
    }

    pub(super) fn render_ocr_text_panel(
        &self,
        anchor: Option<Bounds<Pixels>>,
        viewport: Bounds<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.ocr_text_panel.is_open() {
            return None;
        }
        let overlay = cx.entity();
        let on_copy: PanelActionFn = {
            let overlay = overlay.clone();
            Rc::new(move |_, cx| {
                overlay.update(cx, |this, cx| this.copy_ocr_text_panel(cx));
            })
        };
        let on_close: PanelActionFn = {
            let overlay = overlay.clone();
            Rc::new(move |window, cx| {
                overlay.update(cx, |this, cx| this.close_ocr_text_panel(window, cx));
            })
        };
        let on_drag_start: PanelDragFn = {
            let overlay = overlay.clone();
            Rc::new(move |pos, _, cx| {
                overlay.update(cx, |this, cx| {
                    if this.ocr_text_panel.begin_drag(pos) {
                        cx.notify();
                    }
                });
            })
        };
        let on_drag_move: PanelDragFn = {
            let overlay = overlay.clone();
            Rc::new(move |pos, _, cx| {
                overlay.update(cx, |this, cx| {
                    if this.ocr_text_panel.update_drag(pos, viewport) {
                        cx.notify();
                    }
                });
            })
        };
        let on_drag_end: PanelActionFn = Rc::new(move |_, cx| {
            overlay.update(cx, |this, cx| {
                if this.ocr_text_panel.end_drag() {
                    cx.notify();
                }
            });
        });
        render_floating_ocr_text_panel(
            "overlay-ocr",
            &self.ocr_text_panel,
            anchor,
            viewport,
            theme,
            on_copy,
            on_close,
            on_drag_start,
            on_drag_move,
            on_drag_end,
        )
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
            if self.ocr.clear_hover() {
                cx.notify();
            }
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
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let w = bounds.size.width.as_f32();
        let h = bounds.size.height.as_f32();
        let layer = render_inline_ocr_layer(&self.ocr, w, h, theme);
        let qr_pill = (!self.ocr.is_dragging_marquee())
            .then(|| self.ocr.hovered_qr_code())
            .flatten()
            .map(|(qr_ix, qr, img_w, img_h)| {
                let target = ViewRect { x: 0.0, y: 0.0, w, h };
                let overlay = cx.entity();
                let copy_overlay = overlay.clone();
                let open_overlay = overlay;
                let on_copy: QrActionFn = Rc::new(move |payload, _, cx| {
                    copy_overlay.update(cx, |this, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(payload));
                        this.show_toast(t!("qr.copied").to_string(), cx);
                    });
                });
                let on_open_url: QrActionFn = Rc::new(move |url, window, cx| {
                    let close_overlay = open_overlay.clone();
                    let after_open: AfterOpenUrlFn = Rc::new(move |_, cx| {
                        let close_overlay = close_overlay.clone();
                        cx.defer(move |cx| {
                            close_overlay.update(cx, |this, cx| {
                                this.request(SessionCommand::Cancel, cx);
                            });
                        });
                    });
                    confirm_open_qr_url(url, Some(after_open), window, cx);
                });
                render_qr_hover_pill(
                    qr,
                    qr_ix,
                    img_w,
                    img_h,
                    target,
                    "overlay-qr",
                    on_copy,
                    on_open_url,
                    theme,
                )
            });

        if layer.is_none() && qr_pill.is_none() {
            return None;
        }
        Some(
            div()
                .absolute()
                .left(bounds.origin.x)
                .top(bounds.origin.y)
                .w(bounds.size.width)
                .h(bounds.size.height)
                .overflow_hidden()
                .when_some(layer, |this, layer| this.child(layer))
                .when_some(qr_pill, |this, pill| this.child(pill)),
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
        let qr_count = self.ocr.qr_count();

        let status_label = if self.ocr.is_failed() {
            t!("ocr.failed").to_string()
        } else if total == 0 && qr_count == 0 {
            t!("ocr.empty").to_string()
        } else if total == 0 && qr_count == 1 {
            t!("qr.found_one").to_string()
        } else if total == 0 && qr_count > 1 {
            t!("qr.found_many", count = qr_count).to_string()
        } else if selected > 0 {
            t!("ocr.blocks_selected", selected = selected, total = total).to_string()
        } else if qr_count > 0 {
            t!("ocr.blocks_and_qr_count", count = total, qr = qr_count).to_string()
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
            .when(has_text, |this| {
                let open = self.ocr_text_panel.is_open();
                this.child(
                    Button::new("overlay-ocr-text-panel")
                        .ghost()
                        .selected(open)
                        .xsmall()
                        .label(t!("ocr.text_panel").to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_ocr_text_panel(window, cx);
                        })),
                )
            })
            .when(self.ocr.is_failed(), |this| {
                this.when_some(self.ocr.failure_recovery(), |this, recovery| {
                    this.child(
                        Button::new("overlay-ocr-recovery")
                            .outline()
                            .xsmall()
                            .label(recovery.action_label())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if recovery == RapidOcrRecovery::SwitchOnly {
                                    ocr_models::switch_to_rapidocr(cx);
                                    this.show_toast(t!("ocr.recovery.switched").to_string(), cx);
                                    this.request(SessionCommand::Recognize, cx);
                                } else {
                                    ocr_models::start_recovery_in_settings(recovery, cx);
                                    this.request(SessionCommand::Cancel, cx);
                                }
                            })),
                    )
                })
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
