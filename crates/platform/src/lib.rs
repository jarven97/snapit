//! Cross-platform host capability and backend abstraction boundary for SnapIt.
//!
//! Mirrors `githunk-platform`: shared GPUI views in `snapit-ui` depend only on
//! [`SnapItHost`] and [`HostCapabilities`], never on OS-specific clipboard,
//! filesystem, tray, or windowing APIs.

use gpui_kit::{Bounds, Pixels};
use thiserror::Error;

/// Errors returned by platform host operations.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("unsupported on this platform: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Failed(String),
}

/// Logical window rectangle exposed to SnapIt for window-hover auto-snapping.
#[derive(Clone, Debug)]
pub struct SnapWindowRect {
    pub id: u64,
    pub title: String,
    pub bounds: Bounds<Pixels>,
}

/// Export container formats supported across SnapIt capture, scroll, and recording flows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Apng,
    Mp4,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png | Self::Apng => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Mp4 => "mp4",
        }
    }

    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png | Self::Apng => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Mp4 => "video/mp4",
        }
    }
}

/// Feature flags describing what the current host environment supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostCapabilities {
    pub capture_screen: bool,
    pub scroll_capture: bool,
    pub record_gif: bool,
    pub record_apng: bool,
    pub record_mp4: bool,
    pub clipboard_image: bool,
    pub save_file: bool,
    pub ocr: bool,
    pub os_pin_window: bool,
    pub global_hotkey: bool,
}

impl HostCapabilities {
    /// Native macOS / Windows desktop capabilities.
    pub const fn desktop() -> Self {
        Self {
            capture_screen: true,
            scroll_capture: true,
            record_gif: true,
            record_apng: true,
            record_mp4: true,
            clipboard_image: true,
            save_file: true,
            ocr: true,
            os_pin_window: true,
            global_hotkey: true,
        }
    }

    /// Browser / WebAssembly host capabilities (including live canvas scroll-stitch,
    /// browser Async Clipboard PNG copy, and pure-Rust GIF / APNG recording).
    pub const fn web() -> Self {
        Self {
            capture_screen: true,
            scroll_capture: true,
            record_gif: true,
            record_apng: true,
            record_mp4: false,
            clipboard_image: true,
            save_file: true,
            ocr: false,
            os_pin_window: false,
            global_hotkey: false,
        }
    }
}

/// Platform host implemented by `apps/desktop` (native OS) and `apps/web` (browser).
pub trait SnapItHost: Send + Sync {
    fn capabilities(&self) -> HostCapabilities;

    /// Export encoded bytes (PNG, GIF, APNG, etc.) to disk or browser download.
    fn export_bytes(
        &self,
        filename: &str,
        format: ExportFormat,
        bytes: &[u8],
    ) -> Result<String, PlatformError>;

    /// Copy PNG-encoded image bytes to the clipboard when supported.
    fn copy_png(&self, _bytes: &[u8]) -> Result<String, PlatformError> {
        Err(PlatformError::Unsupported("clipboard image copy".into()))
    }

    /// Open an external `http(s)://` URL.
    fn open_url(&self, url: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(format!("open_url({url})")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_and_web_capabilities_reflect_cross_platform_engines() {
        let desktop = HostCapabilities::desktop();
        assert!(desktop.scroll_capture && desktop.record_gif && desktop.record_apng && desktop.record_mp4);

        let web = HostCapabilities::web();
        assert!(web.capture_screen);
        assert!(web.scroll_capture);
        assert!(web.record_gif);
        assert!(web.record_apng);
        assert!(!web.record_mp4);
        assert!(!web.ocr);
    }

    #[test]
    fn export_formats_have_valid_extensions_and_mime_types() {
        assert_eq!(ExportFormat::Png.extension(), "png");
        assert_eq!(ExportFormat::Gif.mime_type(), "image/gif");
        assert_eq!(ExportFormat::Apng.mime_type(), "image/png");
    }
}
