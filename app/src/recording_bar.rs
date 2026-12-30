//! Small topmost control window shown next to the region while a GIF / APNG / MP4 is
//! recording: timer, pause / resume, cancel (discard) and stop (save).

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    Bounds, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Pixels, Render, Styled as _, Subscription, Window, actions, div, point, px,
    size,
};
pub use snapit_ui::recording_bar::BAR_SIZE;
use snapit_ui::recording_bar::{RecordingBarCallbacks, RecordingBarState, render_recording_bar_card};

/// Extra logical width reserved for the single-window mode badge on the bar.
const WINDOW_MODE_BAR_EXTRA_WIDTH: f32 = 72.;

/// Compute floating recording bar window bounds on `display_bounds`, preferring
/// free space outside `selection`.
pub(crate) fn recording_bar_bounds(
    display_bounds: Bounds<Pixels>,
    selection: Bounds<Pixels>,
    window_mode: bool,
) -> Bounds<Pixels> {
    let bar_width = if window_mode {
        BAR_SIZE.0 + WINDOW_MODE_BAR_EXTRA_WIDTH
    } else {
        BAR_SIZE.0
    };
    let bar = size(px(bar_width), px(BAR_SIZE.1));
    let gap = px(8.);
    let display_size = display_bounds.size;
    let bottom = selection.origin.y + selection.size.height;
    let right = selection.origin.x + selection.size.width;
    let aligned_x = if right >= bar.width {
        right - bar.width
    } else {
        selection.origin.x
    }
    .max(px(0.))
    .min((display_size.width - bar.width).max(px(0.)));
    let (x, y) = if bottom + gap + bar.height <= display_size.height {
        (aligned_x, bottom + gap)
    } else if selection.origin.y >= bar.height + gap {
        (aligned_x, selection.origin.y - gap - bar.height)
    } else if right + gap + bar.width <= display_size.width {
        (right + gap, (bottom - gap - bar.height).max(px(0.)))
    } else if selection.origin.x >= bar.width + gap {
        (
            selection.origin.x - gap - bar.width,
            (bottom - gap - bar.height).max(px(0.)),
        )
    } else {
        (aligned_x, (bottom - gap - bar.height).max(px(0.)))
    };
    Bounds::new(display_bounds.origin + point(x, y), bar)
}

use crate::controller::Controller;

actions!(
    recording_bar,
    [StopRecording, CancelRecording, TogglePauseRecording]
);

const CONTEXT: &str = "RecordingBar";

pub struct RecordingBar {
    controller: Entity<Controller>,
    focus_handle: FocusHandle,
    _subscription: Subscription,
}

/// Keep a control window out of the recording.
///
/// Windows honours `WDA_EXCLUDEFROMCAPTURE` for Desktop Duplication. The macOS
/// recorder drops the process's own windows through ScreenCaptureKit, so it
/// needs no per-window call.
pub(crate) fn exclude_from_capture(window: &mut Window) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
        };

        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
        if unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } == 0 {
            log::debug!("display affinity is not available on this Windows version");
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

impl RecordingBar {
    pub fn new(
        controller: Entity<Controller>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::overlay::set_floating_window_level(window);
        exclude_from_capture(window);
        cx.bind_keys([
            // Esc throws the recording away; stopping is an explicit action
            // (the button, Enter, or a global hotkey) and always saves.
            KeyBinding::new("escape", CancelRecording, Some(CONTEXT)),
            KeyBinding::new("enter", StopRecording, Some(CONTEXT)),
            KeyBinding::new("space", TogglePauseRecording, Some(CONTEXT)),
        ]);
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let subscription = cx.observe(&controller, |_, _, cx| cx.notify());
        Self {
            controller,
            focus_handle,
            _subscription: subscription,
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.stop_recording(cx));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.cancel_recording(cx));
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.toggle_recording_pause(cx));
    }

    /// Move the window with the system drag loop.
    fn drag(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        window.start_window_move();
        #[cfg(target_os = "windows")]
        native_drag(window);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = window;
    }
}

/// The window has no titlebar, so the drag has to start as a caption drag.
#[cfg(target_os = "windows")]
pub(crate) fn native_drag(window: &mut Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{HTCAPTION, SendMessageW, WM_NCLBUTTONDOWN};

    let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
    unsafe {
        ReleaseCapture();
        SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn click_through_ex_style(
    style: isize,
    layered: isize,
    transparent: isize,
    no_activate: isize,
) -> isize {
    style | layered | transparent | no_activate
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn interactive_ex_style(
    style: isize,
    layered: isize,
    transparent: isize,
    no_activate: isize,
) -> isize {
    style & !(layered | transparent | no_activate)
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn needs_layered_alpha(style: isize, no_redirection_bitmap: isize) -> bool {
    (style & no_redirection_bitmap) == 0
}

/// Let pointer events fall through to whatever is underneath. macOS has a window
/// flag for this; on Windows the extended style does the hit-testing.
fn make_click_through(window: &mut Window) {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::{AnyObject, Bool};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return;
        };
        unsafe {
            let view = handle.ns_view.as_ptr().cast::<AnyObject>();
            let native_window: *mut AnyObject = msg_send![view, window];
            if !native_window.is_null() {
                let _: () = msg_send![native_window, setIgnoresMouseEvents: Bool::YES];
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE,
            SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes, SetWindowLongPtrW,
            SetWindowPos, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
            WS_EX_TRANSPARENT,
        };

        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                click_through_ex_style(
                    style,
                    WS_EX_LAYERED as isize,
                    WS_EX_TRANSPARENT as isize,
                    WS_EX_NOACTIVATE as isize,
                ),
            );
            if needs_layered_alpha(style, WS_EX_NOREDIRECTIONBITMAP as isize) {
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            }
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = window;
}

pub(crate) fn make_interactive_window(window: &mut Window) {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::{AnyObject, Bool};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return;
        };
        unsafe {
            let view = handle.ns_view.as_ptr().cast::<AnyObject>();
            let native_window: *mut AnyObject = msg_send![view, window];
            if !native_window.is_null() {
                let _: () = msg_send![native_window, setIgnoresMouseEvents: Bool::NO];
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowLongPtrW, SetWindowPos, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
        };

        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                interactive_ex_style(
                    style,
                    WS_EX_LAYERED as isize,
                    WS_EX_TRANSPARENT as isize,
                    WS_EX_NOACTIVATE as isize,
                ),
            );
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = window;
}

/// Prepare a window that covers the recorded display: keep it out of the
/// capture and let pointer events reach the app being recorded.
pub(crate) fn make_recording_window(window: &mut Window) {
    exclude_from_capture(window);
    make_click_through(window);
}

impl Render for RecordingBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controller = self.controller.read(cx);
        if !controller.has_recording() {
            return div().id("recording-bar").size_full();
        }
        let state = RecordingBarState {
            encoding: controller.is_encoding_recording(),
            starting: controller.is_starting_recording(),
            paused: controller.is_recording_paused(),
            can_pause: controller.can_pause_recording(),
            window_mode: controller.is_window_recording(),
            progress: controller.recording_progress(),
            format_label: controller
                .recording_format()
                .map(crate::controller::format_label),
        };
        let theme = cx.theme();
        let weak_drag = cx.entity().downgrade();
        let weak_pause = cx.entity().downgrade();
        let weak_cancel = cx.entity().downgrade();
        let weak_stop = cx.entity().downgrade();

        div()
            .id("recording-bar")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .on_action(cx.listener(|this, _: &StopRecording, _, cx| {
                if !this.controller.read(cx).is_encoding_recording() {
                    this.stop(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CancelRecording, _, cx| {
                if !this.controller.read(cx).is_encoding_recording() {
                    this.cancel(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &TogglePauseRecording, _, cx| {
                if this.controller.read(cx).can_pause_recording() {
                    this.toggle_pause(cx);
                }
            }))
            .child(
                render_recording_bar_card(
                    &state,
                    RecordingBarCallbacks {
                        on_drag: Rc::new(move |_, window, cx| {
                            let _ = weak_drag.update(cx, |this, cx| this.drag(window, cx));
                        }),
                        on_toggle_pause: Rc::new(move |_, _, cx| {
                            let _ = weak_pause.update(cx, |this, cx| this.toggle_pause(cx));
                        }),
                        on_cancel: Rc::new(move |_, _, cx| {
                            let _ = weak_cancel.update(cx, |this, cx| this.cancel(cx));
                        }),
                        on_stop: Rc::new(move |_, _, cx| {
                            let _ = weak_stop.update(cx, |this, cx| this.stop(cx));
                        }),
                    },
                    None,
                    theme,
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BAR_SIZE, WINDOW_MODE_BAR_EXTRA_WIDTH, click_through_ex_style, interactive_ex_style,
        needs_layered_alpha, recording_bar_bounds,
    };
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn recording_bar_bounds_widens_for_window_mode_and_stays_inside_display() {
        let display = Bounds::new(point(px(100.), px(50.)), size(px(1200.), px(800.)));
        let selection = Bounds::new(point(px(200.), px(150.)), size(px(400.), px(300.)));
        let region_bar = recording_bar_bounds(display, selection, false);
        let window_bar = recording_bar_bounds(display, selection, true);
        assert_eq!(region_bar.size.width, px(BAR_SIZE.0));
        assert_eq!(
            window_bar.size.width,
            px(BAR_SIZE.0 + WINDOW_MODE_BAR_EXTRA_WIDTH)
        );
        assert_eq!(window_bar.origin.y, px(50. + 450. + 8.));
    }

    const LAYERED: isize = 0x0008_0000;
    const TRANSPARENT: isize = 0x0000_0020;
    const NO_ACTIVATE: isize = 0x0800_0000;
    const NO_REDIRECTION_BITMAP: isize = 0x0020_0000;
    const TOPMOST: isize = 0x0000_0008;

    #[test]
    fn windows_click_through_sets_layered_with_transparent_and_restores_cleanly() {
        let base = TOPMOST | NO_REDIRECTION_BITMAP;
        let through = click_through_ex_style(base, LAYERED, TRANSPARENT, NO_ACTIVATE);
        assert_ne!(
            through & LAYERED,
            0,
            "WS_EX_LAYERED is required for click-through"
        );
        assert_ne!(through & TRANSPARENT, 0);
        assert_ne!(through & NO_ACTIVATE, 0);
        assert_ne!(
            through & TOPMOST,
            0,
            "unrelated exstyle bits must remain intact"
        );
        assert!(
            !needs_layered_alpha(base, NO_REDIRECTION_BITMAP),
            "DirectComposition windows with WS_EX_NOREDIRECTIONBITMAP skip SetLayeredWindowAttributes"
        );
        assert!(needs_layered_alpha(TOPMOST, NO_REDIRECTION_BITMAP));

        let restored = interactive_ex_style(through, LAYERED, TRANSPARENT, NO_ACTIVATE);
        assert_eq!(restored, base);
    }
}
