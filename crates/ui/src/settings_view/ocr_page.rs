//! OCR settings page (engine, language, local model status, and text panel toggle).

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::Button,
    h_flex,
    setting::{SettingField, SettingGroup, SettingItem, SettingPage},
};
use gpui_kit::{App, ParentElement as _, SharedString, Styled as _, div, px};
use snapit_store::OcrConfig;

use crate::history_view::format_bytes;

use super::{OcrModelPanelState, SettingsView};

const OCR_LANGUAGES: &[(&str, &str)] = &[
    ("auto", "settings.ocr_language.auto"),
    ("zh-Hans", "settings.ocr_language.zh_hans"),
    ("zh-Hant", "settings.ocr_language.zh_hant"),
    ("en-US", "settings.ocr_language.en"),
    ("ja-JP", "settings.ocr_language.ja"),
    ("ko-KR", "settings.ocr_language.ko"),
    ("fr-FR", "settings.ocr_language.fr"),
    ("de-DE", "settings.ocr_language.de"),
];

/// OCR language codes in priority order for a setting value.
pub fn ocr_languages(value: &str) -> Vec<String> {
    if value == "auto" {
        Vec::new()
    } else {
        vec![value.to_string()]
    }
}

impl SettingsView {
    pub(super) fn ocr_page(&self) -> SettingPage {
        let defaults = OcrConfig::default();
        let host = self.host.clone();
        let mut engine_options: Vec<(SharedString, SharedString)> =
            vec![("auto".into(), t!("settings.ocr_engine.auto").to_string().into())];
        if cfg!(target_os = "macos") {
            engine_options.push((
                "system".into(),
                t!("settings.ocr_engine.macos").to_string().into(),
            ));
        } else if cfg!(target_os = "windows") {
            engine_options.push((
                "system".into(),
                t!("settings.ocr_engine.windows").to_string().into(),
            ));
        }
        engine_options.push((
            "rapidocr".into(),
            t!("settings.ocr_engine.rapidocr").to_string().into(),
        ));
        let engine_desc = if cfg!(target_os = "macos") {
            t!("settings.ocr_engine.desc.macos").to_string()
        } else if cfg!(target_os = "windows") {
            t!("settings.ocr_engine.desc.windows").to_string()
        } else {
            t!("settings.ocr_engine.desc.other").to_string()
        };
        let language_desc = if cfg!(target_os = "macos") {
            t!("settings.ocr.engine.macos").to_string()
        } else if cfg!(target_os = "windows") {
            t!("settings.ocr.engine.windows").to_string()
        } else {
            t!("settings.ocr.engine.rapidocr").to_string()
        };

        SettingPage::new(t!("settings.page.ocr").to_string())
            .icon(Icon::new(LucideIcon::Languages))
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.recognize").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.ocr_engine").to_string(),
                            SettingField::dropdown(
                                engine_options,
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).ocr.engine.into()
                                },
                                {
                                    let host = host.clone();
                                    move |value: SharedString, cx: &mut App| {
                                        let engine = value.to_string();
                                        host.update(cx, move |config| config.ocr.engine = engine);
                                    }
                                },
                            )
                            .default_value("auto"),
                        )
                        .description(engine_desc),
                        SettingItem::new(
                            t!("settings.ocr_language").to_string(),
                            SettingField::dropdown(
                                OCR_LANGUAGES
                                    .iter()
                                    .map(|(value, key)| {
                                        ((*value).into(), t!(*key).to_string().into())
                                    })
                                    .collect(),
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).ocr.language.into()
                                },
                                {
                                    let host = host.clone();
                                    move |value: SharedString, cx: &mut App| {
                                        let lang = value.to_string();
                                        host.update(cx, move |config| config.ocr.language = lang);
                                    }
                                },
                            )
                            .default_value("auto"),
                        )
                        .description(language_desc),
                        SettingItem::new(
                            t!("settings.ocr_models").to_string(),
                            SettingField::render({
                                let host = host.clone();
                                move |options, _, cx| {
                                    let size = options.size();
                                    let download_host = host.clone();
                                    let cancel_host = host.clone();
                                    match host.ocr_models_state(cx) {
                                        OcrModelPanelState::Downloading {
                                            received_bytes,
                                            total_bytes,
                                        } => {
                                            let done = format_bytes(received_bytes);
                                            let total = format_bytes(total_bytes);
                                            h_flex()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(
                                                            t!(
                                                                "settings.ocr_models.downloading",
                                                                done = done,
                                                                total = total
                                                            )
                                                            .to_string(),
                                                        ),
                                                )
                                                .child(
                                                    Button::new("cancel-rapidocr-models")
                                                        .outline()
                                                        .with_size(size)
                                                        .label(t!("update.cancel").to_string())
                                                        .on_click(move |_, _, cx| {
                                                            cancel_host.ocr_cancel_download(cx);
                                                        }),
                                                )
                                        }
                                        OcrModelPanelState::Failed(err) => h_flex()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .max_w(px(260.))
                                                    .truncate()
                                                    .text_sm()
                                                    .text_color(cx.theme().danger)
                                                    .child(err),
                                            )
                                            .child(
                                                Button::new("retry-rapidocr-models")
                                                    .outline()
                                                    .with_size(size)
                                                    .label(
                                                        t!("settings.ocr_models.retry").to_string(),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        download_host.ocr_start_download(cx);
                                                    }),
                                            ),
                                        OcrModelPanelState::Ready {
                                            version,
                                            expected_size,
                                            dir,
                                        } => {
                                            let size_label = format_bytes(expected_size);
                                            let mut row = h_flex().gap_2().child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(
                                                        t!(
                                                            "settings.ocr_models.ready",
                                                            version = version,
                                                            size = size_label
                                                        )
                                                        .to_string(),
                                                    ),
                                            );
                                            if let Some(dir) = dir {
                                                row = row.child(
                                                    Button::new("reveal-rapidocr-models")
                                                        .outline()
                                                        .with_size(size)
                                                        .label(t!("settings.reveal").to_string())
                                                        .on_click(move |_, _, cx| {
                                                            cx.reveal_path(&dir)
                                                        }),
                                                );
                                            }
                                            row
                                        }
                                        OcrModelPanelState::UpdateAvailable {
                                            installed_version,
                                            latest_version,
                                        } => h_flex()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(
                                                        t!(
                                                            "settings.ocr_models.update",
                                                            current = installed_version,
                                                            latest = latest_version
                                                        )
                                                        .to_string(),
                                                    ),
                                            )
                                            .child(
                                                Button::new("update-rapidocr-models")
                                                    .outline()
                                                    .with_size(size)
                                                    .label(
                                                        t!("settings.ocr_models.update_btn")
                                                            .to_string(),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        download_host.ocr_start_download(cx);
                                                    }),
                                            ),
                                        OcrModelPanelState::Incompatible => h_flex()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().danger)
                                                    .child(
                                                        t!("settings.ocr_models.incompatible")
                                                            .to_string(),
                                                    ),
                                            )
                                            .child(
                                                Button::new("redownload-rapidocr-models")
                                                    .outline()
                                                    .with_size(size)
                                                    .label(
                                                        t!("settings.ocr_models.redownload_btn")
                                                            .to_string(),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        download_host.ocr_start_download(cx);
                                                    }),
                                            ),
                                        OcrModelPanelState::Custom { dir } => {
                                            let mut row = h_flex().gap_2().child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(
                                                        t!("settings.ocr_models.custom")
                                                            .to_string(),
                                                    ),
                                            );
                                            if let Some(dir) = dir {
                                                row = row.child(
                                                    Button::new("reveal-rapidocr-custom")
                                                        .outline()
                                                        .with_size(size)
                                                        .label(t!("settings.reveal").to_string())
                                                        .on_click(move |_, _, cx| {
                                                            cx.reveal_path(&dir)
                                                        }),
                                                );
                                            }
                                            row
                                        }
                                        OcrModelPanelState::Missing { expected_size } => {
                                            let size_label = format_bytes(expected_size);
                                            h_flex()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(
                                                            t!(
                                                                "settings.ocr_models.missing",
                                                                size = size_label
                                                            )
                                                            .to_string(),
                                                        ),
                                                )
                                                .child(
                                                    Button::new("download-rapidocr-models")
                                                        .outline()
                                                        .with_size(size)
                                                        .label(
                                                            t!("settings.ocr_models.download_btn")
                                                                .to_string(),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            download_host.ocr_start_download(cx);
                                                        }),
                                                )
                                        }
                                        OcrModelPanelState::Unavailable(reason) => h_flex().child(
                                            div()
                                                .text_sm()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(reason),
                                        ),
                                    }
                                }
                            }),
                        )
                        .description(t!("settings.ocr_models.desc").to_string()),
                        SettingItem::new(
                            t!("settings.ocr_auto_open_text_panel").to_string(),
                            SettingField::switch(
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).ocr.auto_open_text_panel
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.ocr.auto_open_text_panel = value;
                                        });
                                    }
                                },
                            )
                            .default_value(defaults.auto_open_text_panel),
                        )
                        .description(t!("settings.ocr_auto_open_text_panel.desc").to_string()),
                    ]),
            )
    }

}
