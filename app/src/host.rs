//! Unified desktop implementation of [`snapit_ui::SnapItUiHost`] shared by
//! `HistoryView`, `SettingsView`, `WatermarkEditor`, and `ImageEditorView`.

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::Ordering,
};

use chrono::Local;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, Entity, ImageFormat, ImageSource, Keystroke, PathPromptOptions, Window};
use snapit_store::{Config, EntryKind, HistoryEntry, Hotkeys, WatermarkPreset, WatermarkTarget};
use snapit_ui::{
    HistoryCapabilities, ImageEditorCapabilities, SnapItUiHost,
    history_view::{HistoryItem, HistorySnapshot},
    image_editor::{ImageEditorExport, ImageEditorOcrPlugin},
    settings_view::{HotkeyAction, OcrModelPanelState, SettingsPage},
};

use crate::{
    clipboard,
    controller::{self, Captured, Controller, Panel},
    history_store::HistoryStore,
    hotkey, image_editor,
    ocr_models::{self, DownloadPhase},
    pin,
    settings::AppSettings,
    updater, watermark_editor,
};

/// Single desktop host entry point injected into all shared `snapit-ui` views.
#[derive(Default)]
pub struct DesktopSnapItHost {
    copy_serial: Rc<Cell<u64>>,
}

impl DesktopSnapItHost {
    pub fn shared() -> Rc<dyn SnapItUiHost> {
        Rc::new(Self::default())
    }
}

fn export_to_captured(export: ImageEditorExport) -> Captured {
    Captured::from_parts(
        export.image,
        export.hdr,
        export.scale,
        export.shapes,
        export.watermark,
    )
}

impl SnapItUiHost for DesktopSnapItHost {
    fn config(&self, cx: &App) -> Config {
        AppSettings::get(cx).clone()
    }

    fn update_config(&self, cx: &mut App, f: Box<dyn FnOnce(&mut Config)>) {
        AppSettings::update(cx, f);
    }

    fn watermark_dir(&self, cx: &App) -> PathBuf {
        AppSettings::watermark_dir(cx).to_path_buf()
    }

    fn save_dir(&self, cx: &App) -> PathBuf {
        controller::save_dir(cx)
    }

    fn can_choose_save_dir(&self) -> bool {
        true
    }

    fn choose_save_dir(&self, cx: &mut App) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("settings.pick_dir").to_string().into()),
        });
        cx.spawn(async move |cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(dir) = paths.into_iter().next()
            {
                cx.update(|cx| {
                    AppSettings::update(cx, |config| config.capture.save_dir = Some(dir))
                });
            }
        })
        .detach();
    }

    fn config_path(&self, cx: &App) -> Option<PathBuf> {
        Some(AppSettings::config_path(cx).to_path_buf())
    }

    fn animation_format_label(&self, cx: &App) -> String {
        let fmt = controller::last_animation_format(cx);
        controller::format_label(fmt).to_string()
    }

    fn history_summary(&self, cx: &App) -> (usize, u64) {
        let store = HistoryStore::global(cx).read(cx);
        (store.len(), store.total_bytes())
    }

    fn open_history(&self, _window: &mut Window, cx: &mut App) {
        Controller::global(cx).update(cx, |controller, cx| {
            controller.open_panel(Panel::History, cx);
        });
    }

    fn open_watermark_editor(
        &self,
        window: &mut Window,
        cx: &mut App,
        target: WatermarkTarget,
        template_id: Option<String>,
        preset: WatermarkPreset,
    ) {
        watermark_editor::open(window, cx, target, template_id, preset);
    }

    fn ocr_models_state(&self, cx: &App) -> OcrModelPanelState {
        desktop_ocr_models_state(cx)
    }

    fn ocr_start_download(&self, cx: &mut App) {
        ocr_models::start_download(cx);
    }

    fn ocr_cancel_download(&self, cx: &mut App) {
        ocr_models::cancel_download(cx);
    }

    fn hotkey_suspend(&self, cx: &mut App) {
        hotkey::suspend(cx);
    }

    fn hotkey_resume(&self, cx: &mut App) {
        hotkey::resume(cx);
    }

    fn hotkey_from_keystroke(&self, stroke: &Keystroke) -> Result<String, String> {
        hotkey::from_keystroke(stroke)
    }

    fn hotkey_check(&self, action: HotkeyAction, hotkeys: &Hotkeys) -> Result<(), String> {
        hotkey::check(action, hotkeys).map(|_| ())
    }

    fn hotkey_unavailable_reason(&self, cx: &App) -> Option<String> {
        hotkey::unavailable_reason(cx)
    }

    fn hotkey_error(&self, action: HotkeyAction, cx: &App) -> Option<String> {
        hotkey::error(action, cx).map(str::to_string)
    }

    fn app_version(&self) -> String {
        updater::CURRENT_VERSION.to_string()
    }

    fn repo_url(&self) -> Option<String> {
        updater::repo_url()
    }

    fn close_watermark_editor(&self, window: &mut Window, _cx: &mut App) {
        crate::overlay::close_window(window);
    }

    fn image_editor_capabilities(&self) -> ImageEditorCapabilities {
        ImageEditorCapabilities {
            pin: true,
            remember: true,
            show_window_titlebar: true,
        }
    }

    fn image_editor_copy(&self, export: ImageEditorExport, cx: &mut App) {
        let captured = export_to_captured(export);
        Controller::global(cx).update(cx, |controller, cx| {
            controller.remember_and_copy(captured, cx);
        });
    }

    fn image_editor_save(&self, export: ImageEditorExport, cx: &mut App) {
        let captured = export_to_captured(export);
        Controller::global(cx).update(cx, |controller, cx| {
            controller.remember_and_save(captured, cx);
        });
    }

    fn image_editor_pin(&self, export: ImageEditorExport, cx: &mut App) {
        let captured = export_to_captured(export);
        Controller::global(cx).update(cx, |controller, cx| {
            controller.remember_and_pin(captured, cx);
        });
    }

    fn image_editor_remember(&self, export: ImageEditorExport, cx: &mut App) {
        let captured = export_to_captured(export);
        Controller::global(cx).update(cx, |controller, cx| {
            controller.remember(&captured, cx);
        });
    }

    fn close_image_editor(&self, window: &mut Window, _cx: &mut App) {
        crate::overlay::close_window(window);
    }

    fn create_image_editor_ocr(&self) -> Option<Box<dyn ImageEditorOcrPlugin>> {
        Some(image_editor::create_ocr_plugin())
    }

    fn history_capabilities(&self) -> HistoryCapabilities {
        HistoryCapabilities {
            open_folder: true,
            open_settings: true,
            open_entry: true,
            crop_entry: true,
            copy_image: true,
            copy_file: true,
            pin_entry: true,
            reveal_entry: true,
        }
    }

    fn history_snapshot(&self, cx: &App) -> HistorySnapshot {
        let store = HistoryStore::global(cx).read(cx);
        let config = &AppSettings::get(cx).history;
        let entries = store
            .entries()
            .map(|entry| HistoryItem {
                id: entry.id.clone(),
                file: entry.file.clone(),
                kind: entry.kind,
                created_local: format_local_timestamp(entry),
                width: entry.width,
                height: entry.height,
                bytes: entry.bytes,
                ocr_text: entry.ocr_text.clone(),
                hdr: entry.hdr,
                thumbnail: ImageSource::from(store.thumbnail_path(entry)),
            })
            .collect();
        HistorySnapshot {
            generation: store.generation(),
            entries,
            total_count: store.len(),
            enabled: config.enabled,
            max_items: config.max_items,
            error: store.error().map(str::to_string),
        }
    }

    fn history_open_folder(&self, _window: &mut Window, cx: &mut App) {
        let dir = HistoryStore::global(cx).read(cx).dir().to_path_buf();
        cx.reveal_path(&dir);
    }

    fn history_open_settings(&self, _window: &mut Window, cx: &mut App) {
        Controller::global(cx).update(cx, |controller, cx| {
            controller.open_settings_page(SettingsPage::History, cx);
        });
    }

    fn history_clear(&self, _window: &mut Window, cx: &mut App) {
        HistoryStore::global(cx).update(cx, |store, cx| store.clear(cx));
    }

    fn history_open_entry(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let store = HistoryStore::global(cx);
        if let Some(path) = find_entry_file(&store, id, cx) {
            open_with_system(&path);
        }
    }

    fn history_crop_entry(&self, id: &str, window: &mut Window, cx: &mut App) {
        let store = HistoryStore::global(cx);
        if let Some((path, scale, hdr)) = find_entry_crop(&store, id, cx) {
            let display_id = window.display(cx).map(|d| d.id());
            image_editor::open_file(path, scale, hdr, display_id, cx);
        }
    }

    fn history_copy_image(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let store = HistoryStore::global(cx);
        if let Some((path, kind)) = find_entry_kind_file(&store, id, cx) {
            copy_image_async(path, kind, self.copy_serial.clone(), cx);
        }
    }

    fn history_copy_file(&self, id: &str, window: &mut Window, cx: &mut App) {
        let store = HistoryStore::global(cx);
        if let Some(path) = find_entry_file(&store, id, cx) {
            copy_file_to_clipboard(&path, window, cx);
        }
    }

    fn history_pin_entry(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let store = HistoryStore::global(cx);
        if let Some((path, scale)) = find_entry_pin(&store, id, cx) {
            pin::open_file(path, scale, cx);
        }
    }

    fn history_reveal_entry(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let store = HistoryStore::global(cx);
        if let Some(path) = find_entry_file(&store, id, cx) {
            cx.reveal_path(&path);
        }
    }

    fn history_delete_entry(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let id = id.to_owned();
        HistoryStore::global(cx).update(cx, |store, cx| store.remove(&id, cx));
    }
}

fn desktop_ocr_models_state(cx: &App) -> OcrModelPanelState {
    let state = ocr_models::state(cx);
    match &state.phase {
        DownloadPhase::Downloading {
            received, total, ..
        } => OcrModelPanelState::Downloading {
            received_bytes: received.load(Ordering::Relaxed),
            total_bytes: *total,
        },
        DownloadPhase::Failed(err) => OcrModelPanelState::Failed(err.clone()),
        DownloadPhase::Idle => {
            let expected = snapit_ocr::expected_rapidocr_manifest();
            let expected_size = expected.total_bytes();
            match ocr_models::current_status() {
                snapit_ocr::RapidOcrModelStatus::Ready { version, dir } => {
                    OcrModelPanelState::Ready {
                        version,
                        expected_size,
                        dir: Some(dir),
                    }
                }
                snapit_ocr::RapidOcrModelStatus::UpdateAvailable {
                    installed_version,
                    latest_version,
                    ..
                } => OcrModelPanelState::UpdateAvailable {
                    installed_version,
                    latest_version,
                },
                snapit_ocr::RapidOcrModelStatus::Incompatible { .. }
                | snapit_ocr::RapidOcrModelStatus::Corrupted { .. } => {
                    OcrModelPanelState::Incompatible
                }
                snapit_ocr::RapidOcrModelStatus::Custom { dir } => {
                    OcrModelPanelState::Custom { dir: Some(dir) }
                }
                snapit_ocr::RapidOcrModelStatus::Missing { .. } => {
                    OcrModelPanelState::Missing { expected_size }
                }
            }
        }
    }
}

fn find_entry_file(store: &Entity<HistoryStore>, id: &str, cx: &App) -> Option<PathBuf> {
    let store = store.read(cx);
    store
        .entries()
        .find(|entry| entry.id == id)
        .map(|entry| store.file_path(entry))
}

fn find_entry_kind_file(
    store: &Entity<HistoryStore>,
    id: &str,
    cx: &App,
) -> Option<(PathBuf, EntryKind)> {
    let store = store.read(cx);
    store
        .entries()
        .find(|entry| entry.id == id)
        .map(|entry| (store.file_path(entry), entry.kind))
}

fn find_entry_crop(
    store: &Entity<HistoryStore>,
    id: &str,
    cx: &App,
) -> Option<(PathBuf, f32, bool)> {
    let store = store.read(cx);
    store
        .entries()
        .find(|entry| entry.id == id)
        .map(|entry| (store.file_path(entry), entry.scale_factor, entry.hdr))
}

fn find_entry_pin(store: &Entity<HistoryStore>, id: &str, cx: &App) -> Option<(PathBuf, f32)> {
    let store = store.read(cx);
    store
        .entries()
        .find(|entry| entry.id == id)
        .map(|entry| store.pin_source(entry))
}

fn format_local_timestamp(entry: &HistoryEntry) -> String {
    entry
        .created_at
        .with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn copy_image_async(path: PathBuf, kind: EntryKind, serial_cell: Rc<Cell<u64>>, cx: &mut App) {
    let format = match kind {
        EntryKind::Png | EntryKind::Apng => ImageFormat::Png,
        EntryKind::Gif => ImageFormat::Gif,
        EntryKind::Mp4 => return,
    };
    let serial = serial_cell.get().wrapping_add(1);
    serial_cell.set(serial);
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn({
                let path = path.clone();
                async move { clipboard::read_image_file(&path, format) }
            })
            .await;
        let _ = cx.update(|cx| {
            if serial_cell.get() != serial {
                return;
            }
            match result {
                Ok(image) => {
                    clipboard::write_image(image, cx);
                    Controller::global(cx).update(cx, |controller, cx| {
                        controller.inform(t!("history.copied").to_string(), cx)
                    });
                }
                Err(err) => Controller::global(cx).update(cx, |controller, cx| {
                    controller.inform(t!("history.copy_failed", error = err).to_string(), cx)
                }),
            }
        });
    })
    .detach();
}

/// Hand the original file to whatever the OS registered for it: Preview.app,
/// the default GIF viewer, the default video player and so on.
fn open_with_system(path: &Path) {
    #[cfg(target_os = "macos")]
    if let Err(err) = std::process::Command::new("open").arg("--").arg(path).spawn() {
        log::error!("cannot open {}: {err}", path.display());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt as _;
        use std::ptr;
        use windows_sys::Win32::{
            Foundation::GetLastError,
            UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        };

        let file = path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        let opened = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                ptr::null(),
                file.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        } as usize;
        if opened <= 32 {
            log::error!(
                "cannot open {}: ShellExecuteW returned {opened}, error {}",
                path.display(),
                unsafe { GetLastError() }
            );
        }
    }
}

fn copy_file_to_clipboard(path: &Path, window: &mut Window, cx: &mut App) {
    let message = match clipboard::copy_file_reference(path, cx) {
        Ok(clipboard::FileCopy::File) => t!("history.copied_file").to_string(),
        Ok(clipboard::FileCopy::PathText) => t!("history.copied_path").to_string(),
        Err(err) => {
            log::error!("copy file: {err:#}");
            t!("history.copy_file_failed", error = err).to_string()
        }
    };
    window.push_notification(message, cx);
}
