//! On-screen windows for window- and element-level auto selection.
//!
//! [`all`] returns windows in *global* monitor units (the same space as
//! `MonitorInfo::{x,y}`), ordered front-to-back.

use crate::WindowInfo;

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;

    use std::sync::OnceLock;

    use objc2_core_foundation::{
        CFDictionary, CFGetTypeID, CFNumber, CFNumberType, CFRetained, CFString, CFType, CGRect,
        ConcreteType as _,
    };

    struct WindowKeys {
        alpha: CFRetained<CFString>,
        layer: CFRetained<CFString>,
        sharing: CFRetained<CFString>,
        bounds: CFRetained<CFString>,
        number: CFRetained<CFString>,
        owner_pid: CFRetained<CFString>,
    }

    // SAFETY: CoreFoundation constant-like immutable `CFString` instances are
    // thread-safe to share across threads for dictionary lookups.
    unsafe impl Sync for WindowKeys {}
    unsafe impl Send for WindowKeys {}

    fn keys() -> &'static WindowKeys {
        static KEYS: OnceLock<WindowKeys> = OnceLock::new();
        KEYS.get_or_init(|| WindowKeys {
            alpha: CFString::from_str("kCGWindowAlpha"),
            layer: CFString::from_str("kCGWindowLayer"),
            sharing: CFString::from_str("kCGWindowSharingState"),
            bounds: CFString::from_str("kCGWindowBounds"),
            number: CFString::from_str("kCGWindowNumber"),
            owner_pid: CFString::from_str("kCGWindowOwnerPID"),
        })
    }
    use objc2_core_graphics::{
        CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    };

    use crate::{Region, WindowInfo};

    fn dict_value(dict: &CFDictionary, key: &CFString) -> Option<*const c_void> {
        // SAFETY: `dict` is a valid CFDictionary reference and `key` is a valid
        // static CFString alive for the entire process lifetime.
        let value = unsafe { dict.value((key as *const CFString).cast()) };
        (!value.is_null()).then_some(value)
    }

    fn dict_number<'a>(dict: &'a CFDictionary, key: &CFString) -> Option<&'a CFNumber> {
        let value = dict_value(dict, key)?;
        // SAFETY: `value` is a non-null CoreFoundation object borrowed from `dict`.
        let cf_type = unsafe { &*(value as *const CFType) };
        if CFGetTypeID(Some(cf_type)) != CFNumber::type_id() {
            return None;
        }
        // SAFETY: `CFGetTypeID` confirmed `value` is a `CFNumber` borrowed from `dict`.
        Some(unsafe { &*(value as *const CFNumber) })
    }

    fn dict_i32(dict: &CFDictionary, key: &CFString) -> Option<i32> {
        let number = dict_number(dict, key)?;
        let mut out = 0i32;
        // SAFETY: `out` is a valid writable `i32` matching `CFNumberType::IntType`.
        unsafe { number.value(CFNumberType::IntType, (&mut out as *mut i32).cast()) }.then_some(out)
    }

    fn dict_f64(dict: &CFDictionary, key: &CFString) -> Option<f64> {
        let number = dict_number(dict, key)?;
        let mut out = 0f64;
        // SAFETY: `out` is a valid writable `f64` matching `CFNumberType::Float64Type`.
        unsafe { number.value(CFNumberType::Float64Type, (&mut out as *mut f64).cast()) }
            .then_some(out)
    }

    fn as_cf_dict<'a>(ptr: *const c_void) -> Option<&'a CFDictionary> {
        if ptr.is_null() {
            return None;
        }
        // SAFETY: Caller guarantees `ptr` points to a live CoreFoundation object.
        let cf_type = unsafe { &*(ptr as *const CFType) };
        if CFGetTypeID(Some(cf_type)) != CFDictionary::type_id() {
            return None;
        }
        // SAFETY: `CFGetTypeID` confirmed `ptr` is a `CFDictionary`.
        Some(unsafe { &*(ptr as *const CFDictionary) })
    }

    pub fn all() -> Vec<WindowInfo> {
        // The list is ordered front-to-back; desktop elements are excluded.
        let keys = keys();
        let Some(list) = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            0,
        ) else {
            return Vec::new();
        };
        let mut windows = Vec::new();
        for index in 0..list.count() {
            // SAFETY: `index` is strictly within `0..list.count()`.
            let entry = unsafe { list.value_at_index(index) };
            let Some(dict) = as_cf_dict(entry) else {
                continue;
            };
            // Invisible helpers and capture-excluded windows are not in the
            // frozen frame, so selecting them would capture the wrong pixels.
            if dict_f64(dict, &keys.alpha).unwrap_or(0.0) <= 0.0 {
                continue;
            }
            // Only normal application windows. The menu bar, status items,
            // the Dock, and Notification Center report their own layers; the
            // last is a full-screen transparent window that would otherwise
            // sit in front of every app and win the hit test with no
            // selectable elements inside.
            if dict_i32(dict, &keys.layer).unwrap_or(0) != 0 {
                continue;
            }
            if dict_i32(dict, &keys.sharing).unwrap_or(0) == 0 {
                continue;
            }
            let Some(bounds) = dict_value(dict, &keys.bounds).and_then(as_cf_dict) else {
                continue;
            };
            let mut rect = CGRect::default();
            // SAFETY: `bounds` is a verified `CFDictionary` and `rect` is a valid out-pointer.
            if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(bounds), &mut rect) } {
                continue;
            }
            if rect.size.width < 1.0 || rect.size.height < 1.0 {
                continue;
            }
            windows.push(WindowInfo::new(
                Region::new(
                    rect.origin.x as f32,
                    rect.origin.y as f32,
                    rect.size.width as f32,
                    rect.size.height as f32,
                ),
                dict_f64(dict, &keys.number).unwrap_or(0.0) as u64,
                dict_f64(dict, &keys.owner_pid).unwrap_or(0.0) as u32,
            ));
        }
        windows
    }
    pub fn bounds(window_id: u64) -> Option<Region> {
        let cg_id = u32::try_from(window_id).ok().filter(|&id| id != 0)?;
        let keys = keys();
        let list = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionIncludingWindow | CGWindowListOption::OptionOnScreenOnly,
            cg_id,
        )?;
        if list.count() == 0 {
            return None;
        }
        // SAFETY: `list.count() > 0`, so index 0 is in bounds.
        let entry = unsafe { list.value_at_index(0) };
        let dict = as_cf_dict(entry)?;
        if dict_f64(dict, &keys.alpha).unwrap_or(0.0) <= 0.0 {
            return None;
        }
        let bounds = dict_value(dict, &keys.bounds).and_then(as_cf_dict)?;
        let mut rect = CGRect::default();
        // SAFETY: `bounds` is a verified `CFDictionary` and `rect` is a valid out-pointer.
        if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(bounds), &mut rect) } {
            return None;
        }
        (rect.size.width >= 1.0 && rect.size.height >= 1.0).then(|| {
            Region::new(
                rect.origin.x as f32,
                rect.origin.y as f32,
                rect.size.width as f32,
                rect.size.height as f32,
            )
        })
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, RECT, TRUE},
            Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            UI::WindowsAndMessaging::{
                EnumWindows, GetClassNameW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
                IsWindowVisible,
            },
        },
        core::BOOL,
    };

    use crate::{Region, WindowInfo};

    fn window_rect(hwnd: HWND) -> RECT {
        let mut rect = RECT::default();
        // The DWM frame excludes the invisible resize/shadow border.
        // SAFETY: `rect` is a valid writable `RECT` whose size matches `size_of::<RECT>()`.
        let dwm = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        if dwm.is_err() {
            // SAFETY: `rect` is a valid writable out-pointer.
            unsafe {
                let _ = GetWindowRect(hwnd, &mut rect);
            }
        }
        rect
    }

    unsafe extern "system" fn enum_window(hwnd: HWND, state: LPARAM) -> BOOL {
        if state.0 == 0 {
            return TRUE;
        }
        // SAFETY: `all()` passes a live `&mut Vec<WindowInfo>` pointer in `LPARAM`
        // and `EnumWindows` invokes this callback synchronously on the same thread.
        let windows = unsafe { &mut *(state.0 as *mut Vec<WindowInfo>) };
        // SAFETY: Win32 window-query APIs tolerate any `HWND` provided by `EnumWindows`
        // and all output buffers are valid stack allocations.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return TRUE;
            }
            let mut class = [0u16; 64];
            let len = (GetClassNameW(hwnd, &mut class).max(0) as usize).min(class.len());
            let class = String::from_utf16_lossy(&class[..len]);
            if matches!(class.as_str(), "Progman" | "WorkerW") {
                return TRUE;
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return TRUE;
            }
            let rect = window_rect(hwnd);
            if rect.right > rect.left && rect.bottom > rect.top {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                windows.push(WindowInfo::new(
                    Region::new(
                        rect.left as f32,
                        rect.top as f32,
                        (rect.right - rect.left) as f32,
                        (rect.bottom - rect.top) as f32,
                    ),
                    hwnd.0 as usize as u64,
                    pid,
                ));
            }
        }
        TRUE
    }

    pub fn all() -> Vec<WindowInfo> {
        // EnumWindows walks top-level windows front-to-back.
        let mut windows = Vec::new();
        // SAFETY: `windows` stays alive and exclusively borrowed for the synchronous
        // duration of `EnumWindows`.
        unsafe {
            let _ = EnumWindows(
                Some(enum_window),
                LPARAM(&mut windows as *mut Vec<WindowInfo> as isize),
            );
        }
        windows
    }
    pub fn bounds(window_id: u64) -> Option<Region> {
        if window_id == 0 {
            return None;
        }
        let hwnd = HWND(window_id as usize as *mut std::ffi::c_void);
        // SAFETY: Win32 window-query APIs safely return FALSE for invalid or
        // destroyed handles.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return None;
            }
            let rect = window_rect(hwnd);
            (rect.right > rect.left && rect.bottom > rect.top).then(|| {
                Region::new(
                    rect.left as f32,
                    rect.top as f32,
                    (rect.right - rect.left) as f32,
                    (rect.bottom - rect.top) as f32,
                )
            })
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    pub fn all() -> Vec<super::WindowInfo> {
        Vec::new()
    }

    pub fn bounds(_window_id: u64) -> Option<crate::Region> {
        None
    }
}

pub(crate) fn all() -> Vec<WindowInfo> {
    imp::all()
}

pub(crate) fn bounds(window_id: u64) -> Option<crate::Region> {
    imp::bounds(window_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MonitorInfo, Region};

    fn monitor(x: i32, y: i32, width: u32, height: u32) -> MonitorInfo {
        MonitorInfo::new(1, "", x, y, width, height, 1.0, true)
    }

    fn window(x: f32, y: f32, width: f32, height: f32) -> WindowInfo {
        WindowInfo::new(Region::new(x, y, width, height), 7, 42)
    }

    #[test]
    fn clips_and_relativizes() {
        let monitor = monitor(100, 50, 800, 600);
        let windows = [
            window(150.0, 100.0, 200.0, 150.0), // fully inside
            window(50.0, 0.0, 200.0, 200.0),    // overlaps top-left
            window(0.0, 0.0, 50.0, 50.0),       // fully outside
        ];
        let clipped = crate::clip_windows_to_monitor(&windows, &monitor);
        assert_eq!(
            clipped,
            vec![
                WindowInfo::new(Region::new(50.0, 50.0, 200.0, 150.0), 7, 42),
                WindowInfo::new(Region::new(0.0, 0.0, 150.0, 150.0), 7, 42),
            ]
        );
    }

    #[test]
    fn keeps_front_to_back_order() {
        let monitor = monitor(0, 0, 1000, 1000);
        let windows = [
            window(10.0, 10.0, 100.0, 100.0),
            window(20.0, 20.0, 100.0, 100.0),
        ];
        let clipped = crate::clip_windows_to_monitor(&windows, &monitor);
        assert_eq!(clipped[0].region.x, 10.0);
        assert_eq!(clipped[1].region.x, 20.0);
    }

    #[test]
    fn invalid_window_ids_return_no_bounds() {
        assert_eq!(bounds(0), None);
        assert_eq!(bounds(u64::MAX), None);
    }
}
