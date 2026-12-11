//! Two-block drag-and-drop toolbar editor and live annotation style preview.

use std::rc::Rc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::Button,
    h_flex,
    setting::{SettingField, SettingGroup, SettingItem},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, Context, Entity, IntoElement as _, MouseButton,
    ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _,
    prelude::{InteractiveElement as _, StatefulInteractiveElement as _},
    px,
};
use snapit_store::{ToolbarConfig, ToolbarItem, ToolbarSlot};

use crate::{annotate::Tool, capture_toolbar, controller, settings::AppSettings};

use super::SettingsView;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolbarDragPayload {
    ToolbarSlot { slot_ix: usize, slot: ToolbarSlot },
    HiddenItem(ToolbarItem),
    HiddenMore,
    NewDivider,
}

struct ToolbarDragGhost {
    payload: ToolbarDragPayload,
}

impl Render for ToolbarDragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let theme = cx.theme();
        let (icon, label): (Option<Icon>, String) = match self.payload {
            ToolbarDragPayload::ToolbarSlot {
                slot: ToolbarSlot::Item(item),
                ..
            }
            | ToolbarDragPayload::HiddenItem(item) => (
                Some(capture_toolbar::toolbar_item_icon(item)),
                capture_toolbar::toolbar_item_label(item, None),
            ),
            ToolbarDragPayload::ToolbarSlot {
                slot: ToolbarSlot::More,
                ..
            }
            | ToolbarDragPayload::HiddenMore => (
                Some(Icon::new(LucideIcon::Ellipsis)),
                t!("settings.toolbar.more_button").to_string(),
            ),
            ToolbarDragPayload::ToolbarSlot {
                slot: ToolbarSlot::Divider,
                ..
            }
            | ToolbarDragPayload::NewDivider => (None, t!("settings.toolbar.divider").to_string()),
        };

        h_flex()
            .px_2()
            .py_1()
            .gap_1p5()
            .items_center()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.drag_border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_md()
            .text_xs()
            .map(|this| {
                if let Some(icon) = icon {
                    this.child(icon.small())
                } else {
                    this.child(
                        div()
                            .w(px(1.))
                            .h(px(12.))
                            .bg(theme.foreground.opacity(0.65)),
                    )
                }
            })
            .child(label)
    }
}

pub(super) fn apply_drop_on_top(
    toolbar: &mut ToolbarConfig,
    payload: ToolbarDragPayload,
    target_ix: usize,
    is_trailing: bool,
) -> bool {
    match payload {
        ToolbarDragPayload::ToolbarSlot { slot_ix, slot } => {
            if is_trailing {
                if matches!(slot, ToolbarSlot::Divider) {
                    false
                } else {
                    toolbar.move_slot_to(slot_ix, toolbar.slots.len())
                }
            } else if slot_ix == target_ix {
                false
            } else {
                let insert_before = if slot_ix < target_ix {
                    target_ix + 1
                } else {
                    target_ix
                };
                toolbar.move_slot_to(slot_ix, insert_before)
            }
        }
        ToolbarDragPayload::HiddenItem(item) => {
            let insert_before = if is_trailing {
                toolbar.slots.len()
            } else {
                target_ix
            };
            toolbar.show_item_at(item, insert_before)
        }
        ToolbarDragPayload::HiddenMore => {
            let insert_before = if is_trailing {
                toolbar.slots.len()
            } else {
                target_ix
            };
            toolbar.show_more_at(insert_before)
        }
        ToolbarDragPayload::NewDivider => {
            if is_trailing {
                false
            } else {
                toolbar.insert_divider_at(target_ix)
            }
        }
    }
}

pub(super) fn apply_drop_on_pool(
    toolbar: &mut ToolbarConfig,
    payload: ToolbarDragPayload,
    pool_pos: Option<usize>,
) -> bool {
    match payload {
        ToolbarDragPayload::ToolbarSlot {
            slot_ix,
            slot: ToolbarSlot::Item(_),
        } => toolbar.hide_item_at_pool_pos(slot_ix, pool_pos),
        ToolbarDragPayload::ToolbarSlot {
            slot_ix,
            slot: ToolbarSlot::Divider,
        } => toolbar.remove_divider_at(slot_ix),
        ToolbarDragPayload::ToolbarSlot {
            slot: ToolbarSlot::More,
            ..
        } => {
            if toolbar.show_more {
                toolbar.set_show_more(false);
                true
            } else {
                false
            }
        }
        ToolbarDragPayload::HiddenItem(item) => {
            let Some(target_pos) = pool_pos else {
                return false;
            };
            let Some(from) = toolbar.hidden.iter().position(|candidate| *candidate == item) else {
                return false;
            };
            if from == target_pos {
                return false;
            }
            let insert_before = if from < target_pos {
                target_pos + 1
            } else {
                target_pos
            };
            toolbar.move_hidden_item(item, insert_before)
        }
        ToolbarDragPayload::HiddenMore | ToolbarDragPayload::NewDivider => false,
    }
}

fn drop_on_top(payload: ToolbarDragPayload, target_ix: usize, is_trailing: bool, cx: &mut App) {
    AppSettings::update(cx, |config| {
        if apply_drop_on_top(&mut config.capture.toolbar, payload, target_ix, is_trailing) {
            config
                .capture
                .toolbar
                .sync_annotation_toolbar(&mut config.annotations);
            log::debug!("settings: updated toolbar layout via top drop");
        }
    });
}

fn drop_on_pool(payload: ToolbarDragPayload, pool_pos: Option<usize>, cx: &mut App) {
    AppSettings::update(cx, |config| {
        if apply_drop_on_pool(&mut config.capture.toolbar, payload, pool_pos) {
            config
                .capture
                .toolbar
                .sync_annotation_toolbar(&mut config.annotations);
            log::debug!("settings: updated toolbar layout via pool drop");
        }
    });
}

fn pool_accepts_drop(payload: &ToolbarDragPayload, visible_count: usize) -> bool {
    match payload {
        ToolbarDragPayload::ToolbarSlot { slot: ToolbarSlot::Item(_), .. } => visible_count > 1,
        ToolbarDragPayload::ToolbarSlot { .. } => true,
        _ => false,
    }
}

fn reset_toolbar(cx: &mut App) {
    log::info!("settings: reset screenshot toolbar layout");
    AppSettings::update(cx, |config| {
        config.capture.toolbar.reset();
        config.capture.toolbar.sync_annotation_toolbar(&mut config.annotations);
    });
}

impl SettingsView {
    pub(super) fn toolbar_group(&self, view: &Entity<SettingsView>) -> SettingGroup {
        let toolbar_view = view.clone();
        SettingGroup::new()
            .title(t!("settings.group.toolbar").to_string())
            .items([
                SettingItem::new(
                    t!("settings.toolbar.title").to_string(),
                    SettingField::render(move |_, _, cx| {
                        let theme = cx.theme().clone();
                        let config = AppSettings::get(cx);
                        let toolbar = config.capture.toolbar.clone();
                        let is_default = toolbar.is_default();
                        let annotations = config.annotations.clone();
                        let slots_len = toolbar.slots.len();
                        let visible_count = toolbar.visible_item_count();
                        let anim_format = controller::last_animation_format(cx);
                        let anim_label = controller::format_label(anim_format);

                        let (
                            current_tool,
                            style_open,
                            more_open,
                            color_picker,
                            size_slider,
                            preview_size,
                        ) = {
                            let state = toolbar_view.read(cx);
                            let tool = state.preview_tool;
                            let ix = tool.style_index();
                            (
                                tool,
                                state.preview_style_open,
                                state.preview_more_open,
                                state.preview_color_picker.clone(),
                                state.preview_size_sliders[ix].clone(),
                                state.preview_size_shown[ix],
                            )
                        };

                        // Block 1 (top): active live toolbar + live annotation style bar.
                        let more_open_view = toolbar_view.clone();
                        let more_open_cb: capture_toolbar::MoreOpenChangeFn =
                            Rc::new(move |next, _, cx| {
                                let next = *next;
                                more_open_view.update(cx, |this, cx| {
                                    if this.preview_more_open != next {
                                        this.preview_more_open = next;
                                        cx.notify();
                                    }
                                });
                            });
                        let more_open_state = (more_open, more_open_cb);

                        let click_view = toolbar_view.clone();
                        let on_item_click: capture_toolbar::ItemClickFn =
                            Rc::new(move |item, _, _, cx| {
                                if cx.has_active_drag() {
                                    return;
                                }
                                if let Some(key) = item.as_annotation_tool() {
                                    let tool = Tool::from_key(key);
                                    click_view.update(cx, |this, cx| {
                                        this.select_preview_tool(tool, cx)
                                    });
                                }
                            });

                        let more_drag_view = toolbar_view.clone();
                        let wrap_more_trigger: capture_toolbar::WrapMoreTriggerFn =
                            Rc::new(move |slot_ix, trigger_el| {
                                let more_drag_view = more_drag_view.clone();
                                div()
                                    .id("tb-drag-more")
                                    .cursor_grab()
                                    .on_drag(
                                        ToolbarDragPayload::ToolbarSlot {
                                            slot_ix,
                                            slot: ToolbarSlot::More,
                                        },
                                        move |payload, _, _, cx| {
                                            more_drag_view.update(cx, |this, cx| {
                                                if this.preview_more_open {
                                                    this.preview_more_open = false;
                                                    cx.notify();
                                                }
                                            });
                                            cx.new(|_| ToolbarDragGhost { payload: *payload })
                                        },
                                    )
                                    .child(trigger_el)
                                    .into_any_element()
                            });

                        let divider_tip = t!("settings.toolbar.divider_drag_hint").to_string();
                        let accent_hover = theme.accent.opacity(0.6);
                        let wrap_slot: capture_toolbar::WrapSlotFn =
                            Rc::new(move |slot_ix, slot, divider_ordinal, el| {
                                let id: SharedString = match slot {
                                    ToolbarSlot::Item(item) => {
                                        format!("tb-slot-item-{}", item.as_str()).into()
                                    }
                                    ToolbarSlot::More => "tb-slot-more".into(),
                                    ToolbarSlot::Divider => {
                                        format!("tb-slot-div-{divider_ordinal}").into()
                                    }
                                };
                                let mut wrapper = div().id(id);
                                match slot {
                                    ToolbarSlot::Item(_) => {
                                        wrapper = wrapper.cursor_grab().on_drag(
                                            ToolbarDragPayload::ToolbarSlot { slot_ix, slot },
                                            |payload, _, _, cx| {
                                                cx.new(|_| ToolbarDragGhost { payload: *payload })
                                            },
                                        );
                                    }
                                    ToolbarSlot::Divider => {
                                        let tip = divider_tip.clone();
                                        wrapper = wrapper
                                            .px_1()
                                            .h_6()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded_sm()
                                            .cursor_grab()
                                            .hover(move |s| s.bg(accent_hover))
                                            .tooltip(move |window, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    tip.clone(),
                                                )
                                                .build(window, cx)
                                            })
                                            .on_drag(
                                                ToolbarDragPayload::ToolbarSlot { slot_ix, slot },
                                                |payload, _, _, cx| {
                                                    cx.new(|_| ToolbarDragGhost {
                                                        payload: *payload,
                                                    })
                                                },
                                            );
                                    }
                                    ToolbarSlot::More => {}
                                }
                                wrapper
                                    .child(el)
                                    .drag_over::<ToolbarDragPayload>(
                                        move |style, payload, _, cx| match payload {
                                            ToolbarDragPayload::ToolbarSlot {
                                                slot_ix: from,
                                                ..
                                            } => {
                                                if *from == slot_ix {
                                                    style
                                                } else if *from > slot_ix {
                                                    style
                                                        .border_l_2()
                                                        .border_color(cx.theme().drag_border)
                                                } else {
                                                    style
                                                        .border_r_2()
                                                        .border_color(cx.theme().drag_border)
                                                }
                                            }
                                            ToolbarDragPayload::HiddenItem(_)
                                            | ToolbarDragPayload::HiddenMore
                                            | ToolbarDragPayload::NewDivider => style
                                                .border_l_2()
                                                .border_color(cx.theme().drag_border),
                                        },
                                    )
                                    .on_drop::<ToolbarDragPayload>(move |payload, _, cx| {
                                        drop_on_top(*payload, slot_ix, false, cx);
                                    })
                                    .into_any_element()
                            });

                        let trailing_drop_zone: AnyElement = div()
                            .id("tb-slot-end")
                            .w_2()
                            .h_6()
                            .flex_none()
                            .drag_over::<ToolbarDragPayload>(|style, payload, _, cx| {
                                if matches!(payload, ToolbarDragPayload::NewDivider) {
                                    style
                                } else {
                                    style.border_l_2().border_color(cx.theme().drag_border)
                                }
                            })
                            .on_drop::<ToolbarDragPayload>(move |payload, _, cx| {
                                drop_on_top(*payload, slots_len, true, cx);
                            })
                            .into_any_element();

                        let live_toolbar = capture_toolbar::render_capture_toolbar(
                            capture_toolbar::CaptureToolbarOptions {
                                toolbar_id: "settings-toolbar-preview",
                                id_prefix: "tb-prev",
                                config: &toolbar,
                                current_tool: Some(current_tool),
                                multi_count: None,
                                can_undo: true,
                                capture_actions_disabled: false,
                                include_scroll_only: true,
                                anim_format_label: Some(anim_label.as_str()),
                                allow_wrap: false,
                                show_empty_more: true,
                                more_open: Some(more_open_state),
                                on_item_click,
                                slot_hooks: Some(capture_toolbar::CaptureToolbarSlotHooks {
                                    wrap_slot,
                                    wrap_more_trigger,
                                    trailing_drop_zone: Some(trailing_drop_zone),
                                }),
                            },
                            &theme,
                        );

                        let top_block = v_flex()
                            .id("tb-top-drop-zone")
                            .w_full()
                            .gap_2()
                            .p_3()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary.opacity(0.35))
                            .drag_over::<ToolbarDragPayload>(|style, payload, _, cx| {
                                if matches!(
                                    payload,
                                    ToolbarDragPayload::HiddenItem(_)
                                        | ToolbarDragPayload::HiddenMore
                                ) {
                                    style
                                        .border_color(cx.theme().drag_border)
                                        .bg(cx.theme().tokens.drop_target)
                                } else {
                                    style
                                }
                            })
                            .on_mouse_down(MouseButton::Left, {
                                let view = toolbar_view.clone();
                                move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        if this.preview_style_open {
                                            this.preview_style_open = false;
                                            cx.notify();
                                        }
                                    });
                                }
                            })
                            .on_drop::<ToolbarDragPayload>(move |payload, _, cx| {
                                drop_on_top(*payload, slots_len, true, cx);
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(t!("settings.toolbar.active_title").to_string()),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(t!("settings.toolbar.active_hint").to_string()),
                                            )
                                            .child(
                                                Button::new("tb-reset")
                                                    .xsmall()
                                                    .outline()
                                                    .icon(LucideIcon::RotateCcw)
                                                    .label(t!("settings.toolbar.reset").to_string())
                                                    .disabled(is_default)
                                                    .on_click(|_, _, cx| reset_toolbar(cx)),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_start()
                                    .child(capture_toolbar::toolbar_card(&theme).child(live_toolbar))
                                    .when(style_open, |this| {
                                        let style_card = capture_toolbar::toolbar_card(&theme)
                                            .h(px(capture_toolbar::STYLE_BAR_HEIGHT))
                                            .occlude()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                            .child(capture_toolbar::render_annotation_style_bar(
                                                "tb-prev-style",
                                                current_tool,
                                                preview_size,
                                                &color_picker,
                                                &size_slider,
                                                Some(capture_toolbar::ArrowStyleControls {
                                                    current_rect_style: annotations.rect_style,
                                                    on_select_rect_style: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.rect_style = s)),
                                                    current: annotations.arrow_style,
                                                    on_select: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.arrow_style = s)),
                                                    current_line_style: annotations.line_style,
                                                    on_select_line_style: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.line_style = s)),
                                                    current_pen_style: annotations.pen_style,
                                                    on_select_pen_style: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.pen_style = s)),
                                                    current_mosaic_style: annotations.mosaic_style,
                                                    on_select_mosaic_style: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.mosaic_style = s)),
                                                    current_text_style: annotations.text_style,
                                                    on_select_text_style: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.text_style = s)),
                                                    current_text_font: annotations.text_font,
                                                    on_select_text_font: Box::new(|f, _, _, cx| AppSettings::update(cx, |c| c.annotations.text_font = f)),
                                                    current_step_style: annotations.step_style,
                                                    on_select_step_style: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.step_style = s)),
                                                    on_reset_step: None,
                                                    current_spotlight_style: annotations.spotlight_style,
                                                    on_select_spotlight_style: Box::new(|s, _, _, cx| AppSettings::update(cx, |c| c.annotations.spotlight_style = s)),
                                                    current_path: annotations.arrow_path,
                                                    on_select_path: Box::new(|p, _, _, cx| AppSettings::update(cx, |c| c.annotations.arrow_path = p)),
                                                }),
                                                None,
                                                &theme,
                                            ));
                                        this.child(
                                            gpui_kit::deferred(
                                                div().absolute().top_full().left_0().pt_1p5().child(style_card),
                                            )
                                            .with_priority(1),
                                        )
                                    }),
                            );

                        // Block 2 (bottom): hidden / More pool + draggable More & Divider palette.
                        let pool_title = if toolbar.show_more {
                            t!("settings.toolbar.pool_more_title").to_string()
                        } else {
                            t!("settings.toolbar.pool_hidden_title").to_string()
                        };
                        let hidden_items = toolbar.hidden.clone();
                        let mut pool_chips = h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .min_h(px(28.));

                        for (pool_ix, &item) in hidden_items.iter().enumerate() {
                            let label = capture_toolbar::toolbar_item_label(item, None);
                            let icon = capture_toolbar::toolbar_item_icon(item);
                            let hidden_snapshot = hidden_items.clone();
                            pool_chips = pool_chips.child(
                                div()
                                    .id(SharedString::from(format!("tb-pool-{}", item.as_str())))
                                    .cursor_grab()
                                    .on_drag(
                                        ToolbarDragPayload::HiddenItem(item),
                                        |payload, _, _, cx| {
                                            cx.new(|_| ToolbarDragGhost { payload: *payload })
                                        },
                                    )
                                    .drag_over::<ToolbarDragPayload>(
                                        move |style, payload, _, cx| match payload {
                                            ToolbarDragPayload::HiddenItem(dragged) => {
                                                if *dragged == item {
                                                    style
                                                } else if hidden_snapshot
                                                    .iter()
                                                    .position(|c| c == dragged)
                                                    .is_some_and(|from| from > pool_ix)
                                                {
                                                    style
                                                        .border_l_2()
                                                        .border_color(cx.theme().drag_border)
                                                } else {
                                                    style
                                                        .border_r_2()
                                                        .border_color(cx.theme().drag_border)
                                                }
                                            }
                                            ToolbarDragPayload::ToolbarSlot {
                                                slot: ToolbarSlot::Item(_),
                                                ..
                                            } if visible_count > 1 => style
                                                .border_l_2()
                                                .border_color(cx.theme().drag_border),
                                            _ => style,
                                        },
                                    )
                                    .on_drop::<ToolbarDragPayload>(move |payload, _, cx| {
                                        match payload {
                                            ToolbarDragPayload::HiddenItem(_)
                                            | ToolbarDragPayload::ToolbarSlot {
                                                slot: ToolbarSlot::Item(_),
                                                ..
                                            } => drop_on_pool(*payload, Some(pool_ix), cx),
                                            _ => drop_on_pool(*payload, None, cx),
                                        }
                                    })
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "tb-pool-btn-{}",
                                            item.as_str()
                                        )))
                                        .small()
                                        .outline()
                                        .icon(icon)
                                        .label(label)
                                        .on_click(move |_, _, cx| {
                                            if cx.has_active_drag() {
                                                return;
                                            }
                                            drop_on_top(
                                                ToolbarDragPayload::HiddenItem(item),
                                                slots_len,
                                                true,
                                                cx,
                                            );
                                        }),
                                    ),
                            );
                        }

                        if !toolbar.show_more {
                            pool_chips = pool_chips.child(
                                div()
                                    .id("tb-pool-more")
                                    .cursor_grab()
                                    .on_drag(
                                        ToolbarDragPayload::HiddenMore,
                                        |payload, _, _, cx| {
                                            cx.new(|_| ToolbarDragGhost { payload: *payload })
                                        },
                                    )
                                    .child(
                                        Button::new("tb-pool-more-btn")
                                            .small()
                                            .outline()
                                            .icon(LucideIcon::Ellipsis)
                                            .label(t!("settings.toolbar.more_button").to_string())
                                            .on_click(move |_, _, cx| {
                                                if cx.has_active_drag() {
                                                    return;
                                                }
                                                drop_on_top(
                                                    ToolbarDragPayload::HiddenMore,
                                                    slots_len,
                                                    true,
                                                    cx,
                                                );
                                            }),
                                    ),
                            );
                        }

                        if !hidden_items.is_empty() || !toolbar.show_more {
                            pool_chips =
                                pool_chips.child(capture_toolbar::toolbar_divider(&theme));
                        }

                        let divider_hint = t!("settings.toolbar.divider_hint").to_string();
                        pool_chips = pool_chips.child(
                            div()
                                .id("tb-pool-divider")
                                .h_6()
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                                .text_xs()
                                .text_color(theme.foreground)
                                .cursor_grab()
                                .hover(|s| s.bg(theme.accent.opacity(0.6)))
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(divider_hint.clone())
                                        .build(window, cx)
                                })
                                .on_drag(ToolbarDragPayload::NewDivider, |payload, _, _, cx| {
                                    cx.new(|_| ToolbarDragGhost { payload: *payload })
                                })
                                .child(
                                    div()
                                        .w(px(1.))
                                        .h(px(12.))
                                        .bg(theme.foreground.opacity(0.65)),
                                )
                                .child(t!("settings.toolbar.divider").to_string()),
                        );

                        if hidden_items.is_empty() && toolbar.show_more {
                            pool_chips = pool_chips.child(
                                div()
                                    .pl_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("settings.toolbar.pool_drop_hint").to_string()),
                            );
                        }

                        let bottom_block = v_flex()
                            .id("tb-bottom-drop-zone")
                            .w_full()
                            .gap_2()
                            .p_3()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .can_drop(move |any, _, _| {
                                any.downcast_ref::<ToolbarDragPayload>()
                                    .is_some_and(|p| pool_accepts_drop(p, visible_count))
                            })
                            .drag_over::<ToolbarDragPayload>(move |style, payload, _, cx| {
                                if pool_accepts_drop(payload, visible_count) {
                                    style
                                        .border_color(cx.theme().drag_border)
                                        .bg(cx.theme().tokens.drop_target)
                                } else {
                                    style
                                }
                            })
                            .on_drop::<ToolbarDragPayload>(move |payload, _, cx| {
                                drop_on_pool(*payload, None, cx);
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(pool_title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(t!("settings.toolbar.pool_hint").to_string()),
                                    ),
                            )
                            .child(pool_chips);

                        v_flex().w_full().gap_2().child(top_block).child(bottom_block)
                    })
                    .on_reset(
                        |cx: &App| !AppSettings::get(cx).capture.toolbar.is_default(),
                        |_, cx: &mut App| reset_toolbar(cx),
                    ),
                )
                .description(t!("settings.toolbar.desc").to_string())
                .layout(Axis::Vertical),
            ])
    }
}
