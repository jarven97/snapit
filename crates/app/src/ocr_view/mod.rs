//! Interactive visual OCR window:
//! - Shows the captured image immediately with a top-to-bottom scan sweep while
//!   OCR runs (no top progress bar).
//! - Overlays detected `TextBlock` bounding boxes once recognition completes;
//!   supports click / Cmd+click / Shift+click / drag-marquee selection and
//!   one-click or `Cmd/Ctrl+C` copy.
//! - Provides a toggleable plain-text drawer for editing/partial copy, plus an
//!   in-window crop mode to re-run OCR on any sub-region.

pub mod geometry;
pub mod inline;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::Button,
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle,
    FocusOutEvent, Focusable, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _,
    Pixels, Render, SharedString, Styled as _, StyledImage as _, Subscription, Window, canvas, div,
    hsla, img, prelude::FluentBuilder as _, px, rgb,
};
use snapit_ocr::TextBlock;

use crate::appearance;
use crate::controller::{Controller, OcrState};

use geometry::{
    ViewRect, block_to_viewport, fit_image_rect, hit_test_block, intersecting_blocks,
    selected_blocks_text, viewport_rect_to_crop,
};
use inline::SCAN_TICK;

#[derive(Clone, Copy, Debug)]
enum DragMode {
    Marquee { start_x: f32, start_y: f32, cur_x: f32, cur_y: f32 },
    Crop { start_x: f32, start_y: f32 },
}

pub struct OcrView {
    controller: Entity<Controller>,
    focus: FocusHandle,
    ocr_text: Entity<TextareaState>,
    synced_ocr_revision: Option<usize>,
    selected_blocks: BTreeSet<usize>,
    last_clicked_block: Option<usize>,
    hovered_block: Option<usize>,
    show_text_panel: bool,
    crop_mode: bool,
    crop_rect: Option<ViewRect>,
    drag: Option<DragMode>,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    scan_started: Option<Instant>,
    scan_animating: bool,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for OcrView {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl OcrView {
    pub fn new(
        controller: Entity<Controller>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let ocr_text = cx.new(|cx| TextareaState::new(window, cx));
        let subscription = cx.observe_in(&controller, window, |this, _, window, cx| {
            this.sync_from_controller(window, cx);
            cx.notify();
        });
        let focus_sub = cx.on_focus_out(&focus, window, |this, _: FocusOutEvent, _, cx| {
            if this.drag.is_some() {
                this.drag = None;
                cx.notify();
            }
        });
        let mut this = Self {
            controller,
            focus,
            ocr_text,
            synced_ocr_revision: None,
            selected_blocks: BTreeSet::new(),
            last_clicked_block: None,
            hovered_block: None,
            show_text_panel: false,
            crop_mode: false,
            crop_rect: None,
            drag: None,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            scan_started: None,
            scan_animating: false,
            _subscriptions: vec![
                subscription,
                focus_sub,
                appearance::follow_system_theme(window),
            ],
        };
        this.sync_from_controller(window, cx);
        window.focus(&this.focus, cx);
        this
    }

    fn sync_from_controller(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (revision, is_running, text) = {
            let controller = self.controller.read(cx);
            let text = match controller.ocr() {
                OcrState::Done { text, .. } => text.clone(),
                _ => SharedString::default(),
            };
            (controller.ocr_revision(), matches!(controller.ocr(), OcrState::Running { .. }), text)
        };
        if is_running {
            self.scan_started.get_or_insert_with(Instant::now);
            self.ensure_scan_loop(cx);
        } else {
            self.scan_started = None;
        }
        if self.synced_ocr_revision == Some(revision) {
            return;
        }
        self.synced_ocr_revision = Some(revision);
        self.selected_blocks.clear();
        self.last_clicked_block = None;
        self.hovered_block = None;
        self.crop_mode = false;
        self.crop_rect = None;
        self.drag = None;
        self.ocr_text.update(cx, |state, cx| state.set_value(text, window, cx));
    }

    fn ensure_scan_loop(&mut self, cx: &mut Context<Self>) {
        if self.scan_animating {
            return;
        }
        self.scan_animating = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SCAN_TICK).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        let running =
                            matches!(this.controller.read(cx).ocr(), OcrState::Running { .. });
                        if running {
                            cx.notify();
                            true
                        } else {
                            this.scan_animating = false;
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn sync_textarea_for_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text: SharedString = match self.controller.read(cx).ocr() {
            OcrState::Done { blocks, text, .. } => {
                if self.selected_blocks.is_empty() {
                    text.clone()
                } else {
                    selected_blocks_text(blocks, &self.selected_blocks).into()
                }
            }
            _ => SharedString::default(),
        };
        self.ocr_text
            .update(cx, |state, cx| state.set_value(text, window, cx));
    }

    fn copy_current_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = match self.controller.read(cx).ocr() {
            OcrState::Done { blocks, text, .. } => {
                if !self.selected_blocks.is_empty() {
                    selected_blocks_text(blocks, &self.selected_blocks)
                } else {
                    let edited = self.ocr_text.read(cx).value();
                    if !edited.is_empty() {
                        edited.to_string()
                    } else {
                        text.to_string()
                    }
                }
            }
            _ => return,
        };
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(t!("ocr.copied").to_string(), cx);
    }

    fn apply_crop(&mut self, cx: &mut Context<Self>) {
        let Some(crop_rect) = self.crop_rect else {
            return;
        };
        let (img_opt, fitted) = self.current_image_and_fitted(cx);
        let Some(image) = img_opt else {
            return;
        };
        let (img_w, img_h) = image.dimensions();
        let Some((x, y, w, h)) = viewport_rect_to_crop(crop_rect, img_w, img_h, fitted) else {
            return;
        };
        let cropped = image::imageops::crop_imm(image.as_ref(), x, y, w, h).to_image();
        self.crop_mode = false;
        self.crop_rect = None;
        self.drag = None;
        self.controller
            .update(cx, |controller, cx| controller.recognize_crop(cropped, cx));
    }

    fn current_image_and_fitted(
        &self,
        cx: &Context<Self>,
    ) -> (Option<std::sync::Arc<snapit_capture::RgbaImage>>, ViewRect) {
        let image = match self.controller.read(cx).ocr() {
            OcrState::Running { image, .. }
            | OcrState::Done { image, .. }
            | OcrState::Failed { image, .. } => image.clone(),
            OcrState::Idle => None,
        };
        let bounds = self.canvas_bounds.get();
        let fitted = image
            .as_ref()
            .map(|img| {
                fit_image_rect(
                    img.width(),
                    img.height(),
                    bounds.size.width.as_f32(),
                    bounds.size.height.as_f32(),
                )
            })
            .unwrap_or_default();
        (image, fitted)
    }

    fn local_point(&self, position: gpui_kit::Point<Pixels>) -> (f32, f32) {
        let origin = self.canvas_bounds.get().origin;
        (
            (position.x - origin.x).as_f32(),
            (position.y - origin.y).as_f32(),
        )
    }

    fn on_canvas_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        window.focus(&self.focus, cx);
        let (lx, ly) = self.local_point(event.position);

        if self.crop_mode {
            self.crop_rect = None;
            self.drag = Some(DragMode::Crop { start_x: lx, start_y: ly });
            cx.notify();
            return;
        }

        let (img_opt, fitted) = self.current_image_and_fitted(cx);
        let Some(image) = img_opt else {
            return;
        };
        let hit = match self.controller.read(cx).ocr() {
            OcrState::Done { blocks, .. } => {
                hit_test_block(lx, ly, blocks, image.width(), image.height(), fitted)
            }
            _ => None,
        };

        if let Some(idx) = hit {
            let toggle = if cfg!(target_os = "macos") {
                event.modifiers.platform
            } else {
                event.modifiers.control
            };
            if event.modifiers.shift
                && let Some(anchor) = self.last_clicked_block
            {
                let (lo, hi) = if anchor <= idx {
                    (anchor, idx)
                } else {
                    (idx, anchor)
                };
                for i in lo..=hi {
                    self.selected_blocks.insert(i);
                }
            } else if toggle {
                if !self.selected_blocks.remove(&idx) {
                    self.selected_blocks.insert(idx);
                }
            } else {
                self.selected_blocks.clear();
                self.selected_blocks.insert(idx);
            }
            self.last_clicked_block = Some(idx);
            self.sync_textarea_for_selection(window, cx);
            cx.notify();
            return;
        }

        self.selected_blocks.clear();
        self.last_clicked_block = None;
        self.drag = Some(DragMode::Marquee {
            start_x: lx,
            start_y: ly,
            cur_x: lx,
            cur_y: ly,
        });
        self.sync_textarea_for_selection(window, cx);
        cx.notify();
    }

    fn on_canvas_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (lx, ly) = self.local_point(event.position);
        if let Some(drag) = self.drag {
            match drag {
                DragMode::Crop { start_x, start_y } => {
                    self.crop_rect = Some(ViewRect::from_points(start_x, start_y, lx, ly));
                    cx.notify();
                }
                DragMode::Marquee {
                    start_x, start_y, ..
                } => {
                    self.drag = Some(DragMode::Marquee {
                        start_x,
                        start_y,
                        cur_x: lx,
                        cur_y: ly,
                    });
                    let marquee = ViewRect::from_points(start_x, start_y, lx, ly);
                    let (img_opt, fitted) = self.current_image_and_fitted(cx);
                    if let Some(image) = img_opt
                        && let OcrState::Done { blocks, .. } = self.controller.read(cx).ocr()
                    {
                        let hits =
                            intersecting_blocks(marquee, blocks, image.width(), image.height(), fitted);
                        self.selected_blocks = hits.into_iter().collect();
                        self.sync_textarea_for_selection(window, cx);
                    }
                    cx.notify();
                }
            }
            return;
        }

        if self.crop_mode {
            return;
        }

        let (img_opt, fitted) = self.current_image_and_fitted(cx);
        let hovered = if let Some(image) = img_opt
            && let OcrState::Done { blocks, .. } = self.controller.read(cx).ocr()
        {
            hit_test_block(lx, ly, blocks, image.width(), image.height(), fitted)
        } else {
            None
        };
        if self.hovered_block != hovered {
            self.hovered_block = hovered;
            cx.notify();
        }
    }

    fn on_canvas_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let primary = if cfg!(target_os = "macos") {
            event.keystroke.modifiers.platform
        } else {
            event.keystroke.modifiers.control
        };
        match event.keystroke.key.as_str() {
            "c" if primary => {
                self.copy_current_text(window, cx);
            }
            "escape" => {
                if self.crop_mode {
                    self.crop_mode = false;
                    self.crop_rect = None;
                    self.drag = None;
                    cx.notify();
                } else if !self.selected_blocks.is_empty() {
                    self.selected_blocks.clear();
                    self.last_clicked_block = None;
                    self.sync_textarea_for_selection(window, cx);
                    cx.notify();
                }
            }
            "enter" if self.crop_mode && self.crop_rect.is_some() => {
                self.apply_crop(cx);
            }
            _ => {}
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let state = self.controller.read(cx).ocr();
        let has_image = matches!(
            state,
            OcrState::Running { image: Some(_), .. }
                | OcrState::Done { image: Some(_), .. }
                | OcrState::Failed { image: Some(_), .. }
        );
        let is_running = matches!(state, OcrState::Running { .. });
        let is_done = matches!(state, OcrState::Done { .. });
        let has_text = matches!(state, OcrState::Done { text, .. } if !text.is_empty());

        let subtitle: Option<String> = match state {
            OcrState::Done { engine, .. } => Some(t!("ocr.result", engine = engine).to_string()),
            OcrState::Failed { .. } => Some(t!("ocr.failed").to_string()),
            _ => None,
        };

        let copy_label = if !self.selected_blocks.is_empty() {
            t!("ocr.copy_selected", count = self.selected_blocks.len()).to_string()
        } else {
            t!("ocr.copy_all").to_string()
        };

        let mut actions = h_flex().gap_2();
        if self.crop_mode {
            let can_apply = self.crop_rect.is_some();
            actions = actions
                .child(
                    Button::new("ocr-crop-apply")
                        .small()
                        .label(t!("ocr.crop_apply").to_string())
                        .disabled(!can_apply)
                        .on_click(cx.listener(|this, _, _, cx| this.apply_crop(cx))),
                )
                .child(
                    Button::new("ocr-crop-cancel")
                        .small()
                        .outline()
                        .label(t!("ocr.crop_cancel").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.crop_mode = false;
                            this.crop_rect = None;
                            this.drag = None;
                            cx.notify();
                        })),
                );
        } else {
            if has_image && !is_running {
                actions = actions.child(
                    Button::new("ocr-crop-mode")
                        .small()
                        .outline()
                        .label(t!("ocr.crop").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.crop_mode = true;
                            this.crop_rect = None;
                            this.drag = None;
                            cx.notify();
                        })),
                );
            }
            if is_done {
                actions = actions
                    .child(
                        Button::new("ocr-toggle-text")
                            .small()
                            .outline()
                            .label(t!("ocr.text_panel").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_text_panel = !this.show_text_panel;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("copy-ocr-text")
                            .small()
                            .icon(IconName::Copy)
                            .label(copy_label)
                            .disabled(!has_text)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.copy_current_text(window, cx)
                            })),
                    );
            }
        }

        h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("ocr.title").to_string()),
                    )
                    .when_some(subtitle, |el, text| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(if matches!(state, OcrState::Failed { .. }) {
                                    theme.danger
                                } else {
                                    theme.muted_foreground
                                })
                                .child(text),
                        )
                    }),
            )
            .child(actions)
            .into_any_element()
    }

    fn render_scan_overlay(&self, fitted: ViewRect) -> AnyElement {
        let elapsed = self.scan_started.map_or(0.0, |t| t.elapsed().as_secs_f32());
        div()
            .absolute()
            .left(px(fitted.x))
            .top(px(fitted.y))
            .w(px(fitted.w))
            .h(px(fitted.h))
            .child(inline::render_scan_sweep(fitted.w, fitted.h, elapsed))
            .into_any_element()
    }

    fn render_block_overlays(
        &self,
        blocks: &[TextBlock],
        img_w: u32,
        img_h: u32,
        fitted: ViewRect,
    ) -> AnyElement {
        let mut layer = div().absolute().inset_0();
        for (idx, block) in blocks.iter().enumerate() {
            let rect = block_to_viewport(block.bounds, img_w, img_h, fitted);
            let (fill, border) = if self.selected_blocks.contains(&idx) {
                (hsla(0.59, 0.95, 0.55, 0.28), hsla(0.59, 0.95, 0.52, 0.95))
            } else if self.hovered_block == Some(idx) {
                (hsla(0.59, 0.90, 0.58, 0.16), hsla(0.59, 0.90, 0.55, 0.80))
            } else {
                (hsla(0.59, 0.85, 0.58, 0.08), hsla(0.59, 0.85, 0.55, 0.45))
            };
            layer = layer.child(
                div().absolute().left(px(rect.x)).top(px(rect.y)).w(px(rect.w)).h(px(rect.h))
                    .bg(fill).border_1().border_color(border).rounded(px(2.0)),
            );
        }
        if let Some(DragMode::Marquee { start_x, start_y, cur_x, cur_y }) = self.drag {
            let m = ViewRect::from_points(start_x, start_y, cur_x, cur_y);
            layer = layer.child(
                div().absolute().left(px(m.x)).top(px(m.y)).w(px(m.w)).h(px(m.h))
                    .bg(hsla(0.59, 0.95, 0.58, 0.16)).border_1().border_color(rgb(0x3B82F6)),
            );
        }
        layer.into_any_element()
    }

    fn render_crop_overlay(&self, fitted: ViewRect) -> AnyElement {
        let mask = hsla(0.0, 0.0, 0.0, 0.45);
        let mut layer = div().absolute().inset_0();
        if let Some(raw) = self.crop_rect {
            let c = raw.clamp_to(fitted);
            let bands = [
                (fitted.x, fitted.y, fitted.w, (c.y - fitted.y).max(0.0)),
                (fitted.x, c.bottom(), fitted.w, (fitted.bottom() - c.bottom()).max(0.0)),
                (fitted.x, c.y, (c.x - fitted.x).max(0.0), c.h),
                (c.right(), c.y, (fitted.right() - c.right()).max(0.0), c.h),
            ];
            for (x, y, w, h) in bands {
                layer = layer.child(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).bg(mask));
            }
            layer = layer.child(
                div().absolute().left(px(c.x)).top(px(c.y)).w(px(c.w)).h(px(c.h))
                    .border_2().border_color(rgb(0x38BDF8)),
            );
        } else {
            layer = layer.child(
                div().absolute().left(px(fitted.x)).top(px(fitted.y)).w(px(fitted.w)).h(px(fitted.h))
                    .bg(hsla(0.0, 0.0, 0.0, 0.20)),
            );
        }
        layer.into_any_element()
    }

    fn render_canvas(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let state = self.controller.read(cx).ocr().clone();
        let (image_opt, render_opt) = match &state {
            OcrState::Running { image, render }
            | OcrState::Done { image, render, .. }
            | OcrState::Failed { image, render, .. } => (image.clone(), render.clone()),
            OcrState::Idle => (None, None),
        };

        let (Some(image), Some(render)) = (image_opt, render_opt) else {
            return match &state {
                OcrState::Failed { error, .. } => v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.danger)
                            .child(t!("ocr.failed").to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(error.clone()),
                    )
                    .into_any_element(),
                _ => div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t!("ocr.idle").to_string())
                    .into_any_element(),
            };
        };

        let bounds = self.canvas_bounds.get();
        let fitted = fit_image_rect(
            image.width(),
            image.height(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        );
        let bounds_cell = self.canvas_bounds.clone();
        let measure_layer = canvas(
            move |measured, _, _| {
                bounds_cell.set(measured);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        let overlay: Option<AnyElement> = match &state {
            OcrState::Running { .. } => Some(self.render_scan_overlay(fitted)),
            OcrState::Done { blocks, .. } => {
                if self.crop_mode {
                    Some(self.render_crop_overlay(fitted))
                } else {
                    Some(self.render_block_overlays(blocks, image.width(), image.height(), fitted))
                }
            }
            OcrState::Failed { .. } => self
                .crop_mode
                .then(|| self.render_crop_overlay(fitted)),
            OcrState::Idle => None,
        };

        let cursor = if self.crop_mode {
            CursorStyle::Crosshair
        } else if self.hovered_block.is_some() {
            CursorStyle::PointingHand
        } else {
            CursorStyle::Arrow
        };

        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_canvas_mouse_down))
            .on_mouse_move(cx.listener(Self::on_canvas_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_canvas_mouse_up))
            .child(measure_layer)
            .child(
                div()
                    .absolute()
                    .left(px(fitted.x))
                    .top(px(fitted.y))
                    .w(px(fitted.w))
                    .h(px(fitted.h))
                    .child(img(render).size_full().object_fit(ObjectFit::Fill)),
            )
            .when_some(overlay, |el, overlay| el.child(overlay))
            .into_any_element()
    }
}

impl Render for OcrView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (failed_error, is_done, is_empty_done) = match self.controller.read(cx).ocr() {
            OcrState::Failed { error, .. } => (Some(error.clone()), false, false),
            OcrState::Done { text, .. } => (None, true, text.is_empty()),
            _ => (None, false, false),
        };

        let footer_hint = if self.crop_mode {
            Some(t!("ocr.crop_hint").to_string())
        } else if is_done && !is_empty_done {
            Some(t!("ocr.hint").to_string())
        } else if is_empty_done {
            Some(t!("ocr.empty").to_string())
        } else {
            None
        };

        let mut body = h_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(self.render_canvas(cx));

        if self.show_text_panel && is_done {
            body = body.child(
                v_flex()
                    .w(px(260.0))
                    .h_full()
                    .min_h_0()
                    .child(Textarea::new(&self.ocr_text).flex_1().min_h_0()),
            );
        }

        v_flex()
            .size_full().p_3().gap_2()
            .bg(theme.background).text_color(theme.foreground)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_toolbar(cx))
            .when_some(failed_error, |el, error| {
                el.child(div().text_xs().text_color(theme.danger).child(error))
            })
            .child(body)
            .when_some(footer_hint, |el, hint| {
                el.child(div().text_xs().text_color(theme.muted_foreground).child(hint))
            })
    }
}
