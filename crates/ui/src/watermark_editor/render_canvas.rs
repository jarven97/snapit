use super::*;
use super::canvas::{checkerboard_colors, paint_rect_outline, paint_selection_handles};

impl WatermarkEditor {
    pub(super) fn render_layers_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.preset.elements.len();
        let selected_ix = self.selected_index();
        let can_move_up = selected_ix.is_some_and(|ix| ix + 1 < count);
        let can_move_down = selected_ix.is_some_and(|ix| ix > 0);
        let whole_selected = self.selected_id.is_none();

        v_flex()
            .w(px(208.))
            .flex_none()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(cx.theme().border)
            .p_3()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        Label::new(
                            t!("settings.watermark.editor.layers", count = count).to_string(),
                        )
                        .text_sm(),
                    )
                    .child(
                        Button::new("watermark-select-whole")
                            .xsmall()
                            .ghost()
                            .selected(whole_selected)
                            .toggled(whole_selected)
                            .label(t!("settings.watermark.editor.whole").to_string())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_element(None, window, cx);
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("watermark-elements-list")
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .p_1()
                    .gap_1()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().muted)
                    .overflow_y_scrollbar()
                    .children(self.preset.elements.iter().rev().map(|element| {
                        let id = element.id.clone();
                        let selected = self.selected_id.as_deref() == Some(id.as_str());
                        let (icon, title, meta) = match element.kind {
                            WatermarkKind::Text => {
                                let first_line =
                                    element.text.content.lines().next().unwrap_or("").trim();
                                let label = if first_line.is_empty() {
                                    t!("settings.watermark.kind.text").to_string()
                                } else {
                                    first_line.to_string()
                                };
                                (
                                    LucideIcon::Type,
                                    label,
                                    format!("{:.0}px", element.text.font_size),
                                )
                            }
                            WatermarkKind::Image => {
                                let label = if element.image.source.trim().is_empty() {
                                    t!("settings.watermark.image.none").to_string()
                                } else {
                                    element.image.source.clone()
                                };
                                (
                                    LucideIcon::Images,
                                    label,
                                    format!("{:.0}px", element.image.width),
                                )
                            }
                        };
                        let click_id = id.clone();
                        h_flex()
                            .id(ElementId::from(SharedString::from(format!(
                                "watermark-layer-{id}"
                            ))))
                            .w_full()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(selected, |row| row.bg(cx.theme().selection))
                            .when(!selected, |row| {
                                row.hover(|style| style.bg(cx.theme().background.opacity(0.6)))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_element(Some(click_id.clone()), window, cx);
                            }))
                            .child(Icon::new(icon).small())
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(meta),
                            )
                    })),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_1()
                    .child(
                        Button::new("watermark-layer-up")
                            .flex_1()
                            .xsmall()
                            .outline()
                            .icon(LucideIcon::ArrowUp)
                            .label(t!("settings.watermark.editor.move_up").to_string())
                            .disabled(!can_move_up)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.move_selected_layer(1, cx);
                            })),
                    )
                    .child(
                        Button::new("watermark-layer-down")
                            .flex_1()
                            .xsmall()
                            .outline()
                            .icon(LucideIcon::ArrowDown)
                            .label(t!("settings.watermark.editor.move_down").to_string())
                            .disabled(!can_move_down)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.move_selected_layer(-1, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let stamp = self.preview.clone();
        let error = self.preview_error.clone();
        let preview_layout = self.preview_layout.clone();
        let selected_id = self.selected_id.clone();
        let drag_camera = self.gesture.as_ref().map(|g| g.locked_camera());
        let zoom_override = self.zoom_override;
        let stamp_scale = self.preset.scale;
        let show_stamp_outline =
            self.preset.elements.len() > 1 || self.preset.rotation_degrees.abs() > 0.01;
        let is_empty = self.preset.elements.is_empty();
        let snap_guides = self.snap_guides.clone();

        div()
            .id("watermark-design-preview")
            .key_context(CONTEXT)
            .track_focus(&self.canvas_focus)
            .relative()
            .flex_1()
            .min_h(px(240.))
            .w_full()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .cursor(self.hover_cursor)
            .on_action(cx.listener(|this, _: &DeleteElement, window, cx| {
                this.delete_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DuplicateElement, window, cx| {
                this.duplicate_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &UndoEdit, window, cx| {
                this.undo(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RedoEdit, window, cx| {
                this.redo(window, cx);
            }))
            .on_action(cx.listener(|this, _: &PasteImage, window, cx| {
                this.paste_from_clipboard(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeUp, window, cx| {
                this.nudge_selected(0.0, -1.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeDown, window, cx| {
                this.nudge_selected(0.0, 1.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeLeft, window, cx| {
                this.nudge_selected(-1.0, 0.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeRight, window, cx| {
                this.nudge_selected(1.0, 0.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeUpFast, window, cx| {
                this.nudge_selected(0.0, -10.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeDownFast, window, cx| {
                this.nudge_selected(0.0, 10.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeLeftFast, window, cx| {
                this.nudge_selected(-10.0, 0.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NudgeRightFast, window, cx| {
                this.nudge_selected(10.0, 0.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseEditor, window, cx| {
                this.host.close_watermark_editor(window, cx);
            }))
            .on_drop::<ExternalPaths>(cx.listener(Self::on_drop_files))
            .on_scroll(cx.listener(Self::on_canvas_scroll))
            .on_pinch(cx.listener(Self::on_canvas_pinch))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::begin_canvas_gesture))
            .on_mouse_move(cx.listener(Self::move_canvas_gesture))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::end_canvas_gesture))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::end_canvas_gesture))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let (light, dark) =
                            checkerboard_colors(cx.theme().background, cx.theme().foreground);
                        window.paint_quad(fill(bounds, light));
                        let cols = (bounds.size.width.as_f32() / CHECKER_TILE_PX).ceil() as usize;
                        let rows = (bounds.size.height.as_f32() / CHECKER_TILE_PX).ceil() as usize;
                        for row in 0..rows {
                            for col in 0..cols {
                                if (row + col).is_multiple_of(2) {
                                    continue;
                                }
                                let x = bounds.origin.x + px(col as f32 * CHECKER_TILE_PX);
                                let y = bounds.origin.y + px(row as f32 * CHECKER_TILE_PX);
                                let w =
                                    px(CHECKER_TILE_PX.min((bounds.right() - x).as_f32().max(0.0)));
                                let h =
                                    px(CHECKER_TILE_PX
                                        .min((bounds.bottom() - y).as_f32().max(0.0)));
                                if w > px(0.) && h > px(0.) {
                                    window.paint_quad(fill(
                                        Bounds::new(point(x, y), size(w, h)),
                                        dark,
                                    ));
                                }
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .when(!is_empty, |this| {
                this.child(
                    container_query(move |bounds, _, cx| {
                        let Some(stamp) = stamp.clone() else {
                            preview_layout.set(None);
                            return div().size_full().into_any_element();
                        };
                        let viewport_w = bounds.width.as_f32();
                        let viewport_h = bounds.height.as_f32();
                        let world_left = stamp.origin.0 * stamp_scale;
                        let world_top = stamp.origin.1 * stamp_scale;
                        let (zoom, camera_center) = drag_camera.unwrap_or_else(|| {
                            let avail_w = (viewport_w - 56.0).max(40.0);
                            let avail_h = (viewport_h - 56.0).max(40.0);
                            let fit = (avail_w / stamp.logical_size.0.max(1.0))
                                .min(avail_h / stamp.logical_size.1.max(1.0));
                            let zoom = zoom_override.unwrap_or_else(|| fit.clamp(0.25, 2.0));
                            let center = (
                                world_left + stamp.logical_size.0 * 0.5,
                                world_top + stamp.logical_size.1 * 0.5,
                            );
                            (zoom, center)
                        });
                        let stamp_w = stamp.logical_size.0 * zoom;
                        let stamp_h = stamp.logical_size.1 * zoom;
                        let rel_x = viewport_w * 0.5 + (world_left - camera_center.0) * zoom;
                        let rel_y = viewport_h * 0.5 + (world_top - camera_center.1) * zoom;

                        let selected_bounds = selected_id.as_deref().and_then(|id| {
                            stamp
                                .element_bounds
                                .iter()
                                .find(|(candidate, _)| candidate == id)
                                .map(|(_, b)| *b)
                        });
                        let border_color = cx.theme().border;
                        let primary_color = cx.theme().primary;
                        let handle_fill = cx.theme().background;
                        let layout_capture = preview_layout.clone();
                        let snap_guides = snap_guides.clone();

                        div()
                            .relative()
                            .size_full()
                            .child(
                                div()
                                    .absolute()
                                    .left(px(rel_x))
                                    .top(px(rel_y))
                                    .w(px(stamp_w))
                                    .h(px(stamp_h))
                                    .child(
                                        img(stamp.image).size_full().object_fit(ObjectFit::Fill),
                                    ),
                            )
                            .child(
                                canvas(
                                    |_, _, _| (),
                                    move |canvas_bounds, _, window, _| {
                                        let stamp_origin = point(
                                            canvas_bounds.origin.x + px(rel_x),
                                            canvas_bounds.origin.y + px(rel_y),
                                        );
                                        let stamp_size = size(px(stamp_w), px(stamp_h));
                                        layout_capture.set(Some(PreviewLayout {
                                            stamp_origin,
                                            zoom,
                                            camera_center,
                                            stamp_world_origin: (world_left, world_top),
                                        }));
                                        if show_stamp_outline {
                                            paint_rect_outline(
                                                Bounds::new(stamp_origin, stamp_size),
                                                border_color,
                                                window,
                                            );
                                        }
                                        for guide in &snap_guides {
                                            if guide.vertical {
                                                let sx = canvas_bounds.origin.x
                                                    + px(viewport_w * 0.5
                                                        + (guide.world_pos - camera_center.0)
                                                            * zoom);
                                                window.paint_quad(fill(
                                                    Bounds::new(
                                                        point(sx, canvas_bounds.origin.y),
                                                        size(px(1.), canvas_bounds.size.height),
                                                    ),
                                                    primary_color.opacity(0.85),
                                                ));
                                            } else {
                                                let sy = canvas_bounds.origin.y
                                                    + px(viewport_h * 0.5
                                                        + (guide.world_pos - camera_center.1)
                                                            * zoom);
                                                window.paint_quad(fill(
                                                    Bounds::new(
                                                        point(canvas_bounds.origin.x, sy),
                                                        size(canvas_bounds.size.width, px(1.)),
                                                    ),
                                                    primary_color.opacity(0.85),
                                                ));
                                            }
                                        }
                                        if let Some(el_bounds) = selected_bounds {
                                            let rect = Bounds::new(
                                                point(
                                                    stamp_origin.x + px(el_bounds.x * zoom),
                                                    stamp_origin.y + px(el_bounds.y * zoom),
                                                ),
                                                size(
                                                    px(el_bounds.width * zoom),
                                                    px(el_bounds.height * zoom),
                                                ),
                                            );
                                            paint_selection_handles(
                                                rect,
                                                primary_color,
                                                handle_fill,
                                                window,
                                            );
                                        }
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .into_any_element()
                    })
                    .absolute()
                    .inset_0(),
                )
            })
            .when(is_empty, |this| {
                this.child(
                    v_flex()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .p_4()
                        .child(
                            v_flex()
                                .px_4()
                                .py_3()
                                .rounded(cx.theme().radius)
                                .bg(cx.theme().background.opacity(0.92))
                                .border_1()
                                .border_color(cx.theme().border)
                                .items_center()
                                .gap_2()
                                .child(
                                    Label::new(
                                        t!("settings.watermark.editor.empty_title").to_string(),
                                    )
                                    .text_sm(),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(
                                            t!("settings.watermark.editor.empty_desc").to_string(),
                                        ),
                                )
                                .child(h_flex().flex_wrap().justify_center().gap_1().children(
                                    WatermarkStarter::ALL.into_iter().skip(1).map(|starter| {
                                        Button::new(format!("empty-starter-{}", starter.as_str()))
                                            .xsmall()
                                            .outline()
                                            .label(starter.label())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.apply_starter(starter, window, cx);
                                            }))
                                    }),
                                )),
                        ),
                )
            })
            .children(error.map(|error| {
                div()
                    .absolute()
                    .bottom_3()
                    .left_3()
                    .right_3()
                    .px_3()
                    .py_2()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().background.opacity(0.92))
                    .border_1()
                    .border_color(cx.theme().danger)
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error)
            }))
    }

    pub(super) fn render_center_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let stamp_size = self.preview.as_ref().map(|preview| {
            format!(
                "{:.0} × {:.0} px",
                preview.logical_size.0, preview.logical_size.1
            )
        });
        let zoom_pct = self
            .zoom_override
            .or_else(|| self.preview_layout.get().map(|layout| layout.zoom))
            .map_or(100, |z| (z * 100.0).round() as u32);
        let zoom_label = format!("{zoom_pct}%");

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_3()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .when_some(stamp_size, |this, size_text| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(size_text),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("watermark-zoom-out")
                                    .xsmall()
                                    .ghost()
                                    .icon(LucideIcon::ZoomOut)
                                    .tooltip(t!("settings.watermark.editor.zoom_out").to_string())
                                    .accessibility_label(
                                        t!("settings.watermark.editor.zoom_out").to_string(),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_zoom(Some(0.8), cx);
                                    })),
                            )
                            .child(
                                Button::new("watermark-zoom-fit")
                                    .xsmall()
                                    .ghost()
                                    .label(zoom_label)
                                    .tooltip(t!("settings.watermark.editor.zoom_fit").to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_zoom(None, cx);
                                    })),
                            )
                            .child(
                                Button::new("watermark-zoom-in")
                                    .xsmall()
                                    .ghost()
                                    .icon(LucideIcon::ZoomIn)
                                    .tooltip(t!("settings.watermark.editor.zoom_in").to_string())
                                    .accessibility_label(
                                        t!("settings.watermark.editor.zoom_in").to_string(),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_zoom(Some(1.25), cx);
                                    })),
                            ),
                    ),
            )
            .child(self.render_preview(cx))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("settings.watermark.editor.drag_hint").to_string()),
            )
            .into_any_element()
    }

}
