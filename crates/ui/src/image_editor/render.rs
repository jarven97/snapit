//! Root `Render` implementation for `ImageEditorView` (viewport + tiled canvas).

use gpui_kit::component::{
    ActiveTheme as _,
    scroll::{ScrollableElement as _, ScrollbarAxis},
    v_flex,
};
use gpui_kit::{
    Context, CursorStyle, ElementInputHandler, InteractiveElement as _, IntoElement, MouseButton,
    ObjectFit, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window, canvas, div, img, prelude::FluentBuilder as _, px,
};
use snapit_annotate as annotate;

use super::geometry::visible_tile_range;
use super::{
    ActualSize, CONTEXT, CancelEditor, CopyResult, FitWidth, ImageEditorView, MAX_ZOOM, MIN_ZOOM,
    RedoEdit, SaveResult, TILE_OVERSCAN, UndoEdit, VIEWPORT_PADDING_PX, ZoomIn, ZoomOut,
};

impl Render for ImageEditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_style_controls(window, cx);
        let theme = cx.theme().clone();
        let current = self.annotations.tool();
        let can_undo = self.annotations.can_undo();
        let cropped = self.is_cropped();
        let show_crop = self.crop_mode || cropped;

        let (img_w, img_h) = self.image.dimensions();
        let logical_w = img_w as f32 / self.scale;
        let logical_h = img_h as f32 / self.scale;
        let disp_w = (logical_w * self.zoom).max(1.0);
        let disp_h = (logical_h * self.zoom).max(1.0);
        let render_tile_range = self.render_tile_range(img_h);
        self.start_tile_worker(cx);

        let cropped_w = self.crop.width();
        let cropped_h = self.crop.height();
        let size_badge =
            t!("image_editor.size", width = cropped_w, height = cropped_h).to_string();
        let zoom_pct = format!("{}%", (self.zoom * 100.0).round() as u32);
        let viewport_cursor = if self.pan_drag.is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        };
        let canvas_cursor = if self.pan_drag.is_some() {
            CursorStyle::ClosedHand
        } else if self.pan_mode || self.space_panning {
            CursorStyle::OpenHand
        } else if self.ocr_is_active() {
            if self.ocr_has_hovered_block() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::Arrow
            }
        } else if let Some(drag) = self.crop_drag {
            drag.handle.cursor()
        } else {
            CursorStyle::Crosshair
        };

        let image = self.image.clone();
        let layer = self.annotations.clone();
        let scale = self.scale;
        let zoom = self.zoom;
        let mosaics = self.mosaics.clone();
        let canvas_bounds_slot = self.canvas_bounds.clone();
        let requested_tile_range = self.requested_tile_range.clone();
        let viewport_geometry = self.viewport_geometry.clone();
        let scroll_handle = self.scroll_handle.clone();
        let annotation_scroll_handle = scroll_handle.clone();
        let ime_focus = self.focus_handle.clone();
        let view_entity = cx.entity();
        let tile_view = view_entity.downgrade();
        let style_delete_view = view_entity.clone();

        let fit_w_zoom = {
            let vw = (window.viewport_size().width.as_f32() - 64.0).max(200.0);
            (vw / logical_w).clamp(0.15, 1.0)
        };
        let style_left = if self.host.image_editor_capabilities().show_window_titlebar {
            px(if cfg!(target_os = "macos") { 80.0 } else { 12.0 }
                + if window.is_fullscreen() { 12.0 } else { 0.0 })
        } else {
            px(12.0)
        };

        v_flex()
            .id("image-editor")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(|this, _: &CopyResult, _, cx| {
                if this.ocr_is_active() {
                    this.ocr_copy_text(cx);
                } else {
                    this.copy_result(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SaveResult, _, cx| this.save_result(cx)))
            .on_action(cx.listener(|this, _: &UndoEdit, _, cx| {
                this.annotations.undo();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &RedoEdit, _, cx| {
                this.annotations.redo();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CancelEditor, window, cx| {
                if this.ocr_is_active() {
                    this.ocr_exit(cx);
                } else if this.annotations.is_typing() || this.annotations.is_drawing_multi_arrow() {
                    this.annotations.cancel_draft();
                    cx.notify();
                } else {
                    this.ocr_on_close(cx);
                    this.remember_if_unrecorded(cx);
                    this.host.close_image_editor(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
                this.apply_zoom_at((this.zoom * 1.25).min(MAX_ZOOM), None, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
                this.apply_zoom_at((this.zoom / 1.25).max(MIN_ZOOM), None, cx);
            }))
            .on_action(cx.listener(|this, _: &ActualSize, _, cx| {
                this.apply_zoom_at(1.0, None, cx);
            }))
            .on_action(cx.listener(move |this, _: &FitWidth, _, cx| {
                this.apply_zoom_at(fit_w_zoom, None, cx);
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_mouse_move(cx.listener(Self::on_canvas_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_canvas_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_canvas_mouse_up))
            .child(self.render_title_bar(
                current,
                can_undo,
                cropped,
                view_entity.clone(),
                &theme,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("image-editor-viewport")
                            .size_full()
                            .overflow_scroll()
                            .track_scroll(&self.scroll_handle)
                            .cursor(viewport_cursor)
                            .on_pinch(cx.listener(Self::on_viewport_pinch))
                            .on_scroll(cx.listener(Self::on_viewport_scroll_wheel))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(Self::on_viewport_left_down),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(Self::on_viewport_middle_down),
                            )
                            .child(
                                div()
                                    .min_w_full()
                                    .w(px((disp_w + VIEWPORT_PADDING_PX * 2.0).max(1.0)))
                                    .p_6()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .id("image-editor-canvas")
                                            .flex_none()
                                            .relative()
                                            .w(px(disp_w))
                                            .h(px(disp_h))
                                            .shadow_md()
                                            .border_1()
                                            .border_color(theme.border)
                                            .cursor(canvas_cursor)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(Self::on_canvas_mouse_down),
                                            )
                                            .child(div().absolute().inset_0().children(
                                                render_tile_range.clone().filter_map(|ix| {
                                                    self.tiles.get(ix).map(|tile| {
                                                        let tile_h =
                                                            (tile.height as f32 / scale) * zoom;
                                                        div()
                                                            .id(("ed-tile", tile.id))
                                                            .absolute()
                                                            .left_0()
                                                            .top(px((tile.y as f32 / scale) * zoom))
                                                            .w(px(disp_w))
                                                            .h(px(tile_h))
                                                            .bg(theme.background)
                                                            .when_some(
                                                                self.tile_cache.get(&tile.id),
                                                                |tile, render| {
                                                                    tile.child(
                                                                        img(render.clone())
                                                                            .w_full()
                                                                            .h_full()
                                                                            .object_fit(
                                                                                ObjectFit::Fill,
                                                                            ),
                                                                    )
                                                                },
                                                            )
                                                    })
                                                }),
                                            ))
                                            .child(
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .overflow_hidden()
                                                    .child(
                                                        canvas(
                                                            move |bounds, _, cx| {
                                                                canvas_bounds_slot
                                                                    .set(Some(bounds));
                                                                let viewport =
                                                                    scroll_handle.bounds();
                                                                let visible_top = (viewport.top()
                                                                    - bounds.top())
                                                                .as_f32();
                                                                viewport_geometry.set(Some((
                                                                    visible_top,
                                                                    scroll_handle.offset().y,
                                                                )));
                                                                let range = visible_tile_range(
                                                                    img_w,
                                                                    img_h,
                                                                    scale,
                                                                    zoom,
                                                                    visible_top
                                                                        ..visible_top
                                                                            + viewport
                                                                                .size
                                                                                .height
                                                                                .as_f32(),
                                                                    TILE_OVERSCAN,
                                                                );
                                                                let range_key =
                                                                    (range.start, range.end);
                                                                if requested_tile_range.get()
                                                                    != Some(range_key)
                                                                {
                                                                    requested_tile_range
                                                                        .set(Some(range_key));
                                                                    cx.defer(move |cx| {
                                                                        tile_view
                                                                            .update(cx, |this, cx| {
                                                                                this.set_tile_range(
                                                                                    range, cx,
                                                                                );
                                                                            })
                                                                            .ok();
                                                                    });
                                                                }
                                                            },
                                                            move |bounds, _, window, cx| {
                                                                let viewport =
                                                                    annotation_scroll_handle
                                                                        .bounds();
                                                                let visible_top = (viewport.top()
                                                                    - bounds.top())
                                                                .as_f32();
                                                                let clip = [
                                                                    0.0,
                                                                    visible_top / zoom,
                                                                    logical_w,
                                                                    (visible_top
                                                                        + viewport
                                                                            .size
                                                                            .height
                                                                            .as_f32())
                                                                        / zoom,
                                                                ];
                                                                let mut guard = mosaics.lock().ok();
                                                                let mut fallback =
                                                                    annotate::MosaicCache::default(
                                                                    );
                                                                let cache = guard
                                                                    .as_deref_mut()
                                                                    .unwrap_or(&mut fallback);
                                                                let source = layer
                                                                    .needs_source()
                                                                    .then_some(
                                                                        annotate::MosaicSource::source(
                                                                            &image, 1,
                                                                        ),
                                                                    );
                                                                if source.is_none() {
                                                                    cache.clear();
                                                                }
                                                                annotate::paint_layer_zoomed_clipped(
                                                                    &layer,
                                                                    bounds.origin,
                                                                    scale,
                                                                    zoom,
                                                                    clip,
                                                                    source,
                                                                    cache,
                                                                    window,
                                                                    cx,
                                                                );
                                                                if layer.is_typing() {
                                                                    window.handle_input(
                                                                        &ime_focus,
                                                                        ElementInputHandler::new(
                                                                            bounds,
                                                                            view_entity.clone(),
                                                                        ),
                                                                        cx,
                                                                    );
                                                                }
                                                            },
                                                        )
                                                        .size_full(),
                                                    ),
                                            )
                                            .children(render_tile_range.filter_map(|ix| {
                                                let tile = self.tiles.get(ix)?;
                                                let error = self
                                                    .tile_loads
                                                    .error(ix, self.tile_revision)?;
                                                let message =
                                                    format!("{error}\n{}", t!("permission.recheck"));
                                                Some(
                                                    div()
                                                        .id(("ed-tile-error", tile.id))
                                                        .absolute()
                                                        .left_0()
                                                        .top(px((tile.y as f32 / scale) * zoom))
                                                        .w(px(disp_w))
                                                        .h(px((tile.height as f32 / scale) * zoom))
                                                        .bg(theme.background)
                                                        .border_1()
                                                        .border_color(theme.danger)
                                                        .overflow_hidden()
                                                        .cursor_pointer()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(move |this, _, _, cx| {
                                                                this.retry_tile(ix, cx);
                                                                cx.stop_propagation();
                                                            }),
                                                        )
                                                        .child(
                                                            div()
                                                                .size_full()
                                                                .flex()
                                                                .flex_col()
                                                                .items_center()
                                                                .justify_center()
                                                                .gap_1()
                                                                .p_2()
                                                                .text_xs()
                                                                .text_color(theme.danger)
                                                                .child(message),
                                                        ),
                                                )
                                            }))
                                            .when_some(
                                                self.tile_layout_error.as_ref(),
                                                |this, error| {
                                                    this.child(
                                                        div()
                                                            .absolute()
                                                            .inset_0()
                                                            .bg(theme.background)
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .p_4()
                                                            .text_sm()
                                                            .text_color(theme.danger)
                                                            .child(error.clone()),
                                                    )
                                                },
                                            )
                                            .when(show_crop, |this| {
                                                this.child(self.render_crop_overlay(
                                                    disp_w, disp_h, cropped, &theme, cx,
                                                ))
                                            })
                                            .when_some(
                                                self.ocr
                                                    .as_deref()
                                                    .and_then(|ocr| ocr.render_overlay(self, &theme, cx)),
                                                |this, layer| this.child(layer),
                                            ),
                                    ),
                            ),
                    )
                    .scrollbar(&self.scroll_handle, ScrollbarAxis::Both)
                    .when(
                        self.style_open || self.annotations.selected().is_some(),
                        |this| {
                            this.child(self.render_style_popover(
                                style_left,
                                style_delete_view,
                                &theme,
                            ))
                        },
                    )
                    .when_some(
                        self.ocr
                            .as_deref()
                            .and_then(|ocr| ocr.render_bar(self, &theme, cx)),
                        |this, bar| this.child(bar),
                    )
                    .child(self.render_zoom_hud(size_badge, zoom_pct, fit_w_zoom, &theme, cx)),
            )
            .when_some(self.toast.as_ref(), |this, msg| {
                this.child(render_toast(msg, &theme))
            })
    }
}

fn render_toast(msg: &SharedString, theme: &gpui_kit::component::Theme) -> impl IntoElement {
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
