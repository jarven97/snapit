//! General, Hotkeys, Recording, OCR, History, and About settings pages.

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::Button,
    h_flex,
    setting::{NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage},
};
use gpui_kit::{App, Axis, Entity, ParentElement as _, SharedString, Styled as _, div, px};
use snapit_store::{Config, HistoryConfig, Hotkeys, RecordingConfig, ThemePreference};

use crate::{history_view::format_bytes, i18n};

use super::click_effect::click_effect_setting;
use super::{HotkeyAction, SettingsView, hotkey_recorder};

const ANIMATION_FORMATS: &[(&str, &str)] = &[("gif", "format.gif"), ("apng", "format.apng")];

fn language_label(value: &str) -> String {
    match value {
        "zh-CN" => t!("settings.language.zh").to_string(),
        "en" => t!("settings.language.en").to_string(),
        _ => t!("settings.language.auto").to_string(),
    }
}

impl SettingsView {
    pub(super) fn general_page(&self) -> SettingPage {
        let defaults = Config::default();
        let host = self.host.clone();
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).general.language.into()
                                },
                                {
                                    let host = host.clone();
                                    move |value: SharedString, cx: &mut App| {
                                        let lang = value.to_string();
                                        host.update(cx, move |config| {
                                            config.general.language = lang;
                                        });
                                    }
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).general.theme.as_str().into()
                                },
                                {
                                    let host = host.clone();
                                    move |value: SharedString, cx: &mut App| {
                                        if let Some(theme) = ThemePreference::parse(&value) {
                                            host.update(cx, move |config| {
                                                config.general.theme = theme;
                                            });
                                        }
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
                            {
                                let host = host.clone();
                                move |cx: &App| host.config(cx).general.launch_at_login
                            },
                            {
                                let host = host.clone();
                                move |value: bool, cx: &mut App| {
                                    host.update(cx, move |config| {
                                        config.general.launch_at_login = value;
                                    });
                                }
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
                            {
                                let host = host.clone();
                                move |cx: &App| host.config(cx).update.check
                            },
                            {
                                let host = host.clone();
                                move |value: bool, cx: &mut App| {
                                    host.update(cx, move |config| config.update.check = value);
                                }
                            },
                        )
                        .default_value(defaults.update.check),
                    )
                    .description(t!("settings.check_updates.desc").to_string())]),
            )
    }

    pub(super) fn hotkey_page(&self, view: &Entity<Self>, cx: &App) -> SettingPage {
        let host = self.host.clone();
        let items = HotkeyAction::ALL.map(|action| {
            let field_view = view.clone();
            let check_host = host.clone();
            let reset_host = host.clone();
            SettingItem::new(
                action.label(),
                SettingField::render(move |options, _, cx| {
                    hotkey_recorder(&field_view, action, options, cx)
                })
                .on_reset(
                    move |cx: &App| {
                        let default = Hotkeys::default();
                        action.binding(&check_host.config(cx).hotkeys) != action.binding(&default)
                    },
                    move |_, cx: &mut App| {
                        let default = Hotkeys::default();
                        let mut next = reset_host.config(cx).hotkeys;
                        action.set_binding(&mut next, action.binding(&default).to_string());
                        reset_host.update(cx, move |config| config.hotkeys = next);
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

    pub(super) fn recording_page(&self, view: &Entity<SettingsView>) -> SettingPage {
        let defaults = RecordingConfig::default();
        let (min_fps, max_fps) = RecordingConfig::FPS_RANGE;
        let (min_secs, max_secs) = RecordingConfig::DURATION_RANGE;
        let host = self.host.clone();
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| {
                                        host.config(cx).recording.animation_format.into()
                                    }
                                },
                                {
                                    let host = host.clone();
                                    move |value: SharedString, cx: &mut App| {
                                        let fmt = value.to_string();
                                        host.update(cx, move |config| {
                                            config.recording.animation_format = fmt;
                                        });
                                    }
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).recording.gif_fps as f64
                                },
                                {
                                    let host = host.clone();
                                    move |value: f64, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.recording.gif_fps = value.round() as u32;
                                        });
                                    }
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).recording.mp4_fps as f64
                                },
                                {
                                    let host = host.clone();
                                    move |value: f64, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.recording.mp4_fps = value.round() as u32;
                                        });
                                    }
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| {
                                        host.config(cx).recording.mp4_bitrate_kbps.unwrap_or(0)
                                            as f64
                                    }
                                },
                                {
                                    let host = host.clone();
                                    move |value: f64, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.recording.mp4_bitrate_kbps =
                                                Some(value.round() as u32);
                                        });
                                    }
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| {
                                        host.config(cx).recording.max_duration_secs as f64
                                    }
                                },
                                {
                                    let host = host.clone();
                                    move |value: f64, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.recording.max_duration_secs =
                                                value.round() as u32;
                                        });
                                    }
                                },
                            )
                            .w_48()
                            .default_value(defaults.max_duration_secs as f64),
                        )
                        .description(t!("settings.max_duration.desc").to_string()),
                        SettingItem::new(
                            t!("settings.capture_cursor").to_string(),
                            SettingField::switch(
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).recording.captures_cursor
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.recording.captures_cursor = value;
                                        });
                                    }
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
                            {
                                let host = host.clone();
                                move |cx: &App| {
                                    let recording = host.config(cx).recording;
                                    !recording.click_effects || recording.click_effect != "ring"
                                }
                            },
                            {
                                let host = host.clone();
                                move |_, cx: &mut App| {
                                    host.update(cx, |config| {
                                        config.recording.click_effects = true;
                                        config.recording.click_effect = "ring".to_string();
                                    });
                                }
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).recording.hdr
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| config.recording.hdr = value);
                                    }
                                },
                            )
                            .default_value(defaults.hdr),
                        )
                        .description(t!("settings.recording_hdr.desc").to_string()),
                    ]),
            )
    }

    pub(super) fn history_page(&self) -> SettingPage {
        let defaults = HistoryConfig::default();
        let host = self.host.clone();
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).history.enabled
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.history.enabled = value;
                                        });
                                    }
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
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).history.max_items as f64
                                },
                                {
                                    let host = host.clone();
                                    move |value: f64, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.history.max_items = value.round() as usize;
                                        });
                                    }
                                },
                            )
                            .w_48()
                            .default_value(defaults.max_items as f64),
                        )
                        .description(t!("settings.history.max_items.desc").to_string()),
                        SettingItem::new(
                            t!("settings.history.view").to_string(),
                            SettingField::render({
                                let host = host.clone();
                                move |options, _, cx| {
                                    let (count, total_bytes) = host.history_summary(cx);
                                    let summary = t!(
                                        "settings.history.summary",
                                        count = count,
                                        size = format_bytes(total_bytes)
                                    )
                                    .to_string();
                                    let open_host = host.clone();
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
                                                .on_click(move |_, window, cx| {
                                                    open_host.open_history(window, cx);
                                                }),
                                        )
                                }
                            }),
                        ),
                    ]),
            )
    }

    pub(super) fn about_page(&self, cx: &App) -> SettingPage {
        let version = self.host.app_version();
        let mut application = SettingGroup::new()
            .title(t!("settings.group.application").to_string())
            .item(SettingItem::new(
                t!("settings.version").to_string(),
                SettingField::render(move |_, _, cx| {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(version.clone())
                }),
            ));
        if let Some(url) = self.host.repo_url() {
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

        let mut page = SettingPage::new(t!("settings.page.about").to_string())
            .icon(Icon::new(IconName::Info))
            .group(application);
        if self.host.config_path(cx).is_some() {
            let host = self.host.clone();
            page = page.group(
                SettingGroup::new()
                    .title(t!("settings.group.files").to_string())
                    .item(
                        SettingItem::new(
                            t!("settings.config_file").to_string(),
                            SettingField::render(move |options, _, cx| {
                                let path = host.config_path(cx).unwrap_or_default();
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
            );
        }
        page
    }
}
