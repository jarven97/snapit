//! Drag-and-drop payload, ghost view, and layout mutation rules for the toolbar editor.

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::{
    App, Context, ParentElement as _, Render, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use snapit_store::{ToolbarConfig, ToolbarItem, ToolbarSlot};

use crate::capture_toolbar;
use crate::host::SnapItUiHost;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolbarDragPayload {
    ToolbarSlot { slot_ix: usize, slot: ToolbarSlot },
    HiddenItem(ToolbarItem),
    HiddenMore,
    NewDivider,
}

pub(super) struct ToolbarDragGhost {
    pub(super) payload: ToolbarDragPayload,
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

pub(super) fn drop_on_top(
    host: &dyn SnapItUiHost,
    payload: ToolbarDragPayload,
    target_ix: usize,
    is_trailing: bool,
    cx: &mut App,
) {
    host.update(cx, move |config| {
        if apply_drop_on_top(&mut config.capture.toolbar, payload, target_ix, is_trailing) {
            config
                .capture
                .toolbar
                .sync_annotation_toolbar(&mut config.annotations);
            log::debug!("settings: updated toolbar layout via top drop");
        }
    });
}

pub(super) fn drop_on_pool(
    host: &dyn SnapItUiHost,
    payload: ToolbarDragPayload,
    pool_pos: Option<usize>,
    cx: &mut App,
) {
    host.update(cx, move |config| {
        if apply_drop_on_pool(&mut config.capture.toolbar, payload, pool_pos) {
            config
                .capture
                .toolbar
                .sync_annotation_toolbar(&mut config.annotations);
            log::debug!("settings: updated toolbar layout via pool drop");
        }
    });
}

pub(super) fn pool_accepts_drop(payload: &ToolbarDragPayload, visible_count: usize) -> bool {
    match payload {
        ToolbarDragPayload::ToolbarSlot { slot: ToolbarSlot::Item(_), .. } => visible_count > 1,
        ToolbarDragPayload::ToolbarSlot { .. } => true,
        _ => false,
    }
}

pub(super) fn reset_toolbar(host: &dyn SnapItUiHost, cx: &mut App) {
    log::info!("settings: reset screenshot toolbar layout");
    host.update(cx, |config| {
        config.capture.toolbar.reset();
        config.capture.toolbar.sync_annotation_toolbar(&mut config.annotations);
    });
}

