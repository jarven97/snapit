//! Shared floating toolbar building blocks for capture, scrolling-capture
//! annotation, scroll control bar, and long-image editor.

mod full_bar;
mod style_bar;

pub use full_bar::{
    CaptureToolbarOptions, CaptureToolbarSlotHooks, ItemClickFn, MoreOpenChangeFn,
    WrapMoreTriggerFn, WrapSlotFn, render_capture_toolbar,
};
pub use style_bar::{ArrowStyleControls, DeleteHandler, render_annotation_style_bar};

use std::rc::Rc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    Disableable as _, Icon, IconName, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    popover::Popover,
    toolbar::Toolbar,
    v_flex,
};
use gpui_kit::{
    App, ClickEvent, Div, ElementId, Hsla, InteractiveElement as _, MouseButton,
    ParentElement as _, SharedString, Styled as _, Window, div, px,
};
use snapit_store::{AnnotationConfig, ToolbarItem};

use snapit_annotate::Tool;

struct ToolDescriptor {
    tool: Tool,
    slug: &'static str,
    icon: LucideIcon,
    label_key: &'static str,
}

const ANNOTATION_TOOLS: [ToolDescriptor; 9] = [
    ToolDescriptor {
        tool: Tool::Rect,
        slug: "rect",
        icon: LucideIcon::Square,
        label_key: "overlay.tool.rect",
    },
    ToolDescriptor {
        tool: Tool::Arrow,
        slug: "arrow",
        icon: LucideIcon::ArrowUpRight,
        label_key: "overlay.tool.arrow",
    },
    ToolDescriptor {
        tool: Tool::Line,
        slug: "line",
        icon: LucideIcon::Minus,
        label_key: "overlay.tool.line",
    },
    ToolDescriptor {
        tool: Tool::Pen,
        slug: "pen",
        icon: LucideIcon::Pencil,
        label_key: "overlay.tool.pen",
    },
    ToolDescriptor {
        tool: Tool::Mosaic,
        slug: "mosaic",
        icon: LucideIcon::Grid3x3,
        label_key: "overlay.tool.mosaic",
    },
    ToolDescriptor {
        tool: Tool::Text,
        slug: "text",
        icon: LucideIcon::Type,
        label_key: "overlay.tool.text",
    },
    ToolDescriptor {
        tool: Tool::Step,
        slug: "step",
        icon: LucideIcon::ListOrdered,
        label_key: "overlay.tool.step",
    },
    ToolDescriptor {
        tool: Tool::Spotlight,
        slug: "spotlight",
        icon: LucideIcon::Sun,
        label_key: "overlay.tool.spotlight",
    },
    ToolDescriptor {
        tool: Tool::Loupe,
        slug: "loupe",
        icon: LucideIcon::ZoomIn,
        label_key: "overlay.tool.loupe",
    },
];

/// Shared height of the inline annotation style bar card.
pub const STYLE_BAR_HEIGHT: f32 = 36.;

/// Localized tooltips and accessibility labels for the trailing export actions.
pub struct ExportActionLabels {
    pub ocr: String,
    pub pin: String,
    pub save: String,
    pub cancel: String,
    pub copy: String,
}

impl ExportActionLabels {
    /// Scrolling-capture bar labels (copy/save/cancel carry scroll shortcut hints).
    pub fn scroll() -> Self {
        Self {
            ocr: t!("overlay.ocr").to_string(),
            pin: t!("overlay.pin").to_string(),
            save: t!("scroll.save_hint").to_string(),
            cancel: t!("scroll.cancel_hint").to_string(),
            copy: t!("scroll.copy_hint").to_string(),
        }
    }
}

/// Converts a GPUI `Hsla` color into an opaque `0xRRGGBB` annotation color.
pub fn color_to_rgb(color: Hsla) -> u32 {
    let rgba = color.to_rgb();
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
}

/// Standard floating toolbar card shell styled from theme popover tokens.
pub fn toolbar_card(theme: &Theme) -> Div {
    div()
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .shadow_md()
}

/// Consistent vertical separator used between toolbar command groups.
pub fn toolbar_divider(theme: &Theme) -> Div {
    div().w(px(1.)).h(px(16.)).bg(theme.border).mx_0p5()
}

/// Consistent `.small().ghost()` icon button used across capture toolbars.
pub fn toolbar_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: String,
    selected: bool,
    disabled: bool,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .icon(icon.into())
        .tooltip(label.clone())
        .accessibility_label(label)
        .selected(selected)
        .disabled(disabled)
}

fn tool_spec(tool: Tool) -> &'static ToolDescriptor {
    ANNOTATION_TOOLS
        .iter()
        .find(|spec| spec.tool == tool)
        .unwrap_or(&ANNOTATION_TOOLS[0])
}

pub fn toolbar_item_icon(item: ToolbarItem) -> Icon {
    match item {
        ToolbarItem::Rect => LucideIcon::Square.into(),
        ToolbarItem::Arrow => LucideIcon::ArrowUpRight.into(),
        ToolbarItem::Line => LucideIcon::Minus.into(),
        ToolbarItem::Pen => LucideIcon::Pencil.into(),
        ToolbarItem::Mosaic => LucideIcon::Grid3x3.into(),
        ToolbarItem::Text => LucideIcon::Type.into(),
        ToolbarItem::Step => LucideIcon::ListOrdered.into(),
        ToolbarItem::Spotlight => LucideIcon::Sun.into(),
        ToolbarItem::Loupe => LucideIcon::ZoomIn.into(),
        ToolbarItem::Undo => LucideIcon::Undo2.into(),
        ToolbarItem::Clear => LucideIcon::Eraser.into(),
        ToolbarItem::Scroll => LucideIcon::ScrollText.into(),
        ToolbarItem::ScrollAutoUp => LucideIcon::ArrowUp.into(),
        ToolbarItem::ScrollAutoDown => LucideIcon::ArrowDown.into(),
        ToolbarItem::ScrollPreviewToggle => LucideIcon::PanelRight.into(),
        ToolbarItem::ScrollReset => LucideIcon::RotateCcw.into(),
        ToolbarItem::RecordAnimation => LucideIcon::Film.into(),
        ToolbarItem::RecordVideo => LucideIcon::Video.into(),
        ToolbarItem::Edit => LucideIcon::Crop.into(),
        ToolbarItem::Ocr => LucideIcon::ScanText.into(),
        ToolbarItem::Pin => LucideIcon::Pin.into(),
        ToolbarItem::Save => LucideIcon::Save.into(),
        ToolbarItem::Cancel => IconName::Close.into(),
        ToolbarItem::Copy => IconName::Copy.into(),
    }
}

pub fn toolbar_item_label(item: ToolbarItem, anim_format_label: Option<&str>) -> String {
    match item {
        ToolbarItem::Rect => t!("overlay.tool.rect").to_string(),
        ToolbarItem::Arrow => t!("overlay.tool.arrow").to_string(),
        ToolbarItem::Line => t!("overlay.tool.line").to_string(),
        ToolbarItem::Pen => t!("overlay.tool.pen").to_string(),
        ToolbarItem::Mosaic => t!("overlay.tool.mosaic").to_string(),
        ToolbarItem::Text => t!("overlay.tool.text").to_string(),
        ToolbarItem::Step => t!("overlay.tool.step").to_string(),
        ToolbarItem::Spotlight => t!("overlay.tool.spotlight").to_string(),
        ToolbarItem::Loupe => t!("overlay.tool.loupe").to_string(),
        ToolbarItem::Undo => t!("overlay.undo").to_string(),
        ToolbarItem::Clear => t!("overlay.clear").to_string(),
        ToolbarItem::Scroll => t!("overlay.scroll").to_string(),
        ToolbarItem::ScrollAutoUp => t!("settings.toolbar.item.scroll_auto_up").to_string(),
        ToolbarItem::ScrollAutoDown => t!("settings.toolbar.item.scroll_auto_down").to_string(),
        ToolbarItem::ScrollPreviewToggle => {
            t!("settings.toolbar.item.scroll_preview_toggle").to_string()
        }
        ToolbarItem::ScrollReset => t!("settings.toolbar.item.scroll_reset").to_string(),
        ToolbarItem::RecordAnimation => match anim_format_label {
            Some(format) => t!("overlay.record.animation_hint", format = format).to_string(),
            None => t!("settings.toolbar.item.record_animation").to_string(),
        },
        ToolbarItem::RecordVideo => t!("overlay.record.video").to_string(),
        ToolbarItem::Edit => t!("overlay.edit").to_string(),
        ToolbarItem::Ocr => t!("overlay.ocr").to_string(),
        ToolbarItem::Pin => t!("overlay.pin").to_string(),
        ToolbarItem::Save => t!("overlay.save").to_string(),
        ToolbarItem::Cancel => t!("overlay.cancel").to_string(),
        ToolbarItem::Copy => t!("overlay.copy").to_string(),
    }
}

/// Appends configured visible annotation tools, an optional "More tools"
/// overflow dropdown, plus Undo and Clear onto `toolbar`.
#[allow(clippy::too_many_arguments)]
pub fn append_annotation_tools(
    mut toolbar: Toolbar,
    id_prefix: &'static str,
    config: &AnnotationConfig,
    current: Option<Tool>,
    can_undo: bool,
    disabled: bool,
    theme: &Theme,
    on_select: impl Fn(Tool, &ClickEvent, &mut Window, &mut App) + 'static,
    on_undo: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_clear: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Toolbar {
    let on_select = Rc::new(on_select);
    for key in config.toolbar_visible_tools() {
        let tool = Tool::from_key(key);
        let spec = tool_spec(tool);
        let on_select = on_select.clone();
        let label = t!(spec.label_key).to_string();
        toolbar = toolbar.child(
            toolbar_button(
                SharedString::from(format!("{id_prefix}-{}", spec.slug)),
                spec.icon,
                label,
                current == Some(tool),
                disabled,
            )
            .on_click(move |event, window, cx| on_select(tool, event, window, cx)),
        );
    }
    let overflow: Vec<Tool> = config
        .toolbar_overflow_tools()
        .into_iter()
        .map(Tool::from_key)
        .collect();
    if !overflow.is_empty() {
        let overflow_active = current.is_some_and(|tool| overflow.contains(&tool));
        let more_label = t!("overlay.tool.more").to_string();
        let trigger = toolbar_button(
            SharedString::from(format!("{id_prefix}-more-tools-btn")),
            LucideIcon::ChevronDown,
            more_label,
            overflow_active,
            disabled,
        );
        let on_select_more = on_select.clone();
        let popover = Popover::new(SharedString::from(format!("{id_prefix}-more-tools")))
            .p_1()
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover_entity = cx.entity().clone();
                let mut list = v_flex()
                    .gap_0p5()
                    .min_w(px(136.))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for &tool in &overflow {
                    let spec = tool_spec(tool);
                    let label = t!(spec.label_key).to_string();
                    let on_select = on_select_more.clone();
                    let popover_entity = popover_entity.clone();
                    list = list.child(
                        Button::new(SharedString::from(format!(
                            "{id_prefix}-more-{}",
                            spec.slug
                        )))
                        .small()
                        .ghost()
                        .w_full()
                        .justify_start()
                        .icon(spec.icon)
                        .label(label)
                        .selected(current == Some(tool))
                        .on_click(move |event, window, cx| {
                            on_select(tool, event, window, cx);
                            popover_entity.update(cx, |state, cx| state.dismiss(window, cx));
                        }),
                    );
                }
                list
            });
        toolbar = toolbar.content(popover);
    }
    toolbar
        .content(toolbar_divider(theme))
        .child(
            toolbar_button(
                SharedString::from(format!("{id_prefix}-undo")),
                LucideIcon::Undo2,
                t!("overlay.undo").to_string(),
                false,
                disabled || !can_undo,
            )
            .on_click(on_undo),
        )
        .child(
            toolbar_button(
                SharedString::from(format!("{id_prefix}-clear")),
                LucideIcon::Eraser,
                t!("overlay.clear").to_string(),
                false,
                disabled || !can_undo,
            )
            .on_click(on_clear),
        )
}

/// Appends the trailing OCR, Pin, Save, Cancel, and primary Copy actions.
#[allow(clippy::too_many_arguments)]
pub fn append_export_actions(
    toolbar: Toolbar,
    id_prefix: &'static str,
    labels: ExportActionLabels,
    export_disabled: bool,
    cancel_disabled: bool,
    on_ocr: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_pin: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_save: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Toolbar {
    toolbar
        .child(
            toolbar_button(
                SharedString::from(format!("{id_prefix}-ocr")),
                LucideIcon::ScanText,
                labels.ocr,
                false,
                export_disabled,
            )
            .on_click(on_ocr),
        )
        .child(
            toolbar_button(
                SharedString::from(format!("{id_prefix}-pin")),
                LucideIcon::Pin,
                labels.pin,
                false,
                export_disabled,
            )
            .on_click(on_pin),
        )
        .child(
            toolbar_button(
                SharedString::from(format!("{id_prefix}-save")),
                LucideIcon::Save,
                labels.save,
                false,
                export_disabled,
            )
            .on_click(on_save),
        )
        .child(
            toolbar_button(
                SharedString::from(format!("{id_prefix}-cancel")),
                IconName::Close,
                labels.cancel,
                false,
                cancel_disabled,
            )
            .on_click(on_cancel),
        )
        .content(
            div()
                .flex()
                .items_center()
                .h_6()
                .child(
                    Button::new(SharedString::from(format!("{id_prefix}-copy")))
                        .small()
                        .compact()
                        .primary()
                        .icon(IconName::Copy)
                        .tooltip(labels.copy.clone())
                        .accessibility_label(labels.copy)
                        .disabled(export_disabled)
                        .on_click(on_copy),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use snapit_annotate::{ArrowPath, ArrowStyle};
    use snapit_store::AnnotationTool;

    #[test]
    fn every_toolbar_item_has_unique_slug_and_non_empty_label() {
        let mut slugs = std::collections::HashSet::new();
        for item in ToolbarItem::ALL {
            assert!(slugs.insert(item.as_str()), "duplicate slug {}", item.as_str());
            assert!(!toolbar_item_label(item, None).is_empty());
        }
        assert_eq!(slugs.len(), ToolbarItem::ALL.len());
        for key in AnnotationTool::ALL {
            let tool = Tool::from_key(key);
            assert_eq!(tool_spec(tool).tool, tool);
        }
        for style in ArrowStyle::ALL {
            assert!(!style_bar::arrow_style_label(style).is_empty());
        }
        for path in ArrowPath::ALL {
            assert!(!style_bar::arrow_path_toggle_label(path).is_empty());
        }
    }
}
