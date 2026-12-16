//! Floating in-place OCR plain-text panel shared by `OverlayView`, `PinView`,
//! and `ImageEditorView`.
//!
//! Renders an editable `Textarea` card directly inside the host window (above
//! the frozen overlay / pin / editor canvas) so users can select partial words,
//! fix typos, and copy without closing the capture overlay or fighting OS
//! window z-order levels.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{
    IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Bounds, Div, Entity, Focusable as _, InteractiveElement as _,
    MouseButton, MouseMoveEvent, ParentElement as _, Pixels, Point, SharedString, Styled as _,
    Window, div, point, prelude::FluentBuilder as _, px, size,
};

use super::inline::InlineOcrSession;

const PANEL_MARGIN: f32 = 12.0;
const PANEL_GAP: f32 = 12.0;
const PANEL_DEFAULT_WIDTH: f32 = 340.0;
const PANEL_MIN_WIDTH: f32 = 160.0;
const PANEL_MIN_HEIGHT: f32 = 140.0;
const PANEL_PREFERRED_MIN_HEIGHT: f32 = 220.0;
const PANEL_PREFERRED_MAX_HEIGHT: f32 = 460.0;
const PANEL_FALLBACK_TOP_OFFSET: f32 = 52.0;

/// State for a floating, draggable plain-text OCR panel inside an inline OCR host.
#[derive(Default)]
pub struct FloatingOcrTextPanel {
    open: bool,
    textarea: Option<Entity<TextareaState>>,
    synced_generation: Option<u64>,
    position: Option<Point<Pixels>>,
    drag_grab: Option<Point<Pixels>>,
    panel_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl FloatingOcrTextPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_dragging(&self) -> bool {
        self.drag_grab.is_some()
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.open
            && self
                .textarea
                .as_ref()
                .is_some_and(|textarea| textarea.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Close the panel without discarding its `TextareaState` entity.
    pub fn close(&mut self) {
        self.open = false;
        self.drag_grab = None;
    }

    /// Reset panel state when exiting or restarting an inline OCR session.
    pub fn reset(&mut self) {
        self.open = false;
        self.synced_generation = None;
        self.position = None;
        self.drag_grab = None;
        self.panel_bounds.set(None);
    }

    /// Toggle visibility. Opening populates the textarea from `ocr` and focuses it.
    pub fn toggle(
        &mut self,
        ocr: &InlineOcrSession,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if self.open {
            self.close();
            false
        } else {
            self.open_with_session(ocr, window, cx);
            true
        }
    }

    /// Open the floating panel populated with the current OCR result.
    pub fn open_with_session(
        &mut self,
        ocr: &InlineOcrSession,
        window: &mut Window,
        cx: &mut App,
    ) {
        let text: SharedString = ocr.copy_text().unwrap_or_default().into();
        let textarea = self
            .textarea
            .get_or_insert_with(|| cx.new(|cx| TextareaState::new(window, cx)))
            .clone();
        textarea.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            state.focus_handle(cx).focus(window, cx);
        });
        self.synced_generation = Some(ocr.generation());
        self.open = true;
        self.position = None;
        self.drag_grab = None;
    }

    /// Refresh text automatically if OCR completed a newer generation while open.
    pub fn sync_if_needed(
        &mut self,
        ocr: &InlineOcrSession,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.open || !ocr.is_done() || self.synced_generation == Some(ocr.generation()) {
            return;
        }
        let text: SharedString = ocr.copy_text().unwrap_or_default().into();
        if let Some(textarea) = self.textarea.as_ref() {
            textarea.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        self.synced_generation = Some(ocr.generation());
    }

    /// Return the current edited text from the textarea, or `None` if empty.
    pub fn current_text(&self, cx: &App) -> Option<String> {
        let text = self.textarea.as_ref()?.read(cx).value().to_string();
        (!text.is_empty()).then_some(text)
    }

    pub fn begin_drag(&mut self, pointer: Point<Pixels>) -> bool {
        let Some(bounds) = self.panel_bounds.get() else {
            return false;
        };
        self.drag_grab = Some(point(
            pointer.x - bounds.origin.x,
            pointer.y - bounds.origin.y,
        ));
        true
    }

    pub fn update_drag(&mut self, pointer: Point<Pixels>, viewport: Bounds<Pixels>) -> bool {
        let Some(grab) = self.drag_grab else {
            return false;
        };
        let bounds = self
            .panel_bounds
            .get()
            .unwrap_or_else(|| floating_panel_bounds(None, viewport, self.position));
        let desired = point(pointer.x - grab.x, pointer.y - grab.y);
        self.position = Some(clamp_panel_origin(desired, bounds.size, viewport));
        true
    }

    pub fn end_drag(&mut self) -> bool {
        self.drag_grab.take().is_some()
    }
}

/// Clamp a panel's top-left origin so it stays within `viewport` with a small margin.
pub fn clamp_panel_origin(
    origin: Point<Pixels>,
    panel_size: gpui_kit::Size<Pixels>,
    viewport: Bounds<Pixels>,
) -> Point<Pixels> {
    let min_x = viewport.origin.x.as_f32() + PANEL_MARGIN;
    let max_x = (viewport.origin.x.as_f32() + viewport.size.width.as_f32()
        - PANEL_MARGIN
        - panel_size.width.as_f32())
    .max(min_x);
    let min_y = viewport.origin.y.as_f32() + PANEL_MARGIN;
    let max_y = (viewport.origin.y.as_f32() + viewport.size.height.as_f32()
        - PANEL_MARGIN
        - panel_size.height.as_f32())
    .max(min_y);
    point(
        px(origin.x.as_f32().clamp(min_x, max_x)),
        px(origin.y.as_f32().clamp(min_y, max_y)),
    )
}

/// Compute placement bounds for the floating OCR text panel:
/// - When `custom_origin` is set (after dragging), keep it clamped to `viewport`.
/// - When `anchor` is provided (e.g. capture selection rect), place it beside
///   the selection (right first, then left, then inset right inside viewport).
/// - Otherwise place it below the top-right OCR action bar inside `viewport`.
pub fn floating_panel_bounds(
    anchor: Option<Bounds<Pixels>>,
    viewport: Bounds<Pixels>,
    custom_origin: Option<Point<Pixels>>,
) -> Bounds<Pixels> {
    let vp_x = viewport.origin.x.as_f32();
    let vp_y = viewport.origin.y.as_f32();
    let vp_w = viewport.size.width.as_f32();
    let vp_h = viewport.size.height.as_f32();

    let max_w = (vp_w - PANEL_MARGIN * 2.0).max(PANEL_MIN_WIDTH);
    let max_h = (vp_h - PANEL_MARGIN * 2.0).max(PANEL_MIN_HEIGHT);
    let width = PANEL_DEFAULT_WIDTH.min(max_w);
    let preferred_h = anchor
        .map(|a| {
            a.size
                .height
                .as_f32()
                .clamp(PANEL_PREFERRED_MIN_HEIGHT, PANEL_PREFERRED_MAX_HEIGHT)
        })
        .unwrap_or(320.0);
    let height = preferred_h.min(max_h);
    let panel_size = size(px(width), px(height));

    let origin = if let Some(custom) = custom_origin {
        clamp_panel_origin(custom, panel_size, viewport)
    } else if let Some(anchor) = anchor {
        let right_x = anchor.origin.x.as_f32() + anchor.size.width.as_f32() + PANEL_GAP;
        let left_x = anchor.origin.x.as_f32() - PANEL_GAP - width;
        let x = if right_x + width <= vp_x + vp_w - PANEL_MARGIN {
            right_x
        } else if left_x >= vp_x + PANEL_MARGIN {
            left_x
        } else {
            vp_x + vp_w - PANEL_MARGIN - width
        };
        let y = anchor.origin.y.as_f32();
        clamp_panel_origin(point(px(x), px(y)), panel_size, viewport)
    } else {
        let x = vp_x + vp_w - PANEL_MARGIN - width;
        let y = vp_y + PANEL_FALLBACK_TOP_OFFSET;
        clamp_panel_origin(point(px(x), px(y)), panel_size, viewport)
    };

    Bounds::new(origin, panel_size)
}

pub type PanelActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
pub type PanelDragFn = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// Render the floating editable OCR text panel card (plus a full-viewport drag
/// shield while the user is dragging its header).
#[allow(clippy::too_many_arguments)]
pub fn render_floating_ocr_text_panel(
    id_prefix: &'static str,
    panel: &FloatingOcrTextPanel,
    anchor: Option<Bounds<Pixels>>,
    viewport: Bounds<Pixels>,
    theme: &Theme,
    on_copy: PanelActionFn,
    on_close: PanelActionFn,
    on_drag_start: PanelDragFn,
    on_drag_move: PanelDragFn,
    on_drag_end: PanelActionFn,
) -> Option<Div> {
    if !panel.open {
        return None;
    }
    let textarea = panel.textarea.as_ref()?.clone();
    let bounds = floating_panel_bounds(anchor, viewport, panel.position);
    panel.panel_bounds.set(Some(bounds));

    let dragging = panel.is_dragging();
    let copy_id: SharedString = format!("{id_prefix}-text-panel-copy").into();
    let close_id: SharedString = format!("{id_prefix}-text-panel-close").into();
    let header_id: SharedString = format!("{id_prefix}-text-panel-header").into();
    let shield_id: SharedString = format!("{id_prefix}-text-panel-drag-shield").into();

    let card = v_flex()
        .absolute()
        .left(bounds.origin.x)
        .top(bounds.origin.y)
        .w(bounds.size.width)
        .h(bounds.size.height)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .shadow_md()
        .overflow_hidden()
        .occlude()
        .cursor_default()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .id(header_id)
                .h(px(34.0))
                .px_2p5()
                .gap_2()
                .items_center()
                .justify_end()
                .border_b_1()
                .border_color(theme.border)
                .cursor_grab()
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    on_drag_start(event.position, window, cx);
                    cx.stop_propagation();
                })
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new(copy_id)
                                .primary()
                                .xsmall()
                                .icon(IconName::Copy)
                                .label(t!("ocr.copy").to_string())
                                .on_click(move |_, window, cx| on_copy(window, cx)),
                        )
                        .child(
                            Button::new(close_id)
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip(t!("permission.close").to_string())
                                .accessibility_label(t!("permission.close").to_string())
                                .on_click(move |_, window, cx| on_close(window, cx)),
                        ),
                ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .p_2()
                .child(Textarea::new(&textarea).flex_1().min_h_0()),
        );

    Some(
        div()
            .absolute()
            .inset_0()
            .size_full()
            .child(card)
            .when(dragging, |this| {
                let on_drag_end_up_out = on_drag_end.clone();
                this.child(
                    div()
                        .id(shield_id)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .cursor_grabbing()
                        .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
                            on_drag_move(event.position, window, cx);
                            cx.stop_propagation();
                        })
                        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                            on_drag_end(window, cx);
                            cx.stop_propagation();
                        })
                        .on_mouse_up_out(MouseButton::Left, move |_, window, cx| {
                            on_drag_end_up_out(window, cx);
                            cx.stop_propagation();
                        }),
                )
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn places_panel_to_right_of_selection_when_space_allows() {
        let viewport = rect(0.0, 0.0, 1440.0, 900.0);
        let selection = rect(100.0, 120.0, 500.0, 300.0);
        let bounds = floating_panel_bounds(Some(selection), viewport, None);
        assert_eq!(bounds.origin.x, px(612.0));
        assert_eq!(bounds.origin.y, px(120.0));
        assert_eq!(bounds.size.width, px(340.0));
        assert_eq!(bounds.size.height, px(300.0));
    }

    #[test]
    fn flips_panel_to_left_when_selection_is_near_right_edge() {
        let viewport = rect(0.0, 0.0, 1440.0, 900.0);
        let selection = rect(900.0, 150.0, 500.0, 260.0);
        let bounds = floating_panel_bounds(Some(selection), viewport, None);
        assert_eq!(bounds.origin.x, px(900.0 - 12.0 - 340.0));
        assert_eq!(bounds.origin.y, px(150.0));
    }

    #[test]
    fn falls_back_inside_viewport_for_fullscreen_selection() {
        let viewport = rect(0.0, 0.0, 1280.0, 800.0);
        let selection = rect(0.0, 0.0, 1280.0, 800.0);
        let bounds = floating_panel_bounds(Some(selection), viewport, None);
        assert_eq!(bounds.origin.x, px(1280.0 - 12.0 - 340.0));
        assert_eq!(bounds.origin.y, px(12.0));
        assert_eq!(bounds.size.height, px(460.0));
    }

    #[test]
    fn clamps_custom_origin_inside_small_viewport() {
        let viewport = rect(0.0, 0.0, 400.0, 300.0);
        let bounds = floating_panel_bounds(None, viewport, Some(point(px(999.0), px(-50.0))));
        assert_eq!(bounds.size.width, px(340.0));
        assert_eq!(bounds.size.height, px(276.0));
        assert_eq!(bounds.origin.x, px(400.0 - 12.0 - 340.0));
        assert_eq!(bounds.origin.y, px(12.0));
    }
}
