//! General, Hotkeys, Recording, OCR, History, and About settings pages.

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::Button,
    h_flex,
    setting::{NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage},
};
use gpui_kit::{App, Axis, Entity, ParentElement as _, SharedString, Styled as _, div, px};
use snapit_store::{Config, HistoryConfig, Hotkeys, OcrConfig, RecordingConfig, ThemePreference};

use crate::{
    controller::{Controller, Panel},
    history_store::{HistoryStore, format_bytes},
    hotkey::HotkeyAction,
    i18n,
    ocr_models::{self, DownloadPhase},
    settings::AppSettings,
    updater,
};

use super::click_effect::click_effect_setting;
use super::{SettingsView, hotkey_recorder};

const ANIMATION_FORMATS: &[(&str, &str)] = &[("gif", "format.gif"), ("apng", "format.apng")];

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

fn language_label(value: &str) -> String {
    match value {
        "zh-CN" => t!("settings.language.zh").to_string(),
        "en" => t!("settings.language.en").to_string(),
        _ => t!("settings.language.auto").to_string(),
    }
}

/// OCR language codes in priority order for a setting value.
pub fn ocr_languages(value: &str) -> Vec<String> {
    if value == "auto" {
        Vec::new()
    } else {
        vec![value.to_string()]
    }
}

impl SettingsView {
    pub(super) fn general_page(&self) -> SettingPage {
        let defaults = Config::default();
        SettingPage::new(t!("settings.page.general").to_string())
            .icon(Icon::new(IconName::Settings2))
            .default_open(true)
            .resettable(true)
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.appearance").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.language").to_string(),
                            SettingField::dropdown(
                                i18n::LANGUAGE_VALUES
                                    .into_iter()
                                    .map(|value| (value.into(), language_label(value).into()))
                                    .collect(),
                                |cx: &App| AppSettings::get(cx).general.language.clone().into(),
                                |value: SharedString, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.general.language = value.to_string()
                                    });
                                },
                            )
                            .default_value(defaults.general.language.clone()),
                        ),
                        SettingItem::new(
                            t!("settings.theme").to_string(),
                            SettingField::dropdown(
                                vec![
                                    (
                                        "system".into(),
                                        t!("settings.theme.system").to_string().into(),
                                    ),
                                    (
                                        "light".into(),
                                        t!("settings.theme.light").to_string().into(),
                                    ),
                                    ("dark".into(), t!("settings.theme.dark").to_string().into()),
                                ],
                                |cx: &App| AppSettings::get(cx).general.theme.as_str().into(),
                                |value: SharedString, cx: &mut App| {
                                    if let Some(theme) = ThemePreference::parse(&value) {
                                        AppSettings::update(cx, |config| {
                                            config.general.theme = theme
                                        });
                                    }
                                },
                            )
                            .default_value(defaults.general.theme.as_str()),
                        ),
                    ]),
            )
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.launch").to_string())
                    .items([SettingItem::new(
                        t!("settings.launch_at_login").to_string(),
                        SettingField::switch(
                            |cx: &App| AppSettings::get(cx).general.launch_at_login,
                            |value: bool, cx: &mut App| {
                                AppSettings::update(cx, |config| {
                                    config.general.launch_at_login = value
                                })
                            },
                        )
                        .default_value(defaults.general.launch_at_login),
                    )
                    .description(t!("settings.launch_at_login.desc").to_string())]),
            )
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.updates").to_string())
                    .items([SettingItem::new(
                        t!("settings.check_updates").to_string(),
                        SettingField::switch(
                            |cx: &App| AppSettings::get(cx).update.check,
                            |value: bool, cx: &mut App| {
                                AppSettings::update(cx, |config| config.update.check = value)
                            },
                        )
                        .default_value(defaults.update.check),
                    )
                    .description(t!("settings.check_updates.desc").to_string())]),
            )
    }

    pub(super) fn hotkey_page(&self, view: &Entity<Self>, cx: &App) -> SettingPage {
        let items = HotkeyAction::ALL.map(|action| {
            let field_view = view.clone();
            SettingItem::new(
                action.label(),
                SettingField::render(move |options, _, cx| {
                    hotkey_recorder(&field_view, action, options, cx)
                })
                .on_reset(
                    move |cx: &App| {
                        let default = Hotkeys::default();
                        action.binding(&AppSettings::get(cx).hotkeys) != action.binding(&default)
                    },
                    move |_, cx: &mut App| {
                        let default = Hotkeys::default();
                        let mut next = AppSettings::get(cx).hotkeys.clone();
                        action.set_binding(&mut next, action.binding(&default).to_string());
                        AppSettings::update(cx, |config| config.hotkeys = next);
                    },
                ),
            )
            .description(self.hotkey_description(action, cx))
        });
        SettingPage::new(t!("settings.page.hotkeys").to_string())
            .icon(Icon::new(LucideIcon::Keyboard))
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.global_hotkeys").to_string())
                    .description(t!("settings.group.global_hotkeys.desc").to_string())
                    .items(items),
            )
    }

}

impl SettingsView {
    pub(super) fn recording_page(&self, view: &Entity<SettingsView>) -> SettingPage {
        let defaults = RecordingConfig::default();
        let (min_fps, max_fps) = RecordingConfig::FPS_RANGE;
        let (min_secs, max_secs) = RecordingConfig::DURATION_RANGE;
        SettingPage::new(t!("settings.page.recording").to_string())
            .icon(Icon::new(IconName::Play))
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.recording").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.animation_format").to_string(),
                            SettingField::dropdown(
                                ANIMATION_FORMATS
                                    .iter()
                                    .map(|(value, key)| {
                                        ((*value).into(), t!(*key).to_string().into())
                                    })
                                    .collect(),
                                |cx: &App| {
                                    AppSettings::get(cx)
                                        .recording
                                        .animation_format
                                        .clone()
                                        .into()
                                },
                                |value: SharedString, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.recording.animation_format = value.to_string()
                                    })
                                },
                            )
                            .default_value("gif"),
                        )
                        .description(t!("settings.animation_format.desc").to_string()),
                        SettingItem::new(
                            t!("settings.fps.gif").to_string(),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: min_fps as f64,
                                    max: max_fps as f64,
                                    step: 1.,
                                },
                                |cx: &App| AppSettings::get(cx).recording.gif_fps as f64,
                                |value: f64, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.recording.gif_fps = value.round() as u32
                                    })
                                },
                            )
                            .w_48()
                            .default_value(defaults.gif_fps as f64),
                        )
                        .description(t!("settings.fps.gif.desc").to_string()),
                        SettingItem::new(
                            t!("settings.fps.mp4").to_string(),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: min_fps as f64,
                                    max: max_fps as f64,
                                    step: 1.,
                                },
                                |cx: &App| AppSettings::get(cx).recording.mp4_fps as f64,
                                |value: f64, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.recording.mp4_fps = value.round() as u32
                                    })
                                },
                            )
                            .w_48()
                            .default_value(defaults.mp4_fps as f64),
                        )
                        .description(t!("settings.fps.mp4.desc").to_string()),
                        SettingItem::new(
                            t!("settings.mp4_bitrate").to_string(),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 0.,
                                    max: u32::MAX as f64,
                                    step: 1.,
                                },
                                |cx: &App| {
                                    AppSettings::get(cx).recording.mp4_bitrate_kbps.unwrap_or(0)
                                        as f64
                                },
                                |value: f64, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.recording.mp4_bitrate_kbps =
                                            Some(value.round() as u32);
                                    });
                                },
                            )
                            .w_48()
                            .default_value(0.),
                        )
                        .description(t!("settings.mp4_bitrate.desc").to_string()),
                        SettingItem::new(
                            t!("settings.max_duration").to_string(),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: min_secs as f64,
                                    max: max_secs as f64,
                                    step: 5.,
                                },
                                |cx: &App| AppSettings::get(cx).recording.max_duration_secs as f64,
                                |value: f64, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.recording.max_duration_secs = value.round() as u32
                                    })
                                },
                            )
                            .w_48()
                            .default_value(defaults.max_duration_secs as f64),
                        )
                        .description(t!("settings.max_duration.desc").to_string()),
                        SettingItem::new(
                            t!("settings.capture_cursor").to_string(),
                            SettingField::switch(
                                |cx: &App| AppSettings::get(cx).recording.captures_cursor,
                                |value: bool, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.recording.captures_cursor = value
                                    })
                                },
                            )
                            .default_value(defaults.captures_cursor),
                        )
                        .description(t!("settings.capture_cursor.desc").to_string()),
                        SettingItem::render({
                            let view = view.clone();
                            move |options, _, cx| click_effect_setting(&view, options, cx)
                        })
                        .on_reset(
                            |cx: &App| {
                                let recording = &AppSettings::get(cx).recording;
                                !recording.click_effects || recording.click_effect != "ring"
                            },
                            |_, cx: &mut App| {
                                AppSettings::update(cx, |config| {
                                    config.recording.click_effects = true;
                                    config.recording.click_effect = "ring".to_string();
                                })
                            },
                        )
                        .keywords([
                            t!("settings.click_effects").to_string(),
                            t!("settings.click_effect").to_string(),
                            t!("settings.click_effects.desc").to_string(),
                        ]),
                        SettingItem::new(
                            t!("settings.recording_hdr").to_string(),
                            SettingField::switch(
                                |cx: &App| AppSettings::get(cx).recording.hdr,
                                |value: bool, cx: &mut App| {
                                    AppSettings::update(cx, |config| config.recording.hdr = value)
                                },
                            )
                            .default_value(defaults.hdr),
                        )
                        .description(t!("settings.recording_hdr.desc").to_string()),
                    ]),
            )
    }

    pub(super) fn ocr_page(&self) -> SettingPage {
        let defaults = OcrConfig::default();
        let mut engine_options: Vec<(SharedString, SharedString)> =
            vec![("auto".into(), t!("settings.ocr_engine.auto").to_string().into())];
        if cfg!(target_os = "macos") {
            engine_options.push(("system".into(), t!("settings.ocr_engine.macos").to_string().into()));
        } else if cfg!(target_os = "windows") {
            engine_options.push(("system".into(), t!("settings.ocr_engine.windows").to_string().into()));
        }
        engine_options.push(("rapidocr".into(), t!("settings.ocr_engine.rapidocr").to_string().into()));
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
                                |cx: &App| AppSettings::get(cx).ocr.engine.clone().into(),
                                |value: SharedString, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.ocr.engine = value.to_string()
                                    })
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
                                |cx: &App| AppSettings::get(cx).ocr.language.clone().into(),
                                |value: SharedString, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.ocr.language = value.to_string()
                                    })
                                },
                            )
                            .default_value("auto"),
                        )
                        .description(language_desc),
                        SettingItem::new(
                            t!("settings.ocr_models").to_string(),
                            SettingField::render(|options, _, cx| {
                                let size = options.size();
                                let state = ocr_models::state(cx);
                                match &state.phase {
                                    DownloadPhase::Downloading { received, total, .. } => {
                                        let done = format_bytes(
                                            received.load(std::sync::atomic::Ordering::Relaxed),
                                        );
                                        let total = format_bytes(*total);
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
                                                    .on_click(|_, _, cx| {
                                                        ocr_models::cancel_download(cx)
                                                    }),
                                            )
                                    }
                                    DownloadPhase::Failed(err) => h_flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .max_w(px(260.))
                                                .truncate()
                                                .text_sm()
                                                .text_color(cx.theme().danger)
                                                .child(err.clone()),
                                        )
                                        .child(
                                            Button::new("retry-rapidocr-models")
                                                .outline()
                                                .with_size(size)
                                                .label(t!("settings.ocr_models.retry").to_string())
                                                .on_click(|_, _, cx| {
                                                    ocr_models::start_download(cx)
                                                }),
                                        ),
                                    DownloadPhase::Idle => {
                                        let expected = snapit_ocr::expected_rapidocr_manifest();
                                        let expected_size = format_bytes(expected.total_bytes());
                                        match ocr_models::current_status() {
                                            snapit_ocr::RapidOcrModelStatus::Ready {
                                                version,
                                                dir,
                                            } => h_flex()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(
                                                            t!(
                                                                "settings.ocr_models.ready",
                                                                version = version,
                                                                size = expected_size
                                                            )
                                                            .to_string(),
                                                        ),
                                                )
                                                .child(
                                                    Button::new("reveal-rapidocr-models")
                                                        .outline()
                                                        .with_size(size)
                                                        .label(t!("settings.reveal").to_string())
                                                        .on_click(move |_, _, cx| {
                                                            cx.reveal_path(&dir)
                                                        }),
                                                ),
                                            snapit_ocr::RapidOcrModelStatus::UpdateAvailable {
                                                installed_version,
                                                latest_version,
                                                ..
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
                                                        .on_click(|_, _, cx| {
                                                            ocr_models::start_download(cx)
                                                        }),
                                                ),
                                            snapit_ocr::RapidOcrModelStatus::Incompatible { .. }
                                            | snapit_ocr::RapidOcrModelStatus::Corrupted { .. } => {
                                                h_flex()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .text_color(cx.theme().danger)
                                                            .child(
                                                                t!(
                                                                    "settings.ocr_models.incompatible"
                                                                )
                                                                .to_string(),
                                                            ),
                                                    )
                                                    .child(
                                                        Button::new("redownload-rapidocr-models")
                                                            .outline()
                                                            .with_size(size)
                                                            .label(
                                                                t!(
                                                                    "settings.ocr_models.redownload_btn"
                                                                )
                                                                .to_string(),
                                                            )
                                                            .on_click(|_, _, cx| {
                                                                ocr_models::start_download(cx)
                                                            }),
                                                    )
                                            }
                                            snapit_ocr::RapidOcrModelStatus::Custom { dir } => {
                                                h_flex()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .text_color(
                                                                cx.theme().muted_foreground,
                                                            )
                                                            .child(
                                                                t!("settings.ocr_models.custom")
                                                                    .to_string(),
                                                            ),
                                                    )
                                                    .child(
                                                        Button::new("reveal-rapidocr-custom")
                                                            .outline()
                                                            .with_size(size)
                                                            .label(
                                                                t!("settings.reveal").to_string(),
                                                            )
                                                            .on_click(move |_, _, cx| {
                                                                cx.reveal_path(&dir)
                                                            }),
                                                    )
                                            }
                                            snapit_ocr::RapidOcrModelStatus::Missing { .. } => {
                                                h_flex()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .text_color(
                                                                cx.theme().muted_foreground,
                                                            )
                                                            .child(
                                                                t!(
                                                                    "settings.ocr_models.missing",
                                                                    size = expected_size
                                                                )
                                                                .to_string(),
                                                            ),
                                                    )
                                                    .child(
                                                        Button::new("download-rapidocr-models")
                                                            .outline()
                                                            .with_size(size)
                                                            .label(
                                                                t!(
                                                                    "settings.ocr_models.download_btn"
                                                                )
                                                                .to_string(),
                                                            )
                                                            .on_click(|_, _, cx| {
                                                                ocr_models::start_download(cx)
                                                            }),
                                                    )
                                            }
                                        }
                                    }
                                }
                            }),
                        )
                        .description(t!("settings.ocr_models.desc").to_string()),
                        SettingItem::new(
                            t!("settings.ocr_auto_open_text_panel").to_string(),
                            SettingField::switch(
                                |cx: &App| AppSettings::get(cx).ocr.auto_open_text_panel,
                                |value: bool, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.ocr.auto_open_text_panel = value
                                    })
                                },
                            )
                            .default_value(defaults.auto_open_text_panel),
                        )
                        .description(t!("settings.ocr_auto_open_text_panel.desc").to_string()),
                    ]),
            )
    }

    pub(super) fn history_page(&self) -> SettingPage {
        let defaults = HistoryConfig::default();
        SettingPage::new(t!("settings.page.history").to_string())
            .icon(Icon::new(LucideIcon::Images))
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.autosave").to_string())
                    .description(t!("settings.group.autosave.desc").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.history.enabled").to_string(),
                            SettingField::switch(
                                |cx: &App| AppSettings::get(cx).history.enabled,
                                |value: bool, cx: &mut App| {
                                    AppSettings::update(cx, |config| config.history.enabled = value)
                                },
                            )
                            .default_value(defaults.enabled),
                        ),
                        SettingItem::new(
                            t!("settings.history.max_items").to_string(),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 0.,
                                    max: 100_000.,
                                    step: 10.,
                                },
                                |cx: &App| AppSettings::get(cx).history.max_items as f64,
                                |value: f64, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.history.max_items = value.round() as usize
                                    })
                                },
                            )
                            .w_48()
                            .default_value(defaults.max_items as f64),
                        )
                        .description(t!("settings.history.max_items.desc").to_string()),
                        SettingItem::new(
                            t!("settings.history.view").to_string(),
                            SettingField::render(|options, _, cx| {
                                let store = HistoryStore::global(cx).read(cx);
                                let summary = t!(
                                    "settings.history.summary",
                                    count = store.len(),
                                    size = format_bytes(store.total_bytes())
                                )
                                .to_string();
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(summary),
                                    )
                                    .child(
                                        Button::new("open-history")
                                            .outline()
                                            .with_size(options.size())
                                            .label(t!("settings.history.open").to_string())
                                            .on_click(|_, _, cx| {
                                                Controller::global(cx).update(
                                                    cx,
                                                    |controller, cx| {
                                                        controller.open_panel(Panel::History, cx)
                                                    },
                                                )
                                            }),
                                    )
                            }),
                        ),
                    ]),
            )
    }

    pub(super) fn about_page(&self) -> SettingPage {
        let mut application = SettingGroup::new()
            .title(t!("settings.group.application").to_string())
            .item(SettingItem::new(
                t!("settings.version").to_string(),
                SettingField::render(|_, _, cx| {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(updater::CURRENT_VERSION.to_string())
                }),
            ));
        if let Some(url) = updater::repo_url() {
            application = application.item(
                SettingItem::new(
                    t!("settings.repository").to_string(),
                    SettingField::render(move |options, _, cx| {
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .max_w(px(320.))
                                    .truncate()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(url.clone()),
                            )
                            .child(
                                Button::new("open-repository")
                                    .outline()
                                    .with_size(options.size())
                                    .label(t!("settings.open").to_string())
                                    .on_click({
                                        let url = url.clone();
                                        move |_, _, cx| cx.open_url(&url)
                                    }),
                            )
                    }),
                )
                .layout(Axis::Vertical),
            );
        }

        SettingPage::new(t!("settings.page.about").to_string())
            .icon(Icon::new(IconName::Info))
            .group(application)
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.files").to_string())
                    .item(
                        SettingItem::new(
                            t!("settings.config_file").to_string(),
                            SettingField::render(|options, _, cx| {
                                let path = AppSettings::config_path(cx).to_path_buf();
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .max_w(px(320.))
                                            .truncate()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(path.display().to_string()),
                                    )
                                    .child(
                                        Button::new("reveal-config")
                                            .outline()
                                            .with_size(options.size())
                                            .label(t!("settings.reveal").to_string())
                                            .on_click(move |_, _, cx| cx.reveal_path(&path)),
                                    )
                            }),
                        )
                        .layout(Axis::Vertical),
                    ),
            )
    }
}

