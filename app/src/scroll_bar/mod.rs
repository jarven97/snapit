//! Floating control bar and incremental live preview strip shown while a
//! scrolling screenshot is in progress.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyBinding, MouseDownEvent, ParentElement as _, Pixels, Render, Size, Styled as _,
    Subscription, Window, actions, canvas, div, px,
};
#[cfg(test)]
use gpui_kit::{Bounds, point, size};
use snapit_scroll::{ScrollDirection, ScrollSnapshot, ScrollStatus, ScrollWarning};
pub use snapit_ui::scroll_bar::{
    PREVIEW_AREA_PADDING, PREVIEW_CHROME_HEIGHT, PREVIEW_CONTENT_WIDTH,
    SCROLL_BAR_EXPANDED_HEIGHT, SCROLL_BAR_SIZE, ScrollBarCallbacks, ScrollStatusTone,
    render_scroll_warning_row, scroll_bar_bounds, scroll_preview_bounds, scroll_status_info,
};

use crate::annotate::Tool;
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

const CONTEXT: &str = "ScrollBar";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CancelScroll, Some(CONTEXT)),
        KeyBinding::new("enter", FinishCopy, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("s"), FinishSave, Some(CONTEXT)),
        KeyBinding::new("e", FinishEdit, Some(CONTEXT)),
        KeyBinding::new("space", ToggleAutoScroll, Some(CONTEXT)),
    ]);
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

    snapit_ui::scroll_bar::render_scroll_bar_card(
        snap,
        annotation_config,
        toolbar_config,
        active_tool,
        preview_visible,
        can_act,
        can_export,
        can_undo,
        id_prefix,
        ScrollBarCallbacks {
            on_select_tool: Rc::new(on_select_tool),
            on_undo: Rc::new(move |_, _, cx| {
                undo_ctrl.update(cx, |controller, cx| controller.undo_scroll_annotation(cx));
            }),
            on_clear: Rc::new(move |_, _, cx| {
                clear_ctrl.update(cx, |controller, cx| controller.clear_scroll_annotations(cx));
            }),
            on_auto_up: Rc::new(move |_, _, cx| {
                auto_up_ctrl.update(cx, |controller, cx| {
                    controller.set_scroll_auto_direction(ScrollDirection::Up, cx)
                });
            }),
            on_auto_down: Rc::new(move |_, _, cx| {
                auto_down_ctrl.update(cx, |controller, cx| {
                    controller.set_scroll_auto_direction(ScrollDirection::Down, cx)
                });
            }),
            on_toggle_preview: Rc::new(move |_, _, cx| {
                preview_ctrl.update(cx, |controller, cx| controller.toggle_scroll_preview(cx));
            }),
            on_reset: Rc::new(move |_, _, cx| {
                reset_ctrl.update(cx, |controller, cx| controller.reset_scroll(cx));
            }),
            on_edit: Rc::new(move |_, _, cx| {
                edit_ctrl.update(cx, |controller, cx| {
                    controller.finish_scroll(ScrollFinishAction::Edit, cx)
                });
            }),
            on_ocr: Rc::new(move |_, _, cx| {
                ocr_ctrl.update(cx, |controller, cx| {
                    controller.finish_scroll(ScrollFinishAction::Recognize, cx)
                });
            }),
            on_pin: Rc::new(move |_, _, cx| {
                pin_ctrl.update(cx, |controller, cx| {
                    controller.finish_scroll(ScrollFinishAction::Pin, cx)
                });
            }),
            on_save: Rc::new(move |_, _, cx| {
                save_ctrl.update(cx, |controller, cx| {
                    controller.finish_scroll(ScrollFinishAction::Save, cx)
                });
            }),
            on_cancel: Rc::new(move |_, _, cx| {
                cancel_ctrl.update(cx, |controller, cx| controller.cancel_scroll(cx));
            }),
            on_copy: Rc::new(move |_, _, cx| {
                copy_ctrl.update(cx, |controller, cx| {
                    controller.finish_scroll(ScrollFinishAction::Copy, cx)
                });
            }),
            on_drag: Rc::new(on_drag),
        },
        extra_bottom_row,
        theme,
    )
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
            render_scroll_warning_row(warning, |_, window, _| drag_window(window), &theme)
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
