//! Platform-specific native window level, IME, and borderless FFI helpers.
//! Isolated from the GPUI overlay view so all `unsafe` Objective-C / Win32 calls
//! live behind a narrow, auditable boundary.

#[cfg(target_os = "macos")]
pub(super) fn control_key_held() -> bool {
    use objc2::msg_send;
    use objc2::runtime::AnyClass;

    // NSEventModifierFlagControl = 1 << 18 (NSEventModifierFlagDeviceIndependentFlagsMask).
    const NS_CONTROL_KEY_MASK: usize = 1 << 18;
    let Some(class) = AnyClass::get(c"NSEvent") else {
        return false;
    };
    // SAFETY: `NSEvent` is a standard AppKit class and `+modifierFlags` returns a scalar bitmask.
    let flags: usize = unsafe { msg_send![class, modifierFlags] };
    flags & NS_CONTROL_KEY_MASK != 0
}

#[cfg(target_os = "macos")]
pub(super) mod macos_window {
    use std::sync::{Once, OnceLock};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{ffi, msg_send, sel};
    use objc2_core_graphics::CGColor;
    use objc2_foundation::NSRect;

    use gpui_kit::{AnyWindowHandle, App, AsyncApp, Pixels, Point, Window};

    type ConstrainFn =
        unsafe extern "C-unwind" fn(&AnyObject, Sel, NSRect, *mut AnyObject) -> NSRect;
    type WindowLevelFn = unsafe extern "C-unwind" fn(&AnyObject, Sel) -> isize;

    static ORIGINAL: OnceLock<Imp> = OnceLock::new();

    /// 实现 `NSTextInputClient` 可选方法 `- (NSInteger)windowLevel`：
    /// `GPUIView` 继承自 `NSView` 且未实现该方法时，`NSTextInputContext` 会把
    /// TSM 的 `kTSMDocumentWindowLevelPropertyTag` 留空，导致系统原生中文输入法
    /// 把候选框放在默认层（20），被 27 层的全屏浮层遮挡。返回宿主窗口的真实
    /// `level` 后，输入法会自动浮在浮层上方，浮层无需降到菜单栏（24）以下。
    unsafe extern "C-unwind" fn view_window_level(this: &AnyObject, _selector: Sel) -> isize {
        unsafe {
            let window: *mut AnyObject = msg_send![this, window];
            if window.is_null() {
                0
            } else {
                msg_send![window, level]
            }
        }
    }

    /// 全屏尺寸的帧原样返回，不被 AppKit 压到菜单栏下方；小窗（pin/录制条）仍走原约束。
    /// 创建阶段窗口尚未上屏，screen 为 nil，也要按所有屏幕的完整尺寸匹配，
    /// 否则原约束在这一步就把全屏帧下移，浮层整体靠下。
    unsafe extern "C-unwind" fn constrain_frame_rect(
        this: &AnyObject,
        selector: Sel,
        frame: NSRect,
        screen: *mut AnyObject,
    ) -> NSRect {
        let full = unsafe { is_full_screen_frame(frame, screen) };
        if full {
            return frame;
        }
        match ORIGINAL.get() {
            Some(&imp) => unsafe {
                std::mem::transmute::<Imp, ConstrainFn>(imp)(this, selector, frame, screen)
            },
            None => frame,
        }
    }

    unsafe fn is_full_screen_frame(frame: NSRect, screen: *mut AnyObject) -> bool {
        let full = |screen_frame: NSRect| {
            (frame.size.width - screen_frame.size.width).abs() < 1.0
                && (frame.size.height - screen_frame.size.height).abs() < 1.0
        };
        if !screen.is_null() {
            return full(unsafe { msg_send![screen, frame] });
        }
        let Some(class) = AnyClass::get(c"NSScreen") else {
            return false;
        };
        let screens: *mut AnyObject = unsafe { msg_send![class, screens] };
        let count: usize = unsafe { msg_send![screens, count] };
        for index in 0..count {
            let screen: *mut AnyObject = unsafe { msg_send![screens, objectAtIndex: index] };
            if full(unsafe { msg_send![screen, frame] }) {
                return true;
            }
        }
        false
    }

    fn native_view_and_window(window: &Window) -> Option<(*mut AnyObject, *mut AnyObject)> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        unsafe {
            let view = handle.ns_view.as_ptr().cast::<AnyObject>();
            let native_window: *mut AnyObject = msg_send![view, window];
            (!native_window.is_null()).then_some((view, native_window))
        }
    }

    fn native_window(window: &Window) -> Option<*mut AnyObject> {
        native_view_and_window(window).map(|(_, native_window)| native_window)
    }

    unsafe fn remove_tracking_areas(view: *mut AnyObject) {
        if view.is_null() {
            return;
        }
        let areas: *mut AnyObject = unsafe { msg_send![view, trackingAreas] };
        if areas.is_null() {
            return;
        }
        let count: usize = unsafe { msg_send![areas, count] };
        let mut list = Vec::with_capacity(count);
        for index in 0..count {
            let area: *mut AnyObject = unsafe { msg_send![areas, objectAtIndex: index] };
            if !area.is_null() {
                list.push(area);
            }
        }
        for area in list {
            unsafe {
                let _: () = msg_send![view, removeTrackingArea: area];
            }
        }
    }

    unsafe fn detach_native_window(native_window: *mut AnyObject, ns_view: *mut AnyObject) {
        unsafe {
            // 必须在 orderOut 之前清掉 delegate，避免窗口隐藏触发 windowDidResignKey
            // 并把 activate_callback 投递给即将或已经移除的 GPUI WindowId。
            let _: () = msg_send![native_window, setDelegate: std::ptr::null_mut::<AnyObject>()];
            let _: Bool =
                msg_send![native_window, makeFirstResponder: std::ptr::null_mut::<AnyObject>()];
            let _: () = msg_send![native_window, setIgnoresMouseEvents: Bool::YES];
            remove_tracking_areas(ns_view);
            let content_view: *mut AnyObject = msg_send![native_window, contentView];
            if !content_view.is_null() {
                remove_tracking_areas(content_view);
                let subviews: *mut AnyObject = msg_send![content_view, subviews];
                if !subviews.is_null() {
                    let count: usize = msg_send![subviews, count];
                    let mut list = Vec::with_capacity(count);
                    for index in 0..count {
                        let subview: *mut AnyObject = msg_send![subviews, objectAtIndex: index];
                        if !subview.is_null() {
                            list.push(subview);
                        }
                    }
                    for subview in list {
                        remove_tracking_areas(subview);
                    }
                }
            }
            let _: () = msg_send![native_window, orderOut: std::ptr::null_mut::<AnyObject>()];
        }
    }

    /// 预建浮层以零 alpha 置前：GPUI 在冻结期间就能建好 surface、画完透明首帧，而
    /// AppKit 的默认不透明底色不会露出来。GPUI 创建窗口时先 `orderFront` 再应用
    /// `window_background`，直接 `show: true` 会把整屏白底闪一下。零 alpha 的窗口也
    /// 不参与截图合成，冻结帧仍然只包含真实桌面，同时挡住冻结期间的误点击。
    ///
    /// 未出过帧的 `CAMetalLayer` 默认不透明黑，`reveal` 一恢复 alpha 就会黑一帧。
    /// 这里把图层底色清成透明，置前时最后一层画布就是桌面本身。
    pub(crate) fn request_native_display(window: &Window, cx: &mut App) {
        let Some((native_view, native_window)) = native_view_and_window(window) else {
            return;
        };
        // GPUI's frame source can remain stopped for a window created hidden.
        // Run its AppKit display callback after the current update releases App.
        let (retained_view, retained_window) = unsafe {
            (
                Retained::retain(native_view).expect("live overlay view"),
                Retained::retain(native_window).expect("live overlay window"),
            )
        };
        cx.foreground_executor()
            .spawn(async move {
                let view_ptr = Retained::as_ptr(&retained_view).cast_mut();
                let window_ptr = Retained::as_ptr(&retained_window).cast_mut();
                unsafe {
                    let attached_window: *mut AnyObject = msg_send![view_ptr, window];
                    if attached_window != window_ptr {
                        return;
                    }
                    let _: () = msg_send![
                        view_ptr,
                        displayLayer: std::ptr::null_mut::<AnyObject>()
                    ];
                }
            })
            .detach();
    }

    pub fn pre_place(window: &mut Window, cx: &mut App) {
        let Some(native_window) = native_window(window) else {
            return;
        };
        unsafe {
            let occlusion: usize = msg_send![native_window, occlusionState];
            log::info!(target: "timing", "overlay pre-place: occlusion={occlusion}");
            let _: () = msg_send![native_window, setLevel: super::super::OVERLAY_WINDOW_LEVEL];
            let _: () = msg_send![native_window, setAlphaValue: 0.0f64];
            let _: () = msg_send![native_window, setIgnoresMouseEvents: Bool::YES];
            clear_layer_background(native_window);
            let _: () = msg_send![
                native_window,
                orderFront: std::ptr::null_mut::<AnyObject>()
            ];
        }
        request_native_display(window, cx);
    }

    pub fn ensure_application() {
        let Some(app_class) = AnyClass::get(c"GPUIApplication") else {
            log::warn!("GPUIApplication class not found before application()");
            return;
        };
        unsafe {
            let _: *mut AnyObject = msg_send![app_class, sharedApplication];
        }
    }

    pub fn set_window_level(window: &mut Window, level: isize) {
        let Some(native_window) = native_window(window) else {
            return;
        };
        unsafe {
            let _: () = msg_send![native_window, setLevel: level];
        }
    }

    unsafe fn set_clear_background(native_window: *mut AnyObject) {
        unsafe {
            let _: () = msg_send![native_window, setOpaque: Bool::NO];
            if let Some(color_class) = AnyClass::get(c"NSColor") {
                let clear: *mut AnyObject = msg_send![color_class, clearColor];
                let _: () = msg_send![native_window, setBackgroundColor: clear];
            }
            clear_layer_background(native_window);
        }
    }

    /// Removes the native drop shadow from a non-borderless floating panel
    /// (such as the companion OCR text window) while keeping its resizable
    /// frame intact, and returns the macOS system corner radius (10pt).
    pub fn configure_floating_panel_window(window: &mut Window) -> f32 {
        if let Some(native_window) = native_window(window) {
            unsafe {
                let _: () = msg_send![native_window, setHasShadow: Bool::NO];
            }
        }
        10.0
    }

    /// Prepares a hidden pinned-image window for borderless transparent
    /// presentation without invoking `setStyleMask:` or `makeKeyAndOrderFront:`
    /// while `App` is mutably borrowed, and returns the macOS system corner
    /// radius (10pt) for GPUI-side clipping.
    pub fn configure_pin_window(window: &mut Window) -> f32 {
        if let Some(native_window) = native_window(window) {
            unsafe {
                set_clear_background(native_window);
                let _: () = msg_send![native_window, setHasShadow: Bool::NO];
                let _: () = msg_send![native_window, setMovable: Bool::YES];
            }
        }
        10.0
    }

    /// Transitions a hidden pin window to `Borderless | NonactivatingPanel`,
    /// restores its exact requested screen origin (undoing any `Titled`
    /// menu-bar clamp), re-asserts clear transparency, and orders it front.
    /// Runs outside any `App` borrow so AppKit delegate callbacks cannot
    /// re-enter GPUI while `App` is borrowed.
    pub fn present_borderless_pin_window(
        handle: AnyWindowHandle,
        expected_origin: Point<Pixels>,
        cx: &mut AsyncApp,
    ) {
        let Some((retained_view, retained_window)) = handle
            .update(cx, |_, window, _| {
                let (view, native_win) = native_view_and_window(window)?;
                unsafe {
                    Some((
                        Retained::retain(view).expect("live pin view"),
                        Retained::retain(native_win).expect("live pin window"),
                    ))
                }
            })
            .ok()
            .flatten()
        else {
            return;
        };

        let view_ptr = Retained::as_ptr(&retained_view).cast_mut();
        let window_ptr = Retained::as_ptr(&retained_window).cast_mut();
        // NSWindowStyleMaskBorderless (0) | NSWindowStyleMaskNonactivatingPanel (1 << 7).
        const NS_NONACTIVATING_PANEL_MASK: usize = 1 << 7;
        unsafe {
            let attached_window: *mut AnyObject = msg_send![view_ptr, window];
            if attached_window != window_ptr {
                return;
            }
            let mut frame: NSRect = msg_send![window_ptr, frame];
            let screen: *mut AnyObject = msg_send![window_ptr, screen];
            let _: () = msg_send![window_ptr, setStyleMask: NS_NONACTIVATING_PANEL_MASK];
            if !screen.is_null() {
                let screen_frame: NSRect = msg_send![screen, frame];
                frame.origin.x = screen_frame.origin.x + expected_origin.x.as_f32() as f64;
                frame.origin.y = screen_frame.origin.y + screen_frame.size.height
                    - expected_origin.y.as_f32() as f64
                    - frame.size.height;
            }
            let _: () = msg_send![window_ptr, setFrame: frame, display: Bool::NO];
            set_clear_background(window_ptr);
            let _: () = msg_send![window_ptr, setHasShadow: Bool::NO];
            let _: () = msg_send![window_ptr, setMovable: Bool::YES];
            let _: () = msg_send![window_ptr, setLevel: super::super::FLOATING_WINDOW_LEVEL];
            let _: () = msg_send![
                window_ptr,
                makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()
            ];
            let _: Bool = msg_send![window_ptr, makeFirstResponder: view_ptr];
            let _: () = msg_send![
                view_ptr,
                displayLayer: std::ptr::null_mut::<AnyObject>()
            ];
        }
    }

    pub fn sync_typing_ime(window: &mut Window, typing: bool, cx: &mut App) {
        let Some((native_view, native_window)) = native_view_and_window(window) else {
            return;
        };
        let (retained_view, retained_window) = unsafe {
            (
                Retained::retain(native_view).expect("live overlay view"),
                Retained::retain(native_window).expect("live overlay window"),
            )
        };
        // Never call NSTextInputContext synchronously during Render::render:
        // AppKit may invoke NSTextInputClient callbacks that re-enter GPUI.
        cx.foreground_executor()
            .spawn(async move {
                let view_ptr = Retained::as_ptr(&retained_view).cast_mut();
                let window_ptr = Retained::as_ptr(&retained_window).cast_mut();
                unsafe {
                    let visible: Bool = msg_send![window_ptr, isVisible];
                    let attached_window: *mut AnyObject = msg_send![view_ptr, window];
                    if visible == Bool::NO || attached_window != window_ptr {
                        return;
                    }
                    let Some(context_class) = AnyClass::get(c"NSTextInputContext") else {
                        return;
                    };
                    let input_context: *mut AnyObject = msg_send![view_ptr, inputContext];
                    if input_context.is_null() {
                        return;
                    }
                    let current: *mut AnyObject = msg_send![context_class, currentInputContext];
                    if typing {
                        let is_key: Bool = msg_send![window_ptr, isKeyWindow];
                        if is_key == Bool::NO {
                            return;
                        }
                        let first_responder: *mut AnyObject =
                            msg_send![window_ptr, firstResponder];
                        if first_responder != view_ptr {
                            let _: Bool = msg_send![window_ptr, makeFirstResponder: view_ptr];
                        }
                        let current: *mut AnyObject =
                            msg_send![context_class, currentInputContext];
                        let has_marked: Bool = msg_send![view_ptr, hasMarkedText];
                        if current == input_context && has_marked == Bool::NO {
                            let _: () = msg_send![input_context, deactivate];
                            let _: () = msg_send![input_context, activate];
                        } else if current != input_context {
                            let _: () = msg_send![input_context, activate];
                        }
                        let _: () = msg_send![input_context, invalidateCharacterCoordinates];
                        let win_level: isize = msg_send![window_ptr, level];
                        let ctx_level: isize = msg_send![input_context, windowLevel];
                        log::info!(
                            "overlay macOS IME sync: typing=true window_level={win_level} context_window_level={ctx_level}"
                        );
                    } else if current == input_context {
                        let _: () = msg_send![input_context, discardMarkedText];
                    }
                }
            })
            .detach();
    }

    pub fn frontmost_other_app() -> Option<i32> {
        let workspace_class = AnyClass::get(c"NSWorkspace")?;
        unsafe {
            let workspace: *mut AnyObject = msg_send![workspace_class, sharedWorkspace];
            if workspace.is_null() {
                return None;
            }
            let app: *mut AnyObject = msg_send![workspace, frontmostApplication];
            if app.is_null() {
                return None;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            (pid > 0 && pid != std::process::id() as i32).then_some(pid)
        }
    }

    pub fn activate_app_single_window() {
        // NSApplicationActivateIgnoringOtherApps = 1 << 1，刻意不传
        // NSApplicationActivateAllWindows (1 << 0)，避免把后台其它面板拉到最前。
        const ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;
        let Some(app_class) = AnyClass::get(c"NSRunningApplication") else {
            return;
        };
        unsafe {
            let app: *mut AnyObject = msg_send![app_class, currentApplication];
            if !app.is_null() {
                let _: Bool = msg_send![app, activateWithOptions: ACTIVATE_IGNORING_OTHER_APPS];
            }
        }
    }

    pub fn restore_frontmost_app(pid: i32) {
        const ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;
        let Some(app_class) = AnyClass::get(c"NSRunningApplication") else {
            return;
        };
        unsafe {
            let app: *mut AnyObject =
                msg_send![app_class, runningApplicationWithProcessIdentifier: pid];
            if !app.is_null() {
                let _: Bool = msg_send![app, activateWithOptions: ACTIVATE_IGNORING_OTHER_APPS];
            }
        }
    }

    unsafe fn clear_layer_background(native_window: *mut AnyObject) {
        let content_view: *mut AnyObject = unsafe { msg_send![native_window, contentView] };
        if content_view.is_null() {
            return;
        }
        let layer: *mut AnyObject = unsafe { msg_send![content_view, layer] };
        if layer.is_null() {
            return;
        }
        unsafe {
            let _: () = msg_send![layer, setBackgroundColor: None::<&CGColor>];
            let _: () = msg_send![layer, setOpaque: Bool::NO];
        }
    }

    /// 从屏幕移除窗口并摘除事件回调，保留 GPUI 状态供稍后的 `remove_window` 销毁。
    /// `orderOut` 是同步且近乎零成本的；真正昂贵的是 GPUI 释放全屏 layer 的那 37 ms。
    pub fn hide(window: &mut Window) {
        let Some((ns_view, native_window)) = native_view_and_window(window) else {
            return;
        };
        unsafe {
            detach_native_window(native_window, ns_view);
        }
    }

    /// Returns the `CGDirectDisplayID` currently containing the mouse cursor,
    /// so dual-monitor activation only focuses the active display's overlay.
    pub fn mouse_display_id() -> Option<u32> {
        use objc2_foundation::{NSNumber, NSPoint, NSString};

        let event_class = AnyClass::get(c"NSEvent")?;
        let screen_class = AnyClass::get(c"NSScreen")?;
        unsafe {
            let loc: NSPoint = msg_send![event_class, mouseLocation];
            let screens: *mut AnyObject = msg_send![screen_class, screens];
            if screens.is_null() {
                return None;
            }
            let count: usize = msg_send![screens, count];
            let key = NSString::from_str("NSScreenNumber");
            for index in 0..count {
                let screen: *mut AnyObject = msg_send![screens, objectAtIndex: index];
                let frame: NSRect = msg_send![screen, frame];
                let inside = loc.x >= frame.origin.x
                    && loc.x < frame.origin.x + frame.size.width
                    && loc.y >= frame.origin.y
                    && loc.y < frame.origin.y + frame.size.height;
                if !inside {
                    continue;
                }
                let desc: *mut AnyObject = msg_send![screen, deviceDescription];
                if desc.is_null() {
                    continue;
                }
                let number: *mut NSNumber = msg_send![desc, objectForKey: &*key];
                if !number.is_null() {
                    return Some((*number).unsignedIntValue());
                }
            }
            None
        }
    }

    /// 把窗口置前并恢复可见。多屏场景仅对鼠标所在屏执行
    /// `activate_app_single_window` 与 `makeKeyAndOrderFront`，副屏只 `orderFront`，
    /// 避免双窗重复激活与互相抢焦点。
    pub fn reveal(window: &mut Window, make_key: bool) {
        let Some(native_window) = native_window(window) else {
            return;
        };
        unsafe {
            let _: () = msg_send![native_window, setLevel: super::super::OVERLAY_WINDOW_LEVEL];
            let _: () = msg_send![native_window, setAlphaValue: 1.0f64];
            let _: () = msg_send![native_window, setIgnoresMouseEvents: Bool::NO];
            if make_key {
                activate_app_single_window();
                let _: () = msg_send![
                    native_window,
                    makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()
                ];
            } else {
                let _: () = msg_send![
                    native_window,
                    orderFront: std::ptr::null_mut::<AnyObject>()
                ];
            }
        }
    }

    /// 1. 替换 `GPUIPanel` 的 `constrainFrameRect:toScreen:`：GPUI 把浮层建成 titled
    ///    面板，AppKit 默认把它压到菜单栏下，再异步改 borderless 移回全屏就会闪一下。
    ///    替换后全屏帧从创建起就不被下压（titled 已无 chrome、level 27 盖住菜单栏）。
    /// 2. 为 `GPUIView` 补充 `NSTextInputClient` 可选方法 `- (NSInteger)windowLevel`，
    ///    把当前宿主窗口的 `level` 上报给 `NSTextInputContext` / TSM。
    pub fn install() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| unsafe {
            if let Some(class) = AnyClass::get(c"GPUIPanel") {
                let selector = sel!(constrainFrameRect:toScreen:);
                if let Some(method) = class.instance_method(selector) {
                    let _ = ORIGINAL.set(method.implementation());
                    let types = ffi::method_getTypeEncoding(method);
                    let imp =
                        std::mem::transmute::<ConstrainFn, Imp>(constrain_frame_rect as ConstrainFn);
                    ffi::class_replaceMethod(
                        class as *const AnyClass as *mut AnyClass,
                        selector,
                        imp,
                        types,
                    );
                    log::info!("constrain override installed on GPUIPanel");
                } else {
                    log::warn!("constrain override: constrainFrameRect method not found");
                }
            } else {
                log::warn!("constrain override: GPUIPanel class not found");
            }

            if let Some(view_class) = AnyClass::get(c"GPUIView") {
                let selector = sel!(windowLevel);
                if view_class.instance_method(selector).is_none() {
                    let imp = std::mem::transmute::<WindowLevelFn, Imp>(
                        view_window_level as WindowLevelFn,
                    );
                    let added = ffi::class_addMethod(
                        view_class as *const AnyClass as *mut AnyClass,
                        selector,
                        imp,
                        c"q@:".as_ptr(),
                    );
                    log::info!(
                        "NSTextInputClient windowLevel installed on GPUIView: added={}",
                        added.as_bool()
                    );
                }
            } else {
                log::warn!("NSTextInputClient windowLevel: GPUIView class not found");
            }
        });
    }
}

#[cfg(target_os = "windows")]
pub(super) mod windows_window {
    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_BORDER, WS_CAPTION,
        WS_DLGFRAME, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };

    /// GPUI 在 Windows 上创建 `WindowKind::PopUp` 时使用 `dwStyle = 0`（`WS_OVERLAPPED`）
    /// 并调用 `SetWindowPlacement`：`WS_OVERLAPPED` 带有非客户区边框，GPUI 的
    /// `calculate_window_rect` 又把底边框高度均分并从 `rect.top` 扣除，叠加
    /// `SetWindowPlacement` 按工作区（`rcWork`）避让任务栏的自动调整，会导致全屏冻结
    /// 浮层整体向上偏移、冻结瞬间画面抖动。
    /// 在首帧绘制前切为纯无边框 `WS_POPUP`，并用屏幕坐标系的 `SetWindowPos` 精确对齐
    /// 到显示器物理像素矩形。
    pub fn place_fullscreen(window: &mut Window, x: i32, y: i32, width: i32, height: i32) {
        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
        let frame_bits = WS_CAPTION | WS_THICKFRAME | WS_BORDER | WS_DLGFRAME | WS_SYSMENU;
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let borderless = (style & !(frame_bits as isize)) | (WS_POPUP as isize);
            SetWindowLongPtrW(hwnd, GWL_STYLE, borderless);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_FRAMECHANGED | SWP_NOACTIVATE,
            );
        }
    }

    /// Keep floating control bars above the fullscreen recording outline within
    /// the `TOPMOST` Z-band without stealing focus.
    pub fn raise_topmost(window: &mut Window) {
        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    /// Strips native Win32 frame/DWM drop shadow and DWM rounding from a pin
    /// window, returning the OS-aligned corner radius (`8.0` on Windows 11
    /// build >= 22000, `0.0` on Windows 10) for GPUI-side clipping.
    pub fn configure_pin_window(window: &mut Window) -> f32 {
        let Ok(handle) = HasWindowHandle::window_handle(&*window) else {
            return windows_system_corner_radius();
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return windows_system_corner_radius();
        };
        let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
        let frame_bits = WS_CAPTION | WS_THICKFRAME | WS_BORDER | WS_DLGFRAME | WS_SYSMENU;
        let preference = DWMWCP_DONOTROUND;
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let borderless = (style & !(frame_bits as isize)) | (WS_POPUP as isize);
            SetWindowLongPtrW(hwnd, GWL_STYLE, borderless);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&preference as *const i32).cast::<std::ffi::c_void>(),
                std::mem::size_of::<i32>() as u32,
            );
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        windows_system_corner_radius()
    }

    fn windows_system_corner_radius() -> f32 {
        #[repr(C)]
        struct OsVersionInfoExW {
            dw_os_version_info_size: u32,
            dw_major_version: u32,
            dw_minor_version: u32,
            dw_build_number: u32,
            dw_platform_id: u32,
            sz_csd_version: [u16; 128],
            w_service_pack_major: u16,
            w_service_pack_minor: u16,
            w_suite_mask: u16,
            w_product_type: u8,
            w_reserved: u8,
        }

        type RtlGetVersionFn = unsafe extern "system" fn(*mut OsVersionInfoExW) -> i32;

        const NTDLL: &[u16] = &[
            b'n' as u16,
            b't' as u16,
            b'd' as u16,
            b'l' as u16,
            b'l' as u16,
            b'.' as u16,
            b'd' as u16,
            b'l' as u16,
            b'l' as u16,
            0,
        ];
        unsafe {
            let module = GetModuleHandleW(NTDLL.as_ptr());
            if module.is_null() {
                return 0.0;
            }
            let Some(proc) = GetProcAddress(module, c"RtlGetVersion".as_ptr().cast()) else {
                return 0.0;
            };
            let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc);
            let mut info: OsVersionInfoExW = std::mem::zeroed();
            info.dw_os_version_info_size = std::mem::size_of::<OsVersionInfoExW>() as u32;
            if rtl_get_version(&mut info) == 0 {
                return super::windows_corner_radius_for_build(info.dw_build_number);
            }
        }
        0.0
    }
}

/// Maps Windows OS build numbers to the system window corner radius (`8.0` on
/// Windows 11 build >= 22000, `0.0` on Windows 10 and earlier).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn windows_corner_radius_for_build(build: u32) -> f32 {
    if build >= 22000 { 8.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::windows_corner_radius_for_build;

    #[test]
    fn windows_pin_corner_radius_follows_os_build() {
        assert_eq!(windows_corner_radius_for_build(0), 0.0);
        assert_eq!(windows_corner_radius_for_build(19045), 0.0);
        assert_eq!(windows_corner_radius_for_build(21999), 0.0);
        assert_eq!(windows_corner_radius_for_build(22000), 8.0);
        assert_eq!(windows_corner_radius_for_build(26100), 8.0);
    }
}

