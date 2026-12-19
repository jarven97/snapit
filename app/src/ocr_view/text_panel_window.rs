//! Independent same-display floating plain-text window for Pin and Image Editor
//! in-place OCR.
//!
//! Uses `WindowKind::PopUp` (`NonactivatingPanel` on macOS) at the floating
//! window level without activating the application globally, so opening it from
//! a secondary monitor never pulls another app's foreground window across
//! displays, while still allowing the panel to live outside the host window.

use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, ClipboardItem, Context, Entity,
    FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, KeyBinding,
    MouseButton, ParentElement as _, Pixels, Render, SharedString, Styled as _, Task, WeakEntity,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, actions, div,
    prelude::FluentBuilder as _, px, size,
};

use super::text_panel::floating_panel_bounds;

const CONTEXT: &str = "SnapItOcrTextPanel";
const TOAST_DURATION: Duration = Duration::from_millis(1400);

actions!(snapit_ocr_text_panel, [CloseOcrTextPanel]);

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseOcrTextPanel, Some(CONTEXT))]);
}

/// Companion floating plain-text window anchored beside a Pin or Image Editor
/// window on the same display.
pub struct OcrTextPanelWindow {
    focus_handle: FocusHandle,
    textarea: Entity<TextareaState>,
    corner_radius: f32,
    toast: Option<(SharedString, Instant)>,
}

impl OcrTextPanelWindow {
    fn new(text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::overlay::set_floating_window_level(window);
        let corner_radius = crate::overlay::configure_floating_panel_window(window);
        let focus_handle = cx.focus_handle();
        let textarea = cx.new(|cx| TextareaState::new(window, cx));
        textarea.update(cx, |state, cx| {
            state.set_value(SharedString::from(text), window, cx);
            state.focus_handle(cx).focus(window, cx);
        });
        Self {
            focus_handle,
            textarea,
            corner_radius,
            toast: None,
        }
    }

    fn copy_text(&mut self, cx: &mut Context<Self>) {
        let text = self.textarea.read(cx).value().to_string();
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.toast = Some((t!("ocr.copied").to_string().into(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(TOAST_DURATION).await;
            this.update(cx, |this, cx| {
                if this
                    .toast
                    .as_ref()
                    .is_some_and(|(_, shown)| shown.elapsed() >= TOAST_DURATION)
                {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Render for OcrTextPanelWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let radius = if self.corner_radius > 0.0 {
            px(self.corner_radius)
        } else {
            theme.radius
        };
        let toast = self.toast.as_ref().map(|(text, _)| text.clone());

        v_flex()
            .id("ocr-text-panel-window")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(radius)
            .overflow_hidden()
            .on_action(cx.listener(|_, _: &CloseOcrTextPanel, window, _| {
                crate::overlay::close_window(window);
            }))
            .child(
                h_flex()
                    .id("ocr-text-panel-window-header")
                    .h(px(36.0))
                    .px_3()
                    .gap_2()
                    .items_center()
                    .justify_end()
                    .border_b_1()
                    .border_color(theme.border)
                    .cursor_move()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        #[cfg(target_os = "windows")]
                        crate::recording_bar::native_drag(window);
                        #[cfg(not(target_os = "windows"))]
                        window.start_window_move();
                        cx.stop_propagation();
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Button::new("ocr-text-window-copy")
                                    .primary()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .label(t!("ocr.copy").to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_text(cx);
                                    })),
                            )
                            .child(
                                Button::new("ocr-text-window-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .tooltip(t!("permission.close").to_string())
                                    .accessibility_label(t!("permission.close").to_string())
                                    .on_click(|_, window, _| {
                                        crate::overlay::close_window(window);
                                    }),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .child(Textarea::new(&self.textarea).flex_1().min_h_0()),
            )
            .when_some(toast, |this, text| {
                this.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.popover)
                                .text_color(theme.popover_foreground)
                                .text_xs()
                                .shadow_md()
                                .child(text),
                        ),
                )
            })
    }
}

/// Open a standalone non-activating floating OCR text panel window on the same
/// display as `host_window`, positioned right beside `host_window.bounds()`.
pub fn open_companion_window(
    text: String,
    host_window: &Window,
    cx: &mut App,
) -> Task<anyhow::Result<(AnyWindowHandle, Entity<OcrTextPanelWindow>)>> {
    open_companion_window_anchored(text, host_window.bounds(), host_window, cx)
}

/// Open a standalone non-activating floating OCR text panel window on the same
/// display as `host_window`, positioned right beside `anchor` (for example the
/// inset card bounds of a shadow-padded Pin window).
pub fn open_companion_window_anchored(
    text: String,
    anchor: Bounds<Pixels>,
    host_window: &Window,
    cx: &mut App,
) -> Task<anyhow::Result<(AnyWindowHandle, Entity<OcrTextPanelWindow>)>> {
    let display = host_window.display(cx);
    let display_id = display.as_ref().map(|d| d.id());
    let viewport = display
        .map(|d| d.bounds())
        .unwrap_or_else(|| Bounds::new(Default::default(), size(px(1440.0), px(900.0))));
    let bounds = floating_panel_bounds(Some(anchor), viewport, None);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: true,
        is_minimizable: false,
        display_id,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| OcrTextPanelWindow::new(text, window, cx))
    })
}

/// Close a companion OCR text panel window if it is still open.
pub fn close_companion_window(handle: &mut Option<AnyWindowHandle>, cx: &mut App) {
    if let Some(handle) = handle.take() {
        handle
            .update(cx, |_, window, _| crate::overlay::close_window(window))
            .ok();
    }
}

/// Returns true if `handle` still refers to a live open window.
pub fn is_companion_window_open(handle: Option<AnyWindowHandle>, cx: &App) -> bool {
    handle.is_some_and(|h| cx.windows().iter().any(|w| w.window_id() == h.window_id()))
}
