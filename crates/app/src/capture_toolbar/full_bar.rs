//! Full customizable screenshot toolbar shared by `OverlayView` and `SettingsView`.

use std::rc::Rc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    popover::Popover,
    toolbar::Toolbar,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px,
};
use snapit_store::{ToolbarConfig, ToolbarItem, ToolbarSlot};

use crate::annotate::Tool;

use super::{toolbar_button, toolbar_divider, toolbar_item_icon, toolbar_item_label};

pub type WrapSlotFn = Rc<dyn Fn(usize, ToolbarSlot, usize, AnyElement) -> AnyElement>;
pub type WrapMoreTriggerFn = Rc<dyn Fn(usize, AnyElement) -> AnyElement>;
pub type ItemClickFn = Rc<dyn Fn(ToolbarItem, &ClickEvent, &mut Window, &mut App)>;
pub type MoreOpenChangeFn = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// Optional drag-and-drop / slot-wrapping hooks used by the Settings toolbar editor.
pub struct CaptureToolbarSlotHooks {
    pub wrap_slot: WrapSlotFn,
    pub wrap_more_trigger: WrapMoreTriggerFn,
    pub trailing_drop_zone: Option<AnyElement>,
}

/// Configuration for rendering the customizable screenshot capture toolbar.
pub struct CaptureToolbarOptions<'a> {
    pub toolbar_id: &'static str,
    pub id_prefix: &'static str,
    pub config: &'a ToolbarConfig,
    pub current_tool: Option<Tool>,
    pub multi_count: Option<usize>,
    pub can_undo: bool,
    pub capture_actions_disabled: bool,
    pub include_scroll_only: bool,
    pub anim_format_label: Option<&'a str>,
    pub allow_wrap: bool,
    pub show_empty_more: bool,
    pub more_open: Option<(bool, MoreOpenChangeFn)>,
    pub on_item_click: ItemClickFn,
    pub slot_hooks: Option<CaptureToolbarSlotHooks>,
}

#[derive(IntoElement)]
struct WrappedTrigger<T: Selectable + IntoElement + 'static> {
    inner: T,
    wrap: Box<dyn FnOnce(AnyElement) -> AnyElement>,
}

impl<T: Selectable + IntoElement + 'static> Selectable for WrappedTrigger<T> {
    fn selected(mut self, selected: bool) -> Self {
        self.inner = self.inner.selected(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.inner.is_selected()
    }

    fn open(mut self, open: bool) -> Self {
        self.inner = self.inner.open(open);
        self
    }

    fn is_open(&self) -> bool {
        self.inner.is_open()
    }
}

impl<T: Selectable + IntoElement + 'static> RenderOnce for WrappedTrigger<T> {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        (self.wrap)(self.inner.into_any_element())
    }
}

fn capture_toolbar_item_button(
    id: ElementId,
    item: ToolbarItem,
    label: String,
    selected: bool,
    disabled: bool,
) -> Button {
    if item == ToolbarItem::Copy {
        Button::new(id)
            .small()
            .compact()
            .primary()
            .icon(toolbar_item_icon(item))
            .tooltip(label.clone())
            .accessibility_label(label)
            .disabled(disabled)
    } else {
        toolbar_button(id, toolbar_item_icon(item), label, selected, disabled).compact()
    }
}

/// Renders the customizable screenshot toolbar shared by `OverlayView` and
/// `SettingsView` so button sizing, spacing, and selected/primary styling stay identical.
pub fn render_capture_toolbar(options: CaptureToolbarOptions<'_>, theme: &Theme) -> Toolbar {
    let multi = options.multi_count.is_some();
    let overflow_items: Vec<ToolbarItem> = options
        .config
        .hidden
        .iter()
        .copied()
        .filter(|item| {
            (!multi || !item.is_annotation_related())
                && (options.include_scroll_only || !item.is_scroll_only())
        })
        .collect();

    let mut toolbar = Toolbar::new(options.toolbar_id);
    if options.allow_wrap {
        toolbar = toolbar.flex_wrap().max_w_full();
    }
    if let Some(count) = options.multi_count {
        toolbar = toolbar
            .content(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t!("overlay.multi_selected", count = count).to_string()),
            )
            .content(toolbar_divider(theme));
    }

    let mut has_rendered_item = false;
    let mut pending_divider: Option<usize> = None;
    let mut divider_ordinal = 0usize;
    let flush_divider = |toolbar: Toolbar,
                         pending: &mut Option<usize>,
                         ordinal: &mut usize|
     -> Toolbar {
        if let Some(div_ix) = pending.take() {
            let cur_ordinal = *ordinal;
            *ordinal += 1;
            let el = toolbar_divider(theme).into_any_element();
            let el = if let Some(hooks) = &options.slot_hooks {
                (hooks.wrap_slot)(div_ix, ToolbarSlot::Divider, cur_ordinal, el)
            } else {
                el
            };
            toolbar.content(el)
        } else {
            toolbar
        }
    };

    for (slot_ix, &slot) in options.config.slots.iter().enumerate() {
        match slot {
            ToolbarSlot::Divider => {
                if has_rendered_item {
                    pending_divider = Some(slot_ix);
                }
            }
            ToolbarSlot::More => {
                if !options.config.show_more
                    || (!options.show_empty_more && overflow_items.is_empty())
                {
                    continue;
                }
                toolbar = flush_divider(toolbar, &mut pending_divider, &mut divider_ordinal);
                let is_more_open = options.more_open.as_ref().is_some_and(|(open, _)| *open);
                let overflow_active = !multi
                    && options.current_tool.is_some_and(|cur| {
                        overflow_items.iter().any(|item| {
                            item.as_annotation_tool()
                                .is_some_and(|k| Tool::from_key(k) == cur)
                        })
                    });
                let mut trigger_btn = toolbar_button(
                    SharedString::from(format!("{}-more-tools-btn", options.id_prefix)),
                    LucideIcon::Ellipsis,
                    t!("overlay.tool.more").to_string(),
                    overflow_active,
                    false,
                )
                .compact();
                if overflow_items.is_empty() && !overflow_active && !is_more_open {
                    trigger_btn = trigger_btn.opacity(0.55);
                }

                let mut popover = Popover::new(SharedString::from(format!(
                    "{}-more-tools",
                    options.id_prefix
                )))
                .p_1();
                if let Some((open, on_open_change)) = &options.more_open {
                    let on_open_change = on_open_change.clone();
                    popover = popover
                        .open(*open)
                        .on_open_change(move |next, window, cx| on_open_change(next, window, cx));
                }
                popover = if let Some(hooks) = &options.slot_hooks {
                    let wrap_trigger = hooks.wrap_more_trigger.clone();
                    popover.trigger(WrappedTrigger {
                        inner: trigger_btn,
                        wrap: Box::new(move |el| wrap_trigger(slot_ix, el)),
                    })
                } else {
                    popover.trigger(trigger_btn)
                };

                let more_items = overflow_items.clone();
                let more_click = options.on_item_click.clone();
                let more_prefix = options.id_prefix;
                let more_anim_label = options.anim_format_label.map(str::to_string);
                let more_current = options.current_tool;
                let more_can_undo = options.can_undo;
                let more_capture_disabled = options.capture_actions_disabled;
                popover = popover.content(move |_, _, cx| {
                    let popover_entity = cx.entity().clone();
                    let mut list = v_flex()
                        .gap_0p5()
                        .min_w(px(144.))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                    if more_items.is_empty() {
                        list = list.child(
                            div()
                                .px_2()
                                .py_1p5()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t!("settings.toolbar.more_empty").to_string()),
                        );
                    } else {
                        for &item in &more_items {
                            let disabled = match item {
                                ToolbarItem::Undo | ToolbarItem::Clear => !more_can_undo,
                                ToolbarItem::Scroll
                                | ToolbarItem::RecordAnimation
                                | ToolbarItem::RecordVideo => more_capture_disabled,
                                _ => false,
                            };
                            let selected = !multi
                                && more_current.is_some_and(|cur| {
                                    item.as_annotation_tool()
                                        .is_some_and(|k| Tool::from_key(k) == cur)
                                });
                            let label = toolbar_item_label(item, more_anim_label.as_deref());
                            let on_click = more_click.clone();
                            let popover_entity = popover_entity.clone();
                            list = list.child(
                                Button::new(SharedString::from(format!(
                                    "{more_prefix}-more-{}",
                                    item.as_str()
                                )))
                                .small()
                                .ghost()
                                .w_full()
                                .justify_start()
                                .icon(toolbar_item_icon(item))
                                .label(label)
                                .selected(selected)
                                .disabled(disabled)
                                .on_click(move |event, window, cx| {
                                    on_click(item, event, window, cx);
                                    popover_entity
                                        .update(cx, |state, cx| state.dismiss(window, cx));
                                }),
                            );
                        }
                    }
                    list
                });

                let el = popover.into_any_element();
                let el = if let Some(hooks) = &options.slot_hooks {
                    (hooks.wrap_slot)(slot_ix, ToolbarSlot::More, 0, el)
                } else {
                    el
                };
                toolbar = toolbar.content(el);
                has_rendered_item = true;
            }
            ToolbarSlot::Item(item) => {
                if (multi && item.is_annotation_related())
                    || (!options.include_scroll_only && item.is_scroll_only())
                {
                    continue;
                }
                toolbar = flush_divider(toolbar, &mut pending_divider, &mut divider_ordinal);
                let disabled = match item {
                    ToolbarItem::Undo | ToolbarItem::Clear => !options.can_undo,
                    ToolbarItem::Scroll
                    | ToolbarItem::RecordAnimation
                    | ToolbarItem::RecordVideo => options.capture_actions_disabled,
                    _ => false,
                };
                let selected = !multi
                    && options.current_tool.is_some_and(|cur| {
                        item.as_annotation_tool()
                            .is_some_and(|k| Tool::from_key(k) == cur)
                    });
                let label = toolbar_item_label(item, options.anim_format_label);
                let on_click = options.on_item_click.clone();
                let btn = capture_toolbar_item_button(
                    SharedString::from(format!("{}-{}", options.id_prefix, item.as_str())).into(),
                    item,
                    label,
                    selected,
                    disabled,
                )
                .on_click(move |event, window, cx| on_click(item, event, window, cx));
                let wrapped = div()
                    .flex()
                    .items_center()
                    .h_6()
                    .child(btn)
                    .into_any_element();
                let el = if let Some(hooks) = &options.slot_hooks {
                    (hooks.wrap_slot)(slot_ix, ToolbarSlot::Item(item), 0, wrapped)
                } else {
                    wrapped
                };
                toolbar = toolbar.content(el);
                has_rendered_item = true;
            }
        }
    }

    if let Some(hooks) = options.slot_hooks
        && let Some(trailing) = hooks.trailing_drop_zone
    {
        toolbar = toolbar.content(trailing);
    }

    toolbar
}
