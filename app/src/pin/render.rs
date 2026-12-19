//! GPUI rendering for pinned image windows.

use gpui_kit::component::{ActiveTheme as _, scroll::ScrollableElement as _};
use gpui_kit::{
    InteractiveElement as _, IntoElement, MouseExitEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, canvas, div, fill, point,
    prelude::FluentBuilder as _,
};

use super::*;

impl Render for PinView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let background = theme.background;
        let render_range = self.render_tile_range(window);
        self.request_tile_range(render_range.clone(), cx);
        self.start_tile_worker(cx);

        let viewport_size = window.viewport_size();
        let card_size = self.shadow.inset_size(viewport_size);
        let content_w = if self.scrollable {
            self.natural.width * self.zoom
        } else {
            card_size.width
        };
        let content_h = self.natural.height * self.zoom;
        let scale = self.captured.scale;
        let zoom = self.zoom;

        #[derive(Clone)]
        struct PaintedPinTile {
            top: f32,
            height: f32,
            is_last: bool,
            image: Option<Arc<RenderImage>>,
        }

        let total_tiles = self.tiles.len();
        let painted_tiles: Vec<PaintedPinTile> = render_range
            .clone()
            .filter_map(|id| {
                let tile = self.tiles.get(id)?;
                let top = (tile.y as f32 / scale) * zoom;
                let bottom = ((tile.y + tile.height) as f32 / scale) * zoom;
                Some(PaintedPinTile {
                    top,
                    height: (bottom - top).max(0.0),
                    is_last: id + 1 == total_tiles,
                    image: self.tile_cache.get(&id).cloned(),
                })
            })
            .collect();
        let scrollable = self.scrollable;
        let corner_radius = self.corner_radius;
        let shadow = self.shadow;
        let scroll_handle_for_paint = self.scroll_handle.clone();
        let tiles_canvas = div().absolute().inset_0().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let clip_bounds = if scrollable {
                        let scroll_bounds = scroll_handle_for_paint.bounds();
                        if scroll_bounds.size.width > px(0.0)
                            && scroll_bounds.size.height > px(0.0)
                        {
                            scroll_bounds
                        } else {
                            shadow.card_bounds(window.viewport_size())
                        }
                    } else {
                        bounds
                    };
                    for tile in &painted_tiles {
                        let tile_top = bounds.origin.y + px(tile.top);
                        let tile_bottom = if tile.is_last {
                            bounds.bottom().max(tile_top + px(tile.height))
                        } else {
                            tile_top + px(tile.height)
                        };
                        let tile_rect = Bounds::from_corners(
                            point(bounds.origin.x, tile_top),
                            point(bounds.right(), tile_bottom),
                        );
                        let visible = tile_rect.intersect(&clip_bounds);
                        if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
                            continue;
                        }
                        let radii = tile_corner_radii(visible, clip_bounds, px(corner_radius));
                        window.paint_quad(fill(visible, background).corner_radii(radii));
                        if let Some(image) = &tile.image {
                            let _ = window.paint_image(
                                visible,
                                tile_rect,
                                radii,
                                image.clone(),
                                0,
                                false,
                            );
                        }
                    }
                },
            )
            .size_full(),
        );

        let viewport_geometry = self.viewport_geometry.clone();
        let content_bounds = self.content_bounds.clone();
        let scroll_handle = self.scroll_handle.clone();
        let ocr_overlay = self
            .ocr
            .is_active()
            .then(|| self.render_inline_ocr_overlay(content_w, content_h, &theme, cx))
            .flatten();
        let ocr_bar = self.render_inline_ocr_bar(&theme, cx);
        let toast = self.render_toast(&theme);
        let retry_label = t!("permission.recheck").to_string();
        let error_elements = |range: Range<usize>| {
            range
                .filter_map(|id| {
                    let tile = self.tiles.get(id)?;
                    let error = self.tile_loads.error(id, self.tile_revision)?;
                    let message = format!("{error}\n{retry_label}");
                    Some(
                        div()
                            .id(SharedString::from(format!("pin-tile-error-{id}")))
                            .absolute()
                            .left_0()
                            .top(px((tile.y as f32 / scale) * zoom))
                            .w(content_w)
                            .h(px((tile.height as f32 / scale) * zoom))
                            .bg(background)
                            .border_1()
                            .border_color(theme.danger)
                            .overflow_hidden()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.retry_tile(id, cx);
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
                })
                .collect::<Vec<_>>()
        };
        let geometry = || {
            let viewport_geometry = viewport_geometry.clone();
            let content_bounds = content_bounds.clone();
            let scroll_handle = scroll_handle.clone();
            div().absolute().inset_0().child(
                canvas(
                    move |bounds, _, _cx| {
                        content_bounds.set(Some(bounds));
                        let viewport = scroll_handle.bounds();
                        let visible_top = if scrollable {
                            (viewport.top() - bounds.top()).as_f32()
                        } else {
                            0.0
                        };
                        viewport_geometry.set(Some((visible_top, scroll_handle.offset().y)));
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
        };

        let pin_card = div()
            .id("pin-card")
            .absolute()
            .left(px(self.shadow.left))
            .top(px(self.shadow.top))
            .w(card_size.width)
            .h(card_size.height)
            .when(self.corner_radius > 0.0, |this| {
                this.rounded(px(self.corner_radius)).overflow_hidden()
            })
            .opacity(self.opacity)
            .when(self.ocr.is_active(), |this| this.cursor_default())
            .when(!self.ocr.is_active(), |this| this.cursor_move())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(if self.scrollable {
                let content = div()
                    .id("pin-content")
                    .relative()
                    .w(content_w)
                    .h(content_h)
                    .child(tiles_canvas)
                    .child(geometry())
                    .when_some(ocr_overlay, |this, overlay| this.child(overlay))
                    .children(error_elements(render_range));
                div()
                    .id("pin-scroll-wrap")
                    .size_full()
                    .relative()
                    .child(
                        div()
                            .id("pin-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .child(content),
                    )
                    .vertical_scrollbar(&self.scroll_handle)
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .child(tiles_canvas)
                    .child(geometry())
                    .when_some(ocr_overlay, |this, overlay| this.child(overlay))
                    .children(error_elements(render_range))
                    .into_any_element()
            })
            .when_some(ocr_bar, |this, bar| this.child(bar))
            .when_some(toast, |this, toast| this.child(toast))
            .when_some(self.tile_layout_error.as_ref(), |this, error| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(error.clone()),
                )
            });

        div()
            .id("pin")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .on_action(cx.listener(|this, _: &EscapePin, window, cx| {
                if this.ocr.is_active() {
                    this.exit_inline_ocr(cx);
                } else {
                    crate::ocr_view::text_panel_window::close_companion_window(
                        &mut this.ocr_text_window,
                        cx,
                    );
                    crate::overlay::close_window(window);
                }
            }))
            .on_action(cx.listener(|this, _: &ClosePin, window, cx| {
                crate::ocr_view::text_panel_window::close_companion_window(
                    &mut this.ocr_text_window,
                    cx,
                );
                crate::overlay::close_window(window);
            }))
            .on_action(cx.listener(|this, _: &CopyPin, _, cx| {
                if this.ocr.is_active() {
                    this.copy_inline_ocr_text(cx);
                } else {
                    this.copy_image(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyPinImage, _, cx| this.copy_image(cx)))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::edit))
            .on_action(cx.listener(|this, _: &RecognizePin, window, cx| {
                this.toggle_inline_ocr(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, w, cx| this.set_zoom(this.zoom * 1.25, w, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, w, cx| this.set_zoom(this.zoom / 1.25, w, cx)))
            .on_action(cx.listener(|this, _: &ResetZoom, w, cx| this.set_zoom(1.0, w, cx)))
            .on_action(cx.listener(|this, _: &Opacity100, _, cx| this.set_opacity(1.0, cx)))
            .on_action(cx.listener(|this, _: &Opacity80, _, cx| this.set_opacity(0.8, cx)))
            .on_action(cx.listener(|this, _: &Opacity60, _, cx| this.set_opacity(0.6, cx)))
            .on_action(cx.listener(|this, _: &Opacity40, _, cx| this.set_opacity(0.4, cx)))
            .on_key_down(cx.listener(|this, event, _, cx| this.inline_ocr_key_down(event, cx)))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_exit(cx.listener(|this, _: &MouseExitEvent, _, cx| {
                if this.ocr.clear_hover() {
                    cx.notify();
                }
            }))
            .when(self.shadow.is_enabled(), |this| {
                this.child(render_pin_shadow(
                    viewport_size,
                    self.shadow,
                    self.corner_radius,
                    self.opacity,
                ))
            })
            .child(pin_card)
    }
}
