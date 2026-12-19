//! Unified UI host trait decoupling shared `snapit-ui` views (`HistoryView`,
//! `SettingsView`, `WatermarkEditor`, `ImageEditorView`) from platform-specific
//! desktop globals or web/studio state.
//!
//! Every method provides a safe default implementation so hosts only override
//! the capabilities they support.

use std::path::PathBuf;

use gpui_kit::{App, Keystroke, Window};
use snapit_store::{Config, Hotkeys, WatermarkPreset, WatermarkTarget};

use crate::{
    history_view::HistorySnapshot,
    image_editor::{ImageEditorExport, ImageEditorOcrPlugin},
    settings_view::{HotkeyAction, OcrModelPanelState},
};

/// Which optional actions are enabled in [`crate::history_view::HistoryView`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryCapabilities {
    pub open_folder: bool,
    pub open_settings: bool,
    pub open_entry: bool,
    pub crop_entry: bool,
    pub copy_image: bool,
    pub copy_file: bool,
    pub pin_entry: bool,
    pub reveal_entry: bool,
}

/// Which optional actions and window chrome are enabled in
/// [`crate::image_editor::ImageEditorView`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageEditorCapabilities {
    pub pin: bool,
    pub remember: bool,
    /// True for standalone desktop windows (renders `TitleBar` and registers
    /// `on_window_should_close`), false for embedded panels.
    pub show_window_titlebar: bool,
}

/// Unified host interface for all application-level `snapit-ui` views.
pub trait SnapItUiHost {
    // ── Shared configuration ────────────────────────────────────────────────

    fn config(&self, _cx: &App) -> Config {
        Config::default()
    }

    fn update_config(&self, _cx: &mut App, _f: Box<dyn FnOnce(&mut Config)>) {}

    fn watermark_dir(&self, _cx: &App) -> PathBuf {
        PathBuf::new()
    }

    // ── Settings ────────────────────────────────────────────────────────────

    fn save_dir(&self, _cx: &App) -> PathBuf {
        PathBuf::new()
    }

    fn can_choose_save_dir(&self) -> bool {
        false
    }

    fn choose_save_dir(&self, _cx: &mut App) {}

    fn config_path(&self, _cx: &App) -> Option<PathBuf> {
        None
    }

    fn animation_format_label(&self, _cx: &App) -> String {
        "GIF".to_string()
    }

    fn history_summary(&self, _cx: &App) -> (usize, u64) {
        (0, 0)
    }

    fn open_history(&self, _window: &mut Window, _cx: &mut App) {}

    fn open_watermark_editor(
        &self,
        _window: &mut Window,
        _cx: &mut App,
        _target: WatermarkTarget,
        _template_id: Option<String>,
        _preset: WatermarkPreset,
    ) {
    }

    fn ocr_models_state(&self, _cx: &App) -> OcrModelPanelState {
        OcrModelPanelState::Unavailable(String::new())
    }

    fn ocr_start_download(&self, _cx: &mut App) {}

    fn ocr_cancel_download(&self, _cx: &mut App) {}

    fn hotkey_suspend(&self, _cx: &mut App) {}

    fn hotkey_resume(&self, _cx: &mut App) {}

    fn hotkey_from_keystroke(&self, _stroke: &Keystroke) -> Result<String, String> {
        Err(String::new())
    }

    fn hotkey_check(&self, _action: HotkeyAction, _hotkeys: &Hotkeys) -> Result<(), String> {
        Ok(())
    }

    fn hotkey_unavailable_reason(&self, _cx: &App) -> Option<String> {
        None
    }

    fn hotkey_error(&self, _action: HotkeyAction, _cx: &App) -> Option<String> {
        None
    }

    fn app_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn repo_url(&self) -> Option<String> {
        None
    }

    // ── Watermark Editor ────────────────────────────────────────────────────

    fn close_watermark_editor(&self, _window: &mut Window, _cx: &mut App) {}

    // ── Image Editor ────────────────────────────────────────────────────────

    fn image_editor_capabilities(&self) -> ImageEditorCapabilities {
        ImageEditorCapabilities::default()
    }

    fn image_editor_copy(&self, _export: ImageEditorExport, _cx: &mut App) {}

    fn image_editor_save(&self, _export: ImageEditorExport, _cx: &mut App) {}

    fn image_editor_pin(&self, _export: ImageEditorExport, _cx: &mut App) {}

    fn image_editor_remember(&self, _export: ImageEditorExport, _cx: &mut App) {}

    fn close_image_editor(&self, _window: &mut Window, _cx: &mut App) {}

    fn create_image_editor_ocr(&self) -> Option<Box<dyn ImageEditorOcrPlugin>> {
        None
    }

    // ── History ─────────────────────────────────────────────────────────────

    fn history_capabilities(&self) -> HistoryCapabilities {
        HistoryCapabilities::default()
    }

    fn history_snapshot(&self, _cx: &App) -> HistorySnapshot {
        HistorySnapshot::empty()
    }

    fn history_open_folder(&self, _window: &mut Window, _cx: &mut App) {}

    fn history_open_settings(&self, _window: &mut Window, _cx: &mut App) {}

    fn history_clear(&self, _window: &mut Window, _cx: &mut App) {}

    fn history_open_entry(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}

    fn history_crop_entry(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}

    fn history_copy_image(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}

    fn history_copy_file(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}

    fn history_pin_entry(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}

    fn history_reveal_entry(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}

    fn history_delete_entry(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}
}

impl dyn SnapItUiHost + '_ {
    pub fn update(&self, cx: &mut App, f: impl FnOnce(&mut Config) + 'static) {
        self.update_config(cx, Box::new(f));
    }
}

/// Minimal no-op host using all default trait implementations.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultSnapItUiHost;

impl SnapItUiHost for DefaultSnapItUiHost {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_host_returns_safe_fallbacks() {
        let host = DefaultSnapItUiHost;
        assert_eq!(host.history_capabilities(), HistoryCapabilities::default());
        assert_eq!(
            host.image_editor_capabilities(),
            ImageEditorCapabilities::default()
        );
        assert!(!host.can_choose_save_dir());
        assert!(host.repo_url().is_none());
        assert!(host.create_image_editor_ocr().is_none());
        assert_eq!(host.app_version(), env!("CARGO_PKG_VERSION"));
        assert!(host.hotkey_check(HotkeyAction::Screenshot, &Hotkeys::default()).is_ok());
    }
}
