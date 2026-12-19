//! Desktop inline OCR plugin for the shared `snapit_ui::image_editor::ImageEditorView`:
//! - Runs native OCR directly on the current image (or active crop rectangle) with a
//!   top-to-bottom luminous scan sweep.
//! - Overlays selectable `TextBlock` boxes aligned to zoom/scroll/crop.
//! - Supports click / Cmd|Ctrl-click / Shift-click / drag-marquee selection,
//!   `Cmd|Ctrl+C` copy, `Cmd|Ctrl+A` select all, and a compact floating OCR bar.

use std::{any::Any, rc::Rc};

use gpui_kit::component::{
    Disableable as _, IconName, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, ClipboardItem, Context, Div, InteractiveElement as _,
    IntoElement as _, KeyDownEvent, Modifiers, MouseButton, ParentElement as _, Pixels, Point,
    Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use snapit_ui::image_editor::{CropRect, ImageEditorOcrPlugin, ImageEditorView};

use crate::capture_toolbar;
use crate::controller::Controller;
use crate::ocr_models::{self, RapidOcrRecovery};
use crate::ocr_view::geometry::ViewRect;
use crate::ocr_view::inline::{InlineOcrSession, SCAN_TICK, render_inline_ocr_layer};
use crate::ocr_view::qr::{QrActionFn, confirm_open_qr_url, render_qr_hover_pill};
use crate::ocr_view::text_panel_window::{
    close_companion_window, is_companion_window_open, open_companion_window,
};

#[derive(Default)]
pub(super) struct DesktopOcrPlugin {
    ocr: InlineOcrSession,
    ocr_text_window: Option<AnyWindowHandle>,
    ocr_crop: Option<CropRect>,
}

impl DesktopOcrPlugin {
    fn toggle_inline_ocr(
        &mut self,
        view: &mut ImageEditorView,
        window: &mut Window,
        cx: &mut Context<ImageEditorView>,
    ) {
        if self.ocr.is_active() {
            self.exit_inline_ocr(cx);
            return;
        }
        let host_window = window.window_handle();
        view.enter_ocr_mode();

        let export = match view.export_for_ocr(cx) {
            Ok(export) => export,
            Err(err) => {
                view.show_toast(format!("{err:#}"), cx);
                return;
            }
        };

        let (img_w, img_h) = export.image.dimensions();
        self.ocr_crop = Some(view.crop());
        let generation = self.ocr.start();
        let scan_task = cx.spawn(async move |this: WeakEntity<ImageEditorView>, cx| {
            loop {
                cx.background_executor().timer(SCAN_TICK).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        this.with_ocr_plugin(|plugin: &mut Self, _| {
                            if plugin.ocr.needs_animation_tick()
                                && plugin.ocr.generation() == generation
                            {
                                cx.notify();
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false)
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
            controller.start_inline_ocr(std::sync::Arc::new(export.image), None, cx)
        });
        cx.spawn(async move |this: WeakEntity<ImageEditorView>, cx| {
            let result = ocr_task.await;
            let auto_open = this
                .update(cx, |this, cx| {
                    this.with_ocr_plugin(|plugin: &mut Self, view| {
                        let empty = matches!(
                            &result,
                            Ok(out) if out.blocks.is_empty() && out.text.is_empty() && out.qr_codes.is_empty()
                        );
                        let err_toast = result.as_ref().err().map(|err| match err.recovery {
                            Some(rec) => format!("{} · {}", t!("ocr.failed"), rec.hint_text()),
                            None => format!("{}: {}", t!("ocr.failed"), err.message),
                        });
                        if plugin.ocr.finish(generation, img_w, img_h, result) {
                            if let Some(msg) = err_toast {
                                view.show_toast(msg, cx);
                            } else if empty {
                                view.show_toast(t!("ocr.empty").to_string(), cx);
                            }
                            cx.notify();
                            return plugin.ocr.has_text()
                                && !is_companion_window_open(plugin.ocr_text_window, cx)
                                && crate::settings::AppSettings::get(cx).ocr.auto_open_text_panel;
                        }
                        false
                    })
                    .unwrap_or(false)
                })
                .unwrap_or(false);
            if auto_open {
                let _ = host_window.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.with_ocr_plugin(|plugin: &mut Self, _| {
                            if plugin.ocr.generation() == generation
                                && plugin.ocr.has_text()
                                && !is_companion_window_open(plugin.ocr_text_window, cx)
                            {
                                plugin.open_ocr_text_panel(window, cx);
                            }
                        });
                    });
                });
            }
        })
        .detach();
    }

    fn exit_inline_ocr(&mut self, cx: &mut Context<ImageEditorView>) {
        close_companion_window(&mut self.ocr_text_window, cx);
        if self.ocr.is_active() || self.ocr_crop.is_some() {
            self.ocr.clear();
            self.ocr_crop = None;
            cx.notify();
        }
    }

    fn toggle_ocr_text_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<ImageEditorView>,
    ) {
        if is_companion_window_open(self.ocr_text_window, cx) {
            close_companion_window(&mut self.ocr_text_window, cx);
            cx.notify();
            return;
        }
        self.open_ocr_text_panel(window, cx);
    }

    fn open_ocr_text_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<ImageEditorView>,
    ) {
        let Some(text) = self.ocr.copy_text() else {
            return;
        };
        let task = open_companion_window(text, window, cx);
        cx.spawn(async move |this: WeakEntity<ImageEditorView>, cx| {
            match task.await {
                Ok((handle, _)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.with_ocr_plugin(|plugin: &mut Self, _| {
                            if !plugin.ocr.is_active() {
                                handle
                                    .update(cx, |_, window, _| {
                                        crate::overlay::close_window(window)
                                    })
                                    .ok();
                                return;
                            }
                            close_companion_window(&mut plugin.ocr_text_window, cx);
                            plugin.ocr_text_window = Some(handle);
                            cx.notify();
                        });
                    });
                }
                Err(err) => log::error!("failed to open image editor OCR text panel: {err:#}"),
            }
        })
        .detach();
    }

    fn copy_inline_ocr_text(
        &mut self,
        view: &mut ImageEditorView,
        cx: &mut Context<ImageEditorView>,
    ) -> bool {
        let Some(text) = self.ocr.copy_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        view.show_toast(t!("ocr.copied").to_string(), cx);
        true
    }

    fn ocr_crop_disp_rect(&self, view: &ImageEditorView) -> Option<(f32, f32, f32, f32)> {
        let crop = self.ocr_crop?;
        let scale = view.scale();
        let zoom = view.zoom();
        let px_to_disp = |v: u32| (v as f32 / scale) * zoom;
        let x = px_to_disp(crop.left);
        let y = px_to_disp(crop.top);
        let w = (px_to_disp(crop.right) - x).max(1.0);
        let h = (px_to_disp(crop.bottom) - y).max(1.0);
        Some((x, y, w, h))
    }
}

impl ImageEditorOcrPlugin for DesktopOcrPlugin {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn is_active(&self) -> bool {
        self.ocr.is_active()
    }

    fn has_hovered_block(&self) -> bool {
        self.ocr.hovered_block().is_some()
    }

    fn clear(&mut self) {
        self.ocr.clear();
        self.ocr_crop = None;
    }

    fn exit(&mut self, cx: &mut Context<ImageEditorView>) {
        self.exit_inline_ocr(cx);
    }

    fn on_close(&mut self, cx: &mut App) {
        close_companion_window(&mut self.ocr_text_window, cx);
    }

    fn toggle(
        &mut self,
        view: &mut ImageEditorView,
        window: &mut Window,
        cx: &mut Context<ImageEditorView>,
    ) {
        self.toggle_inline_ocr(view, window, cx);
    }

    fn copy_text(
        &mut self,
        view: &mut ImageEditorView,
        cx: &mut Context<ImageEditorView>,
    ) -> bool {
        self.copy_inline_ocr_text(view, cx)
    }

    fn on_mouse_down(
        &mut self,
        view: &ImageEditorView,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<ImageEditorView>,
    ) -> bool {
        if !self.ocr.is_active() {
            return false;
        }
        let Some(bounds) = view.canvas_bounds() else {
            return false;
        };
        let Some((rx, ry, rw, rh)) = self.ocr_crop_disp_rect(view) else {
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

    fn on_mouse_move(
        &mut self,
        view: &ImageEditorView,
        position: Point<Pixels>,
        pressed: bool,
        cx: &mut Context<ImageEditorView>,
    ) -> bool {
        if !self.ocr.is_active() {
            return false;
        }
        let Some(bounds) = view.canvas_bounds() else {
            return false;
        };
        let Some((rx, ry, rw, rh)) = self.ocr_crop_disp_rect(view) else {
            return false;
        };
        let lx = (position.x - bounds.origin.x).as_f32() - rx;
        let ly = (position.y - bounds.origin.y).as_f32() - ry;
        let inside = lx >= 0.0 && ly >= 0.0 && lx <= rw && ly <= rh;
        if !pressed && !inside && !self.ocr.is_dragging_marquee() {
            if self.ocr.clear_hover() {
                cx.notify();
            }
            return false;
        }
        if self.ocr.pointer_move(lx, ly, rw, rh, pressed) {
            cx.notify();
        }
        self.ocr.is_dragging_marquee() || inside
    }

    fn on_mouse_up(&mut self, cx: &mut Context<ImageEditorView>) -> bool {
        if self.ocr.pointer_up() {
            cx.notify();
            return true;
        }
        false
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<ImageEditorView>) -> bool {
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

    fn render_overlay(
        &self,
        view: &ImageEditorView,
        theme: &Theme,
        cx: &mut Context<ImageEditorView>,
    ) -> Option<Div> {
        let (x, y, w, h) = self.ocr_crop_disp_rect(view)?;
        let layer = render_inline_ocr_layer(&self.ocr, w, h, theme);
        let qr_pill = (!self.ocr.is_dragging_marquee())
            .then(|| self.ocr.hovered_qr_code())
            .flatten()
            .map(|(qr_ix, qr, img_w, img_h)| {
                let target = ViewRect { x: 0.0, y: 0.0, w, h };
                let view_entity = cx.entity();
                let on_copy: QrActionFn = Rc::new(move |payload, _, cx| {
                    view_entity.update(cx, |this, cx| {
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
                    "ed-qr",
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
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .overflow_hidden()
                .when_some(layer, |this, layer| this.child(layer))
                .when_some(qr_pill, |this, pill| this.child(pill)),
        )
    }

    fn render_bar(
        &self,
        _view: &ImageEditorView,
        theme: &Theme,
        cx: &mut Context<ImageEditorView>,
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
                                                this.with_ocr_plugin(|plugin: &mut Self, view| {
                                                    plugin.copy_inline_ocr_text(view, cx);
                                                });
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
                                                this.with_ocr_plugin(|plugin: &mut Self, _| {
                                                    if plugin.ocr.select_all() {
                                                        cx.notify();
                                                    }
                                                });
                                            })),
                                    )
                                })
                                .when(has_text, |this| {
                                    let open = is_companion_window_open(self.ocr_text_window, cx);
                                    this.child(
                                        Button::new("ed-ocr-text-panel")
                                            .ghost()
                                            .selected(open)
                                            .xsmall()
                                            .label(t!("ocr.text_panel").to_string())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.with_ocr_plugin(|plugin: &mut Self, _| {
                                                    plugin.toggle_ocr_text_panel(window, cx);
                                                });
                                            })),
                                    )
                                })
                                .when(self.ocr.is_failed(), |this| {
                                    this.when_some(self.ocr.failure_recovery(), |this, recovery| {
                                        this.child(
                                            Button::new("ed-ocr-recovery")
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
                                                        this.with_ocr_plugin(
                                                            |plugin: &mut Self, view| {
                                                                plugin.exit_inline_ocr(cx);
                                                                plugin.toggle_inline_ocr(
                                                                    view, window, cx,
                                                                );
                                                            },
                                                        );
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
                                    Button::new("ed-ocr-exit")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .tooltip(t!("ocr.exit").to_string())
                                        .accessibility_label(t!("ocr.exit").to_string())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.with_ocr_plugin(|plugin: &mut Self, _| {
                                                plugin.exit_inline_ocr(cx);
                                            });
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
