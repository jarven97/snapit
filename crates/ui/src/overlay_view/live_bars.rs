//! Live Scroll Capture and Live GIF/APNG Recording overlay bars and borders,
//! built directly on the shared `scroll_bar` and `recording_bar` components so
//! desktop and web render identical themed GPUI controls, icons, and i18n text.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    Bounds, Context, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, div, point, prelude::FluentBuilder as _, px,
};
use snapit_stitch::{ScrollDirection, ScrollStatus};

use crate::record_session::LiveRecordSession;
use crate::recording_bar::{
    BAR_SIZE, RecordingBarCallbacks, RecordingBarState, render_recording_bar_card,
};
use crate::scroll_bar::{
    PREVIEW_AREA_PADDING, PREVIEW_CHROME_HEIGHT, ScrollBarCallbacks, ScrollBarHorizontalAnchor,
    ScrollPreviewTileRender, ScrollStatusTone, render_scroll_bar_card, render_scroll_preview_card,
    render_scroll_warning_row, scroll_bar_bounds, scroll_bar_horizontal_anchor,
    scroll_preview_bounds, scroll_status_info, synced_preview_offset,
};
use crate::scroll_session::LiveScrollSession;

use super::{ActiveSession, LiveVideoSession, SnapItOverlayView};

/// Draws a 2px frame strictly *outside* `rect` so live scroll stitching and
/// recording never capture the colored border pixels inside the cropped region.
fn render_region_border(rect: gpui_kit::Bounds<gpui_kit::Pixels>, color: Hsla) -> impl IntoElement {
    let border = px(2.0);
    div()
        .absolute()
        .inset_0()
        .size_full()
        .child(
            div()
                .absolute()
                .left(rect.origin.x - border)
                .top(rect.origin.y - border)
                .w(rect.size.width + border * 2.0)
                .h(border)
                .bg(color),
        )
        .child(
            div()
                .absolute()
                .left(rect.origin.x - border)
                .top(rect.origin.y + rect.size.height)
                .w(rect.size.width + border * 2.0)
                .h(border)
                .bg(color),
        )
        .child(
            div()
                .absolute()
                .left(rect.origin.x - border)
                .top(rect.origin.y)
                .w(border)
                .h(rect.size.height)
                .bg(color),
        )
        .child(
            div()
                .absolute()
                .left(rect.origin.x + rect.size.width)
                .top(rect.origin.y)
                .w(border)
                .h(rect.size.height)
                .bg(color),
        )
}

impl SnapItOverlayView {
    pub(super) fn render_live_scroll(
        &self,
        scroll: &LiveScrollSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rect = scroll.region;
        let snap = scroll.snapshot();
        let info = scroll_status_info(&snap);
        let show_warning = !scroll.preview_visible && info.warning.is_some();

        let display_bounds = Bounds::new(point(px(0.0), px(0.0)), self.viewport);
        let bar_bounds = scroll_bar_bounds(display_bounds, rect);
        let bar_anchor = scroll_bar_horizontal_anchor(display_bounds, rect);
        let bar_y = bar_bounds.origin.y;
        let preview_bounds = scroll_preview_bounds(display_bounds, rect, bar_bounds);
        let preview_x = preview_bounds.origin.x;
        let preview_y = preview_bounds.origin.y;
        let preview_w = preview_bounds.size.width;
        let preview_h = preview_bounds.size.height;

        let warning_row = info
            .warning
            .clone()
            .filter(|_| show_warning)
            .map(|warning| render_scroll_warning_row(warning, |_, _, cx| cx.stop_propagation(), &theme));

        let w_select = cx.entity().downgrade();
        let w_undo = cx.entity().downgrade();
        let w_clear = cx.entity().downgrade();
        let w_up = cx.entity().downgrade();
        let w_down = cx.entity().downgrade();
        let w_preview = cx.entity().downgrade();
        let w_reset = cx.entity().downgrade();
        let w_edit = cx.entity().downgrade();
        let w_ocr = cx.entity().downgrade();
        let w_pin = cx.entity().downgrade();
        let w_save = cx.entity().downgrade();
        let w_cancel = cx.entity().downgrade();
        let w_copy = cx.entity().downgrade();

        let scroll_bar_card = render_scroll_bar_card(
            &snap,
            &self.annotation_config,
            &self.toolbar_config,
            self.active_tool,
            scroll.preview_visible,
            true,
            snap.started,
            self.layer.can_undo(),
            "web-scroll-bar",
            ScrollBarCallbacks {
                on_select_tool: Rc::new(move |tool, _, _, cx| {
                    let _ = w_select.update(cx, |this, cx| {
                        this.select_tool(tool);
                        cx.notify();
                    });
                }),
                on_undo: Rc::new(move |_, _, cx| {
                    let _ = w_undo.update(cx, |this, cx| {
                        this.layer.undo();
                        cx.notify();
                    });
                }),
                on_clear: Rc::new(move |_, _, cx| {
                    let _ = w_clear.update(cx, |this, cx| {
                        this.layer.clear();
                        cx.notify();
                    });
                }),
                on_auto_up: Rc::new(move |_, _, cx| {
                    let _ = w_up.update(cx, |this, cx| {
                        this.toggle_scroll_auto(ScrollDirection::Up, cx);
                    });
                }),
                on_auto_down: Rc::new(move |_, _, cx| {
                    let _ = w_down.update(cx, |this, cx| {
                        this.toggle_scroll_auto(ScrollDirection::Down, cx);
                    });
                }),
                on_toggle_preview: Rc::new(move |_, _, cx| {
                    let _ = w_preview.update(cx, |this, cx| {
                        if let ActiveSession::Scroll(s) = &mut this.session {
                            s.toggle_preview();
                            cx.notify();
                        }
                    });
                }),
                on_reset: Rc::new(move |_, _, cx| {
                    let _ = w_reset.update(cx, |this, cx| {
                        this.reset_scroll_session(cx);
                    });
                }),
                on_edit: Rc::new(move |_, window, cx| {
                    let _ = w_edit.update(cx, |this, cx| {
                        this.finish_scroll_export(true, false, window, cx);
                    });
                }),
                on_ocr: Rc::new(move |_, window, cx| {
                    let _ = w_ocr.update(cx, |this, cx| {
                        (this.callbacks.on_toast)(
                            "OCR is available on SnapIt desktop".into(),
                            window,
                            cx,
                        );
                    });
                }),
                on_pin: Rc::new(move |_, window, cx| {
                    let _ = w_pin.update(cx, |this, cx| {
                        this.finish_scroll_export(true, false, window, cx);
                    });
                }),
                on_save: Rc::new(move |_, window, cx| {
                    let _ = w_save.update(cx, |this, cx| {
                        this.finish_scroll_export(false, false, window, cx);
                    });
                }),
                on_cancel: Rc::new(move |_, window, cx| {
                    let _ = w_cancel.update(cx, |this, cx| {
                        this.cancel(window, cx);
                    });
                }),
                on_copy: Rc::new(move |_, window, cx| {
                    let _ = w_copy.update(cx, |this, cx| {
                        this.finish_scroll_export(false, true, window, cx);
                    });
                }),
                on_drag: Rc::new(|_, _, cx| cx.stop_propagation()),
            },
            warning_row,
            &theme,
        )
        .shadow_lg();

        let highlight_warning = info.warning.is_some() || snap.status == ScrollStatus::Failed;
        let dot_color = Some(match info.tone {
            ScrollStatusTone::Active => theme.primary,
            ScrollStatusTone::Success => theme.success,
            ScrollStatusTone::Warning => theme.warning,
        });
        let dims = snap
            .started
            .then(|| format!("{} × {}", snap.width, snap.height));
        let w_close_preview = cx.entity().downgrade();

        div()
            .id("snapit-live-scroll-layer")
            .absolute()
            .inset_0()
            .size_full()
            .child(render_region_border(rect, theme.primary))
            .when(scroll.preview_visible, |this| {
                this.when_some(scroll.preview.clone(), |this, preview_img| {
                    let content_w = (preview_w - px(PREVIEW_AREA_PADDING))
                        .max(px(64.0))
                        .as_f32();
                    let inner_viewport_h = (preview_h.as_f32() - PREVIEW_CHROME_HEIGHT).max(64.0);
                    let img_sz = preview_img.size(0);
                    let src_w = img_sz.width.0.max(1) as u32;
                    let src_h = img_sz.height.0.max(1) as u32;
                    let logical_per_source = content_w / src_w as f32;
                    if scroll.preview_synced_revision.get() != scroll.preview_revision {
                        scroll.preview_synced_revision.set(scroll.preview_revision);
                        let target_top = synced_preview_offset(
                            if scroll.direction == ScrollDirection::Down {
                                i64::from(src_h)
                            } else {
                                0
                            },
                            src_h,
                            src_h,
                            scroll.direction,
                            inner_viewport_h,
                            logical_per_source,
                        );
                        scroll
                            .preview_scroll_handle
                            .set_offset(point(px(0.0), px(-target_top)));
                    }
                    this.child(
                        render_scroll_preview_card(
                            "snapit-scroll",
                            info.label.clone(),
                            dims.clone(),
                            dot_color,
                            highlight_warning,
                            src_w,
                            src_h,
                            content_w,
                            Some(ScrollPreviewTileRender {
                                image: preview_img,
                                source_start: 0,
                                source_rows: src_h,
                            }),
                            &scroll.preview_scroll_handle,
                            None,
                            |_, _, cx| cx.stop_propagation(),
                            move |_, _, cx| {
                                let _ = w_close_preview.update(cx, |this, cx| {
                                    if let ActiveSession::Scroll(s) = &mut this.session {
                                        s.toggle_preview();
                                        cx.notify();
                                    }
                                });
                            },
                            &theme,
                        )
                        .occlude()
                        .cursor_default()
                        .absolute()
                        .left(preview_x)
                        .top(preview_y)
                        .w(preview_w)
                        .h(preview_h)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                    )
                })
            })
            .child({
                let bar_el = div()
                    .id("snapit-scroll-control-bar")
                    .occlude()
                    .cursor_default()
                    .absolute()
                    .top(bar_y)
                    .child(scroll_bar_card);
                match bar_anchor {
                    ScrollBarHorizontalAnchor::Right(right_inset) => bar_el.right(right_inset),
                    ScrollBarHorizontalAnchor::Left(left_inset) => bar_el.left(left_inset),
                }
            })
    }

    pub(super) fn render_live_record(
        &self,
        rec: &LiveRecordSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rect = rec.region;
        let bar_w = BAR_SIZE.0 + 52.0;
        let bar_y = if rect.origin.y + rect.size.height + px(BAR_SIZE.1 + 10.0)
            < self.viewport.height
        {
            rect.origin.y + rect.size.height + px(8.0)
        } else {
            (rect.origin.y - px(BAR_SIZE.1 + 8.0)).max(px(10.0))
        };
        let bar_x = (rect.origin.x + rect.size.width - px(bar_w))
            .clamp(px(12.0), (self.viewport.width - px(bar_w + 12.0)).max(px(12.0)));

        let state = RecordingBarState {
            encoding: false,
            starting: false,
            paused: rec.paused,
            can_pause: true,
            window_mode: false,
            progress: Some((rec.elapsed, rec.max_duration)),
            format_label: Some(rec.format_label().to_owned()),
        };

        let w_fmt = cx.entity().downgrade();
        let w_pause = cx.entity().downgrade();
        let w_cancel = cx.entity().downgrade();
        let w_stop = cx.entity().downgrade();

        let format_toggle = Button::new("rec-format-toggle")
            .xsmall()
            .ghost()
            .label(rec.format_label())
            .on_click(move |_, _, cx| {
                let _ = w_fmt.update(cx, |this, cx| {
                    if let ActiveSession::Record(r) = &mut this.session {
                        r.toggle_format();
                        cx.notify();
                    }
                });
            })
            .into_any_element();

        let bar_card = render_recording_bar_card(
            &state,
            RecordingBarCallbacks {
                on_drag: Rc::new(|_, _, cx| cx.stop_propagation()),
                on_toggle_pause: Rc::new(move |_, _, cx| {
                    let _ = w_pause.update(cx, |this, cx| {
                        if let ActiveSession::Record(r) = &mut this.session {
                            r.toggle_pause();
                            cx.notify();
                        }
                    });
                }),
                on_cancel: Rc::new(move |_, window, cx| {
                    let _ = w_cancel.update(cx, |this, cx| {
                        this.cancel(window, cx);
                    });
                }),
                on_stop: Rc::new(move |_, window, cx| {
                    let _ = w_stop.update(cx, |this, cx| {
                        this.finish_recording_export(window, cx);
                    });
                }),
            },
            Some(format_toggle),
            &theme,
        )
        .w(px(bar_w))
        .h(px(BAR_SIZE.1))
        .border_1()
        .border_color(theme.border)
        .shadow_lg();

        div()
            .id("snapit-live-record-layer")
            .absolute()
            .inset_0()
            .size_full()
            .child(render_region_border(
                rect,
                if rec.paused {
                    theme.warning
                } else {
                    theme.danger
                },
            ))
            .child(
                div()
                    .id("snapit-record-control-bar")
                    .occlude()
                    .cursor_default()
                    .absolute()
                    .left(bar_x)
                    .top(bar_y)
                    .child(bar_card),
            )
    }

    pub(super) fn render_live_video(
        &self,
        video: &LiveVideoSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rect = video.region;
        let bar_w = BAR_SIZE.0 + 56.0;
        let bar_y = if rect.origin.y + rect.size.height + px(BAR_SIZE.1 + 10.0)
            < self.viewport.height
        {
            rect.origin.y + rect.size.height + px(8.0)
        } else {
            (rect.origin.y - px(BAR_SIZE.1 + 8.0)).max(px(10.0))
        };
        let bar_x = (rect.origin.x + rect.size.width - px(bar_w))
            .clamp(px(12.0), (self.viewport.width - px(bar_w + 12.0)).max(px(12.0)));

        let state = RecordingBarState {
            encoding: false,
            starting: false,
            paused: video.paused,
            can_pause: true,
            window_mode: false,
            progress: Some((video.elapsed, video.max_duration)),
            format_label: Some(video.format_label.clone()),
        };

        let w_pause = cx.entity().downgrade();
        let w_cancel = cx.entity().downgrade();
        let w_stop = cx.entity().downgrade();

        let badge = div()
            .px_1p5()
            .py_0p5()
            .rounded_sm()
            .bg(theme.danger.opacity(0.18))
            .text_xs()
            .text_color(theme.danger)
            .child(video.format_label.clone())
            .into_any_element();

        let bar_card = render_recording_bar_card(
            &state,
            RecordingBarCallbacks {
                on_drag: Rc::new(|_, _, cx| cx.stop_propagation()),
                on_toggle_pause: Rc::new(move |_, _, cx| {
                    let _ = w_pause.update(cx, |this, cx| {
                        this.toggle_video_pause(cx);
                    });
                }),
                on_cancel: Rc::new(move |_, window, cx| {
                    let _ = w_cancel.update(cx, |this, cx| {
                        this.cancel(window, cx);
                    });
                }),
                on_stop: Rc::new(move |_, window, cx| {
                    let _ = w_stop.update(cx, |this, cx| {
                        this.finish_video_export(window, cx);
                    });
                }),
            },
            Some(badge),
            &theme,
        )
        .w(px(bar_w))
        .h(px(BAR_SIZE.1))
        .border_1()
        .border_color(theme.border)
        .shadow_lg();

        div()
            .id("snapit-live-video-layer")
            .absolute()
            .inset_0()
            .size_full()
            .child(render_region_border(
                rect,
                if video.paused {
                    theme.warning
                } else {
                    theme.danger
                },
            ))
            .child(
                div()
                    .id("snapit-video-control-bar")
                    .occlude()
                    .cursor_default()
                    .absolute()
                    .left(bar_x)
                    .top(bar_y)
                    .child(bar_card),
            )
    }
}
