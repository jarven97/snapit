//! Title bar, crop overlay, floating annotation style bar, zoom HUD, and toast.

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    IconName, Selectable as _, Sizable as _, Theme, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    toolbar::Toolbar,
};
use gpui_kit::{
    Context, CursorStyle, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};

use crate::annotate::Tool;
use crate::capture_toolbar;
use crate::settings::AppSettings;

use super::geometry::{CropHandle, CropRect};
use super::{ImageEditorView, MAX_ZOOM, MIN_ZOOM};

impl ImageEditorView {
    pub(super) fn render_title_bar(
        &self,
        current: Tool,
        can_undo: bool,
        cropped: bool,
        view_entity: Entity<Self>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let select_view = view_entity.clone();
        let undo_view = view_entity.clone();
        let clear_view = view_entity;

        TitleBar::new()
            .child(
                h_flex()
                    .items_center()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        capture_toolbar::append_annotation_tools(
                            Toolbar::new("image-editor-tools").min_h_0().p_0(),
                            "ed",
                            &AppSettings::get(cx).annotations,
                            if self.crop_mode || self.pan_mode || self.ocr.is_active() {
                                None
                            } else {
                                Some(current)
                            },
                            can_undo,
                            false,
                            theme,
                            move |tool, _, _, cx| {
                                select_view.update(cx, |this, cx| {
                                    let same = !this.crop_mode
                                        && !this.pan_mode
                                        && !this.ocr.is_active()
                                        && this.annotations.tool() == tool
                                        && this.annotations.selected().is_none();
                                    this.crop_mode = false;
                                    this.pan_mode = false;
                                    this.ocr.clear();
                                    this.ocr_crop = None;
                                    this.annotations.deselect();
                                    this.annotations.set_tool(tool);
                                    this.style_open = if same { !this.style_open } else { true };
                                    cx.notify();
                                });
                            },
                            move |_, _, cx| {
                                undo_view.update(cx, |this, cx| {
                                    this.annotations.undo();
                                    cx.notify();
                                });
                            },
                            move |_, _, cx| {
                                clear_view.update(cx, |this, cx| {
                                    this.annotations.clear();
                                    cx.notify();
                                });
                            },
                        )
                        .content(capture_toolbar::toolbar_divider(theme))
                        .child(
                            Button::new("ed-trim")
                                .ghost()
                                .small()
                                .selected(self.crop_mode)
                                .icon(LucideIcon::Crop)
                                .tooltip(t!("image_editor.trim_hint").to_string())
                                .accessibility_label(t!("image_editor.trim").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.crop_mode = !this.crop_mode;
                                    if this.crop_mode {
                                        this.pan_mode = false;
                                        this.style_open = false;
                                        this.ocr.clear();
                                        this.ocr_crop = None;
                                        this.annotations.deselect();
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("ed-pan")
                                .ghost()
                                .small()
                                .selected(self.pan_mode)
                                .icon(LucideIcon::Hand)
                                .tooltip(t!("image_editor.pan_hint").to_string())
                                .accessibility_label(t!("image_editor.pan").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pan_mode = !this.pan_mode;
                                    if this.pan_mode {
                                        this.crop_mode = false;
                                        this.style_open = false;
                                        this.ocr.clear();
                                        this.ocr_crop = None;
                                        this.annotations.deselect();
                                    }
                                    cx.notify();
                                })),
                        )
                        .when(cropped, |this| {
                            this.child(
                                Button::new("ed-trim-reset")
                                    .ghost()
                                    .small()
                                    .icon(LucideIcon::RotateCcw)
                                    .tooltip(t!("image_editor.trim_reset").to_string())
                                    .accessibility_label(t!("image_editor.trim_reset").to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let (w, h) = this.image.dimensions();
                                        this.crop = CropRect::full(w, h);
                                        this.ocr.clear();
                                        this.ocr_crop = None;
                                        cx.notify();
                                    })),
                            )
                        }),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .pr_2()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new("ed-ocr")
                            .ghost()
                            .small()
                            .selected(self.ocr.is_active())
                            .icon(LucideIcon::ScanText)
                            .tooltip(t!("overlay.ocr").to_string())
                            .accessibility_label(t!("overlay.ocr").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.ocr_result(window, cx))),
                    )
                    .child(
                        Button::new("ed-pin")
                            .ghost()
                            .small()
                            .icon(LucideIcon::Pin)
                            .tooltip(t!("overlay.pin").to_string())
                            .accessibility_label(t!("overlay.pin").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.pin_result(cx))),
                    )
                    .child(
                        Button::new("ed-save")
                            .ghost()
                            .small()
                            .icon(LucideIcon::Save)
                            .label(t!("overlay.save").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.save_result(cx))),
                    )
                    .child(
                        Button::new("ed-copy")
                            .primary()
                            .small()
                            .icon(IconName::Copy)
                            .label(t!("overlay.copy").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.copy_result(cx))),
                    ),
            )
    }

    pub(super) fn render_crop_overlay(
        &self,
        disp_w: f32,
        disp_h: f32,
        cropped: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let px_to_disp = |v: u32| (v as f32 / self.scale) * self.zoom;
        let crop_left_disp = px_to_disp(self.crop.left);
        let crop_top_disp = px_to_disp(self.crop.top);
        let crop_right_disp = px_to_disp(self.crop.right);
        let crop_bottom_disp = px_to_disp(self.crop.bottom);
        let crop_w_disp = (crop_right_disp - crop_left_disp).max(1.0);
        let crop_h_disp = (crop_bottom_disp - crop_top_disp).max(1.0);
        let cropped_w = self.crop.width();
        let cropped_h = self.crop.height();
        let mask_shade = gpui_kit::hsla(0., 0., 0., 0.55);
        let dragging_crop = self.crop_drag.is_some();
        let guide_color = gpui_kit::hsla(0., 0., 1., 0.32);
        let inside_move_cursor = if self
            .crop_drag
            .is_some_and(|d| d.handle == CropHandle::Move)
        {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        };
        let corner_hit = 14.0_f32;
        let corner_marker = |id: &'static str,
                             handle: CropHandle,
                             cx_pos: f32,
                             cy_pos: f32,
                             cursor: CursorStyle| {
            div()
                .id(id)
                .absolute()
                .left(px((cx_pos - corner_hit * 0.5)
                    .clamp(0.0, (disp_w - corner_hit).max(0.0))))
                .top(px((cy_pos - corner_hit * 0.5)
                    .clamp(0.0, (disp_h - corner_hit).max(0.0))))
                .size(px(corner_hit))
                .flex()
                .items_center()
                .justify_center()
                .cursor(cursor)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev, _, cx| {
                        this.begin_crop_handle(handle, ev, cx);
                    }),
                )
                .child(
                    div()
                        .size(px(8.))
                        .rounded(px(2.))
                        .bg(theme.primary_foreground)
                        .border_2()
                        .border_color(theme.primary),
                )
        };

        div()
            .absolute()
            .inset_0()
            .when(crop_top_disp > 0.5, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(disp_w))
                        .h(px(crop_top_disp))
                        .bg(mask_shade),
                )
            })
            .when(disp_h - crop_bottom_disp > 0.5, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(crop_bottom_disp))
                        .left_0()
                        .w(px(disp_w))
                        .h(px((disp_h - crop_bottom_disp).max(0.0)))
                        .bg(mask_shade),
                )
            })
            .when(crop_left_disp > 0.5, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(crop_top_disp))
                        .w(px(crop_left_disp))
                        .h(px(crop_h_disp))
                        .bg(mask_shade),
                )
            })
            .when(disp_w - crop_right_disp > 0.5, |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px(crop_right_disp))
                        .top(px(crop_top_disp))
                        .w(px((disp_w - crop_right_disp).max(0.0)))
                        .h(px(crop_h_disp))
                        .bg(mask_shade),
                )
            })
            .when(self.crop_mode && cropped, |this| {
                this.child(
                    div()
                        .id("crop-move-area")
                        .absolute()
                        .left(px(crop_left_disp))
                        .top(px(crop_top_disp))
                        .w(px(crop_w_disp))
                        .h(px(crop_h_disp))
                        .cursor(inside_move_cursor),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(crop_left_disp))
                    .top(px(crop_top_disp))
                    .w(px(crop_w_disp))
                    .h(px(crop_h_disp))
                    .border_2()
                    .border_color(theme.primary)
                    .when(dragging_crop, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left(px(crop_w_disp / 3.0))
                                .top_0()
                                .bottom_0()
                                .w(px(1.))
                                .bg(guide_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(crop_w_disp * 2.0 / 3.0))
                                .top_0()
                                .bottom_0()
                                .w(px(1.))
                                .bg(guide_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(crop_h_disp / 3.0))
                                .left_0()
                                .right_0()
                                .h(px(1.))
                                .bg(guide_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(crop_h_disp * 2.0 / 3.0))
                                .left_0()
                                .right_0()
                                .h(px(1.))
                                .bg(guide_color),
                        )
                    }),
            )
            .child(
                div()
                    .id("crop-handle-top")
                    .absolute()
                    .left(px(crop_left_disp))
                    .top(px((crop_top_disp - 6.0).max(0.0)))
                    .w(px(crop_w_disp))
                    .h(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev, _, cx| {
                            this.begin_crop_handle(CropHandle::Top, ev, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px((crop_w_disp * 0.28).clamp(16., 36.)))
                            .h(px(4.))
                            .rounded_full()
                            .bg(theme.primary),
                    ),
            )
            .child(
                div()
                    .id("crop-handle-bottom")
                    .absolute()
                    .left(px(crop_left_disp))
                    .top(px((crop_bottom_disp - 6.0).clamp(0.0, (disp_h - 12.0).max(0.0))))
                    .w(px(crop_w_disp))
                    .h(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev, _, cx| {
                            this.begin_crop_handle(CropHandle::Bottom, ev, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px((crop_w_disp * 0.28).clamp(16., 36.)))
                            .h(px(4.))
                            .rounded_full()
                            .bg(theme.primary),
                    ),
            )
            .child(
                div()
                    .id("crop-handle-left")
                    .absolute()
                    .left(px((crop_left_disp - 6.0).max(0.0)))
                    .top(px(crop_top_disp))
                    .w(px(12.))
                    .h(px(crop_h_disp))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev, _, cx| {
                            this.begin_crop_handle(CropHandle::Left, ev, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px(4.))
                            .h(px((crop_h_disp * 0.28).clamp(16., 36.)))
                            .rounded_full()
                            .bg(theme.primary),
                    ),
            )
            .child(
                div()
                    .id("crop-handle-right")
                    .absolute()
                    .left(px((crop_right_disp - 6.0).clamp(0.0, (disp_w - 12.0).max(0.0))))
                    .top(px(crop_top_disp))
                    .w(px(12.))
                    .h(px(crop_h_disp))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev, _, cx| {
                            this.begin_crop_handle(CropHandle::Right, ev, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px(4.))
                            .h(px((crop_h_disp * 0.28).clamp(16., 36.)))
                            .rounded_full()
                            .bg(theme.primary),
                    ),
            )
            .child(corner_marker(
                "crop-corner-tl",
                CropHandle::TopLeft,
                crop_left_disp,
                crop_top_disp,
                CursorStyle::ResizeUpLeftDownRight,
            ))
            .child(corner_marker(
                "crop-corner-tr",
                CropHandle::TopRight,
                crop_right_disp,
                crop_top_disp,
                CursorStyle::ResizeUpRightDownLeft,
            ))
            .child(corner_marker(
                "crop-corner-bl",
                CropHandle::BottomLeft,
                crop_left_disp,
                crop_bottom_disp,
                CursorStyle::ResizeUpRightDownLeft,
            ))
            .child(corner_marker(
                "crop-corner-br",
                CropHandle::BottomRight,
                crop_right_disp,
                crop_bottom_disp,
                CursorStyle::ResizeUpLeftDownRight,
            ))
            .when(dragging_crop, |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px((crop_left_disp + 8.0)
                            .clamp(4.0, (disp_w - 110.0).max(4.0))))
                        .top(px((crop_top_disp + 8.0)
                            .clamp(4.0, (disp_h - 28.0).max(4.0))))
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .bg(theme.primary)
                        .text_color(theme.primary_foreground)
                        .text_xs()
                        .child(format!("{cropped_w} × {cropped_h}")),
                )
            })
    }

    pub(super) fn render_style_popover(
        &self,
        style_left: Pixels,
        style_delete_view: Entity<Self>,
        theme: &Theme,
    ) -> impl IntoElement {
        let active = self.annotations.active_tool();
        let style = self.annotations.style();
        let arrow_style = self.annotations.arrow_style();
        let picked = self.annotations.selected().is_some();
        let delete_view = style_delete_view.clone();
        let arrow_view = style_delete_view;
        let on_delete = picked.then(|| -> capture_toolbar::DeleteHandler {
            Box::new(move |_, _, cx| {
                delete_view.update(cx, |this, cx| {
                    if this.annotations.delete_selected() {
                        this.style_open = false;
                        cx.notify();
                    }
                });
            })
        });
        div()
            .id("image-editor-style-anchor")
            .absolute()
            .top_2()
            .left(style_left)
            .child(
                capture_toolbar::toolbar_card(theme)
                    .occlude()
                    .cursor_default()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(capture_toolbar::render_annotation_style_bar(
                        "ed-style",
                        active,
                        style.size,
                        &self.color_picker,
                        &self.size_sliders[active.style_index()],
                        Some(capture_toolbar::ArrowStyleControls {
                            current_rect_style: self.annotations.rect_style(),
                            on_select_rect_style: {
                                let rect_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    rect_view.update(cx, |this, cx| {
                                        this.annotations.set_rect_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current: arrow_style,
                            on_select: {
                                let style_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    style_view.update(cx, |this, cx| {
                                        this.annotations.set_arrow_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current_line_style: self.annotations.line_style(),
                            on_select_line_style: {
                                let line_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    line_view.update(cx, |this, cx| {
                                        this.annotations.set_line_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current_pen_style: self.annotations.pen_style(),
                            on_select_pen_style: {
                                let pen_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    pen_view.update(cx, |this, cx| {
                                        this.annotations.set_pen_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current_mosaic_style: self.annotations.mosaic_style(),
                            on_select_mosaic_style: {
                                let mosaic_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    mosaic_view.update(cx, |this, cx| {
                                        this.annotations.set_mosaic_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current_text_style: self.annotations.text_style(),
                            on_select_text_style: {
                                let text_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    text_view.update(cx, |this, cx| {
                                        this.annotations.set_text_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current_text_font: self.annotations.text_font(),
                            on_select_text_font: {
                                let font_view = arrow_view.clone();
                                Box::new(move |font, _, _, cx| {
                                    font_view.update(cx, |this, cx| {
                                        this.annotations.set_text_font(font);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current_step_style: self.annotations.step_style(),
                            on_select_step_style: {
                                let step_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    step_view.update(cx, |this, cx| {
                                        this.annotations.set_step_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            on_reset_step: Some({
                                let reset_view = arrow_view.clone();
                                Box::new(move |_, _, cx| {
                                    reset_view.update(cx, |this, cx| {
                                        this.annotations.reset_step_counter();
                                        cx.notify();
                                    });
                                })
                            }),
                            current_spotlight_style: self.annotations.spotlight_style(),
                            on_select_spotlight_style: {
                                let spotlight_view = arrow_view.clone();
                                Box::new(move |style, _, _, cx| {
                                    spotlight_view.update(cx, |this, cx| {
                                        this.annotations.set_spotlight_style(style);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                            current_path: self.annotations.arrow_path(),
                            on_select_path: {
                                let path_view = arrow_view;
                                Box::new(move |path, _, _, cx| {
                                    path_view.update(cx, |this, cx| {
                                        this.annotations.set_arrow_path(path);
                                        this.persist_defaults(cx);
                                        cx.notify();
                                    });
                                })
                            },
                        }),
                        on_delete,
                        theme,
                    )),
            )
    }

    pub(super) fn render_zoom_hud(
        &self,
        size_badge: String,
        zoom_pct: String,
        fit_w_zoom: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("image-editor-zoom-hud")
            .absolute()
            .bottom_4()
            .right_4()
            .child(
                capture_toolbar::toolbar_card(theme)
                    .occlude()
                    .cursor_default()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .px_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .px_1()
                            .child(size_badge),
                    )
                    .child(capture_toolbar::toolbar_divider(theme))
                    .child(
                        Button::new("ed-zoom-out")
                            .ghost()
                            .small()
                            .icon(LucideIcon::ZoomOut)
                            .tooltip(t!("pin.zoom_out").to_string())
                            .accessibility_label(t!("pin.zoom_out").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.apply_zoom_at((this.zoom / 1.25).max(MIN_ZOOM), None, cx);
                            })),
                    )
                    .child(
                        Button::new("ed-zoom-fit")
                            .ghost()
                            .small()
                            .label(zoom_pct)
                            .tooltip(t!("image_editor.fit_width").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let next = if (this.zoom - fit_w_zoom).abs() < 0.02 {
                                    1.0
                                } else {
                                    fit_w_zoom
                                };
                                this.apply_zoom_at(next, None, cx);
                            })),
                    )
                    .child(
                        Button::new("ed-zoom-in")
                            .ghost()
                            .small()
                            .icon(LucideIcon::ZoomIn)
                            .tooltip(t!("pin.zoom_in").to_string())
                            .accessibility_label(t!("pin.zoom_in").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.apply_zoom_at((this.zoom * 1.25).min(MAX_ZOOM), None, cx);
                            })),
                    ),
            )
    }

    pub(super) fn render_toast(&self, msg: &SharedString, theme: &Theme) -> impl IntoElement {
        div()
            .absolute()
            .bottom_4()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .px_3()
                    .py_1()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .text_color(theme.popover_foreground)
                    .text_sm()
                    .shadow_md()
                    .child(msg.clone()),
            )
    }
}
