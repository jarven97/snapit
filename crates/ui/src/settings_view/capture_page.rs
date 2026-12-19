//! Capture settings page (save directory, format, snap, and toolbar editor).

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    setting::{NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage},
};
use gpui_kit::{
    App, Axis, Entity, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use snapit_store::{ColorFormat, Config, ImageFormat};

use super::SettingsView;

impl SettingsView {
    pub(super) fn capture_page(&self, view: &Entity<SettingsView>) -> SettingPage {
        let defaults = Config::default();
        let host = self.host.clone();
        SettingPage::new(t!("settings.page.capture").to_string())
            .icon(Icon::new(IconName::Frame))
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.save").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.save_dir").to_string(),
                            SettingField::render({
                                let host = host.clone();
                                move |options, _, cx| {
                                    let custom = host.config(cx).capture.save_dir.is_some();
                                    let can_choose = host.can_choose_save_dir();
                                    let choose_host = host.clone();
                                    let reset_host = host.clone();
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .max_w(px(260.))
                                                .truncate()
                                                .text_sm()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(host.save_dir(cx).display().to_string()),
                                        )
                                        .when(can_choose, |this| {
                                            this.child(
                                                Button::new("choose-save-dir")
                                                    .outline()
                                                    .with_size(options.size())
                                                    .label(
                                                        t!("settings.save_dir.choose").to_string(),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        choose_host.choose_save_dir(cx);
                                                    }),
                                            )
                                        })
                                        .when(custom, |this| {
                                            this.child(
                                                Button::new("reset-save-dir")
                                                    .ghost()
                                                    .with_size(options.size())
                                                    .label(
                                                        t!("settings.save_dir.reset").to_string(),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        reset_host.update(cx, |config| {
                                                            config.capture.save_dir = None
                                                        });
                                                    }),
                                            )
                                        })
                                }
                            })
                            .on_reset(
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).capture.save_dir.is_some()
                                },
                                {
                                    let host = host.clone();
                                    move |_, cx: &mut App| {
                                        host.update(cx, |config| config.capture.save_dir = None);
                                    }
                                },
                            ),
                        )
                        .layout(Axis::Vertical),
                        SettingItem::new(
                            t!("settings.image_format").to_string(),
                            SettingField::dropdown(
                                vec![
                                    ("png".into(), "PNG".into()),
                                    ("jpg".into(), "JPG".into()),
                                    ("webp".into(), "WebP".into()),
                                ],
                                {
                                    let host = host.clone();
                                    move |cx: &App| {
                                        host.config(cx).capture.image_format.extension().into()
                                    }
                                },
                                {
                                    let host = host.clone();
                                    move |value: SharedString, cx: &mut App| {
                                        if let Some(format) = ImageFormat::parse(&value) {
                                            host.update(cx, move |config| {
                                                config.capture.image_format = format
                                            });
                                        }
                                    }
                                },
                            )
                            .default_value(defaults.capture.image_format.extension()),
                        )
                        .description(t!("settings.image_format.desc").to_string()),
                        SettingItem::new(
                            t!("settings.jpeg_quality").to_string(),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 1.,
                                    max: 100.,
                                    step: 5.,
                                },
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).capture.jpeg_quality as f64
                                },
                                {
                                    let host = host.clone();
                                    move |value: f64, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.capture.jpeg_quality = value.round() as u8
                                        });
                                    }
                                },
                            )
                            .w_48()
                            .default_value(defaults.capture.jpeg_quality as f64),
                        ),
                    ]),
            )
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.selection").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.window_snap").to_string(),
                            SettingField::switch(
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).capture.window_snap
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.capture.window_snap = value
                                        });
                                    }
                                },
                            )
                            .default_value(defaults.capture.window_snap),
                        )
                        .description(t!("settings.window_snap.desc").to_string()),
                        SettingItem::new(
                            t!("settings.element_snap").to_string(),
                            SettingField::switch(
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).capture.element_snap
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.capture.element_snap = value
                                        });
                                    }
                                },
                            )
                            .default_value(defaults.capture.element_snap),
                        )
                        .description(t!("settings.element_snap.desc").to_string()),
                        SettingItem::new(
                            t!("settings.mask_opacity").to_string(),
                            SettingField::number_input(
                                NumberFieldOptions {
                                    min: 0.,
                                    max: 100.,
                                    step: 5.,
                                },
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).capture.mask_opacity as f64
                                },
                                {
                                    let host = host.clone();
                                    move |value: f64, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.capture.mask_opacity = value.round() as u8
                                        });
                                    }
                                },
                            )
                            .w_48()
                            .default_value(defaults.capture.mask_opacity as f64),
                        )
                        .description(t!("settings.mask_opacity.desc").to_string()),
                        SettingItem::new(
                            t!("settings.selection_shadow").to_string(),
                            SettingField::switch(
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).capture.selection_shadow
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.capture.selection_shadow = value
                                        });
                                    }
                                },
                            )
                            .default_value(defaults.capture.selection_shadow),
                        )
                        .description(t!("settings.selection_shadow.desc").to_string()),
                        SettingItem::new(
                            t!("settings.pin_shadow").to_string(),
                            SettingField::switch(
                                {
                                    let host = host.clone();
                                    move |cx: &App| host.config(cx).capture.pin_shadow
                                },
                                {
                                    let host = host.clone();
                                    move |value: bool, cx: &mut App| {
                                        host.update(cx, move |config| {
                                            config.capture.pin_shadow = value
                                        });
                                    }
                                },
                            )
                            .default_value(defaults.capture.pin_shadow),
                        )
                        .description(t!("settings.pin_shadow.desc").to_string()),
                        SettingItem::new(
                            t!("settings.color_format").to_string(),
                            SettingField::dropdown(
                                ColorFormat::ALL
                                    .into_iter()
                                    .map(|fmt| (fmt.as_str().into(), fmt.label().into()))
                                    .collect(),
                                {
                                    let host = host.clone();
                                    move |cx: &App| {
                                        host.config(cx).capture.color_format.as_str().into()
                                    }
                                },
                                {
                                    let host = host.clone();
                                    move |value: SharedString, cx: &mut App| {
                                        if let Some(format) = ColorFormat::parse(&value) {
                                            host.update(cx, move |config| {
                                                config.capture.color_format = format
                                            });
                                        }
                                    }
                                },
                            )
                            .default_value(defaults.capture.color_format.as_str()),
                        )
                        .description(t!("settings.color_format.desc").to_string()),
                    ]),
            )
            .group(self.toolbar_group(view))
    }
}
