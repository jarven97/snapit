//! Shared scrolling-capture control bar, layout bounds, and live preview UI
//! components used by both `apps/desktop` and `apps/web` overlays.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    toolbar::Toolbar,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Div, Hsla, ImageSource, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ObjectFit, ParentElement as _, Pixels, RenderImage,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, div, img, point, prelude::FluentBuilder as _, px, size,
};
use snapit_annotate::Tool;
use snapit_stitch::{ScrollDirection, ScrollSnapshot, ScrollStatus, ScrollWarning};
use snapit_store::{AnnotationConfig, ToolbarConfig, ToolbarItem};

use crate::capture_toolbar::{self, ExportActionLabels};

pub const SCROLL_BAR_SIZE: (f32, f32) = (586., 36.);
pub const SCROLL_BAR_WARNING_HEIGHT: f32 = 28.;
pub const SCROLL_BAR_EXPANDED_HEIGHT: f32 = SCROLL_BAR_SIZE.1 + SCROLL_BAR_WARNING_HEIGHT;
pub const PREVIEW_WINDOW_WIDTH: f32 = 280.;
pub const PREVIEW_CONTENT_WIDTH: f32 = PREVIEW_WINDOW_WIDTH - 16.;
pub const PREVIEW_CHROME_HEIGHT: f32 = 48.;
pub const PREVIEW_AREA_PADDING: f32 = 16.;

/// Horizontal edge anchor for floating overlay scroll bars so their rendered
/// right edge stays flush with `selection` even when intrinsic width varies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollBarHorizontalAnchor {
    /// Offset from the viewport's left edge.
    Left(Pixels),
    /// Offset from the viewport's right edge.
    Right(Pixels),
}

/// Computes the horizontal edge anchor for the floating scroll control bar.
///
/// When `selection`'s right edge has enough room to its left, anchors the bar's
/// right edge flush with `selection.right` (clamped within `display_bounds`) so
/// auto-sized scroll bars never protrude to the right of the selection.
pub fn scroll_bar_horizontal_anchor(
    display_bounds: Bounds<Pixels>,
    selection: Bounds<Pixels>,
) -> ScrollBarHorizontalAnchor {
    let bar_w = px(SCROLL_BAR_SIZE.0);
    let right = selection.origin.x + selection.size.width;
    if right >= bar_w {
        let right_inset = (display_bounds.size.width - right).max(px(0.));
        ScrollBarHorizontalAnchor::Right(right_inset)
    } else {
        let left_inset = selection
            .origin
            .x
            .max(px(0.))
            .min((display_bounds.size.width - bar_w).max(px(0.)));
        ScrollBarHorizontalAnchor::Left(left_inset)
    }
}

/// Computes the floating scroll control bar rectangle aligned to `selection`
/// inside `display_bounds`, reserving room for the optional warning strip.
pub fn scroll_bar_bounds(
    display_bounds: Bounds<Pixels>,
    selection: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let bar = size(px(SCROLL_BAR_SIZE.0), px(SCROLL_BAR_SIZE.1));
    let gap = px(8.);
    let bottom = selection.origin.y + selection.size.height;
    let right = selection.origin.x + selection.size.width;
    let aligned_x = if right >= bar.width {
        right - bar.width
    } else {
        selection.origin.x
    }
    .max(px(0.))
    .min((display_bounds.size.width - bar.width).max(px(0.)));
    let expanded_h = px(SCROLL_BAR_EXPANDED_HEIGHT);
    let y = if bottom + gap + expanded_h <= display_bounds.size.height {
        bottom + gap
    } else if selection.origin.y >= bar.height + gap {
        selection.origin.y - gap - bar.height
    } else {
        (bottom - gap - expanded_h).max(px(0.))
    }
    .min((display_bounds.size.height - expanded_h).max(px(0.)));
    Bounds::new(display_bounds.origin + point(aligned_x, y), bar)
}

/// Computes the live scroll preview rectangle positioned beside `selection`
/// inside `display_bounds` without intersecting `bar`.
pub fn scroll_preview_bounds(
    display_bounds: Bounds<Pixels>,
    selection: Bounds<Pixels>,
    bar: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let gap = px(10.);
    let margin = px(16.);
    let w = px(PREVIEW_WINDOW_WIDTH).min((display_bounds.size.width - margin * 2.).max(px(140.)));
    let max_h = (display_bounds.size.height - margin * 2.).max(px(220.));
    let content_h = PREVIEW_CONTENT_WIDTH * selection.size.height.as_f32()
        / selection.size.width.as_f32().max(1.0);
    let h = px(content_h + PREVIEW_CHROME_HEIGHT)
        .max(px(220.))
        .min(max_h);
    let y = selection
        .origin
        .y
        .max(margin)
        .min((display_bounds.size.height - margin - h).max(margin));

    let right = selection.origin.x + selection.size.width;
    let x = if right + gap + w <= display_bounds.size.width {
        right + gap
    } else if selection.origin.x >= gap + w {
        selection.origin.x - gap - w
    } else {
        (display_bounds.size.width - w - margin).max(px(0.))
    };

    let mut bounds = Bounds::new(display_bounds.origin + point(x, y), size(w, h));
    if !bounds.intersects(&bar) {
        return bounds;
    }
    let display_top = display_bounds.origin.y;
    let display_bottom = display_top + display_bounds.size.height;
    let above = bar.origin.y - gap - display_top;
    let below = display_bottom - (bar.origin.y + bar.size.height) - gap;
    if above >= px(220.) && above >= below {
        bounds.size.height = bounds.size.height.min(above - margin);
        bounds.origin.y = display_top
            + (bounds.origin.y - display_top)
                .max(margin)
                .min((above - bounds.size.height).max(margin));
    } else if below >= px(220.) {
        bounds.origin.y = bar.origin.y + bar.size.height + gap;
        bounds.size.height = bounds.size.height.min(below - margin);
    } else if bar.origin.x - display_bounds.origin.x >= gap + w {
        bounds.origin.x = bar.origin.x - gap - w;
    } else {
        bounds.origin.x = (bar.origin.x + bar.size.width + gap)
            .min(display_bounds.origin.x + (display_bounds.size.width - w).max(px(0.)))
            .max(display_bounds.origin.x);
    }
    bounds
}

/// Computes the vertical scroll offset that keeps the live scroll edge visible
/// inside the preview viewport.
pub fn synced_preview_offset(
    viewport_origin_y: i64,
    frame_height: u32,
    total_height: u32,
    direction: ScrollDirection,
    viewport_height: f32,
    logical_per_source: f32,
) -> f32 {
    let max_top = (total_height as f32 * logical_per_source - viewport_height).max(0.0);
    if max_top <= 0.0 {
        return 0.0;
    }
    let vp_top = viewport_origin_y.clamp(0, total_height as i64) as f32;
    let vp_bottom = (vp_top + frame_height as f32).min(total_height as f32);
    match direction {
        ScrollDirection::Down => {
            (vp_bottom * logical_per_source - viewport_height).clamp(0.0, max_top)
        }
        ScrollDirection::Up => (vp_top * logical_per_source).clamp(0.0, max_top),
    }
}

/// Preserves the user's manually scrolled preview position across stitched
/// height changes and upward content shifts.
pub fn anchored_preview_offset(
    offset: f32,
    old_height: u32,
    new_height: u32,
    content_shift_delta: i64,
    direction: ScrollDirection,
    viewport_height: f32,
    logical_per_source: f32,
) -> f32 {
    if old_height == 0 {
        return 0.0;
    }
    let old_max = (old_height as f32 * logical_per_source - viewport_height).max(0.0);
    let new_max = (new_height as f32 * logical_per_source - viewport_height).max(0.0);
    let offset = offset.clamp(0.0, old_max);
    let target = offset + content_shift_delta as f32 * logical_per_source;
    let target = match direction {
        ScrollDirection::Up if offset <= 1.0 => 0.0,
        ScrollDirection::Down if offset >= old_max - 1.0 => new_max,
        _ => target,
    };
    target.clamp(0.0, new_max)
}

/// Computes the `(source_start, source_rows)` tile slice needed to cover the
/// preview viewport around `offset`.
pub fn preview_tile_range(
    offset: f32,
    viewport_height: f32,
    logical_per_source: f32,
    height: u32,
) -> (u32, u32) {
    if height == 0 {
        return (0, 1);
    }
    let viewport_rows = (viewport_height / logical_per_source).ceil().max(1.0) as u32;
    let first = (offset / logical_per_source).max(0.0) as u32;
    let start = first
        .saturating_sub(viewport_rows / 2)
        .min(height.saturating_sub(1));
    let rows = viewport_rows.saturating_mul(3).min(height - start).max(1);
    (start, rows)
}

/// Returns the desired `(start, rows, follow)` preview tile request for the
/// stitcher.
pub fn desired_preview_request(
    follow_live: bool,
    target_top: f32,
    viewport_height: f32,
    logical_per_source: f32,
    display_height: u32,
) -> (u32, u32, bool) {
    if follow_live {
        let viewport_rows = (viewport_height / logical_per_source).ceil().max(1.0) as u32;
        (0, viewport_rows.saturating_mul(3).max(1), true)
    } else {
        let (start, rows) =
            preview_tile_range(target_top, viewport_height, logical_per_source, display_height);
        (start, rows, false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollStatusTone {
    Active,
    Success,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScrollStatusInfo {
    pub label: String,
    pub tone: ScrollStatusTone,
    pub warning: Option<String>,
}

/// Computes localized status text, indicator tone, and optional warning banner
/// message from a [`ScrollSnapshot`].
pub fn scroll_status_info(snap: &ScrollSnapshot) -> ScrollStatusInfo {
    let warning = snap.warning.map(|warn| match warn {
        ScrollWarning::TooFast => t!("scroll.warning.too_fast").to_string(),
        ScrollWarning::LowTexture => t!("scroll.warning.low_texture").to_string(),
    });
    let tone = if snap.warning.is_some() || !snap.started || snap.status == ScrollStatus::Failed {
        ScrollStatusTone::Warning
    } else if snap.status == ScrollStatus::ReachedEnd {
        ScrollStatusTone::Success
    } else {
        ScrollStatusTone::Active
    };
    let state_label = if !snap.started {
        t!("scroll.starting").to_string()
    } else {
        match snap.status {
            ScrollStatus::Starting => t!("scroll.starting").to_string(),
            ScrollStatus::Capturing => t!("scroll.capturing").to_string(),
            ScrollStatus::AutoScrolling => match snap.auto_direction {
                ScrollDirection::Up => t!("scroll.auto_up").to_string(),
                ScrollDirection::Down => t!("scroll.auto_down").to_string(),
            },
            ScrollStatus::Paused => t!("scroll.paused").to_string(),
            ScrollStatus::ReachedEnd => match snap.auto_direction {
                ScrollDirection::Up => t!("scroll.reached_top").to_string(),
                ScrollDirection::Down => t!("scroll.reached_end").to_string(),
            },
            ScrollStatus::StoppedByUser => t!("scroll.stopped_by_user").to_string(),
            ScrollStatus::Failed => t!("scroll.failed").to_string(),
        }
    };
    let label = warning.clone().unwrap_or(state_label);
    ScrollStatusInfo {
        label,
        tone,
        warning,
    }
}

/// Callbacks wired into [`render_scroll_bar_card`].
pub struct ScrollBarCallbacks {
    pub on_select_tool: Rc<dyn Fn(Tool, &ClickEvent, &mut Window, &mut App)>,
    pub on_undo: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_clear: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_auto_up: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_auto_down: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_toggle_preview: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_reset: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_edit: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_ocr: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_pin: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_save: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_cancel: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_copy: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    pub on_drag: Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>,
}

/// Unified scrolling-capture control bar card shared by the floating desktop
/// `ScrollBar` window, desktop in-place annotation state, and web overlay.
#[allow(clippy::too_many_arguments)]
pub fn render_scroll_bar_card(
    snap: &ScrollSnapshot,
    annotation_config: &AnnotationConfig,
    toolbar_config: &ToolbarConfig,
    active_tool: Option<Tool>,
    preview_visible: bool,
    can_act: bool,
    can_export: bool,
    can_undo: bool,
    id_prefix: &'static str,
    callbacks: ScrollBarCallbacks,
    extra_bottom_row: Option<AnyElement>,
    theme: &Theme,
) -> Div {
    let info = scroll_status_info(snap);
    let dot_color = if active_tool.is_some() {
        theme.primary
    } else {
        match info.tone {
            ScrollStatusTone::Active => theme.primary,
            ScrollStatusTone::Success => theme.success,
            ScrollStatusTone::Warning => theme.warning,
        }
    };
    let auto_up_hint = t!("scroll.auto_up_hint").to_string();
    let auto_down_hint = t!("scroll.auto_down_hint").to_string();
    let preview_hint = t!("scroll.preview_toggle").to_string();
    let reset_hint = t!("scroll.reset").to_string();
    let edit_hint = t!("scroll.edit").to_string();

    let on_select_tool = callbacks.on_select_tool;
    let on_undo = callbacks.on_undo;
    let on_clear = callbacks.on_clear;
    let on_auto_up = callbacks.on_auto_up;
    let on_auto_down = callbacks.on_auto_down;
    let on_toggle_preview = callbacks.on_toggle_preview;
    let on_reset = callbacks.on_reset;
    let on_edit = callbacks.on_edit;
    let on_ocr = callbacks.on_ocr;
    let on_pin = callbacks.on_pin;
    let on_save = callbacks.on_save;
    let on_cancel = callbacks.on_cancel;
    let on_copy = callbacks.on_copy;
    let on_drag = callbacks.on_drag;

    let actions_toolbar = capture_toolbar::append_export_actions(
        capture_toolbar::append_annotation_tools(
            Toolbar::new(SharedString::from(format!("{id_prefix}-actions"))).p_0(),
            id_prefix,
            annotation_config,
            active_tool,
            can_undo,
            !can_export,
            theme,
            move |tool, event, window, cx| on_select_tool(tool, event, window, cx),
            move |event, window, cx| on_undo(event, window, cx),
            move |event, window, cx| on_clear(event, window, cx),
        )
        .content(capture_toolbar::toolbar_divider(theme))
        .children(
            toolbar_config
                .visible_scroll_control_items()
                .into_iter()
                .map(|item| match item {
                    ToolbarItem::ScrollAutoUp => {
                        let cb = on_auto_up.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-auto-up")),
                            LucideIcon::ArrowUp,
                            auto_up_hint.clone(),
                            snap.auto_scrolling && snap.auto_direction == ScrollDirection::Up,
                            !can_export,
                        )
                        .on_click(move |event, window, cx| cb(event, window, cx))
                    }
                    ToolbarItem::ScrollAutoDown => {
                        let cb = on_auto_down.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-auto-down")),
                            LucideIcon::ArrowDown,
                            auto_down_hint.clone(),
                            snap.auto_scrolling && snap.auto_direction == ScrollDirection::Down,
                            !can_export,
                        )
                        .on_click(move |event, window, cx| cb(event, window, cx))
                    }
                    ToolbarItem::ScrollPreviewToggle => {
                        let cb = on_toggle_preview.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-preview-toggle")),
                            LucideIcon::PanelRight,
                            preview_hint.clone(),
                            preview_visible,
                            !can_act,
                        )
                        .on_click(move |event, window, cx| cb(event, window, cx))
                    }
                    _ => {
                        let cb = on_reset.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-reset")),
                            LucideIcon::RotateCcw,
                            reset_hint.clone(),
                            false,
                            !can_export,
                        )
                        .on_click(move |event, window, cx| cb(event, window, cx))
                    }
                }),
        )
        .child(
            capture_toolbar::toolbar_button(
                SharedString::from(format!("{id_prefix}-edit")),
                LucideIcon::Crop,
                edit_hint,
                false,
                !can_export,
            )
            .on_click(move |event, window, cx| on_edit(event, window, cx)),
        )
        .content(capture_toolbar::toolbar_divider(theme)),
        id_prefix,
        ExportActionLabels::scroll(),
        !can_export,
        !can_act,
        move |event, window, cx| on_ocr(event, window, cx),
        move |event, window, cx| on_pin(event, window, cx),
        move |event, window, cx| on_save(event, window, cx),
        move |event, window, cx| on_cancel(event, window, cx),
        move |event, window, cx| on_copy(event, window, cx),
    );

    v_flex()
        .flex_none()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .child(
            h_flex()
                .w_full()
                .h(px(SCROLL_BAR_SIZE.1 - 2.))
                .px_1()
                .items_center()
                .justify_between()
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    on_drag(event, window, cx);
                })
                .child(
                    h_flex()
                        .flex_none()
                        .h_full()
                        .pl_1p5()
                        .pr_1p5()
                        .items_center()
                        .justify_center()
                        .child(div().size_2().flex_none().rounded_full().bg(dot_color)),
                )
                .child(
                    div()
                        .flex_none()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(actions_toolbar),
                ),
        )
        .when_some(extra_bottom_row, |this, row| this.child(row))
}

/// Renders the optional bottom warning strip attached to [`render_scroll_bar_card`]
/// when the preview strip is hidden and a warning is active.
pub fn render_scroll_warning_row(
    warning: String,
    on_drag: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    theme: &Theme,
) -> AnyElement {
    h_flex()
        .w_full()
        .h(px(SCROLL_BAR_WARNING_HEIGHT))
        .px_2p5()
        .gap_1p5()
        .items_center()
        .border_t_1()
        .border_color(theme.warning.opacity(0.45))
        .bg(theme.warning.opacity(0.14))
        .on_mouse_down(MouseButton::Left, on_drag)
        .child(div().size_2().flex_none().rounded_full().bg(theme.warning))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(theme.foreground)
                .truncate()
                .child(warning),
        )
        .into_any_element()
}

/// Renders the themed header bar of the live scroll preview card.
pub fn render_scroll_preview_header(
    prompt: String,
    dims: Option<String>,
    dot_color: Option<Hsla>,
    highlight_warning: bool,
    on_drag: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    theme: &Theme,
) -> Div {
    h_flex()
        .flex_none()
        .px_2()
        .py_1()
        .gap_1p5()
        .items_center()
        .border_b_1()
        .when(highlight_warning, |this| {
            this.border_color(theme.warning.opacity(0.45))
                .bg(theme.warning.opacity(0.14))
        })
        .when(!highlight_warning, |this| this.border_color(theme.border))
        .on_mouse_down(MouseButton::Left, on_drag)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .items_center()
                .when_some(dot_color, |this, color| {
                    this.child(div().size_2().flex_none().rounded_full().bg(color))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(if highlight_warning {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .truncate()
                        .child(prompt),
                )
                .when_some(dims, |this, dims| {
                    this.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(dims),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Button::new("close-scroll-preview")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip(t!("scroll.preview_toggle").to_string())
                        .accessibility_label(t!("scroll.preview_toggle").to_string())
                        .on_click(on_close),
                ),
        )
}

/// Rendered preview tile slice positioned inside [`render_scroll_preview_card`].
#[derive(Clone)]
pub struct ScrollPreviewTileRender {
    pub image: Arc<RenderImage>,
    pub source_start: u32,
    pub source_rows: u32,
}

/// Unified scrollable live preview card shared by both the floating desktop
/// `ScrollPreview` window and the web overlay.
///
/// Keeps the stitched preview image at full `content_width` and scrolls
/// vertically inside a scrollable viewport with an attached scrollbar so tall
/// captures never shrink horizontally. Desktop passes its annotation/bounds
/// canvas via `overlay_child`; web passes `None`.
#[allow(clippy::too_many_arguments)]
pub fn render_scroll_preview_card(
    id_prefix: &'static str,
    prompt: String,
    dims: Option<String>,
    dot_color: Option<Hsla>,
    highlight_warning: bool,
    image_width: u32,
    image_height: u32,
    content_width: f32,
    tile: Option<ScrollPreviewTileRender>,
    scroll_handle: &ScrollHandle,
    overlay_child: Option<AnyElement>,
    on_drag: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    theme: &Theme,
) -> Stateful<Div> {
    let safe_w = image_width.max(1) as f32;
    let safe_h = image_height.max(1) as f32;
    let safe_content_w = content_width.max(1.0);
    let canvas_h = px((safe_h * safe_content_w / safe_w).max(1.0));

    v_flex()
        .id(SharedString::from(format!("{id_prefix}-preview")))
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .overflow_hidden()
        .child(render_scroll_preview_header(
            prompt,
            dims,
            dot_color,
            highlight_warning,
            on_drag,
            on_close,
            theme,
        ))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-preview-area")))
                        .size_full()
                        .p_2()
                        .overflow_y_scroll()
                        .track_scroll(scroll_handle)
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-preview-canvas")))
                                .w_full()
                                .h(canvas_h)
                                .relative()
                                .when_some(tile, |content, tile| {
                                    content.child(
                                        img(ImageSource::Render(tile.image))
                                            .id(SharedString::from(format!(
                                                "{id_prefix}-preview-tile"
                                            )))
                                            .absolute()
                                            .left_0()
                                            .top(px(
                                                tile.source_start as f32 * safe_content_w / safe_w,
                                            ))
                                            .w_full()
                                            .h(px(
                                                (tile.source_rows as f32 * safe_content_w / safe_w)
                                                    .max(1.0),
                                            ))
                                            .object_fit(ObjectFit::Fill),
                                    )
                                })
                                .when_some(overlay_child, |content, overlay| {
                                    content.child(overlay)
                                }),
                        ),
                )
                .vertical_scrollbar(scroll_handle),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_scroll_bounds_avoid_overlap_and_preserve_alignment() {
        let display = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
        let selection = Bounds::new(point(px(100.), px(100.)), size(px(600.), px(500.)));
        let bar = scroll_bar_bounds(display, selection);
        let preview = scroll_preview_bounds(display, selection, bar);
        assert!(!preview.intersects(&bar));
        assert_eq!(preview.origin.x, px(710.));
        assert_eq!(preview.origin.y, px(100.));
    }

    #[test]
    fn shared_synced_preview_offset_tracks_active_edge() {
        assert_eq!(
            synced_preview_offset(1000, 500, 1500, ScrollDirection::Down, 200.0, 0.5),
            550.0
        );
        assert_eq!(
            synced_preview_offset(0, 500, 1500, ScrollDirection::Up, 200.0, 0.5),
            0.0
        );
    }

    #[test]
    fn scroll_bar_horizontal_anchor_flushes_right_edge_with_selection() {
        let display = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
        // Selection right = 700 >= SCROLL_BAR_SIZE.0 (586): anchor right edge at 1440 - 700 = 740.
        let mid = Bounds::new(point(px(100.), px(100.)), size(px(600.), px(400.)));
        assert_eq!(
            scroll_bar_horizontal_anchor(display, mid),
            ScrollBarHorizontalAnchor::Right(px(740.))
        );

        // Selection near left edge (right = 320 < 586): fall back to left anchor at selection.x.
        let narrow_left = Bounds::new(point(px(20.), px(100.)), size(px(300.), px(400.)));
        assert_eq!(
            scroll_bar_horizontal_anchor(display, narrow_left),
            ScrollBarHorizontalAnchor::Left(px(20.))
        );

        // Selection flush with viewport right edge: right inset clamps at 0.
        let flush_right = Bounds::new(point(px(840.), px(100.)), size(px(600.), px(400.)));
        assert_eq!(
            scroll_bar_horizontal_anchor(display, flush_right),
            ScrollBarHorizontalAnchor::Right(px(0.))
        );
    }
}
