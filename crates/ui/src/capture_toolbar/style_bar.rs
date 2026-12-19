//! Shared inline annotation style strip (color picker, size slider, tool style popovers, delete).

use std::rc::Rc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    color_picker::{ColorPicker, ColorPickerState},
    h_flex,
    popover::Popover,
    slider::{Slider, SliderState},
    v_flex,
};
use gpui_kit::{
    App, Bounds, ClickEvent, Div, Entity, Hsla, InteractiveElement as _, MouseButton,
    ParentElement as _, Pixels, Rgba, SharedString, Styled as _, Window, canvas, div,
    prelude::FluentBuilder as _, px, rgb,
};

use snapit_annotate::{
    self as annotate, ArrowPath, ArrowStyle, LineStyle, MosaicStyle, PenStyle, RectStyle,
    SpotlightStyle, StepStyle, TextFont, TextStyle, Tool,
};

use super::toolbar_divider;

pub type DeleteHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
pub type RectStyleHandler = Box<dyn Fn(RectStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type ArrowStyleHandler = Box<dyn Fn(ArrowStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type LineStyleHandler = Box<dyn Fn(LineStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type PenStyleHandler = Box<dyn Fn(PenStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type MosaicStyleHandler = Box<dyn Fn(MosaicStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type TextStyleHandler = Box<dyn Fn(TextStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type TextFontHandler = Box<dyn Fn(TextFont, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type StepStyleHandler = Box<dyn Fn(StepStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type ResetStepHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
pub type SpotlightStyleHandler =
    Box<dyn Fn(SpotlightStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type ArrowPathHandler = Box<dyn Fn(ArrowPath, &ClickEvent, &mut Window, &mut App) + 'static>;

pub struct ArrowStyleControls {
    pub current_rect_style: RectStyle,
    pub on_select_rect_style: RectStyleHandler,
    pub current: ArrowStyle,
    pub on_select: ArrowStyleHandler,
    pub current_line_style: LineStyle,
    pub on_select_line_style: LineStyleHandler,
    pub current_pen_style: PenStyle,
    pub on_select_pen_style: PenStyleHandler,
    pub current_mosaic_style: MosaicStyle,
    pub on_select_mosaic_style: MosaicStyleHandler,
    pub current_text_style: TextStyle,
    pub on_select_text_style: TextStyleHandler,
    pub current_text_font: TextFont,
    pub on_select_text_font: TextFontHandler,
    pub current_step_style: StepStyle,
    pub on_select_step_style: StepStyleHandler,
    pub on_reset_step: Option<ResetStepHandler>,
    pub current_spotlight_style: SpotlightStyle,
    pub on_select_spotlight_style: SpotlightStyleHandler,
    pub current_path: ArrowPath,
    pub on_select_path: ArrowPathHandler,
}

pub(super) fn arrow_style_label(style: ArrowStyle) -> String {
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

pub(super) fn line_style_label(style: LineStyle) -> String {
    let key = match style {
        LineStyle::Solid => "overlay.line.style.solid",
        LineStyle::Dashed => "overlay.line.style.dashed",
        LineStyle::Dotted => "overlay.line.style.dotted",
        LineStyle::DashDot => "overlay.line.style.dash_dot",
        LineStyle::Double => "overlay.line.style.double",
        LineStyle::DotEnds => "overlay.line.style.dot_ends",
        LineStyle::BarEnds => "overlay.line.style.bar_ends",
        LineStyle::Wavy => "overlay.line.style.wavy",
    };
    t!(key).to_string()
}

pub(super) fn rect_style_label(style: RectStyle) -> String {
    let key = match style {
        RectStyle::Outline => "overlay.rect.style.outline",
        RectStyle::Rounded => "overlay.rect.style.rounded",
        RectStyle::Ellipse => "overlay.rect.style.ellipse",
        RectStyle::Dashed => "overlay.rect.style.dashed",
        RectStyle::FilledRect => "overlay.rect.style.filled_rect",
        RectStyle::FilledEllipse => "overlay.rect.style.filled_ellipse",
    };
    t!(key).to_string()
}

pub(super) fn pen_style_label(style: PenStyle) -> String {
    let key = match style {
        PenStyle::Normal => "overlay.pen.style.normal",
        PenStyle::Highlighter => "overlay.pen.style.highlighter",
        PenStyle::StraightHighlighter => "overlay.pen.style.straight_highlighter",
    };
    t!(key).to_string()
}

pub(super) fn mosaic_style_label(style: MosaicStyle) -> String {
    let key = match style {
        MosaicStyle::PixelRect => "overlay.mosaic.style.pixel_rect",
        MosaicStyle::BlurRect => "overlay.mosaic.style.blur_rect",
        MosaicStyle::PixelBrush => "overlay.mosaic.style.pixel_brush",
        MosaicStyle::BlurBrush => "overlay.mosaic.style.blur_brush",
    };
    t!(key).to_string()
}

pub(super) fn text_style_label(style: TextStyle) -> String {
    let key = match style {
        TextStyle::Plain => "overlay.text.style.plain",
        TextStyle::Bold => "overlay.text.style.bold",
        TextStyle::Pill => "overlay.text.style.pill",
        TextStyle::Outlined => "overlay.text.style.outlined",
    };
    t!(key).to_string()
}

pub(super) fn text_font_label(font: TextFont) -> String {
    let key = match font {
        TextFont::System => "overlay.text.font.system",
        TextFont::Serif => "overlay.text.font.serif",
        TextFont::Mono => "overlay.text.font.mono",
        TextFont::Rounded => "overlay.text.font.rounded",
        TextFont::Handwriting => "overlay.text.font.handwriting",
        TextFont::Display => "overlay.text.font.display",
    };
    t!(key).to_string()
}

fn text_font_popover(
    id_prefix: &'static str,
    current: TextFont,
    icon_color: Rgba,
    on_select: TextFontHandler,
) -> Popover {
    let on_select = Rc::new(on_select);
    let current_label = text_font_label(current);
    let trigger_preview = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            annotate::paint_text_font_preview(window, cx, bounds, current, icon_color)
        },
    )
    .w(px(20.))
    .h(px(14.));
    let trigger = Button::new(SharedString::from(format!("{id_prefix}-text-font-btn")))
        .small()
        .ghost()
        .compact()
        .dropdown_caret(true)
        .tooltip(current_label.clone())
        .accessibility_label(current_label)
        .child(trigger_preview);

    Popover::new(SharedString::from(format!("{id_prefix}-text-font-popover")))
        .p_1()
        .trigger(trigger)
        .content(move |_, _, cx| {
            let popover_entity = cx.entity().clone();
            let item_color = cx.theme().popover_foreground.to_rgb();
            let mut list = v_flex()
                .gap_0p5()
                .min_w(px(116.))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            for &font_preset in &TextFont::ALL {
                let on_select = on_select.clone();
                let popover_entity = popover_entity.clone();
                let label = text_font_label(font_preset);
                let preview = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        annotate::paint_text_font_preview(window, cx, bounds, font_preset, item_color)
                    },
                )
                .w(px(22.))
                .h(px(16.))
                .flex_none();
                list = list.child(
                    Button::new(SharedString::from(format!(
                        "{id_prefix}-text-font-{}",
                        font_preset.as_str()
                    )))
                    .small()
                    .ghost()
                    .w_full()
                    .justify_start()
                    .selected(current == font_preset)
                    .child(h_flex().items_center().gap_2().child(preview).child(label))
                    .on_click(move |event, window, cx| {
                        on_select(font_preset, event, window, cx);
                        popover_entity.update(cx, |state, cx| state.dismiss(window, cx));
                    }),
                );
            }
            list
        })
}

pub(super) fn step_style_label(style: StepStyle) -> String {
    let key = match style {
        StepStyle::Number => "overlay.step.style.number",
        StepStyle::Letter => "overlay.step.style.letter",
        StepStyle::NumberCallout => "overlay.step.style.number_callout",
        StepStyle::LetterCallout => "overlay.step.style.letter_callout",
    };
    t!(key).to_string()
}

pub(super) fn spotlight_style_label(style: SpotlightStyle) -> String {
    let key = match style {
        SpotlightStyle::Rect => "overlay.spotlight.style.rect",
        SpotlightStyle::Rounded => "overlay.spotlight.style.rounded",
        SpotlightStyle::Ellipse => "overlay.spotlight.style.ellipse",
        SpotlightStyle::Circle => "overlay.spotlight.style.circle",
    };
    t!(key).to_string()
}

pub(super) fn arrow_path_toggle_label(path: ArrowPath) -> String {
    let key = match path {
        ArrowPath::Curve => "overlay.arrow.path.toggle_curve",
        ArrowPath::Polyline => "overlay.arrow.path.toggle_polyline",
    };
    t!(key).to_string()
}

type StyleSelectHandler<T> = Box<dyn Fn(T, &ClickEvent, &mut Window, &mut App) + 'static>;

#[allow(clippy::too_many_arguments)]
fn style_grid_popover<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    kind: &'static str,
    all: &'static [T],
    columns: usize,
    cell_width: f32,
    current: T,
    icon_color: Rgba,
    as_str: fn(T) -> &'static str,
    label_of: fn(T) -> String,
    paint: fn(&mut Window, &mut App, Bounds<Pixels>, T, Rgba),
    on_select: StyleSelectHandler<T>,
) -> Popover {
    let on_select = Rc::new(on_select);
    let current_label = label_of(current);
    let trigger_preview = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| paint(window, cx, bounds, current, icon_color),
    )
    .w(px(18.))
    .h(px(14.));
    let trigger = Button::new(SharedString::from(format!("{id_prefix}-{kind}-style-btn")))
        .small()
        .ghost()
        .compact()
        .dropdown_caret(true)
        .tooltip(current_label.clone())
        .accessibility_label(current_label)
        .child(trigger_preview);

    Popover::new(SharedString::from(format!(
        "{id_prefix}-{kind}-style-popover"
    )))
    .p_1()
    .trigger(trigger)
    .content(move |_, _, cx| {
        let popover_entity = cx.entity().clone();
        let item_icon_color = cx.theme().popover_foreground.to_rgb();
        let mut grid = v_flex()
            .gap_0p5()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for row_styles in all.chunks(columns.max(1)) {
            let mut row = h_flex().gap_0p5().items_center();
            for &style in row_styles {
                let on_select = on_select.clone();
                let popover_entity = popover_entity.clone();
                let label = label_of(style);
                let selected = current == style;
                let preview = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| paint(window, cx, bounds, style, item_icon_color),
                )
                .w(px(cell_width))
                .h(px(16.))
                .flex_none();
                row = row.child(
                    Button::new(SharedString::from(format!(
                        "{id_prefix}-{kind}-{}",
                        as_str(style)
                    )))
                    .small()
                    .ghost()
                    .compact()
                    .selected(selected)
                    .tooltip(label.clone())
                    .accessibility_label(label)
                    .child(preview)
                    .on_click(move |event, window, cx| {
                        on_select(style, event, window, cx);
                        popover_entity.update(cx, |state, cx| state.dismiss(window, cx));
                    }),
                );
            }
            grid = grid.child(row);
        }
        grid
    })
}

/// Compact inline style strip matching the live scroll-annotation bar:
/// ColorPicker + 88 px Slider + value label + optional tool controls + Delete.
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
    let show_rect_style = active_tool == Tool::Rect;
    let show_arrow_style = active_tool == Tool::Arrow;
    let show_line_style = active_tool == Tool::Line;
    let show_pen_style = active_tool == Tool::Pen;
    let show_mosaic_style = active_tool == Tool::Mosaic;
    let show_text_style = active_tool == Tool::Text;
    let show_step_style = active_tool == Tool::Step;
    let show_spotlight_style = active_tool == Tool::Spotlight;
    let show_path_toggle = matches!(active_tool, Tool::Arrow | Tool::Line);
    let arrow_controls = matches!(
        active_tool,
        Tool::Rect
            | Tool::Arrow
            | Tool::Line
            | Tool::Pen
            | Tool::Mosaic
            | Tool::Text
            | Tool::Step
            | Tool::Spotlight
    )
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
            let rect_popover = style_grid_popover(
                id_prefix,
                "rect",
                &RectStyle::ALL,
                3,
                24.0,
                controls.current_rect_style,
                icon_color,
                RectStyle::as_str,
                rect_style_label,
                |w, _, b, s, c| annotate::paint_rect_style_preview(w, b, s, c),
                controls.on_select_rect_style,
            );
            let arrow_popover = style_grid_popover(
                id_prefix,
                "arrow",
                &ArrowStyle::ALL,
                3,
                24.0,
                controls.current,
                icon_color,
                ArrowStyle::as_str,
                arrow_style_label,
                |w, _, b, s, c| annotate::paint_arrow_style_preview(w, b, s, c),
                controls.on_select,
            );
            let line_popover = style_grid_popover(
                id_prefix,
                "line",
                &LineStyle::ALL,
                2,
                28.0,
                controls.current_line_style,
                icon_color,
                LineStyle::as_str,
                line_style_label,
                |w, _, b, s, c| annotate::paint_line_style_preview(w, b, s, c),
                controls.on_select_line_style,
            );
            let pen_popover = style_grid_popover(
                id_prefix,
                "pen",
                &PenStyle::ALL,
                3,
                26.0,
                controls.current_pen_style,
                icon_color,
                PenStyle::as_str,
                pen_style_label,
                |w, _, b, s, c| annotate::paint_pen_style_preview(w, b, s, c),
                controls.on_select_pen_style,
            );
            let mosaic_popover = style_grid_popover(
                id_prefix,
                "mosaic",
                &MosaicStyle::ALL,
                2,
                24.0,
                controls.current_mosaic_style,
                icon_color,
                MosaicStyle::as_str,
                mosaic_style_label,
                |w, _, b, s, c| annotate::paint_mosaic_style_preview(w, b, s, c),
                controls.on_select_mosaic_style,
            );
            let text_popover = style_grid_popover(
                id_prefix,
                "text",
                &TextStyle::ALL,
                2,
                24.0,
                controls.current_text_style,
                icon_color,
                TextStyle::as_str,
                text_style_label,
                annotate::paint_text_style_preview,
                controls.on_select_text_style,
            );
            let text_font_picker = text_font_popover(
                id_prefix,
                controls.current_text_font,
                icon_color,
                controls.on_select_text_font,
            );
            let step_popover = style_grid_popover(
                id_prefix,
                "step",
                &StepStyle::ALL,
                2,
                24.0,
                controls.current_step_style,
                icon_color,
                StepStyle::as_str,
                step_style_label,
                annotate::paint_step_style_preview,
                controls.on_select_step_style,
            );
            let reset_step_btn = controls.on_reset_step.map(|on_reset| {
                let label = t!("overlay.step.reset").to_string();
                Button::new(SharedString::from(format!("{id_prefix}-step-reset")))
                    .small()
                    .ghost()
                    .compact()
                    .icon(LucideIcon::RotateCcw)
                    .tooltip(label.clone())
                    .accessibility_label(label)
                    .on_click(move |event, window, cx| on_reset(event, window, cx))
            });
            let spotlight_popover = style_grid_popover(
                id_prefix,
                "spotlight",
                &SpotlightStyle::ALL,
                2,
                24.0,
                controls.current_spotlight_style,
                icon_color,
                SpotlightStyle::as_str,
                spotlight_style_label,
                |w, _, b, s, c| annotate::paint_spotlight_style_preview(w, b, s, c),
                controls.on_select_spotlight_style,
            );

            let current_path = controls.current_path;
            let next_path = current_path.toggle();
            let on_select_path = Rc::new(controls.on_select_path);
            let path_label = arrow_path_toggle_label(current_path);
            let path_preview = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    annotate::paint_arrow_path_preview(window, bounds, current_path, icon_color);
                },
            )
            .w(px(16.))
            .h(px(14.));
            let path_button = Button::new(SharedString::from(format!(
                "{id_prefix}-arrow-path-toggle"
            )))
            .small()
            .ghost()
            .compact()
            .tooltip(path_label.clone())
            .accessibility_label(path_label)
            .child(path_preview)
            .on_click(move |event, window, cx| on_select_path(next_path, event, window, cx));

            this.child(toolbar_divider(theme))
                .when(show_rect_style, |this| this.child(rect_popover))
                .when(show_arrow_style, |this| this.child(arrow_popover))
                .when(show_line_style, |this| this.child(line_popover))
                .when(show_pen_style, |this| this.child(pen_popover))
                .when(show_mosaic_style, |this| this.child(mosaic_popover))
                .when(show_text_style, |this| {
                    this.child(text_popover).child(text_font_picker)
                })
                .when(show_step_style, |this| {
                    this.child(step_popover)
                        .when_some(reset_step_btn, |this, btn| this.child(btn))
                })
                .when(show_spotlight_style, |this| this.child(spotlight_popover))
                .when(show_path_toggle, |this| this.child(path_button))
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
