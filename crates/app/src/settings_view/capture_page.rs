//! Capture settings page (save directory, format, snap, and interactive toolbar editor).

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    setting::{NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage},
    v_flex,
};
use gpui_kit::{
    App, Axis, ParentElement as _, PathPromptOptions, SharedString, Styled as _, div,
    prelude::FluentBuilder as _,
    prelude::{InteractiveElement as _, StatefulInteractiveElement as _},
    px,
};
use snapit_store::{Config, ImageFormat, ToolbarSlot};

use crate::{controller, settings::AppSettings};

use super::SettingsView;

impl SettingsView {
    pub(super) fn capture_page(&self) -> SettingPage {
        let defaults = Config::default();
        SettingPage::new(t!("settings.page.capture").to_string())
            .icon(Icon::new(IconName::Frame))
            .group(
                SettingGroup::new()
                    .title(t!("settings.group.save").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.save_dir").to_string(),
                            SettingField::render(|options, _, cx| {
                                let custom = AppSettings::get(cx).capture.save_dir.is_some();
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .max_w(px(260.))
                                            .truncate()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(controller::save_dir(cx).display().to_string()),
                                    )
                                    .child(
                                        Button::new("choose-save-dir")
                                            .outline()
                                            .with_size(options.size())
                                            .label(t!("settings.save_dir.choose").to_string())
                                            .on_click(|_, _, cx| choose_save_dir(cx)),
                                    )
                                    .when(custom, |this| {
                                        this.child(
                                            Button::new("reset-save-dir")
                                                .ghost()
                                                .with_size(options.size())
                                                .label(t!("settings.save_dir.reset").to_string())
                                                .on_click(|_, _, cx| {
                                                    AppSettings::update(cx, |config| {
                                                        config.capture.save_dir = None
                                                    })
                                                }),
                                        )
                                    })
                            })
                            .on_reset(
                                |cx: &App| AppSettings::get(cx).capture.save_dir.is_some(),
                                |_, cx: &mut App| {
                                    AppSettings::update(cx, |config| config.capture.save_dir = None)
                                },
                            ),
                        )
                        .layout(Axis::Vertical),
                        SettingItem::new(
                            t!("settings.image_format").to_string(),
                            SettingField::dropdown(
                                vec![("png".into(), "PNG".into()), ("jpg".into(), "JPG".into())],
                                |cx: &App| {
                                    AppSettings::get(cx).capture.image_format.extension().into()
                                },
                                |value: SharedString, cx: &mut App| {
                                    if let Some(format) = ImageFormat::parse(&value) {
                                        AppSettings::update(cx, |config| {
                                            config.capture.image_format = format
                                        });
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
                                |cx: &App| AppSettings::get(cx).capture.jpeg_quality as f64,
                                |value: f64, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.capture.jpeg_quality = value.round() as u8
                                    })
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
                                |cx: &App| AppSettings::get(cx).capture.window_snap,
                                |value: bool, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.capture.window_snap = value
                                    })
                                },
                            )
                            .default_value(defaults.capture.window_snap),
                        )
                        .description(t!("settings.window_snap.desc").to_string()),
                        SettingItem::new(
                            t!("settings.element_snap").to_string(),
                            SettingField::switch(
                                |cx: &App| AppSettings::get(cx).capture.element_snap,
                                |value: bool, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.capture.element_snap = value
                                    })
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
                                |cx: &App| AppSettings::get(cx).capture.mask_opacity as f64,
                                |value: f64, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.capture.mask_opacity = value.round() as u8
                                    })
                                },
                            )
                            .w_48()
                            .default_value(defaults.capture.mask_opacity as f64),
                        )
                        .description(t!("settings.mask_opacity.desc").to_string()),
                        SettingItem::new(
                            t!("settings.selection_shadow").to_string(),
                            SettingField::switch(
                                |cx: &App| AppSettings::get(cx).capture.selection_shadow,
                                |value: bool, cx: &mut App| {
                                    AppSettings::update(cx, |config| {
                                        config.capture.selection_shadow = value
                                    })
                                },
                            )
                            .default_value(defaults.capture.selection_shadow),
                        )
                        .description(t!("settings.selection_shadow.desc").to_string()),
                    ]),
            )
            .group({
                let selected_slot = self.selected_toolbar_slot.clone();
                let reset_selected = self.selected_toolbar_slot.clone();
                SettingGroup::new()
                    .title(t!("settings.group.toolbar").to_string())
                    .items([
                        SettingItem::new(
                            t!("settings.toolbar.title").to_string(),
                            SettingField::render(move |_, _, cx| {
                                let theme = cx.theme().clone();
                                let toolbar = AppSettings::get(cx).capture.toolbar.clone();
                                let total = toolbar.slots.len();
                                let mut current_ix = selected_slot
                                    .get()
                                    .filter(|&ix| ix < total)
                                    .filter(|&ix| {
                                        toolbar.show_more
                                            || !matches!(toolbar.slots[ix], ToolbarSlot::More)
                                    });
                                if current_ix.is_none() && total > 0 {
                                    current_ix = toolbar.slots.iter().position(|slot| {
                                        toolbar.show_more || !matches!(slot, ToolbarSlot::More)
                                    });
                                    selected_slot.set(current_ix);
                                }

                                // 1. Live interactive toolbar preview card.
                                let mut preview_items =
                                    h_flex().flex_wrap().items_center().gap_0p5().px_1p5().py_1();
                                for (ix, &slot) in toolbar.slots.iter().enumerate() {
                                    let is_selected = current_ix == Some(ix);
                                    let select_slot = selected_slot.clone();
                                    match slot {
                                        ToolbarSlot::Divider => {
                                            let tip = t!("settings.toolbar.divider").to_string();
                                            preview_items = preview_items.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "tb-prev-div-{ix}"
                                                    )))
                                                    .px_1()
                                                    .py_1()
                                                    .rounded(px(4.))
                                                    .cursor_pointer()
                                                    .border_1()
                                                    .border_color(if is_selected {
                                                        theme.primary
                                                    } else {
                                                        gpui_kit::transparent_black()
                                                    })
                                                    .when(is_selected, |this| {
                                                        this.bg(theme.primary.opacity(0.14))
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        select_slot.set(Some(ix));
                                                        cx.refresh_windows();
                                                    })
                                                    .child(
                                                        div()
                                                            .w(px(2.))
                                                            .h(px(16.))
                                                            .rounded(px(1.))
                                                            .bg(if is_selected {
                                                                theme.primary
                                                            } else {
                                                                theme.border
                                                            }),
                                                    )
                                                    .tooltip(move |window, cx| {
                                                        gpui_kit::component::tooltip::Tooltip::new(
                                                            tip.clone(),
                                                        )
                                                        .build(window, cx)
                                                    }),
                                            );
                                        }
                                        ToolbarSlot::More => {
                                            if !toolbar.show_more {
                                                continue;
                                            }
                                            let hidden_count = toolbar.hidden.len();
                                            let tip = t!("settings.toolbar.more_button").to_string();
                                            let mut btn = Button::new(SharedString::from(format!(
                                                "tb-prev-more-{ix}"
                                            )))
                                            .small()
                                            .ghost()
                                            .icon(LucideIcon::Ellipsis)
                                            .selected(is_selected)
                                            .tooltip(tip)
                                            .on_click(move |_, _, cx| {
                                                select_slot.set(Some(ix));
                                                cx.refresh_windows();
                                            });
                                            if hidden_count > 0 {
                                                btn = btn.label(format!("{hidden_count}"));
                                            }
                                            preview_items = preview_items.child(
                                                div()
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(if is_selected {
                                                        theme.primary
                                                    } else {
                                                        gpui_kit::transparent_black()
                                                    })
                                                    .when(hidden_count == 0 && !is_selected, |this| {
                                                        this.opacity(0.55)
                                                    })
                                                    .child(btn),
                                            );
                                        }
                                        ToolbarSlot::Item(item) => {
                                            let label = crate::capture_toolbar::toolbar_item_label(
                                                item, None,
                                            );
                                            let icon =
                                                crate::capture_toolbar::toolbar_item_icon(item);
                                            let btn = if item
                                                == snapit_store::ToolbarItem::Copy
                                            {
                                                Button::new(SharedString::from(format!(
                                                    "tb-prev-{}",
                                                    item.as_str()
                                                )))
                                                .small()
                                                .primary()
                                                .icon(icon)
                                                .tooltip(label)
                                            } else {
                                                Button::new(SharedString::from(format!(
                                                    "tb-prev-{}",
                                                    item.as_str()
                                                )))
                                                .small()
                                                .ghost()
                                                .icon(icon)
                                                .selected(is_selected)
                                                .tooltip(label)
                                            }
                                            .on_click(move |_, _, cx| {
                                                select_slot.set(Some(ix));
                                                cx.refresh_windows();
                                            });
                                            preview_items = preview_items.child(
                                                div()
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(if is_selected {
                                                        theme.primary
                                                    } else {
                                                        gpui_kit::transparent_black()
                                                    })
                                                    .child(btn),
                                            );
                                        }
                                    }
                                }

                                let preview_box = v_flex()
                                    .w_full()
                                    .gap_1p5()
                                    .p_2p5()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.secondary.opacity(0.45))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(
                                                        t!("settings.toolbar.preview").to_string(),
                                                    ),
                                            )
                                            .child({
                                                let show_more = toolbar.show_more;
                                                let more_slot_ref = selected_slot.clone();
                                                Button::new("tb-toggle-more")
                                                    .xsmall()
                                                    .outline()
                                                    .icon(if show_more {
                                                        LucideIcon::EyeOff
                                                    } else {
                                                        LucideIcon::Ellipsis
                                                    })
                                                    .label(if show_more {
                                                        t!("settings.toolbar.hide_more").to_string()
                                                    } else {
                                                        t!("settings.toolbar.show_more").to_string()
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        let next = !show_more;
                                                        log::debug!(
                                                            "settings: set toolbar show_more={next}"
                                                        );
                                                        let mut more_ix = None;
                                                        AppSettings::update(cx, |config| {
                                                            config
                                                                .capture
                                                                .toolbar
                                                                .set_show_more(next);
                                                            if next {
                                                                more_ix = config
                                                                    .capture
                                                                    .toolbar
                                                                    .slots
                                                                    .iter()
                                                                    .position(|slot| {
                                                                        matches!(
                                                                            slot,
                                                                            ToolbarSlot::More
                                                                        )
                                                                    });
                                                            }
                                                        });
                                                        if let Some(ix) = more_ix {
                                                            more_slot_ref.set(Some(ix));
                                                        }
                                                    })
                                            }),
                                    )
                                    .child(
                                        h_flex().w_full().justify_center().child(
                                            crate::capture_toolbar::toolbar_card(&theme)
                                                .child(preview_items),
                                        ),
                                    );

                                // 2. Single compact action strip for the selected slot.
                                let action_strip = {
                                    let mut row = h_flex()
                                        .w_full()
                                        .px_2p5()
                                        .py_1p5()
                                        .gap_1p5()
                                        .items_center()
                                        .justify_between()
                                        .rounded(theme.radius)
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.background);
                                    if let Some(ix) = current_ix
                                        && let Some(&slot) = toolbar.slots.get(ix)
                                    {
                                        let slot_name = match slot {
                                            ToolbarSlot::Item(item) => {
                                                crate::capture_toolbar::toolbar_item_label(
                                                    item, None,
                                                )
                                            }
                                            ToolbarSlot::Divider => {
                                                t!("settings.toolbar.divider").to_string()
                                            }
                                            ToolbarSlot::More => {
                                                t!("settings.toolbar.more_button").to_string()
                                            }
                                        };
                                        let can_left = ix > 0;
                                        let can_right = ix + 1 < total;
                                        let can_add_divider = !matches!(slot, ToolbarSlot::Divider)
                                            && ix + 1 < total
                                            && !matches!(
                                                toolbar.slots.get(ix + 1),
                                                Some(ToolbarSlot::Divider)
                                            );
                                        let can_hide = matches!(slot, ToolbarSlot::Item(_))
                                            && toolbar.visible_item_count() > 1;
                                        let left_sel = selected_slot.clone();
                                        let right_sel = selected_slot.clone();
                                        let div_sel = selected_slot.clone();
                                        let hide_sel = selected_slot.clone();

                                        let mut controls = h_flex().items_center().gap_1();
                                        controls = controls
                                            .child(
                                                Button::new("tb-act-left")
                                                    .xsmall()
                                                    .outline()
                                                    .icon(LucideIcon::ChevronLeft)
                                                    .tooltip(
                                                        t!("settings.toolbar.move_left")
                                                            .to_string(),
                                                    )
                                                    .disabled(!can_left)
                                                    .on_click(move |_, _, cx| {
                                                        let mut moved = None;
                                                        AppSettings::update(cx, |config| {
                                                            moved = config
                                                                .capture
                                                                .toolbar
                                                                .move_slot(ix, -1);
                                                            config
                                                                .capture
                                                                .toolbar
                                                                .sync_annotation_toolbar(
                                                                    &mut config.annotations,
                                                                );
                                                        });
                                                        if let Some(next_ix) = moved {
                                                            left_sel.set(Some(next_ix));
                                                        }
                                                    }),
                                            )
                                            .child(
                                                Button::new("tb-act-right")
                                                    .xsmall()
                                                    .outline()
                                                    .icon(LucideIcon::ChevronRight)
                                                    .tooltip(
                                                        t!("settings.toolbar.move_right")
                                                            .to_string(),
                                                    )
                                                    .disabled(!can_right)
                                                    .on_click(move |_, _, cx| {
                                                        let mut moved = None;
                                                        AppSettings::update(cx, |config| {
                                                            moved = config
                                                                .capture
                                                                .toolbar
                                                                .move_slot(ix, 1);
                                                            config
                                                                .capture
                                                                .toolbar
                                                                .sync_annotation_toolbar(
                                                                    &mut config.annotations,
                                                                );
                                                        });
                                                        if let Some(next_ix) = moved {
                                                            right_sel.set(Some(next_ix));
                                                        }
                                                    }),
                                            );
                                        match slot {
                                            ToolbarSlot::Divider => {
                                                controls = controls.child(
                                                    Button::new("tb-act-rm-div")
                                                        .xsmall()
                                                        .outline()
                                                        .icon(LucideIcon::Trash)
                                                        .label(
                                                            t!("settings.toolbar.remove_divider")
                                                                .to_string(),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            log::debug!(
                                                                "settings: remove toolbar divider at {ix}"
                                                            );
                                                            AppSettings::update(cx, |config| {
                                                                config
                                                                    .capture
                                                                    .toolbar
                                                                    .remove_divider_at(ix);
                                                            });
                                                            div_sel.set(Some(ix.saturating_sub(1)));
                                                        }),
                                                );
                                            }
                                            ToolbarSlot::More => {
                                                controls = controls.child(
                                                    Button::new("tb-act-hide-more")
                                                        .xsmall()
                                                        .outline()
                                                        .icon(LucideIcon::EyeOff)
                                                        .label(
                                                            t!("settings.toolbar.hide_more")
                                                                .to_string(),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            AppSettings::update(cx, |config| {
                                                                config
                                                                    .capture
                                                                    .toolbar
                                                                    .set_show_more(false);
                                                            });
                                                            hide_sel.set(Some(0));
                                                        }),
                                                );
                                            }
                                            ToolbarSlot::Item(_) => {
                                                controls = controls
                                                    .child(
                                                        Button::new("tb-act-add-div")
                                                            .xsmall()
                                                            .outline()
                                                            .icon(LucideIcon::Plus)
                                                            .label(
                                                                t!("settings.toolbar.add_divider")
                                                                    .to_string(),
                                                            )
                                                            .disabled(!can_add_divider)
                                                            .on_click(move |_, _, cx| {
                                                                let mut inserted = None;
                                                                AppSettings::update(cx, |config| {
                                                                    inserted = config
                                                                        .capture
                                                                        .toolbar
                                                                        .insert_divider_after(ix);
                                                                });
                                                                if let Some(new_ix) = inserted {
                                                                    log::debug!(
                                                                        "settings: insert toolbar divider at {new_ix}"
                                                                    );
                                                                    div_sel.set(Some(new_ix));
                                                                }
                                                            }),
                                                    )
                                                    .child(
                                                        Button::new("tb-act-hide")
                                                            .xsmall()
                                                            .outline()
                                                            .icon(LucideIcon::EyeOff)
                                                            .label(
                                                                t!("settings.toolbar.hide")
                                                                    .to_string(),
                                                            )
                                                            .disabled(!can_hide)
                                                            .on_click(move |_, _, cx| {
                                                                log::debug!(
                                                                    "settings: hide toolbar slot {ix}"
                                                                );
                                                                AppSettings::update(cx, |config| {
                                                                    config
                                                                        .capture
                                                                        .toolbar
                                                                        .hide_item_at(ix);
                                                                    config
                                                                        .capture
                                                                        .toolbar
                                                                        .sync_annotation_toolbar(
                                                                            &mut config.annotations,
                                                                        );
                                                                });
                                                                hide_sel.set(Some(
                                                                    ix.saturating_sub(1),
                                                                ));
                                                            }),
                                                    );
                                            }
                                        }
                                        row = row
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(theme.foreground)
                                                    .child(slot_name),
                                            )
                                            .child(controls);
                                    } else {
                                        row = row.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(
                                                    t!("settings.toolbar.select_hint").to_string(),
                                                ),
                                        );
                                    }
                                    row
                                };

                                // 3. Compact wrapped chip pool for hidden / More items.
                                let pool_title = if toolbar.show_more {
                                    t!("settings.toolbar.in_more_pool").to_string()
                                } else {
                                    t!("settings.toolbar.hidden_pool").to_string()
                                };
                                let mut pool_chips = h_flex().w_full().flex_wrap().gap_1();
                                if toolbar.hidden.is_empty() {
                                    pool_chips = pool_chips.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(t!("settings.toolbar.empty_pool").to_string()),
                                    );
                                } else {
                                    for &item in &toolbar.hidden {
                                        let label =
                                            crate::capture_toolbar::toolbar_item_label(item, None);
                                        let icon = crate::capture_toolbar::toolbar_item_icon(item);
                                        let restore_sel = selected_slot.clone();
                                        pool_chips = pool_chips.child(
                                            Button::new(SharedString::from(format!(
                                                "tb-restore-{}",
                                                item.as_str()
                                            )))
                                            .xsmall()
                                            .outline()
                                            .icon(icon)
                                            .label(label)
                                            .on_click(move |_, _, cx| {
                                                log::debug!(
                                                    "settings: restore toolbar item {}",
                                                    item.as_str()
                                                );
                                                let mut restored = None;
                                                AppSettings::update(cx, |config| {
                                                    restored =
                                                        config.capture.toolbar.show_item(item);
                                                    config
                                                        .capture
                                                        .toolbar
                                                        .sync_annotation_toolbar(
                                                            &mut config.annotations,
                                                        );
                                                });
                                                if let Some(ix) = restored {
                                                    restore_sel.set(Some(ix));
                                                }
                                            }),
                                        );
                                    }
                                }

                                let pool_box = v_flex()
                                    .w_full()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(pool_title),
                                    )
                                    .child(pool_chips);

                                v_flex()
                                    .w_full()
                                    .gap_2()
                                    .child(preview_box)
                                    .child(action_strip)
                                    .child(pool_box)
                            })
                            .on_reset(
                                |cx: &App| !AppSettings::get(cx).capture.toolbar.is_default(),
                                move |_, cx: &mut App| {
                                    log::info!("settings: reset screenshot toolbar layout");
                                    AppSettings::update(cx, |config| {
                                        config.capture.toolbar.reset();
                                        config
                                            .capture
                                            .toolbar
                                            .sync_annotation_toolbar(&mut config.annotations);
                                    });
                                    reset_selected.set(Some(0));
                                },
                            ),
                        )
                        .description(t!("settings.toolbar.desc").to_string())
                        .layout(Axis::Vertical),
                    ])
            })
    }

}

fn choose_save_dir(cx: &mut App) {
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
            cx.update(|cx| AppSettings::update(cx, |config| config.capture.save_dir = Some(dir)));
        }
    })
    .detach();
}

