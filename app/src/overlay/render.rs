use super::*;
use super::paint::*;

impl Render for OverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(selection) = self.recording {
            if self.scroll_annotation.is_some() {
                return self.render_scroll_annotation(selection, window, cx);
            }
            let viewport = Bounds::new(Default::default(), window.viewport_size());
            return recording_frame(
                selection,
                viewport,
                window.scale_factor(),
                self.live_warning,
                self.recording_click_effect,
                &self.recording_clicks,
                cx,
            );
        }
        self.sync_style_controls(window, cx);
        self.ocr_text_panel.sync_if_needed(&self.ocr, window, cx);
        let typing = self.typing(cx);
        self.sync_typing_window(typing, window, cx);
        let session = self.session.read(cx);
        let Some(frame) = session.frame(self.frame_ix) else {
            return div().into_any_element();
        };
        let image = frame.image().clone();
        let scale = frame.physical_scale();
        let physical_size = |bounds| frame.physical_size(bounds);
        let local_selection = session.selection().and_then(|selection| {
            session
                .selection_bounds_in_frame(selection, self.frame_ix)
                .map(|bounds| (selection, bounds))
        });
        let other_monitor_selected = session.selection().is_some() && local_selection.is_none();
        let selections_on_frame: Vec<Bounds<Pixels>> = session
            .selection_bounds_on_frame(self.frame_ix)
            .into_iter()
            .map(|bounds| snap_bounds(bounds, scale))
            .collect();
        let intent = session.intent();
        let hint = intent.hint();
        let committed = local_selection.filter(|(selection, _)| !selection.is_dragging());
        let selection_bounds = local_selection.map(|(_, bounds)| snap_bounds(bounds, scale));
        let committed_bounds = committed.map(|(_, bounds)| snap_bounds(bounds, scale));
        let show_toolbar = session.toolbar_frame_ix() == Some(self.frame_ix);
        let cross_display = session.is_cross_display_selection();
        let hover_bounds = session
            .hover_bounds(self.frame_ix)
            .map(|bounds| snap_bounds(bounds, scale));
        let collecting = session.collecting();
        let composed = session.is_composed();
        let multi = session.multi_selection();
        let watermark_preview = committed_bounds.and_then(|_| {
            (intent == CaptureIntent::Choose)
                .then(|| self.selection_watermark_preview(multi, composed, cx))
                .flatten()
        });
        // Crosshair only while a region can still be drawn. Once the region is
        // locked the arrow comes back; over an annotation a hand says the
        // press will pick it instead of drawing.
        let cursor = if let Some(handle) = self.hover_handle {
            resize_cursor(Some(handle))
        } else if self.ocr.is_active() {
            if self.ocr.hovered_qr().is_some() {
                CursorStyle::Arrow
            } else if self.ocr.hovered_block().is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::Arrow
            }
        } else if self.hover_shape {
            CursorStyle::OpenHand
        } else if collecting || committed.is_none() {
            // A Shift collection keeps the crosshair: the next drag adds
            // another region rather than annotating the finished one.
            CursorStyle::Crosshair
        } else {
            CursorStyle::Arrow
        };
        // The region a Shift-click would remove, drawn in the danger color.
        let remove_bounds = if collecting {
            self.pointer
                .and_then(|position| session.selection_at(self.frame_ix, position))
                .map(|selection| snap_bounds(selection.bounds(), scale))
        } else {
            None
        };
        // Before a selection is committed (or while collecting), the hovered
        // target is lit like a selection so it reads as the region a click
        // would capture. A finished selection stops those previews.
        let mut mask_holes = selections_on_frame.clone();
        mask_holes.extend(hover_bounds);
        // Before a selection exists, the hovered window previews like one.
        let preview_bounds = hover_bounds.or(selection_bounds);
        let toast = self.toast.clone();
        let hover_window_record = matches!(intent, CaptureIntent::Record(_))
            && session.hover_is_single_window(self.frame_ix);
        let size_label = preview_bounds
            .filter(|_| hover_bounds.is_some() || show_toolbar)
            .map(|bounds| {
                if cross_display
                    && hover_bounds.is_none()
                    && let Some((w, h, _)) = session.selection_pixel_dimensions()
                {
                    return format!("{w} × {h}");
                }
                let (w, h) = physical_size(bounds);
                if hover_window_record {
                    format!("{} · {w} × {h}", t!("recording.window_badge"))
                } else {
                    format!("{w} × {h}")
                }
            });
        let viewport = Bounds::new(Default::default(), window.viewport_size());
        let shadows = selection_shadow(AppSettings::get(cx).capture.selection_shadow);
        let theme = cx.theme();
        let (ring, label_bg, label_fg, muted, radius, toast_border, danger) = (
            theme.primary,
            theme.popover,
            theme.popover_foreground,
            theme.muted_foreground,
            theme.radius,
            theme.border,
            theme.danger,
        );
        let collect_hint = if remove_bounds.is_some() {
            t!("session.hint.collect_remove").to_string()
        } else {
            t!("session.hint.collect").to_string()
        };
        let session_entity = self.session.clone();
        let paint_cache = self.paint_cache.clone();
        let frame_ix = self.frame_ix;
        let overlay = cx.entity();
        let ime_focus = self.focus_handle.clone();
        let has_selection = session.selection().is_some();
        let magnifier = self.render_magnifier(viewport, cx);
        let ocr_text_panel = self.render_ocr_text_panel(
            committed_bounds,
            viewport,
            &cx.theme().clone(),
            cx,
        );

        // Shift is the multi-select modifier: holding it collects regions and
        // releasing it finishes, like Xnip's multiple-window capture.
        let collect_session = self.session.clone();
        div()
            .id("capture-overlay")
            .key_context(if typing { TYPING_CONTEXT } else { CONTEXT })
            .track_focus(&self.focus_handle)
            .on_modifiers_changed(move |event, _, cx| {
                collect_session.update(cx, |session, cx| {
                    session.set_collecting(event.modifiers.shift, cx)
                });
            })
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                if this.ocr_text_panel.is_open() {
                    this.close_ocr_text_panel(window, cx);
                    return;
                }
                if this.ocr.is_active() {
                    this.exit_inline_ocr(cx);
                    return;
                }
                if this.typing(cx)
                    || this.session.read(cx).annotations().is_drawing_multi_arrow()
                {
                    this.style_open = false;
                    this.session
                        .update(cx, |session, cx| session.cancel_annotation_draft(cx));
                    return;
                }
                // Esc exits the capture in one press; right-click still clears
                // the selection first.
                this.request(SessionCommand::Cancel, cx);
            }))
            .on_action(cx.listener(|this, _: &ConfirmSelection, window, cx| {
                if this.ocr_text_panel.is_focused(window, cx) {
                    return;
                }
                if this.ocr.is_active() {
                    this.copy_inline_ocr_text(cx);
                    return;
                }
                if this.typing(cx)
                    || this.session.read(cx).annotations().is_drawing_multi_arrow()
                {
                    this.style_open = false;
                    this.session
                        .update(cx, |session, _| session.finish_annotations());
                    cx.notify();
                    return;
                }
                this.request(SessionCommand::Copy, cx)
            }))
            .on_action(cx.listener(|this, _: &CopySelection, window, cx| {
                if this.ocr_text_panel.is_focused(window, cx) {
                    return;
                }
                if this.ocr.is_active() {
                    this.copy_inline_ocr_text(cx);
                    return;
                }
                this.request(SessionCommand::Copy, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SaveSelection, _, cx| {
                    this.request(SessionCommand::Save, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &PinSelection, _, cx| this.request(SessionCommand::Pin, cx)),
            )
            .on_action(cx.listener(|this, _: &RecognizeSelection, _, cx| {
                if this.ocr.is_active() {
                    this.exit_inline_ocr(cx);
                } else {
                    this.request(SessionCommand::Recognize, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ScrollCapture, _, cx| {
                if this.session.read(cx).is_composed() {
                    return;
                }
                this.request(SessionCommand::Scroll, cx)
            }))
            .on_action(cx.listener(|this, _: &RecordAnimation, _, cx| {
                if this.session.read(cx).is_composed() {
                    return;
                }
                this.request(
                    SessionCommand::Record(crate::controller::last_animation_format(cx)),
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &RecordVideo, _, cx| {
                if this.session.read(cx).is_composed() {
                    return;
                }
                this.request(SessionCommand::Record(RecordFormat::Mp4), cx)
            }))
            .on_action(cx.listener(|this, _: &EditSelection, _, cx| {
                if this.typing(cx) || !this.selection_committed(cx) {
                    return;
                }
                this.request(SessionCommand::Edit, cx)
            }))
            .on_action(cx.listener(|this, _: &UndoAnnotations, window, cx| {
                if this.ocr_text_panel.is_focused(window, cx) {
                    return;
                }
                this.style_open = false;
                this.session
                    .update(cx, |session, cx| session.undo_annotations(cx));
            }))
            .on_action(cx.listener(|this, _: &RedoAnnotations, window, cx| {
                if this.ocr_text_panel.is_focused(window, cx) {
                    return;
                }
                this.style_open = false;
                this.session
                    .update(cx, |session, cx| session.redo_annotations(cx));
            }))
            .on_action(cx.listener(|this, _: &ClearAnnotations, _, cx| {
                this.style_open = false;
                this.session
                    .update(cx, |session, cx| session.clear_annotations(cx));
            }))
            .on_action(cx.listener(|this, _: &SelectFullScreen, _, cx| {
                // `F` picks a display while choosing a region; after that it
                // would silently replace the annotated selection.
                if this.typing(cx) || this.selection_committed(cx) {
                    return;
                }
                let frame_ix = this.frame_ix;
                this.style_open = false;
                this.session
                    .update(cx, |session, cx| session.select_full(frame_ix, cx));
            }))
            .on_action(cx.listener(|this, _: &CopyColor, _, cx| this.copy_color(cx)))
            .on_action(cx.listener(|this, _: &CycleColorFormat, _, cx| this.cycle_color_format(cx)))
            .on_key_down(cx.listener(Self::on_annotation_key))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_right_mouse_up))
            .on_mouse_exit(cx.listener(|this, _: &MouseExitEvent, _, cx| {
                let pointer = this.pointer.take().is_some();
                let ocr_hover = this.ocr.clear_hover();
                if pointer || ocr_hover {
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    {
                        let drag_overlay = overlay.clone();
                        move |bounds, _, window, _| {
                            let drag_overlay = drag_overlay.clone();
                            window.on_mouse_event::<MouseMoveEvent>(move |event, phase, window, cx| {
                                if phase == gpui_kit::DispatchPhase::Bubble
                                    && !bounds.contains(&event.position)
                                    && event.pressed_button == Some(MouseButton::Left)
                                {
                                    drag_overlay.update(cx, |this, cx| {
                                        this.on_mouse_move(event, window, cx)
                                    });
                                }
                            });
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .child(
                img(image.clone())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .children(self.render_mask(
                &mask_holes,
                has_selection || hover_bounds.is_some(),
                viewport,
                cx,
            ))
            .when(
                selection_bounds.is_none() && !other_monitor_selected && !collecting,
                |this| {
                    this.child(
                        div()
                            .absolute()
                            .top_6()
                            .left_0()
                            .w_full()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded(radius)
                                    .bg(label_bg)
                                    .text_color(muted)
                                    .text_sm()
                                    .child(hint),
                            ),
                    )
                },
            )
            .children(selections_on_frame.clone().into_iter().flat_map({
                let image = image.clone();
                let shadows = shadows.clone();
                move |bounds| {
                    let removing = remove_bounds == Some(bounds);
                    shadowed_frame(
                        bounds,
                        shadows.clone(),
                        &image,
                        viewport,
                        scale,
                        if removing { danger } else { ring },
                    )
                }
            }))
            .when_some(hover_bounds, |this, bounds| {
                this.children(shadowed_frame(
                    bounds,
                    shadows.clone(),
                    &image,
                    viewport,
                    scale,
                    ring,
                ))
            })
            .when_some(preview_bounds, |this, bounds| {
                let label_top = if bounds.origin.y >= px(28.) {
                    bounds.origin.y - px(28.)
                } else {
                    bounds.origin.y + px(4.)
                };
                this.when_some(size_label, |this, label| {
                    this.child(
                        div()
                            .absolute()
                            .left(bounds.origin.x)
                            .top(label_top)
                            .px_2()
                            .py_0p5()
                            .rounded(radius)
                            .bg(label_bg)
                            .text_color(label_fg)
                            .text_xs()
                            .child(label),
                    )
                })
            })
            .when_some(committed_bounds, |this, bounds| {
                this.child(
                    div()
                        .absolute()
                        .left(bounds.origin.x)
                        .top(bounds.origin.y)
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        .overflow_hidden()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, cx| {
                                    let (layer, scale, crop_key) = {
                                        let session = session_entity.read(cx);
                                        let Some(frame) = session.frame(frame_ix) else {
                                            return;
                                        };
                                        let layer = session.annotations().clone();
                                        let scale = frame.physical_scale();
                                        let crop_key = layer
                                            .needs_source()
                                            .then(|| session.crop_key())
                                            .flatten();
                                        (layer, scale, crop_key)
                                    };
                                    // The mosaic needs the region pixels, and this
                                    // closure runs on every frame: cut them once per
                                    // region instead of once per frame.
                                    let mut cache = paint_cache.lock().ok();
                                    if let Some(cache) = cache.as_deref_mut() {
                                        match crop_key {
                                            None => {
                                                cache.crop = None;
                                                cache.mosaics.clear();
                                            }
                                            Some(key)
                                                if cache
                                                    .crop
                                                    .as_ref()
                                                    .is_none_or(|(hit, _)| *hit != key) =>
                                            {
                                                cache.crop = session_entity
                                                    .read(cx)
                                                    .crop_selection()
                                                    .map(|image| (key, image));
                                            }
                                            Some(_) => {}
                                        }
                                    }
                                    let mut fallback = annotate::MosaicCache::default();
                                    let (source, mosaics) = match cache.as_deref_mut() {
                                        Some(cache) => (
                                            cache.crop.as_ref().map(|(key, image)| {
                                                annotate::MosaicSource::memory(image, key.stamp())
                                            }),
                                            &mut cache.mosaics,
                                        ),
                                        None => (None, &mut fallback),
                                    };
                                    let clip = [
                                        0.0,
                                        0.0,
                                        bounds.size.width.as_f32(),
                                        bounds.size.height.as_f32(),
                                    ];
                                    annotate::paint_layer_zoomed_clipped(
                                        &layer,
                                        bounds.origin,
                                        scale,
                                        1.0,
                                        clip,
                                        source,
                                        mosaics,
                                        window,
                                        cx,
                                    );
                                    if layer.is_typing() {
                                        window.handle_input(
                                            &ime_focus,
                                            ElementInputHandler::new(bounds, overlay.clone()),
                                            cx,
                                        );
                                    }
                                },
                            )
                            .size_full(),
                        ),
                )
                .when_some(watermark_preview, |this, preview| {
                    let left = bounds.origin.x + px(bounds.size.width.as_f32() * preview.left_ratio);
                    let top = bounds.origin.y + px(bounds.size.height.as_f32() * preview.top_ratio);
                    let w = px(bounds.size.width.as_f32() * preview.width_ratio);
                    let h = px(bounds.size.height.as_f32() * preview.height_ratio);
                    this.child(
                        img(preview.image)
                            .absolute()
                            .left(left)
                            .top(top)
                            .w(w)
                            .h(h)
                            .object_fit(ObjectFit::Fill),
                    )
                })
                .when_some(
                    self.render_inline_ocr_overlay(bounds, &cx.theme().clone(), cx),
                    |this, layer| this.child(layer),
                )
                .when(!collecting && !composed, |this| {
                    this.children(resize_handles(bounds, ring, cx.theme().background))
                })
            })
            .when_some(
                committed_bounds
                    .filter(|_| intent == CaptureIntent::Choose && !collecting && show_toolbar),
                |this, bounds| {
                    let left = bounds.origin.x.max(px(0.)).min(viewport.size.width);
                    let top = bounds.origin.y.max(px(0.)).min(viewport.size.height);
                    let right = (bounds.origin.x + bounds.size.width)
                        .max(left)
                        .min(viewport.size.width);
                    let bottom = (bounds.origin.y + bounds.size.height)
                        .max(top)
                        .min(viewport.size.height);
                    let visible = Bounds::new(point(left, top), size(right - left, bottom - top));
                    this.child(self.render_toolbar(visible, viewport, cx))
                },
            )
            .when_some(ocr_text_panel, |this, panel| this.child(panel))
            .when_some(magnifier, |this, loupe| this.child(loupe))
            .when(collecting, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom(px(20.))
                        .left(px(20.))
                        .px_3()
                        .py_1()
                        .rounded(radius)
                        .border_1()
                        .border_color(toast_border)
                        .bg(label_bg)
                        .text_color(if remove_bounds.is_some() {
                            danger
                        } else {
                            label_fg
                        })
                        .text_sm()
                        .shadow_md()
                        .child(collect_hint),
                )
            })
            .when_some(toast, |this, (text, _)| {
                this.child(
                    div()
                        .absolute()
                        .bottom(px(20.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded(radius)
                                .border_1()
                                .border_color(toast_border)
                                .bg(label_bg)
                                .text_color(label_fg)
                                .text_sm()
                                .shadow_md()
                                .child(text),
                        ),
                )
            })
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

