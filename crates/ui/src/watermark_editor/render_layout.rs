use super::*;
use super::elements::add_images;

impl WatermarkEditor {
    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> Toolbar {
        let editor = cx.entity();
        let count = self.preset.elements.len();
        let at_limit = count >= WatermarkPreset::MAX_ELEMENTS;
        let has_selection = self.selected_index().is_some();
        let can_align = count >= 2 && self.preview.is_some();

        let align_button = |id: &'static str, icon: LucideIcon, key: &'static str, op: AlignOp| {
            let editor = editor.clone();
            Button::new(id)
                .ghost()
                .icon(icon)
                .tooltip(t!(key).to_string())
                .accessibility_label(t!(key).to_string())
                .disabled(!can_align)
                .on_click(move |_, window, cx| {
                    editor.update(cx, |this, cx| this.align_all(op, window, cx));
                })
        };

        Toolbar::new("watermark-design-tools")
            .child(
                Button::new("watermark-add-text")
                    .icon(LucideIcon::Type)
                    .label(t!("settings.watermark.editor.add_text").to_string())
                    .disabled(at_limit)
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| this.add_text(window, cx));
                        }
                    }),
            )
            .child(
                Button::new("watermark-add-image")
                    .icon(LucideIcon::ImagePlus)
                    .label(t!("settings.watermark.editor.add_image").to_string())
                    .disabled(at_limit)
                    .on_click({
                        let editor = editor.clone();
                        move |_, _, cx| add_images(editor.clone(), cx)
                    }),
            )
            .content(div().w(px(1.)).h(px(20.)).bg(cx.theme().border).mx_1())
            .child(
                Button::new("watermark-undo")
                    .ghost()
                    .icon(LucideIcon::Undo2)
                    .tooltip(t!("settings.watermark.editor.undo").to_string())
                    .accessibility_label(t!("settings.watermark.editor.undo").to_string())
                    .disabled(self.undo_stack.is_empty())
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| this.undo(window, cx));
                        }
                    }),
            )
            .child(
                Button::new("watermark-redo")
                    .ghost()
                    .icon(LucideIcon::Redo2)
                    .tooltip(t!("settings.watermark.editor.redo").to_string())
                    .accessibility_label(t!("settings.watermark.editor.redo").to_string())
                    .disabled(self.redo_stack.is_empty())
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| this.redo(window, cx));
                        }
                    }),
            )
            .content(div().w(px(1.)).h(px(20.)).bg(cx.theme().border).mx_1())
            .child(
                Button::new("watermark-duplicate-element")
                    .ghost()
                    .icon(IconName::Copy)
                    .tooltip(t!("settings.watermark.editor.duplicate").to_string())
                    .accessibility_label(t!("settings.watermark.editor.duplicate").to_string())
                    .disabled(!has_selection || at_limit)
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| this.duplicate_selected(window, cx));
                        }
                    }),
            )
            .child(
                Button::new("watermark-delete-element")
                    .ghost()
                    .icon(LucideIcon::Trash)
                    .tooltip(t!("settings.watermark.editor.delete").to_string())
                    .accessibility_label(t!("settings.watermark.editor.delete").to_string())
                    .disabled(!has_selection)
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| this.delete_selected(window, cx));
                        }
                    }),
            )
            .content(div().w(px(1.)).h(px(20.)).bg(cx.theme().border).mx_1())
            .child(align_button(
                "watermark-align-left",
                LucideIcon::AlignStartVertical,
                "settings.watermark.editor.align_left",
                AlignOp::Left,
            ))
            .child(align_button(
                "watermark-align-center-h",
                LucideIcon::AlignCenterVertical,
                "settings.watermark.editor.align_center_h",
                AlignOp::CenterH,
            ))
            .child(align_button(
                "watermark-align-center-v",
                LucideIcon::AlignCenterHorizontal,
                "settings.watermark.editor.align_center_v",
                AlignOp::CenterV,
            ))
            .child(align_button(
                "watermark-arrange-row",
                LucideIcon::AlignHorizontalSpaceBetween,
                "settings.watermark.editor.arrange_row",
                AlignOp::Row,
            ))
            .child(align_button(
                "watermark-arrange-column",
                LucideIcon::AlignVerticalSpaceBetween,
                "settings.watermark.editor.arrange_column",
                AlignOp::Column,
            ))
    }

    pub(super) fn render_layout_toolbar(&self, cx: &mut Context<Self>) -> Toolbar {
        let editor = cx.entity();
        Toolbar::new("watermark-layout-tools")
            .child(
                Button::new("watermark-layout-undo")
                    .ghost()
                    .icon(LucideIcon::Undo2)
                    .tooltip(t!("settings.watermark.editor.undo").to_string())
                    .accessibility_label(t!("settings.watermark.editor.undo").to_string())
                    .disabled(self.undo_stack.is_empty())
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| this.undo(window, cx));
                        }
                    }),
            )
            .child(
                Button::new("watermark-layout-redo")
                    .ghost()
                    .icon(LucideIcon::Redo2)
                    .tooltip(t!("settings.watermark.editor.redo").to_string())
                    .accessibility_label(t!("settings.watermark.editor.redo").to_string())
                    .disabled(self.redo_stack.is_empty())
                    .on_click(move |_, window, cx| {
                        editor.update(cx, |this, cx| this.redo(window, cx));
                    }),
            )
    }

    pub(super) fn render_layout_preview_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let target = self.target;
        let image = self.layout_preview.clone();
        let error = self.layout_preview_error.clone();
        let drag_enabled =
            !self.preset.tiled && self.preset.placement != WatermarkPlacement::Center;
        let start_margin_x = self.preset.margin_x;
        let start_margin_y = self.preset.margin_y;
        let placement = self.preset.placement;
        let editor = cx.entity();
        let theme = cx.theme();

        v_flex()
            .id("watermark-layout-preview-pane")
            .key_context(CONTEXT)
            .track_focus(&self.canvas_focus)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_3()
            .gap_2()
            .on_action(cx.listener(|this, _: &UndoEdit, window, cx| {
                this.undo(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RedoEdit, window, cx| {
                this.redo(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseEditor, window, cx| {
                this.host.close_watermark_editor(window, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some(drag) = this.layout_drag.as_ref() else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    let start = drag.start_preset.clone();
                    this.layout_drag = None;
                    if this.preset != start {
                        this.push_specific_undo(start);
                    }
                    cx.notify();
                    return;
                }
                let (x_dir, y_dir) =
                    crate::watermark_preview::preview_margin_axes(drag.placement);
                let dx = f32::from(event.position.x - drag.press.x) * drag.ratio;
                let dy = f32::from(event.position.y - drag.press.y) * drag.ratio;
                let mut changed = false;
                if x_dir != 0.0 {
                    let next = (drag.start_margin_x + dx * x_dir)
                        .round()
                        .clamp(0.0, 2048.0);
                    if (this.preset.margin_x - next).abs() > 0.1 {
                        this.preset.margin_x = next;
                        changed = true;
                    }
                }
                if y_dir != 0.0 {
                    let next = (drag.start_margin_y + dy * y_dir)
                        .round()
                        .clamp(0.0, 2048.0);
                    if (this.preset.margin_y - next).abs() > 0.1 {
                        this.preset.margin_y = next;
                        changed = true;
                    }
                }
                if changed {
                    this.sync_controls(window, cx);
                    this.refresh_layout_preview(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(drag) = this.layout_drag.take() {
                        if this.preset != drag.start_preset {
                            this.push_specific_undo(drag.start_preset);
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(drag) = this.layout_drag.take() {
                        if this.preset != drag.start_preset {
                            this.push_specific_undo(drag.start_preset);
                        }
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(240.))
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .overflow_hidden()
                    .p_4()
                    .child(container_query(move |avail, _, cx| {
                        let (width, height) = crate::watermark_preview::watermark_preview_size(
                            target,
                            f32::from(avail.width).max(1.0),
                            f32::from(avail.height).max(1.0),
                        );
                        let logical_width = match target {
                            WatermarkTarget::Animation => 240.0,
                            WatermarkTarget::Screenshot | WatermarkTarget::Video => 480.0,
                        };
                        let ratio = if width > 0.0 {
                            logical_width / width
                        } else {
                            1.0
                        };
                        let down_editor = editor.clone();

                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(image.clone().map(|image| {
                                div()
                                    .id("watermark-layout-preview-canvas")
                                    .w(px(width))
                                    .h(px(height))
                                    .flex_none()
                                    .rounded(cx.theme().radius)
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .when(drag_enabled, |this| this.cursor(CursorStyle::OpenHand))
                                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                                        if !drag_enabled {
                                            return;
                                        }
                                        down_editor.update(cx, |this, cx| {
                                            this.layout_drag = Some(LayoutPreviewDrag {
                                                press: event.position,
                                                start_margin_x,
                                                start_margin_y,
                                                ratio,
                                                placement,
                                                start_preset: this.preset.clone(),
                                            });
                                            cx.notify();
                                        });
                                    })
                                    .child(img(image).size_full().object_fit(ObjectFit::Fill))
                            }))
                            .children(error.clone().map(|error| {
                                div()
                                    .p_4()
                                    .text_sm()
                                    .text_color(cx.theme().danger)
                                    .child(error)
                            }))
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if drag_enabled {
                        format!(
                            "{} {}",
                            t!("settings.watermark.preview.desc"),
                            t!("settings.watermark.preview.drag_hint")
                        )
                    } else {
                        t!("settings.watermark.preview.desc").to_string()
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_layout_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        const ROWS: [[WatermarkPlacement; 3]; 3] = [
            [
                WatermarkPlacement::TopLeft,
                WatermarkPlacement::TopCenter,
                WatermarkPlacement::TopRight,
            ],
            [
                WatermarkPlacement::MiddleLeft,
                WatermarkPlacement::Center,
                WatermarkPlacement::MiddleRight,
            ],
            [
                WatermarkPlacement::BottomLeft,
                WatermarkPlacement::BottomCenter,
                WatermarkPlacement::BottomRight,
            ],
        ];
        let theme = cx.theme().clone();
        let current = self.preset.placement;
        let tiled = self.preset.tiled;

        v_flex()
            .w(px(300.))
            .flex_none()
            .h_full()
            .min_h_0()
            .border_l_1()
            .border_color(theme.border)
            .p_3()
            .gap_3()
            .overflow_y_scrollbar()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t!("settings.watermark.editor.layout_desc").to_string()),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(Label::new(t!("settings.watermark.placement").to_string()).text_sm())
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .child(
                                v_flex()
                                    .gap(px(3.))
                                    .p(px(4.))
                                    .rounded_md()
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.muted)
                                    .when(tiled, |this| this.opacity(0.5))
                                    .children(ROWS.into_iter().map(|row| {
                                        h_flex().gap(px(3.)).children(row.into_iter().map(|cell| {
                                            let active = cell == current;
                                            let label = placement_label(cell);
                                            Button::new(SharedString::from(format!(
                                                "wm-editor-place-{}",
                                                cell.as_str()
                                            )))
                                            .ghost()
                                            .p_0()
                                            .w(px(34.))
                                            .h(px(26.))
                                            .selected(active)
                                            .disabled(tiled)
                                            .tooltip(label.clone())
                                            .accessibility_label(label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if this.preset.placement == cell {
                                                    return;
                                                }
                                                this.push_undo_snapshot();
                                                this.preset.placement = cell;
                                                this.refresh_layout_preview(cx);
                                            }))
                                            .child(
                                                div()
                                                    .size_full()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(div().size(px(7.)).rounded_full().bg(
                                                        if active {
                                                            theme.primary
                                                        } else {
                                                            theme.muted_foreground.opacity(0.45)
                                                        },
                                                    )),
                                            )
                                        }))
                                    })),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(if tiled {
                                        theme.muted_foreground
                                    } else {
                                        theme.foreground
                                    })
                                    .child(placement_label(current)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(Label::new(t!("settings.watermark.margin_x").to_string()).text_sm())
                    .child(self.compact_number_input(
                        5,
                        t!("settings.watermark.margin_x").to_string(),
                        px(110.),
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(Label::new(t!("settings.watermark.margin_y").to_string()).text_sm())
                    .child(self.compact_number_input(
                        6,
                        t!("settings.watermark.margin_y").to_string(),
                        px(110.),
                    )),
            )
            .child(div().h(px(1.)).w_full().bg(theme.border))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(Label::new(t!("settings.watermark.tiled").to_string()).text_sm())
                    .child(
                        Switch::new("watermark-editor-tiled")
                            .small()
                            .checked(tiled)
                            .accessibility_label(t!("settings.watermark.tiled").to_string())
                            .on_change(cx.listener(|this, next: &bool, window, cx| {
                                if this.preset.tiled == *next {
                                    return;
                                }
                                this.push_undo_snapshot();
                                this.preset.tiled = *next;
                                this.sync_controls(window, cx);
                                this.refresh_layout_preview(cx);
                            })),
                    ),
            )
            .when(tiled, |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(Label::new(t!("settings.watermark.spacing_x").to_string()).text_sm())
                        .child(self.compact_number_input(
                            7,
                            t!("settings.watermark.spacing_x").to_string(),
                            px(110.),
                        )),
                )
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(Label::new(t!("settings.watermark.spacing_y").to_string()).text_sm())
                        .child(self.compact_number_input(
                            8,
                            t!("settings.watermark.spacing_y").to_string(),
                            px(110.),
                        )),
                )
            })
            .child(div().h(px(1.)).w_full().bg(theme.border))
            .child(
                self.slider_field(
                    0,
                    t!("settings.watermark.editor.whole_rotation")
                        .to_string()
                        .into(),
                    self.preset.rotation_degrees,
                    cx,
                ),
            )
            .child(
                self.slider_field(
                    1,
                    t!("settings.watermark.editor.whole_scale")
                        .to_string()
                        .into(),
                    self.preset.scale,
                    cx,
                ),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(theme.danger).child(error)),
            )
            .into_any_element()
    }

}
