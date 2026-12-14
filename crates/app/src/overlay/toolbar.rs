use super::*;

/// Top-left corner of the annotation toolbar for a committed selection.
pub(super) fn toolbar_origin(
    selection: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    toolbar_height: f32,
) -> Point<Pixels> {
    let bottom = selection.origin.y + selection.size.height;
    let right = selection.origin.x + selection.size.width;
    let top = if bottom + px(toolbar_height + TOOLBAR_GAP) <= viewport.size.height {
        bottom + px(TOOLBAR_GAP)
    } else if selection.origin.y >= px(toolbar_height + TOOLBAR_GAP) {
        selection.origin.y - px(toolbar_height + TOOLBAR_GAP)
    } else {
        (bottom - px(toolbar_height + TOOLBAR_GAP)).max(px(0.))
    };
    let left = if right >= px(TOOLBAR_WIDTH) {
        right - px(TOOLBAR_WIDTH)
    } else {
        selection.origin.x
    };
    point(left, top)
}

/// Place the style row independently so opening it never moves the primary toolbar.
pub(super) fn style_row_origin(
    toolbar_origin: Point<Pixels>,
    viewport: Size<Pixels>,
    toolbar_size: Size<Pixels>,
    style_size: Size<Pixels>,
) -> Point<Pixels> {
    let gap = px(STYLE_ROW_GAP);
    let below = toolbar_origin.y + toolbar_size.height + gap;
    let above = toolbar_origin.y - style_size.height - gap;
    let y = if below + style_size.height <= viewport.height {
        below
    } else if above >= px(0.) {
        above
    } else {
        let below_space = viewport.height - below;
        let above_space = toolbar_origin.y - gap;
        if below_space >= above_space {
            below
        } else {
            above
        }
    };
    clamp_toolbar_origin_with_size(point(toolbar_origin.x, y), viewport, style_size)
}

/// The canvas measures the content box, so its height excludes the card border.
pub(super) fn style_row_size_from_measurement(measured: Option<Bounds<Pixels>>) -> Size<Pixels> {
    size(
        measured.map_or(px(STYLE_ROW_WIDTH), |bounds| bounds.size.width),
        px(STYLE_ROW_HEIGHT),
    )
}

/// Keep a floating toolbar element inside the overlay using its measured size.
pub(super) fn clamp_toolbar_origin_with_size(
    origin: Point<Pixels>,
    viewport: Size<Pixels>,
    toolbar_size: Size<Pixels>,
) -> Point<Pixels> {
    let max_x = (viewport.width - toolbar_size.width).max(px(0.));
    let max_y = (viewport.height - toolbar_size.height).max(px(0.));
    point(
        origin.x.max(px(0.)).min(max_x),
        origin.y.max(px(0.)).min(max_y),
    )
}

/// Keep a dragged toolbar inside the overlay.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn clamp_toolbar_origin(
    origin: Point<Pixels>,
    viewport: Size<Pixels>,
    toolbar_height: f32,
) -> Point<Pixels> {
    clamp_toolbar_origin_with_size(
        origin,
        viewport,
        size(px(TOOLBAR_WIDTH), px(toolbar_height)),
    )
}


impl OverlayView {
    /// The toolbar keeps the position the user dragged it to; otherwise it
    /// follows the selection.
    pub(super) fn toolbar_place(
        &self,
        selection: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        toolbar_size: Size<Pixels>,
    ) -> Point<Pixels> {
        self.toolbar_position
            .map(|pos| clamp_toolbar_origin_with_size(pos, viewport.size, toolbar_size))
            .unwrap_or_else(|| toolbar_origin(selection, viewport, toolbar_size.height.as_f32()))
    }

    pub(super) fn trigger_toolbar_item(
        &mut self,
        item: ToolbarItem,
        anim_format: RecordFormat,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = item.as_annotation_tool() {
            self.ocr.clear();
            let tool = crate::annotate::Tool::from_key(key);
            let same = self.session.read(cx).annotations().tool() == tool
                && self.session.read(cx).annotations().selected().is_none();
            self.session.update(cx, |session, cx| {
                session.deselect_annotation(cx);
                session.set_annotation_tool(tool, cx);
            });
            self.style_open = if same { !self.style_open } else { true };
            cx.notify();
            return;
        }
        match item {
            ToolbarItem::Undo => {
                self.style_open = false;
                self.session
                    .update(cx, |session, cx| session.undo_annotations(cx));
            }
            ToolbarItem::Clear => {
                self.style_open = false;
                self.session
                    .update(cx, |session, cx| session.clear_annotations(cx));
            }
            ToolbarItem::Scroll => self.request(SessionCommand::Scroll, cx),
            ToolbarItem::RecordAnimation => {
                self.request(SessionCommand::Record(anim_format), cx)
            }
            ToolbarItem::RecordVideo => {
                self.request(SessionCommand::Record(RecordFormat::Mp4), cx)
            }
            ToolbarItem::Edit => self.request(SessionCommand::Edit, cx),
            ToolbarItem::Ocr => {
                if self.ocr.is_active() {
                    self.exit_inline_ocr(cx);
                } else {
                    self.request(SessionCommand::Recognize, cx);
                }
            }
            ToolbarItem::Pin => self.request(SessionCommand::Pin, cx),
            ToolbarItem::Save => self.request(SessionCommand::Save, cx),
            ToolbarItem::Cancel => self.request(SessionCommand::Cancel, cx),
            ToolbarItem::Copy => self.request(SessionCommand::Copy, cx),
            ToolbarItem::Rect
            | ToolbarItem::Arrow
            | ToolbarItem::Line
            | ToolbarItem::Pen
            | ToolbarItem::Mosaic
            | ToolbarItem::Text
            | ToolbarItem::Step
            | ToolbarItem::Spotlight
            | ToolbarItem::Loupe
            | ToolbarItem::ScrollAutoUp
            | ToolbarItem::ScrollAutoDown
            | ToolbarItem::ScrollPreviewToggle
            | ToolbarItem::ScrollReset => {}
        }
    }

    pub(super) fn render_toolbar(
        &self,
        selection: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Primary row: annotation tools, capture modes, then export actions.
        // Clicking an annotation tool toggles or switches the attached inline
        // style bar; picking an existing annotation also reveals it.
        let session = self.session.read(cx);
        let annotations = session.annotations();
        let current = annotations.tool();
        let active_tool = annotations.active_tool();
        let style_size = annotations.style().size;
        let arrow_style = annotations.arrow_style();
        let picked = annotations.selected().is_some();
        let can_undo = annotations.can_undo();
        let multi = session.multi_selection();
        let composed = session.is_composed();
        let count = session.selection_count();
        let show_style = !multi && (self.style_open || picked);
        let show_ocr_bar = !multi && !show_style && (self.ocr.is_done() || self.ocr.is_failed());
        if !show_style && !show_ocr_bar {
            self.style_bounds.set(None);
        }
        let toolbar_width = self
            .toolbar_bounds
            .get()
            .map_or(px(TOOLBAR_WIDTH), |bounds| bounds.size.width);
        let toolbar_size = size(toolbar_width, px(TOOLBAR_HEIGHT));
        let origin = self.toolbar_place(selection, viewport, toolbar_size);
        let style_row_size = style_row_size_from_measurement(self.style_bounds.get());
        let style_origin = (show_style || show_ocr_bar)
            .then(|| style_row_origin(origin, viewport.size, toolbar_size, style_row_size));
        let right = selection.origin.x + selection.size.width;
        let anchored_right = right >= px(TOOLBAR_WIDTH);
        let moved = self.toolbar_position.is_some();
        let theme = cx.theme().clone();
        let overlay = cx.entity();
        let toolbar_bounds = self.toolbar_bounds.clone();
        let style_bounds = self.style_bounds.clone();

        div()
            .id("selection-toolbar")
            .flex()
            .flex_col()
            .items_start()
            .absolute()
            .map(|this| {
                if moved {
                    this.left(origin.x).top(origin.y)
                } else if anchored_right {
                    this.top(origin.y).right(viewport.size.width - right)
                } else {
                    this.top(origin.y).left(selection.origin.x)
                }
            })
            .child(
                capture_toolbar::toolbar_card(&theme)
                    .relative()
                    .occlude()
                    .cursor_default()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let actual_origin = this
                                .toolbar_bounds
                                .get()
                                .map_or(origin, |bounds| bounds.origin);
                            this.toolbar_drag = Some(ToolbarDrag {
                                grab: event.position - actual_origin,
                                press: event.position,
                                active: false,
                            });
                            cx.stop_propagation();
                        }),
                    )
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
                    )
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        canvas(
                            move |bounds, _, _| toolbar_bounds.set(Some(bounds)),
                            |_, _, _, _| (),
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .child({
                        let toolbar_config = AppSettings::get(cx).capture.toolbar.clone();
                        let anim_format = crate::controller::last_animation_format(cx);
                        let anim_label = crate::controller::format_label(anim_format);
                        let item_overlay = overlay.clone();
                        capture_toolbar::render_capture_toolbar(
                            capture_toolbar::CaptureToolbarOptions {
                                toolbar_id: "selection-actions",
                                id_prefix: "sel",
                                config: &toolbar_config,
                                current_tool: Some(current),
                                multi_count: multi.then_some(count),
                                can_undo,
                                capture_actions_disabled: multi || composed,
                                include_scroll_only: false,
                                anim_format_label: Some(anim_label.as_str()),
                                allow_wrap: false,
                                show_empty_more: false,
                                more_open: None,
                                on_item_click: Rc::new(move |item, _, _, cx| {
                                    item_overlay.update(cx, |this, cx| {
                                        this.trigger_toolbar_item(item, anim_format, cx)
                                    });
                                }),
                                slot_hooks: None,
                            },
                            &theme,
                        )
                    }),
            )
            .when_some(style_origin, |this, style_origin| {
                let style_offset = style_origin - origin;
                let card = capture_toolbar::toolbar_card(&theme)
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
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    );
                if show_ocr_bar {
                    return this.child(card.child(self.render_inline_ocr_bar_content(&theme, cx)));
                }
                let delete_overlay = overlay.clone();
                let on_delete = picked.then(|| -> capture_toolbar::DeleteHandler {
                    Box::new(move |_, _, cx| {
                        delete_overlay.update(cx, |this, cx| {
                            this.style_open = false;
                            this.session
                                .update(cx, |session, cx| session.delete_selected_annotation(cx));
                        });
                    })
                });
                this.child(
                    card.child(capture_toolbar::render_annotation_style_bar(
                            "sel-style",
                            active_tool,
                            style_size,
                            &self.color_picker,
                            &self.size_sliders[active_tool.style_index()],
                            Some(capture_toolbar::ArrowStyleControls {
                                current_rect_style: self.session.read(cx).annotations().rect_style(),
                                on_select_rect_style: {
                                    let rect_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        rect_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_rect_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current: arrow_style,
                                on_select: {
                                    let arrow_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        arrow_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_arrow_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current_line_style: self.session.read(cx).annotations().line_style(),
                                on_select_line_style: {
                                    let line_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        line_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_line_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current_pen_style: self.session.read(cx).annotations().pen_style(),
                                on_select_pen_style: {
                                    let pen_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        pen_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_pen_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current_mosaic_style: self.session.read(cx).annotations().mosaic_style(),
                                on_select_mosaic_style: {
                                    let mosaic_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        mosaic_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_mosaic_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current_text_style: self.session.read(cx).annotations().text_style(),
                                on_select_text_style: {
                                    let text_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        text_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_text_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current_text_font: self.session.read(cx).annotations().text_font(),
                                on_select_text_font: {
                                    let font_overlay = overlay.clone();
                                    Box::new(move |font, _, _, cx| {
                                        font_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_text_font(font, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current_step_style: self.session.read(cx).annotations().step_style(),
                                on_select_step_style: {
                                    let step_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        step_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_step_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                on_reset_step: Some({
                                    let reset_overlay = overlay.clone();
                                    Box::new(move |_, _, cx| {
                                        reset_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.reset_annotation_step_counter(cx)
                                            });
                                        });
                                    })
                                }),
                                current_spotlight_style: self
                                    .session
                                    .read(cx)
                                    .annotations()
                                    .spotlight_style(),
                                on_select_spotlight_style: {
                                    let spotlight_overlay = overlay.clone();
                                    Box::new(move |style, _, _, cx| {
                                        spotlight_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_spotlight_style(style, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                                current_path: self.session.read(cx).annotations().arrow_path(),
                                on_select_path: {
                                    let path_overlay = overlay.clone();
                                    Box::new(move |path, _, _, cx| {
                                        path_overlay.update(cx, |this, cx| {
                                            this.session.update(cx, |session, cx| {
                                                session.set_annotation_arrow_path(path, cx)
                                            });
                                            this.schedule_style_persist(cx);
                                        });
                                    })
                                },
                            }),
                            on_delete,
                            &theme,
                        )),
                )
            })
    }
}
