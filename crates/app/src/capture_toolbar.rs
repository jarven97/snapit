//! Shared floating toolbar building blocks for capture, scrolling-capture
//! annotation, scroll control bar, and long-image editor.

use std::rc::Rc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    Disableable as _, Icon, IconName, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    color_picker::{ColorPicker, ColorPickerState},
    h_flex,
    popover::Popover,
    slider::{Slider, SliderState},
    toolbar::Toolbar,
    v_flex,
};
use gpui_kit::{
    App, ClickEvent, Div, ElementId, Entity, Hsla, InteractiveElement as _, MouseButton,
    ParentElement as _, SharedString, Styled as _, Window, canvas, div,
    prelude::FluentBuilder as _, px, rgb,
};
use snapit_store::{AnnotationConfig, ToolbarItem};

use crate::annotate::{self, ArrowPath, ArrowStyle, Tool};

struct ToolDescriptor {
    tool: Tool,
    slug: &'static str,
    icon: LucideIcon,
    label_key: &'static str,
}

const ANNOTATION_TOOLS: [ToolDescriptor; 7] = [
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
];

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
        ToolbarItem::Undo => LucideIcon::Undo2.into(),
        ToolbarItem::Clear => LucideIcon::Eraser.into(),
        ToolbarItem::Scroll => LucideIcon::ScrollText.into(),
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
        ToolbarItem::Undo => t!("overlay.undo").to_string(),
        ToolbarItem::Clear => t!("overlay.clear").to_string(),
        ToolbarItem::Scroll => t!("overlay.scroll").to_string(),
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
        .child(
            Button::new(SharedString::from(format!("{id_prefix}-copy")))
                .small()
                .primary()
                .icon(IconName::Copy)
                .tooltip(labels.copy.clone())
                .accessibility_label(labels.copy)
                .disabled(export_disabled)
                .on_click(on_copy),
        )
}

/// Compact inline style strip matching the live scroll-annotation bar:
/// ColorPicker + 88 px Slider + value label + optional tool controls + Delete.
pub type DeleteHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
pub type ArrowStyleHandler = Box<dyn Fn(ArrowStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type ArrowPathHandler = Box<dyn Fn(ArrowPath, &ClickEvent, &mut Window, &mut App) + 'static>;

pub struct ArrowStyleControls {
    pub current: ArrowStyle,
    pub on_select: ArrowStyleHandler,
    pub current_path: ArrowPath,
    pub on_select_path: ArrowPathHandler,
}

fn arrow_style_label(style: ArrowStyle) -> String {
    let key = match style {
        ArrowStyle::Classic => "overlay.arrow.style.classic",
        ArrowStyle::Hollow => "overlay.arrow.style.hollow",
        ArrowStyle::Tapered => "overlay.arrow.style.tapered",
        ArrowStyle::Barbed => "overlay.arrow.style.barbed",
        ArrowStyle::Open => "overlay.arrow.style.open",
        ArrowStyle::Dashed => "overlay.arrow.style.dashed",
        ArrowStyle::Dot => "overlay.arrow.style.dot",
        ArrowStyle::Double => "overlay.arrow.style.double",
        ArrowStyle::HollowDouble => "overlay.arrow.style.hollow_double",
    };
    t!(key).to_string()
}

fn arrow_path_label(path: ArrowPath) -> String {
    let key = match path {
        ArrowPath::Curve => "overlay.arrow.path.curve",
        ArrowPath::Polyline => "overlay.arrow.path.polyline",
    };
    t!(key).to_string()
}

#[allow(clippy::too_many_arguments)]
pub fn render_annotation_style_bar(
    id_prefix: &'static str,
    active_tool: Tool,
    size_value: f32,
    color_picker: &Entity<ColorPickerState>,
    size_slider: &Entity<SliderState>,
    arrow_controls: Option<ArrowStyleControls>,
    on_delete: Option<DeleteHandler>,
    theme: &Theme,
) -> Div {
    let picker = ColorPicker::new(color_picker)
        .with_size(px(14.))
        .accessibility_label(t!("overlay.style").to_string())
        .featured_colors(
            annotate::COLORS
                .into_iter()
                .map(|color| Hsla::from(rgb(color)))
                .collect(),
        );
    let value_label = t!("overlay.size_value", value = size_value.round() as u32).to_string();
    let delete_label = t!("overlay.delete").to_string();
    let arrow_controls = (active_tool == Tool::Arrow)
        .then_some(arrow_controls)
        .flatten();
    let icon_color = theme.popover_foreground.to_rgb();

    h_flex()
        .h_full()
        .justify_center()
        .px_2()
        .py_1()
        .gap_2()
        .items_center()
        .when(active_tool.uses_color(), |this| this.child(picker))
        .child(div().w(px(88.)).flex_none().child(Slider::new(size_slider)))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(value_label),
        )
        .when_some(arrow_controls, |this, controls| {
            let on_select = Rc::new(controls.on_select);
            let mut group = h_flex().items_center().gap_0p5();
            for style in ArrowStyle::ALL {
                let on_select = on_select.clone();
                let label = arrow_style_label(style);
                let selected = controls.current == style;
                let preview = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        annotate::paint_arrow_style_preview(window, bounds, style, icon_color);
                    },
                )
                .w(px(16.))
                .h(px(14.));
                group = group.child(
                    Button::new(SharedString::from(format!(
                        "{id_prefix}-arrow-{}",
                        style.as_str()
                    )))
                    .small()
                    .ghost()
                    .selected(selected)
                    .tooltip(label.clone())
                    .accessibility_label(label)
                    .child(preview)
                    .on_click(move |event, window, cx| on_select(style, event, window, cx)),
                );
            }
            let on_select_path = Rc::new(controls.on_select_path);
            let mut path_group = h_flex().items_center().gap_0p5();
            for path in ArrowPath::ALL {
                let on_select_path = on_select_path.clone();
                let label = arrow_path_label(path);
                let selected = controls.current_path == path;
                let preview = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        annotate::paint_arrow_path_preview(window, bounds, path, icon_color);
                    },
                )
                .w(px(16.))
                .h(px(14.));
                path_group = path_group.child(
                    Button::new(SharedString::from(format!(
                        "{id_prefix}-arrow-path-{}",
                        path.as_str()
                    )))
                    .small()
                    .ghost()
                    .selected(selected)
                    .tooltip(label.clone())
                    .accessibility_label(label)
                    .child(preview)
                    .on_click(move |event, window, cx| on_select_path(path, event, window, cx)),
                );
            }
            this.child(toolbar_divider(theme))
                .child(group)
                .child(toolbar_divider(theme))
                .child(path_group)
        })
        .when_some(on_delete, |this, on_delete| {
            this.child(
                Button::new(SharedString::from(format!("{id_prefix}-delete")))
                    .small()
                    .ghost()
                    .icon(LucideIcon::Trash)
                    .tooltip(delete_label.clone())
                    .accessibility_label(delete_label)
                    .on_click(move |event, window, cx| on_delete(event, window, cx)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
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
    }
}
