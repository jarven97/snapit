//! Shared recording control bar UI component used by both `apps/desktop` and
//! `apps/web` overlays.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    Disableable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, InteractiveElement as _, MouseButton, MouseDownEvent,
    ParentElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};

/// Default floating recording bar size in logical pixels: wide enough for the
/// status dot, timer label, and three icon-only buttons side by side.
pub const BAR_SIZE: (f32, f32) = (312., 44.);

/// Formats an elapsed or maximum recording duration as `MM:SS`.
pub fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

/// Pure view-model snapshot rendered by [`render_recording_bar_card`].
#[derive(Clone, Debug)]
pub struct RecordingBarState {
    pub encoding: bool,
    pub starting: bool,
    pub paused: bool,
    pub can_pause: bool,
    pub window_mode: bool,
    pub progress: Option<(Duration, Duration)>,
    pub format_label: Option<String>,
}

pub type RecordingDragCallback = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;
pub type RecordingClickCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Interactive callbacks wired into [`render_recording_bar_card`].
pub struct RecordingBarCallbacks {
    pub on_drag: RecordingDragCallback,
    pub on_toggle_pause: RecordingClickCallback,
    pub on_cancel: RecordingClickCallback,
    pub on_stop: RecordingClickCallback,
}

/// Localized status text shown next to the recording indicator dot.
pub fn recording_status_label(state: &RecordingBarState) -> String {
    if state.encoding {
        let format = state
            .format_label
            .clone()
            .unwrap_or_else(|| t!("format.gif").to_string());
        t!("recording.encoding", format = format).to_string()
    } else if state.starting {
        t!("recording.starting").to_string()
    } else if state.paused {
        let elapsed = format_duration(
            state
                .progress
                .map(|(elapsed, _)| elapsed)
                .unwrap_or_default(),
        );
        t!("recording.paused", elapsed = elapsed).to_string()
    } else {
        state
            .progress
            .map(|(elapsed, max)| {
                let elapsed = format_duration(elapsed);
                if max.is_zero() {
                    t!("recording.elapsed", elapsed = elapsed).to_string()
                } else {
                    t!(
                        "recording.progress",
                        elapsed = elapsed,
                        total = format_duration(max)
                    )
                    .to_string()
                }
            })
            .unwrap_or_else(|| t!("recording.finishing").to_string())
    }
}

/// Renders the themed recording control bar card shared by desktop and web.
pub fn render_recording_bar_card(
    state: &RecordingBarState,
    callbacks: RecordingBarCallbacks,
    extra_control: Option<AnyElement>,
    theme: &Theme,
) -> Div {
    let label = recording_status_label(state);
    let can_act = !state.encoding;
    let pause_hint = if state.paused {
        t!("recording.resume").to_string()
    } else {
        t!("recording.pause").to_string()
    };
    let cancel_hint = t!("recording.cancel").to_string();
    let stop_hint = if state.encoding {
        t!("recording.busy").to_string()
    } else {
        t!("recording.stop_hint").to_string()
    };
    let stop_label = t!("recording.stop").to_string();

    let on_drag = callbacks.on_drag;
    let on_toggle_pause = callbacks.on_toggle_pause;
    let on_cancel = callbacks.on_cancel;
    let on_stop = callbacks.on_stop;

    h_flex()
        .px_2()
        .gap_2()
        .items_center()
        .justify_between()
        .rounded(theme.radius)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .text_sm()
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            on_drag(event, window, cx);
        })
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().size_2().rounded_full().bg(
                    if state.encoding || state.paused {
                        theme.warning
                    } else {
                        theme.danger
                    },
                ))
                .when(state.window_mode, |this| {
                    this.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme.primary.opacity(0.16))
                            .text_xs()
                            .text_color(theme.primary)
                            .whitespace_nowrap()
                            .child(t!("recording.window_badge").to_string()),
                    )
                })
                .child(div().whitespace_nowrap().child(label)),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when_some(extra_control, |this, el| this.child(el))
                .child(
                    Button::new("pause-recording")
                        .small()
                        .ghost()
                        .icon(if state.paused {
                            LucideIcon::Play
                        } else {
                            LucideIcon::Pause
                        })
                        .tooltip(pause_hint.clone())
                        .accessibility_label(pause_hint)
                        .disabled(!state.can_pause)
                        .on_click(move |event, window, cx| {
                            on_toggle_pause(event, window, cx);
                        }),
                )
                .child(
                    Button::new("cancel-recording")
                        .small()
                        .ghost()
                        .icon(LucideIcon::CircleX)
                        .tooltip(cancel_hint.clone())
                        .accessibility_label(cancel_hint)
                        .disabled(!can_act)
                        .on_click(move |event, window, cx| {
                            on_cancel(event, window, cx);
                        }),
                )
                .child(
                    Button::new("stop-recording")
                        .small()
                        .icon(LucideIcon::CircleStop)
                        .tooltip(stop_hint)
                        .accessibility_label(stop_label)
                        .disabled(!can_act)
                        .on_click(move |event, window, cx| {
                            on_stop(event, window, cx);
                        }),
                ),
        )
}
