//! Shared in-memory host wiring for mounting `HistoryView`, `SettingsView`,
//! `WatermarkEditor`, and `ImageEditorView` inside [`super::SnapItStudioView`].

use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Entity, ImageSource as GpuiImageSource, Keystroke, RenderImage,
    SharedString, Window,
};
use snapit_core::{ImageSource, RgbaImage, encode_png};
use snapit_platform::{ExportFormat, SnapItHost};
use snapit_store::{Config, EntryKind, WatermarkPreset, WatermarkTarget};

use crate::{
    history_view::{HistoryItem, HistorySnapshot, HistoryView},
    host::{HistoryCapabilities, ImageEditorCapabilities, SnapItUiHost},
    image_editor::{ImageEditorExport, ImageEditorView},
    pin_view::PinnedCard,
    settings_view::{HotkeyAction, OcrModelPanelState, SettingsPage, SettingsView},
    watermark_editor::WatermarkEditor,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StudioTab {
    Studio,
    History,
    Editor,
    Settings,
    Watermark,
}

pub enum StudioPanelRequest {
    SwitchTab(StudioTab),
    OpenWatermark {
        target: WatermarkTarget,
        template_id: Option<String>,
        preset: WatermarkPreset,
    },
    OpenEditor(Arc<RgbaImage>),
    PinImage(Arc<RgbaImage>),
}

#[derive(Clone)]
pub struct StudioHistoryEntry {
    pub id: String,
    pub file: String,
    pub created_local: String,
    pub rgba: Arc<RgbaImage>,
    pub render_image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

pub type LocaleChangeCallback = Rc<dyn Fn(&str)>;

pub struct StudioState {
    pub config: Config,
    pub history: Vec<StudioHistoryEntry>,
    pub history_gen: u64,
    pub next_seq: u64,
    pub last_message: Option<SharedString>,
    pub pending_request: Option<StudioPanelRequest>,
    /// Optional host callback invoked instead of mutating process-global locale
    /// when SnapIt panels run inside a multi-app embedded host.
    pub on_locale_change: Option<LocaleChangeCallback>,
}

impl Default for StudioState {
    fn default() -> Self {
        Self {
            config: Config::default(),
            history: Vec::new(),
            history_gen: 1,
            next_seq: 1,
            last_message: None,
            pending_request: None,
            on_locale_change: None,
        }
    }
}

impl StudioState {
    pub fn record_pins(&mut self, pins: &[PinnedCard]) {
        let mut changed = false;
        for card in pins {
            let id = format!("pin-{}", card.id);
            if self.history.iter().any(|entry| entry.id == id) {
                continue;
            }
            let bytes = (card.width_px as u64) * (card.height_px as u64) * 4;
            self.history.insert(
                0,
                StudioHistoryEntry {
                    id,
                    file: format!("snapit-pin-{}.png", card.id),
                    created_local: format!("Capture #{}", card.id),
                    rgba: Arc::clone(&card.rgba),
                    render_image: Arc::clone(&card.render_image),
                    width: card.width_px,
                    height: card.height_px,
                    bytes,
                },
            );
            changed = true;
        }
        if changed {
            self.history_gen = self.history_gen.wrapping_add(1);
        }
    }

    pub fn record_rgba(&mut self, label: &str, rgba: Arc<RgbaImage>) {
        let seq = self.next_seq;
        self.next_seq += 1;
        let (width, height) = rgba.dimensions();
        let render_image = snapit_annotate::rgba_to_render_image(&rgba);
        let bytes = (width as u64) * (height as u64) * 4;
        self.history.insert(
            0,
            StudioHistoryEntry {
                id: format!("edit-{seq}"),
                file: format!("snapit-edit-{seq}.png"),
                created_local: format!("{label} #{seq}"),
                rgba,
                render_image,
                width,
                height,
                bytes,
            },
        );
        self.history_gen = self.history_gen.wrapping_add(1);
    }
}

/// Unified [`SnapItUiHost`] implementation backed by in-memory [`StudioState`]
/// and an optional platform [`SnapItHost`] for clipboard/export actions.
pub struct StudioSnapItHost {
    state: Rc<RefCell<StudioState>>,
    platform_host: Option<Arc<dyn SnapItHost>>,
    notify: Rc<dyn Fn(&mut App)>,
}

impl StudioSnapItHost {
    pub fn shared(
        state: Rc<RefCell<StudioState>>,
        platform_host: Option<Arc<dyn SnapItHost>>,
        notify: Rc<dyn Fn(&mut App)>,
    ) -> Rc<dyn SnapItUiHost> {
        Rc::new(Self {
            state,
            platform_host,
            notify,
        })
    }

    fn export_editor_image(&self, export: ImageEditorExport, copy_only: bool, cx: &mut App) {
        let msg = match flatten_editor_export(export) {
            Ok(rgba) => {
                let rgba = Arc::new(rgba);
                let seq = {
                    let mut st = self.state.borrow_mut();
                    st.record_rgba("Edited", Arc::clone(&rgba));
                    st.next_seq.saturating_sub(1)
                };
                match encode_png(&rgba) {
                    Ok(bytes) => {
                        if let Some(host) = &self.platform_host {
                            let res = if copy_only {
                                host.copy_png(&bytes)
                            } else {
                                let filename = format!("snapit-edited-{seq}.png");
                                host.export_bytes(&filename, ExportFormat::Png, &bytes)
                            };
                            match res {
                                Ok(res) => res,
                                Err(err) => err.to_string(),
                            }
                        } else {
                            format!("Saved capture #{seq} in studio history")
                        }
                    }
                    Err(err) => format!("PNG encode error: {err}"),
                }
            }
            Err(err) => format!("Export error: {err}"),
        };
        self.state.borrow_mut().last_message = Some(msg.into());
        (self.notify)(cx);
    }
}

impl SnapItUiHost for StudioSnapItHost {
    fn config(&self, _cx: &App) -> Config {
        self.state.borrow().config.clone()
    }

    fn update_config(&self, cx: &mut App, f: Box<dyn FnOnce(&mut Config)>) {
        let (prev_lang, cfg, on_locale_change) = {
            let mut st = self.state.borrow_mut();
            let prev_lang = st.config.general.language.clone();
            f(&mut st.config);
            (
                prev_lang,
                st.config.clone(),
                st.on_locale_change.clone(),
            )
        };
        apply_studio_locale_change(&prev_lang, &cfg, on_locale_change.as_ref());
        (self.notify)(cx);
    }

    fn watermark_dir(&self, _cx: &App) -> PathBuf {
        PathBuf::from("/tmp/snapit-web-watermarks")
    }

    fn save_dir(&self, _cx: &App) -> PathBuf {
        PathBuf::from("Downloads")
    }

    fn history_summary(&self, _cx: &App) -> (usize, u64) {
        let st = self.state.borrow();
        let bytes = st.history.iter().map(|e| e.bytes).sum();
        (st.history.len(), bytes)
    }

    fn open_history(&self, _window: &mut Window, cx: &mut App) {
        self.state.borrow_mut().pending_request =
            Some(StudioPanelRequest::SwitchTab(StudioTab::History));
        (self.notify)(cx);
    }

    fn open_watermark_editor(
        &self,
        _window: &mut Window,
        cx: &mut App,
        target: WatermarkTarget,
        template_id: Option<String>,
        preset: WatermarkPreset,
    ) {
        self.state.borrow_mut().pending_request = Some(StudioPanelRequest::OpenWatermark {
            target,
            template_id,
            preset,
        });
        (self.notify)(cx);
    }

    fn ocr_models_state(&self, _cx: &App) -> OcrModelPanelState {
        OcrModelPanelState::Unavailable("Local OCR models are desktop-only".to_string())
    }

    fn hotkey_from_keystroke(&self, stroke: &Keystroke) -> Result<String, String> {
        studio_hotkey_from_keystroke(stroke)
    }

    fn hotkey_check(&self, action: HotkeyAction, hotkeys: &snapit_store::Hotkeys) -> Result<(), String> {
        studio_hotkey_check(action, hotkeys)
    }

    fn hotkey_unavailable_reason(&self, _cx: &App) -> Option<String> {
        None
    }

    fn repo_url(&self) -> Option<String> {
        Some("https://github.com/jarven97/snapit".to_string())
    }

    fn close_watermark_editor(&self, _window: &mut Window, cx: &mut App) {
        self.state.borrow_mut().pending_request =
            Some(StudioPanelRequest::SwitchTab(StudioTab::Settings));
        (self.notify)(cx);
    }

    fn image_editor_capabilities(&self) -> ImageEditorCapabilities {
        ImageEditorCapabilities {
            pin: false,
            remember: false,
            show_window_titlebar: false,
        }
    }

    fn image_editor_copy(&self, export: ImageEditorExport, cx: &mut App) {
        self.export_editor_image(export, true, cx);
    }

    fn image_editor_save(&self, export: ImageEditorExport, cx: &mut App) {
        self.export_editor_image(export, false, cx);
    }

    fn close_image_editor(&self, _window: &mut Window, cx: &mut App) {
        self.state.borrow_mut().pending_request =
            Some(StudioPanelRequest::SwitchTab(StudioTab::Studio));
        (self.notify)(cx);
    }

    fn history_capabilities(&self) -> HistoryCapabilities {
        HistoryCapabilities {
            open_folder: false,
            open_settings: true,
            open_entry: true,
            crop_entry: true,
            copy_image: self.platform_host.is_some(),
            copy_file: false,
            pin_entry: true,
            reveal_entry: false,
        }
    }

    fn history_snapshot(&self, _cx: &App) -> HistorySnapshot {
        let st = self.state.borrow();
        let entries = st
            .history
            .iter()
            .map(|entry| HistoryItem {
                id: entry.id.clone(),
                file: entry.file.clone(),
                kind: EntryKind::Png,
                created_local: entry.created_local.clone(),
                width: entry.width,
                height: entry.height,
                bytes: entry.bytes,
                ocr_text: None,
                hdr: false,
                thumbnail: GpuiImageSource::Render(Arc::clone(&entry.render_image)),
            })
            .collect::<Vec<_>>();
        let total_count = entries.len();
        HistorySnapshot {
            generation: st.history_gen,
            entries,
            total_count,
            enabled: st.config.history.enabled,
            max_items: st.config.history.max_items,
            error: None,
        }
    }

    fn history_open_settings(&self, _window: &mut Window, cx: &mut App) {
        self.state.borrow_mut().pending_request =
            Some(StudioPanelRequest::SwitchTab(StudioTab::Settings));
        (self.notify)(cx);
    }

    fn history_clear(&self, _window: &mut Window, cx: &mut App) {
        let mut st = self.state.borrow_mut();
        st.history.clear();
        st.history_gen = st.history_gen.wrapping_add(1);
        st.last_message = Some("Cleared capture history".into());
        drop(st);
        (self.notify)(cx);
    }

    fn history_open_entry(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let rgba = self
            .state
            .borrow()
            .history
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| Arc::clone(&entry.rgba));
        if let Some(rgba) = rgba {
            self.state.borrow_mut().pending_request = Some(StudioPanelRequest::OpenEditor(rgba));
            (self.notify)(cx);
        }
    }

    fn history_crop_entry(&self, id: &str, window: &mut Window, cx: &mut App) {
        self.history_open_entry(id, window, cx);
    }

    fn history_copy_image(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let Some(host) = &self.platform_host else {
            return;
        };
        let found = self
            .state
            .borrow()
            .history
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| Arc::clone(&entry.rgba));
        if let Some(rgba) = found {
            let msg = match encode_png(&rgba) {
                Ok(bytes) => match host.copy_png(&bytes) {
                    Ok(msg) => msg,
                    Err(err) => err.to_string(),
                },
                Err(err) => format!("PNG encode error: {err}"),
            };
            self.state.borrow_mut().last_message = Some(msg.into());
            (self.notify)(cx);
        }
    }

    fn history_pin_entry(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let rgba = self
            .state
            .borrow()
            .history
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| Arc::clone(&entry.rgba));
        if let Some(rgba) = rgba {
            self.state.borrow_mut().pending_request = Some(StudioPanelRequest::PinImage(rgba));
            (self.notify)(cx);
        }
    }

    fn history_delete_entry(&self, id: &str, _window: &mut Window, cx: &mut App) {
        let mut st = self.state.borrow_mut();
        st.history.retain(|entry| entry.id != id);
        st.history_gen = st.history_gen.wrapping_add(1);
        drop(st);
        (self.notify)(cx);
    }
}

pub fn build_history_view(
    state: Rc<RefCell<StudioState>>,
    host: Arc<dyn SnapItHost>,
    notify: Rc<dyn Fn(&mut App)>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<HistoryView> {
    let ui_host = StudioSnapItHost::shared(state, Some(host), notify);
    cx.new(|cx| HistoryView::new(ui_host, Vec::new(), window, cx))
}

pub fn build_settings_view(
    state: Rc<RefCell<StudioState>>,
    notify: Rc<dyn Fn(&mut App)>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SettingsView> {
    let ui_host = StudioSnapItHost::shared(state, None, notify);
    cx.new(|cx| SettingsView::new_with_page(ui_host, SettingsPage::General, Vec::new(), window, cx))
}

pub fn build_watermark_editor(
    state: Rc<RefCell<StudioState>>,
    notify: Rc<dyn Fn(&mut App)>,
    target: WatermarkTarget,
    template_id: Option<String>,
    preset: WatermarkPreset,
    window: &mut Window,
    cx: &mut App,
) -> Entity<WatermarkEditor> {
    let fallback_name = {
        let st = state.borrow();
        template_id
            .as_deref()
            .and_then(|id| st.config.watermark.templates.get(id))
            .map(|tpl| tpl.name.clone())
            .unwrap_or_else(|| "Custom".to_string())
    };
    let ui_host = StudioSnapItHost::shared(state, None, notify);
    cx.new(|cx| {
        WatermarkEditor::new(
            ui_host,
            target,
            template_id,
            fallback_name,
            preset,
            Vec::new(),
            window,
            cx,
        )
    })
}

fn flatten_editor_export(export: ImageEditorExport) -> anyhow::Result<RgbaImage> {
    let mut rgba = match export.image {
        ImageSource::Memory(img) => (*img).clone(),
        ImageSource::Disk(disk) => {
            let (_, h) = disk.dimensions();
            disk.read_rows(0, h)?
        }
    };
    if let Some(shapes) = export.shapes.as_deref()
        && !shapes.is_empty()
    {
        snapit_annotate::bake(&mut rgba, shapes, export.scale);
    }
    if !export.watermark.elements.is_empty() {
        let (w, h) = rgba.dimensions();
        let layer = export.watermark.rasterize(w, h, export.scale)?;
        rgba = (*Arc::new(layer).apply_sdr(Arc::new(rgba))).clone();
    }
    Ok(rgba)
}

pub fn build_image_editor(
    state: Rc<RefCell<StudioState>>,
    host: Arc<dyn SnapItHost>,
    notify: Rc<dyn Fn(&mut App)>,
    rgba: Arc<RgbaImage>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ImageEditorView> {
    let ui_host = StudioSnapItHost::shared(state, Some(host), notify);
    cx.new(|cx| {
        ImageEditorView::new(
            ImageSource::Memory(rgba),
            None,
            1.0,
            Arc::new(Vec::new()),
            false,
            true,
            ui_host,
            Vec::new(),
            window,
            cx,
        )
    })
}

pub(crate) fn synthesize_sample_editor_image() -> Arc<RgbaImage> {
    let (w, h) = (640u32, 400u32);
    let img = RgbaImage::from_fn(w, h, |x, y| {
        let gx = (x * 40 / w) as u8;
        let gy = (y * 40 / h) as u8;
        if (48..592).contains(&x) && (44..96).contains(&y) {
            image::Rgba([30, 41, 59, 255])
        } else if (48..310).contains(&x) && (116..356).contains(&y) {
            image::Rgba([24 + gx / 2, 34 + gy / 2, 54 + gx / 2, 255])
        } else if (330..592).contains(&x) && (116..226).contains(&y) {
            image::Rgba([36, 48, 72, 255])
        } else if (330..592).contains(&x) && (246..356).contains(&y) {
            image::Rgba([28, 38, 60, 255])
        } else {
            image::Rgba([15 + gx / 3, 23 + gy / 3, 42 + gy / 2, 255])
        }
    });
    Arc::new(img)
}

fn apply_studio_locale_change(
    prev_lang: &str,
    cfg: &Config,
    on_locale_change: Option<&LocaleChangeCallback>,
) {
    if cfg.general.language == prev_lang {
        return;
    }
    if let Some(on_locale_change) = on_locale_change {
        on_locale_change(crate::i18n::resolve(&cfg.general.language));
    } else {
        crate::i18n::apply(cfg);
    }
}

const STUDIO_SHIFTED_SYMBOLS: &str = "~!@#$%^&*()_+{}|:\"<>?";
const STUDIO_PLAIN_SYMBOLS: &str = "`1234567890-=[]\\;',./";

fn normalize_studio_hotkey_key(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    match lower.as_str() {
        "å" => "a".to_owned(),
        "∫" | "ı" => "b".to_owned(),
        "ç" => "c".to_owned(),
        "∂" | "î" => "d".to_owned(),
        "´" => "e".to_owned(),
        "ƒ" | "ï" => "f".to_owned(),
        "©" | "˝" => "g".to_owned(),
        "˙" | "ó" => "h".to_owned(),
        "ˆ" => "i".to_owned(),
        "∆" | "ô" => "j".to_owned(),
        "˚" | "" => "k".to_owned(),
        "¬" | "ò" => "l".to_owned(),
        "µ" | "â" => "m".to_owned(),
        "˜" => "n".to_owned(),
        "ø" => "o".to_owned(),
        "π" | "∏" => "p".to_owned(),
        "œ" => "q".to_owned(),
        "®" | "‰" => "r".to_owned(),
        "ß" | "í" => "s".to_owned(),
        "†" | "ˇ" => "t".to_owned(),
        "¨" => "u".to_owned(),
        "√" | "◊" => "v".to_owned(),
        "∑" | "„" => "w".to_owned(),
        "≈" | "˛" => "x".to_owned(),
        "¥" | "á" => "y".to_owned(),
        "Ω" | "ω" | "¸" => "z".to_owned(),
        other => other.to_owned(),
    }
}

fn studio_hotkey_from_keystroke(stroke: &Keystroke) -> Result<String, String> {
    let mut held = stroke.modifiers;
    if held.function {
        return Err(t!("hotkey.error.fn").to_string());
    }
    let mut key = normalize_studio_hotkey_key(&stroke.key);
    if key.len() == 1
        && let Some(ix) = STUDIO_SHIFTED_SYMBOLS.find(&key)
    {
        key = STUDIO_PLAIN_SYMBOLS[ix..ix + 1].to_string();
        held.shift = true;
    }
    if !(held.control || held.alt || held.shift || held.platform) {
        return Err(t!("hotkey.error.need_modifier").to_string());
    }
    key.make_ascii_uppercase();
    let mut tokens = Vec::new();
    if held.control {
        tokens.push("Ctrl");
    }
    if held.alt {
        tokens.push("Alt");
    }
    if held.shift {
        tokens.push("Shift");
    }
    if held.platform {
        tokens.push(if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Super"
        });
    }
    tokens.push(&key);
    Ok(tokens.join("+"))
}

fn canonical_hotkey_id(binding: &str) -> Option<(bool, bool, bool, bool, String)> {
    let trimmed = binding.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut platform = false;
    let mut key: Option<String> = None;
    for token in trimmed.split('+').map(str::trim).filter(|t| !t.is_empty()) {
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" | "opt" => alt = true,
            "shift" => shift = true,
            "cmd" | "command" | "meta" | "super" | "platform" => platform = true,
            other => key = Some(normalize_studio_hotkey_key(other)),
        }
    }
    let key = key?;
    Some((ctrl, alt, shift, platform, key))
}

fn studio_hotkey_check(
    action: HotkeyAction,
    hotkeys: &snapit_store::Hotkeys,
) -> Result<(), String> {
    let Some(target) = canonical_hotkey_id(action.binding(hotkeys)) else {
        return Ok(());
    };
    if !(target.0 || target.1 || target.2 || target.3) {
        return Err(t!("hotkey.error.modifier").to_string());
    }
    if let Some(other) = HotkeyAction::ALL.into_iter().find(|other| {
        *other != action && canonical_hotkey_id(other.binding(hotkeys)) == Some(target.clone())
    }) {
        return Err(t!("hotkey.error.conflict", action = other.label()).to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_locale_callback_only_fires_when_language_changes_and_isolates_global_locale() {
        let prev_global = rust_i18n::locale().to_string();
        rust_i18n::set_locale("en");

        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen_cb = Rc::clone(&seen);
        let cb: Rc<dyn Fn(&str)> = Rc::new(move |loc| seen_cb.borrow_mut().push(loc.to_string()));

        let mut cfg = Config::default();
        cfg.general.language = "en".to_string();
        apply_studio_locale_change("en", &cfg, Some(&cb));
        assert!(seen.borrow().is_empty());
        assert_eq!(&*rust_i18n::locale(), "en");

        cfg.general.language = "zh-CN".to_string();
        apply_studio_locale_change("en", &cfg, Some(&cb));
        assert_eq!(seen.borrow().as_slice(), &["zh-CN"]);
        assert_eq!(&*rust_i18n::locale(), "en");

        rust_i18n::set_locale(&prev_global);
    }

    #[test]
    fn studio_host_capabilities_match_platform_host_presence() {
        let state = Rc::new(RefCell::new(StudioState::default()));
        let notify: Rc<dyn Fn(&mut App)> = Rc::new(|_| {});
        let without_platform =
            StudioSnapItHost::shared(Rc::clone(&state), None, Rc::clone(&notify));
        assert!(!without_platform.history_capabilities().copy_image);
        assert!(without_platform.history_capabilities().open_entry);
        assert!(!without_platform.image_editor_capabilities().show_window_titlebar);
        assert!(!without_platform.image_editor_capabilities().pin);
    }
}
