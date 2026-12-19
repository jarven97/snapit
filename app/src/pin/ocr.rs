//! In-place visual OCR & QR code interaction inside [`PinView`].

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    Disableable as _, IconName, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    AnyElement, Bounds, ClipboardItem, Context, Div, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, Modifiers, MouseButton, ParentElement as _, Pixels, Point, SharedString,
    Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _,
};

use crate::capture_toolbar;
use crate::controller::Controller;
use crate::ocr_models::{self, RapidOcrRecovery};
use crate::ocr_view::geometry::ViewRect;
use crate::ocr_view::inline::{SCAN_TICK, render_inline_ocr_layer};
use crate::ocr_view::qr::{QrActionFn, confirm_open_qr_url, render_qr_hover_pill};
use crate::ocr_view::text_panel_window::{
    close_companion_window, is_companion_window_open, open_companion_window_anchored,
};

use super::PinView;

const TOAST_DURATION: Duration = Duration::from_millis(1600);

/// Map a window-space pointer point into coordinates local to `bounds`, returning
/// `(local_x, local_y, bounds_width, bounds_height)` when valid.
pub(super) fn local_content_coords(
    position: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> Option<(f32, f32, f32, f32, bool)> {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let lx = (position.x - bounds.origin.x).as_f32();
    let ly = (position.y - bounds.origin.y).as_f32();
    let inside = lx >= 0.0 && ly >= 0.0 && lx <= w && ly <= h;
    Some((lx, ly, w, h, inside))
}

impl PinView {
    pub(super) fn show_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast = Some((text.into(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            cx.background_executor().timer(TOAST_DURATION).await;
            this.update(cx, |this, cx| {
                let expired = this
                    .toast
                    .as_ref()
                    .is_some_and(|(_, shown)| shown.elapsed() >= TOAST_DURATION);
                if expired {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn toggle_inline_ocr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ocr.is_active() {
            self.exit_inline_ocr(cx);
            return;
        }
        let host_window = window.window_handle();
        let (img_w, img_h) = self.image.dimensions();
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
            controller.start_inline_ocr(self.image.clone(), None, cx)
        });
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
                            && !is_companion_window_open(this.ocr_text_window, cx)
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
                            && !is_companion_window_open(this.ocr_text_window, cx)
                        {
                            this.open_ocr_text_panel(window, cx);
                        }
                    });
                });
            }
        })
        .detach();
    }

    pub(super) fn exit_inline_ocr(&mut self, cx: &mut Context<Self>) {
        close_companion_window(&mut self.ocr_text_window, cx);
        if self.ocr.is_active() {
            self.ocr.clear();
            cx.notify();
        }
    }

    pub(super) fn toggle_ocr_text_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if is_companion_window_open(self.ocr_text_window, cx) {
            close_companion_window(&mut self.ocr_text_window, cx);
            cx.notify();
            return;
        }
        self.open_ocr_text_panel(window, cx);
    }

    fn open_ocr_text_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.ocr.copy_text() else {
            return;
        };
        let task = open_companion_window_anchored(
            text,
            self.shadow.inset_bounds(window.bounds()),
            window,
            cx,
        );
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            match task.await {
                Ok((handle, _)) => {
                    let _ = this.update(cx, |this, cx| {
                        if !this.ocr.is_active() {
                            handle
                                .update(cx, |_, window, _| crate::overlay::close_window(window))
                                .ok();
                            return;
                        }
                        close_companion_window(&mut this.ocr_text_window, cx);
                        this.ocr_text_window = Some(handle);
                        cx.notify();
                    });
                }
                Err(err) => log::error!("failed to open pin OCR text panel: {err:#}"),
            }
        })
        .detach();
    }

    pub(super) fn copy_inline_ocr_text(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.ocr.copy_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast(t!("ocr.copied").to_string(), cx);
        true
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
        let Some(bounds) = self.content_bounds.get() else {
            return true;
        };
        let Some((lx, ly, w, h, inside)) = local_content_coords(position, bounds) else {
            return true;
        };
        if !inside {
            return true;
        }
        let additive = if cfg!(target_os = "macos") {
            modifiers.platform
        } else {
            modifiers.control
        };
        if self.ocr.pointer_down(lx, ly, w, h, additive, modifiers.shift) {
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
        let Some(bounds) = self.content_bounds.get() else {
            return false;
        };
        let Some((lx, ly, w, h, inside)) = local_content_coords(position, bounds) else {
            return false;
        };
        if !pressed && !inside && !self.ocr.is_dragging_marquee() {
            if self.ocr.clear_hover() {
                cx.notify();
            }
            return false;
        }
        if self.ocr.pointer_move(lx, ly, w, h, pressed) {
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

    pub(super) fn inline_ocr_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.ocr.is_active() {
            return;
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
            cx.stop_propagation();
        }
    }

    pub(super) fn render_inline_ocr_overlay(
        &self,
        content_w: Pixels,
        content_h: Pixels,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let w = content_w.as_f32();
        let h = content_h.as_f32();
        let layer = render_inline_ocr_layer(&self.ocr, w, h, theme);
        let qr_pill = (!self.ocr.is_dragging_marquee())
            .then(|| self.ocr.hovered_qr_code())
            .flatten()
            .map(|(qr_ix, qr, img_w, img_h)| {
                let target = ViewRect { x: 0.0, y: 0.0, w, h };
                let view = cx.entity();
                let on_copy: QrActionFn = Rc::new(move |payload, _, cx| {
                    view.update(cx, |this, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(payload));
                        this.show_toast(t!("qr.copied").to_string(), cx);
                    });
                });
                let on_open_url: QrActionFn = Rc::new(|url, window, cx| {
                    confirm_open_qr_url(url, None, window, cx);
                });
                render_qr_hover_pill(
                    qr,
                    qr_ix,
                    img_w,
                    img_h,
                    target,
                    "pin-qr",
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
                .inset_0()
                .overflow_hidden()
                .when_some(layer, |this, layer| this.child(layer))
                .when_some(qr_pill, |this, pill| this.child(pill)),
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

        Some(
            div()
                .id("pin-inline-ocr-bar")
                .absolute()
                .top_2()
                .right_2()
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
                                        Button::new("pin-ocr-copy")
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
                                        Button::new("pin-ocr-select-all")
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
                                    let open = is_companion_window_open(self.ocr_text_window, cx);
                                    this.child(
                                        Button::new("pin-ocr-text-panel")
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
                                            Button::new("pin-ocr-recovery")
                                                .outline()
                                                .xsmall()
                                                .label(recovery.action_label())
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    if recovery == RapidOcrRecovery::SwitchOnly {
                                                        ocr_models::switch_to_rapidocr(cx);
                                                        this.show_toast(
                                                            t!("ocr.recovery.switched").to_string(),
                                                            cx,
                                                        );
                                                        this.exit_inline_ocr(cx);
                                                        this.toggle_inline_ocr(window, cx);
                                                    } else {
                                                        ocr_models::start_recovery_in_settings(
                                                            recovery, cx,
                                                        );
                                                    }
                                                })),
                                        )
                                    })
                                })
                                .child(
                                    Button::new("pin-ocr-exit")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .tooltip(t!("pin.exit_ocr").to_string())
                                        .accessibility_label(t!("pin.exit_ocr").to_string())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.exit_inline_ocr(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_toast(&self, theme: &Theme) -> Option<AnyElement> {
        let (text, _) = self.toast.as_ref()?;
        Some(
            div()
                .absolute()
                .bottom_2()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px_2p5()
                        .py_1()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .text_color(theme.popover_foreground)
                        .text_xs()
                        .shadow_md()
                        .child(text.clone()),
                )
                .into_any_element(),
        )
    }
}
