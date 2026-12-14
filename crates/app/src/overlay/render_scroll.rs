use super::*;
use super::paint::*;
use super::toolbar::*;

impl OverlayView {
    pub(super) fn selection_watermark_preview(
        &self,
        multi: bool,
        composed: bool,
        cx: &App,
    ) -> Option<SelectionWatermarkPreview> {
        let config = &AppSettings::get(cx).watermark;
        if !config.target_enabled(WatermarkTarget::Screenshot) || (multi && !composed) {
            self.watermark_preview.borrow_mut().take();
            return None;
        }
        let Some(preset) = config.preset(WatermarkTarget::Screenshot) else {
            self.watermark_preview.borrow_mut().take();
            return None;
        };
        let session = self.session.read(cx);
        let key = session.crop_key()?;
        if let Some(cached) = self.watermark_preview.borrow().as_ref()
            && cached.key.0 == key
            && cached.key.1 == *preset
        {
            return cached.result.clone().ok().flatten();
        }
        let preset = preset.clone();
        let result = (|| -> std::result::Result<Option<SelectionWatermarkPreview>, String> {
            let (width, height, scale) = session
                .selection_pixel_dimensions()
                .ok_or_else(|| "selection pixels are unavailable".to_string())?;
            if width == 0 || height == 0 {
                return Ok(None);
            }
            let spec = crate::export::watermark_spec(&preset, AppSettings::watermark_dir(cx))
                .map_err(|err| err.to_string())?;
            let layer = spec
                .rasterize(width, height, scale)
                .map_err(|err| err.to_string())?;
            let Some(bbox) = layer.bounding_box() else {
                return Ok(None);
            };
            // Allocate only the watermark's union bounding box rather than a
            // full-selection 5K transparent buffer.
            let mut pixels = RgbaImage::new(bbox.width, bbox.height);
            layer.apply_sdr_mut_offset(&mut pixels, bbox.x, bbox.y);
            Ok(Some(SelectionWatermarkPreview {
                image: crate::session::render_image(&pixels),
                left_ratio: bbox.x as f32 / width as f32,
                top_ratio: bbox.y as f32 / height as f32,
                width_ratio: bbox.width as f32 / width as f32,
                height_ratio: bbox.height as f32 / height as f32,
            }))
        })();
        if let Err(error) = &result {
            log::warn!("selection watermark preview failed: {error}");
        }
        self.watermark_preview
            .replace(Some(SelectionWatermarkCache {
                key: (key, preset),
                result: result.clone(),
            }));
        result.ok().flatten()
    }
}

impl OverlayView {
    pub(super) fn render_scroll_annotation(
        &mut self,
        selection: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(controller) = self.scroll_controller() else {
            return recording_frame(
                selection,
                Bounds::new(Default::default(), window.viewport_size()),
                window.scale_factor(),
                false,
                None,
                &[],
                cx,
            );
        };
        self.sync_style_controls(window, cx);
        let Some((origin_y, scale, paused, revision)) =
            controller.read(cx).scroll_annotation_state()
        else {
            return recording_frame(
                selection,
                Bounds::new(Default::default(), window.viewport_size()),
                window.scale_factor(),
                false,
                None,
                &[],
                cx,
            );
        };
        let Some(layer) = controller.read(cx).scroll_annotations().cloned() else {
            self.sync_typing_window(false, window, cx);
            return div().into_any_element();
        };
        self.sync_typing_window(layer.is_typing(), window, cx);
        let Some(snap) = controller.read(cx).scroll_snapshot() else {
            return div().into_any_element();
        };
        let preview_visible = controller.read(cx).is_scroll_preview_visible();
        let finishing = controller.read(cx).is_finishing_scroll();
        let can_act = !finishing;
        let can_export = snap.started && !finishing;
        let viewport = Bounds::new(Default::default(), window.viewport_size());
        let theme = cx.theme().clone();
        let current = layer.tool();
        let can_undo = layer.can_undo();
        let style = layer.style();
        let arrow_style = layer.arrow_style();
        let active = layer.active_tool();
        let picked = layer.selected().is_some();
        let bar_size = self.toolbar_bounds.get().map_or(
            size(
                px(crate::scroll_bar::SCROLL_BAR_SIZE.0),
                px(crate::scroll_bar::SCROLL_BAR_SIZE.1),
            ),
            |bounds| bounds.size,
        );
        let fallback_origin = controller
            .read(cx)
            .scroll_bar_local_origin()
            .unwrap_or_else(|| toolbar_origin(selection, viewport, bar_size.height.as_f32()));
        let bar_origin = clamp_toolbar_origin_with_size(
            self.toolbar_position.unwrap_or(fallback_origin),
            viewport.size,
            bar_size,
        );
        let style_row_size = style_row_size_from_measurement(self.style_bounds.get());
        let style_origin = style_row_origin(bar_origin, viewport.size, bar_size, style_row_size);
        let style_offset = style_origin - bar_origin;
        let style_bounds = self.style_bounds.clone();
        let render_image = match &self.scroll_pause_render {
            Some((cached_rev, cached_img)) if *cached_rev == revision => cached_img.clone(),
            _ => {
                let image = crate::session::render_image(&paused);
                self.scroll_pause_render = Some((revision, image.clone()));
                image
            }
        };
        let paint_cache = self.paint_cache.clone();
        let overlay = cx.entity();
        let focus_handle = self.focus_handle.clone();
        let canvas_layer = layer.clone();
        let canvas_origin_y = origin_y;
        let canvas_scale = scale;
        let canvas_paused = paused.clone();
        let canvas_revision = revision;
        let width = paused.width() as f32 / scale;
        let height = paused.height() as f32 / scale;

        let select_controller = controller.clone();
        let drag_overlay = overlay.clone();
        let on_delete = picked.then(|| -> capture_toolbar::DeleteHandler {
            let controller = controller.clone();
            Box::new(move |_, _, cx| {
                controller.update(cx, |controller, cx| controller.delete_scroll_annotation(cx));
            })
        });
        let style_card = capture_toolbar::toolbar_card(&theme)
            .absolute()
            .h(px(STYLE_ROW_HEIGHT))
            .left(style_offset.x)
            .top(style_offset.y)
            .occlude()
            .cursor_default()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                canvas(
                    move |bounds, _, _| style_bounds.set(Some(bounds)),
                    |_, _, _, _| (),
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .child(capture_toolbar::render_annotation_style_bar(
                "scroll-ann-style",
                active,
                style.size,
                &self.color_picker,
                &self.size_sliders[active.style_index()],
                Some(capture_toolbar::ArrowStyleControls {
                    current_rect_style: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::RectStyle::Outline, Layer::rect_style),
                    on_select_rect_style: {
                        let rect_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            rect_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_rect_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current: arrow_style,
                    on_select: {
                        let arrow_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            arrow_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_arrow_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current_line_style: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::LineStyle::Solid, Layer::line_style),
                    on_select_line_style: {
                        let line_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            line_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_line_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current_pen_style: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::PenStyle::Normal, Layer::pen_style),
                    on_select_pen_style: {
                        let pen_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            pen_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_pen_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current_mosaic_style: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::MosaicStyle::PixelRect, Layer::mosaic_style),
                    on_select_mosaic_style: {
                        let mosaic_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            mosaic_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_mosaic_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current_text_style: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::TextStyle::Plain, Layer::text_style),
                    on_select_text_style: {
                        let text_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            text_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_text_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current_text_font: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::TextFont::System, Layer::text_font),
                    on_select_text_font: {
                        let font_overlay = overlay.clone();
                        Box::new(move |font, _, _, cx| {
                            font_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_text_font(font, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current_step_style: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::StepStyle::Number, Layer::step_style),
                    on_select_step_style: {
                        let step_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            step_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_step_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    on_reset_step: Some({
                        let reset_overlay = overlay.clone();
                        Box::new(move |_, _, cx| {
                            reset_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.reset_scroll_annotation_step_counter(cx)
                                    });
                                }
                            });
                        })
                    }),
                    current_spotlight_style: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::SpotlightStyle::Rect, Layer::spotlight_style),
                    on_select_spotlight_style: {
                        let spotlight_overlay = overlay.clone();
                        Box::new(move |style, _, _, cx| {
                            spotlight_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_spotlight_style(style, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                    current_path: controller
                        .read(cx)
                        .scroll_annotations()
                        .map_or(crate::annotate::ArrowPath::Curve, Layer::arrow_path),
                    on_select_path: {
                        let path_overlay = overlay.clone();
                        Box::new(move |path, _, _, cx| {
                            path_overlay.update(cx, |this, cx| {
                                if let Some(controller) = this.scroll_controller() {
                                    controller.update(cx, |controller, cx| {
                                        controller.set_scroll_annotation_arrow_path(path, cx)
                                    });
                                    this.schedule_style_persist(cx);
                                }
                            });
                        })
                    },
                }),
                on_delete,
                &theme,
            ));
        let toolbar_bounds = self.toolbar_bounds.clone();
        let bar_card = crate::scroll_bar::render_scroll_bar_card(
            controller.clone(),
            &snap,
            &AppSettings::get(cx).annotations,
            &AppSettings::get(cx).capture.toolbar,
            Some(current),
            preview_visible,
            can_act,
            can_export,
            can_undo,
            "scroll-ann-bar",
            move |tool, _, _, cx| {
                let should_finish = {
                    let layer = select_controller.read(cx).scroll_annotations();
                    layer.is_some_and(|l| l.tool() == tool && l.selected().is_none())
                };
                select_controller.update(cx, |controller, cx| {
                    if should_finish {
                        controller.finish_scroll_annotation(cx);
                    } else {
                        controller.set_scroll_annotation_tool(tool, cx);
                    }
                });
            },
            move |event, _, cx| {
                drag_overlay.update(cx, |this, _| {
                    this.toolbar_drag = Some(ToolbarDrag {
                        grab: event.position - bar_origin,
                        press: event.position,
                        active: false,
                    });
                });
                cx.stop_propagation();
            },
            None,
            &theme,
        )
        .relative()
        .child(
            canvas(
                move |bounds, _, _| toolbar_bounds.set(Some(bounds)),
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .shadow_md()
        .occlude()
        .cursor_default()
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
            if this.handle_toolbar_drag_move(event, window, cx) {
                cx.stop_propagation();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.toolbar_drag.take().is_some() {
                    cx.notify();
                }
            }),
        );
        let annotation_bar = div()
            .id("scroll-annotation-bar")
            .absolute()
            .left(bar_origin.x)
            .top(bar_origin.y)
            .flex()
            .flex_col()
            .items_start()
            .child(bar_card)
            .child(style_card);

        div()
            .id("scroll-annotation-overlay")
            .key_context(if layer.is_typing() {
                TYPING_CONTEXT
            } else {
                CONTEXT
            })
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor_crosshair()
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                let Some(controller) = this.scroll_controller() else {
                    return;
                };
                if controller
                    .read(cx)
                    .scroll_annotations()
                    .is_some_and(|layer| layer.is_typing() || layer.is_drawing_multi_arrow())
                {
                    controller.update(cx, |controller, cx| {
                        controller.cancel_scroll_annotation_draft(cx)
                    });
                } else {
                    controller.update(cx, |controller, cx| controller.finish_scroll_annotation(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ConfirmSelection, _, cx| {
                let Some(controller) = this.scroll_controller() else {
                    return;
                };
                if controller
                    .read(cx)
                    .scroll_annotations()
                    .is_some_and(|layer| layer.is_typing() || layer.is_drawing_multi_arrow())
                {
                    controller.update(cx, |controller, cx| controller.commit_scroll_annotation(cx));
                } else {
                    controller.update(cx, |controller, cx| controller.finish_scroll_annotation(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &UndoAnnotations, _, cx| {
                if let Some(controller) = this.scroll_controller() {
                    controller.update(cx, |controller, cx| controller.undo_scroll_annotation(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &RedoAnnotations, _, cx| {
                if let Some(controller) = this.scroll_controller() {
                    controller.update(cx, |controller, cx| controller.redo_scroll_annotation(cx));
                }
            }))
            .on_key_down(cx.listener(Self::on_annotation_key))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_right_mouse_up))
            .child(recording_frame(selection, viewport, scale, false, None, &[], cx))
            .child(
                div()
                    .absolute()
                    .left(selection.origin.x)
                    .top(selection.origin.y)
                    .w(selection.size.width)
                    .h(selection.size.height)
                    .overflow_hidden()
                    .child(
                        img(render_image)
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(ObjectFit::Fill),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let clip = [
                                    0.0,
                                    canvas_origin_y as f32 / canvas_scale,
                                    width,
                                    canvas_origin_y as f32 / canvas_scale + height,
                                ];
                                let source = canvas_layer.needs_source().then(|| {
                                    annotate::MosaicSource::source_at_with_ratio(
                                        &canvas_paused,
                                        canvas_revision,
                                        [0.0, canvas_origin_y as f32 / canvas_scale],
                                        canvas_scale,
                                    )
                                });
                                let mut cache = paint_cache.lock().ok();
                                let mut fallback = annotate::MosaicCache::default();
                                let mosaics = cache
                                    .as_deref_mut()
                                    .map_or(&mut fallback, |cache| &mut cache.mosaics);
                                annotate::paint_layer_zoomed_clipped(
                                    &canvas_layer,
                                    bounds.origin
                                        - point(px(0.), px(canvas_origin_y as f32 / canvas_scale)),
                                    canvas_scale,
                                    1.0,
                                    clip,
                                    source,
                                    mosaics,
                                    window,
                                    cx,
                                );
                                if canvas_layer.is_typing() {
                                    window.handle_input(
                                        &focus_handle,
                                        ElementInputHandler::new(bounds, overlay.clone()),
                                        cx,
                                    );
                                }
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    ),
            )
            .child(annotation_bar)
            .when(self.toolbar_drag.is_some_and(|drag| drag.active), |this| {
                this.child(
                    div()
                        .id("toolbar-drag-shield")
                        .absolute()
                        .inset_0()
                        .size_full()
                        .cursor_grabbing()
                        .on_mouse_move(cx.listener(|this, event, window, cx| {
                            this.handle_toolbar_drag_move(event, window, cx);
                            cx.stop_propagation();
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.toolbar_drag = None;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                )
            })
            .into_any_element()
    }
}

