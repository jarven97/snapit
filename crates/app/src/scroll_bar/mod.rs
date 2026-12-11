//! Floating control bar and incremental live preview strip shown while a
//! scrolling screenshot is in progress.


use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Theme,
    h_flex,
    toolbar::Toolbar,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyBinding, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render, SharedString,
    Size, Styled as _, Subscription, Window, actions,
    canvas, div, point, prelude::FluentBuilder as _, px, size,
};
use snapit_scroll::{ScrollDirection, ScrollSnapshot, ScrollStatus, ScrollWarning};

use crate::annotate::Tool;
use crate::capture_toolbar::{self, ExportActionLabels};
use crate::controller::{Controller, ScrollFinishAction};
use crate::recording_bar::exclude_from_capture;

actions!(
    scroll_bar,
    [
        FinishCopy,
        FinishSave,
        FinishEdit,
        CancelScroll,
        ToggleAutoScroll,
        TogglePreview,
        ResetScroll,
    ]
);

mod preview;
pub use preview::ScrollPreview;
#[cfg(test)]
use preview::*;

pub const SCROLL_BAR_SIZE: (f32, f32) = (586., 36.);
const SCROLL_BAR_WARNING_HEIGHT: f32 = 28.;
pub const SCROLL_BAR_EXPANDED_HEIGHT: f32 = SCROLL_BAR_SIZE.1 + SCROLL_BAR_WARNING_HEIGHT;
pub const PREVIEW_WINDOW_WIDTH: f32 = 280.;
const CONTEXT: &str = "ScrollBar";
const PREVIEW_CONTENT_WIDTH: f32 = PREVIEW_WINDOW_WIDTH - 16.;
const PREVIEW_CHROME_HEIGHT: f32 = 48.;
const PREVIEW_AREA_PADDING: f32 = 16.;

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CancelScroll, Some(CONTEXT)),
        KeyBinding::new("enter", FinishCopy, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("s"), FinishSave, Some(CONTEXT)),
        KeyBinding::new("e", FinishEdit, Some(CONTEXT)),
        KeyBinding::new("space", ToggleAutoScroll, Some(CONTEXT)),
    ]);
}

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

pub fn scroll_preview_bounds(
    display_bounds: Bounds<Pixels>,
    selection: Bounds<Pixels>,
    bar: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let gap = px(10.);
    let margin = px(16.);
    let w = px(PREVIEW_WINDOW_WIDTH);
    let max_h = (display_bounds.size.height - margin * 2.).max(px(220.));
    let content_h = PREVIEW_CONTENT_WIDTH * selection.size.height.as_f32()
        / selection.size.width.as_f32().max(1.0);
    let h = (px(content_h + PREVIEW_CHROME_HEIGHT))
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
                .min(above - bounds.size.height);
    } else if below >= px(220.) {
        bounds.origin.y = bar.origin.y + bar.size.height + gap;
        bounds.size.height = bounds.size.height.min(below - margin);
    } else if bar.origin.x - display_bounds.origin.x >= gap + w {
        bounds.origin.x = bar.origin.x - gap - w;
    } else {
        bounds.origin.x = (bar.origin.x + bar.size.width + gap)
            .min(display_bounds.origin.x + display_bounds.size.width - w)
            .max(display_bounds.origin.x);
    }
    bounds
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollStatusTone {
    Active,
    Success,
    Warning,
}

struct ScrollStatusInfo {
    label: String,
    tone: ScrollStatusTone,
    warning: Option<String>,
}

fn scroll_status_info(snap: &ScrollSnapshot) -> ScrollStatusInfo {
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct ScrollBarDisplayState {
    started: bool,
    finishing: bool,
    status: ScrollStatus,
    warning: Option<ScrollWarning>,
    auto_scrolling: bool,
    auto_direction: ScrollDirection,
    preview_visible: bool,
    can_undo: bool,
}

impl ScrollBarDisplayState {
    fn from_controller(controller: &Controller) -> Option<Self> {
        let snap = controller.scroll_snapshot()?;
        Some(Self {
            started: snap.started,
            finishing: controller.is_finishing_scroll(),
            status: snap.status,
            warning: snap.warning,
            auto_scrolling: snap.auto_scrolling,
            auto_direction: snap.auto_direction,
            preview_visible: controller.is_scroll_preview_visible(),
            can_undo: controller
                .scroll_annotations()
                .is_some_and(|layer| layer.can_undo()),
        })
    }
}

pub struct ScrollBar {
    controller: Entity<Controller>,
    focus_handle: FocusHandle,
    last_resized: Rc<Cell<Option<Size<Pixels>>>>,
    display_state: Option<ScrollBarDisplayState>,
    _subscription: Subscription,
}

fn should_resize_scroll_bar(current: Size<Pixels>, measured: Size<Pixels>) -> bool {
    measured.width > px(0.)
        && measured.height > px(0.)
        && ((measured.width - current.width).abs() > px(0.5)
            || (measured.height - current.height).abs() > px(0.5))
}

fn drag_window(window: &mut Window) {
    #[cfg(target_os = "macos")]
    window.start_window_move();
    #[cfg(target_os = "windows")]
    crate::recording_bar::native_drag(window);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = window;
}

/// Unified scrolling-capture control bar card shared by the floating
/// `ScrollBar` window and the in-place `OverlayView` annotation state.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_scroll_bar_card(
    controller: Entity<Controller>,
    snap: &ScrollSnapshot,
    annotation_config: &snapit_store::AnnotationConfig,
    toolbar_config: &snapit_store::ToolbarConfig,
    active_tool: Option<Tool>,
    preview_visible: bool,
    can_act: bool,
    can_export: bool,
    can_undo: bool,
    id_prefix: &'static str,
    on_select_tool: impl Fn(Tool, &ClickEvent, &mut Window, &mut App) + 'static,
    on_drag: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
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

    let undo_ctrl = controller.clone();
    let clear_ctrl = controller.clone();
    let auto_up_ctrl = controller.clone();
    let auto_down_ctrl = controller.clone();
    let preview_ctrl = controller.clone();
    let reset_ctrl = controller.clone();
    let edit_ctrl = controller.clone();
    let ocr_ctrl = controller.clone();
    let pin_ctrl = controller.clone();
    let save_ctrl = controller.clone();
    let cancel_ctrl = controller.clone();
    let copy_ctrl = controller;

    let actions_toolbar = capture_toolbar::append_export_actions(
        capture_toolbar::append_annotation_tools(
            Toolbar::new(SharedString::from(format!("{id_prefix}-actions"))).p_0(),
            id_prefix,
            annotation_config,
            active_tool,
            can_undo,
            !can_export,
            theme,
            on_select_tool,
            move |_, _, cx| {
                undo_ctrl.update(cx, |controller, cx| controller.undo_scroll_annotation(cx));
            },
            move |_, _, cx| {
                clear_ctrl.update(cx, |controller, cx| controller.clear_scroll_annotations(cx));
            },
        )
        .content(capture_toolbar::toolbar_divider(theme))
        .children(
            toolbar_config
                .visible_scroll_control_items()
                .into_iter()
                .map(|item| match item {
                    snapit_store::ToolbarItem::ScrollAutoUp => {
                        let ctrl = auto_up_ctrl.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-auto-up")),
                            LucideIcon::ArrowUp,
                            auto_up_hint.clone(),
                            snap.auto_scrolling && snap.auto_direction == ScrollDirection::Up,
                            !can_export,
                        )
                        .on_click(move |_, _, cx| {
                            ctrl.update(cx, |controller, cx| {
                                controller.set_scroll_auto_direction(ScrollDirection::Up, cx)
                            });
                        })
                    }
                    snapit_store::ToolbarItem::ScrollAutoDown => {
                        let ctrl = auto_down_ctrl.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-auto-down")),
                            LucideIcon::ArrowDown,
                            auto_down_hint.clone(),
                            snap.auto_scrolling && snap.auto_direction == ScrollDirection::Down,
                            !can_export,
                        )
                        .on_click(move |_, _, cx| {
                            ctrl.update(cx, |controller, cx| {
                                controller.set_scroll_auto_direction(ScrollDirection::Down, cx)
                            });
                        })
                    }
                    snapit_store::ToolbarItem::ScrollPreviewToggle => {
                        let ctrl = preview_ctrl.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-preview-toggle")),
                            LucideIcon::PanelRight,
                            preview_hint.clone(),
                            preview_visible,
                            !can_act,
                        )
                        .on_click(move |_, _, cx| {
                            ctrl.update(cx, |controller, cx| controller.toggle_scroll_preview(cx));
                        })
                    }
                    _ => {
                        let ctrl = reset_ctrl.clone();
                        capture_toolbar::toolbar_button(
                            SharedString::from(format!("{id_prefix}-reset")),
                            LucideIcon::RotateCcw,
                            reset_hint.clone(),
                            false,
                            !can_export,
                        )
                        .on_click(move |_, _, cx| {
                            ctrl.update(cx, |controller, cx| controller.reset_scroll(cx));
                        })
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
            .on_click(move |_, _, cx| {
                edit_ctrl.update(cx, |controller, cx| {
                    controller.finish_scroll(ScrollFinishAction::Edit, cx)
                });
            }),
        )
        .content(capture_toolbar::toolbar_divider(theme)),
        id_prefix,
        ExportActionLabels::scroll(),
        !can_export,
        !can_act,
        move |_, _, cx| {
            ocr_ctrl.update(cx, |controller, cx| {
                controller.finish_scroll(ScrollFinishAction::Recognize, cx)
            });
        },
        move |_, _, cx| {
            pin_ctrl.update(cx, |controller, cx| {
                controller.finish_scroll(ScrollFinishAction::Pin, cx)
            });
        },
        move |_, _, cx| {
            save_ctrl.update(cx, |controller, cx| {
                controller.finish_scroll(ScrollFinishAction::Save, cx)
            });
        },
        move |_, _, cx| {
            cancel_ctrl.update(cx, |controller, cx| controller.cancel_scroll(cx));
        },
        move |_, _, cx| {
            copy_ctrl.update(cx, |controller, cx| {
                controller.finish_scroll(ScrollFinishAction::Copy, cx)
            });
        },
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
                .on_mouse_down(MouseButton::Left, on_drag)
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

impl ScrollBar {
    pub fn new(
        controller: Entity<Controller>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::overlay::set_floating_window_level(window);
        exclude_from_capture(window);
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let initial_state = ScrollBarDisplayState::from_controller(controller.read(cx));
        let subscription = cx.observe(&controller, |this, controller, cx| {
            let next_state = ScrollBarDisplayState::from_controller(controller.read(cx));
            if next_state != this.display_state {
                this.display_state = next_state;
                cx.notify();
            }
        });
        Self {
            controller,
            focus_handle,
            last_resized: Rc::new(Cell::new(None)),
            display_state: initial_state,
            _subscription: subscription,
        }
    }

    fn finish(&mut self, action: ScrollFinishAction, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.finish_scroll(action, cx));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.cancel_scroll(cx));
    }
}

impl Render for ScrollBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controller = self.controller.read(cx);
        if !controller.has_scroll() {
            return div().id("scroll-bar").size_full();
        }
        let Some(snap) = controller.scroll_snapshot() else {
            return div().id("scroll-bar").size_full();
        };
        let finishing = controller.is_finishing_scroll();
        let preview_visible = controller.is_scroll_preview_visible();
        let can_undo = controller
            .scroll_annotations()
            .is_some_and(|layer| layer.can_undo());
        let started = snap.started;
        let can_act = !finishing;
        let can_export = started && !finishing;
        let info = scroll_status_info(&snap);
        let show_warning = !preview_visible && info.warning.is_some();

        let theme = cx.theme().clone();
        let select_controller = self.controller.clone();
        let last_resized = self.last_resized.clone();
        let warning_row = info.warning.filter(|_| show_warning).map(|warning| {
            h_flex()
                .w_full()
                .h(px(SCROLL_BAR_WARNING_HEIGHT))
                .px_2p5()
                .gap_1p5()
                .items_center()
                .border_t_1()
                .border_color(theme.warning.opacity(0.45))
                .bg(theme.warning.opacity(0.14))
                .on_mouse_down(MouseButton::Left, |_, window, _| drag_window(window))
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
        });

        div()
            .id("scroll-bar")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .flex()
            .items_start()
            .on_action(cx.listener(|this, _: &FinishCopy, _, cx| {
                if this.controller.read(cx).can_finish_scroll() {
                    this.finish(ScrollFinishAction::Copy, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FinishSave, _, cx| {
                if this.controller.read(cx).can_finish_scroll() {
                    this.finish(ScrollFinishAction::Save, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FinishEdit, _, cx| {
                if this.controller.read(cx).can_finish_scroll() {
                    this.finish(ScrollFinishAction::Edit, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CancelScroll, _, cx| {
                if !this.controller.read(cx).is_finishing_scroll() {
                    this.cancel(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleAutoScroll, _, cx| {
                this.controller
                    .update(cx, |controller, cx| controller.toggle_scroll_auto(cx));
            }))
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| {
                this.controller
                    .update(cx, |controller, cx| controller.toggle_scroll_preview(cx));
            }))
            .on_action(cx.listener(|this, _: &ResetScroll, _, cx| {
                this.controller
                    .update(cx, |controller, cx| controller.reset_scroll(cx));
            }))
            .child(
                render_scroll_bar_card(
                    self.controller.clone(),
                    &snap,
                    &crate::settings::AppSettings::get(cx).annotations,
                    &crate::settings::AppSettings::get(cx).capture.toolbar,
                    None,
                    preview_visible,
                    can_act,
                    can_export,
                    can_undo,
                    "scroll-bar",
                    move |tool, _, _, cx| {
                        select_controller.update(cx, |controller, cx| {
                            controller.start_scroll_annotation_with_tool(tool, cx)
                        });
                    },
                    |_, window, _| drag_window(window),
                    warning_row,
                    &theme,
                )
                .relative()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let next = bounds.size;
                            if should_resize_scroll_bar(window.viewport_size(), next)
                                && last_resized.get() != Some(next)
                            {
                                last_resized.set(Some(next));
                                window.resize(next);
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                ),
            )
    }
}


#[cfg(test)]
mod tests;
