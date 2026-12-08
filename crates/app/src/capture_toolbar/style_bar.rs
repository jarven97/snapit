//! Shared inline annotation style strip (color picker, size slider, arrow controls, delete).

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
    App, ClickEvent, Div, Entity, Hsla, InteractiveElement as _, MouseButton, ParentElement as _,
    SharedString, Styled as _, Window, canvas, div, prelude::FluentBuilder as _, px, rgb,
};

use crate::annotate::{self, ArrowPath, ArrowStyle, LineStyle, MosaicStyle, PenStyle, RectStyle, Tool};

use super::toolbar_divider;

pub type DeleteHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
pub type RectStyleHandler = Box<dyn Fn(RectStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type ArrowStyleHandler = Box<dyn Fn(ArrowStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type LineStyleHandler = Box<dyn Fn(LineStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type PenStyleHandler = Box<dyn Fn(PenStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
pub type MosaicStyleHandler = Box<dyn Fn(MosaicStyle, &ClickEvent, &mut Window, &mut App) + 'static>;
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

pub(super) fn arrow_path_toggle_label(path: ArrowPath) -> String {
    let key = match path {
        ArrowPath::Curve => "overlay.arrow.path.toggle_curve",
        ArrowPath::Polyline => "overlay.arrow.path.toggle_polyline",
    };
    t!(key).to_string()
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
    let show_path_toggle = matches!(active_tool, Tool::Arrow | Tool::Line);
    let arrow_controls = matches!(
        active_tool,
        Tool::Rect | Tool::Arrow | Tool::Line | Tool::Pen | Tool::Mosaic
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
            let current_style = controls.current;
            let on_select = Rc::new(controls.on_select);
            let current_style_label = arrow_style_label(current_style);
            let trigger_preview = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    annotate::paint_arrow_style_preview(
                        window,
                        bounds,
                        current_style,
                        icon_color,
                    );
                },
            )
            .w(px(18.))
            .h(px(14.));
            let arrow_trigger = Button::new(SharedString::from(format!(
                "{id_prefix}-arrow-style-btn"
            )))
            .small()
            .ghost()
            .compact()
            .dropdown_caret(true)
            .tooltip(current_style_label.clone())
            .accessibility_label(current_style_label)
            .child(trigger_preview);

            let arrow_popover = Popover::new(SharedString::from(format!(
                "{id_prefix}-arrow-style-popover"
            )))
            .p_1()
            .trigger(arrow_trigger)
            .content(move |_, _, cx| {
                let popover_entity = cx.entity().clone();
                let item_icon_color = cx.theme().popover_foreground.to_rgb();
                let mut grid = v_flex()
                    .gap_0p5()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for row_styles in ArrowStyle::ALL.chunks(3) {
                    let mut row = h_flex().gap_0p5().items_center();
                    for &style in row_styles {
                        let on_select = on_select.clone();
                        let popover_entity = popover_entity.clone();
                        let label = arrow_style_label(style);
                        let selected = current_style == style;
                        let preview = canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                annotate::paint_arrow_style_preview(
                                    window,
                                    bounds,
                                    style,
                                    item_icon_color,
                                );
                            },
                        )
                        .w(px(24.))
                        .h(px(16.))
                        .flex_none();
                        row = row.child(
                            Button::new(SharedString::from(format!(
                                "{id_prefix}-arrow-{}",
                                style.as_str()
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
            });

            let current_line_style = controls.current_line_style;
            let on_select_line_style = Rc::new(controls.on_select_line_style);
            let current_line_label = line_style_label(current_line_style);
            let line_trigger_preview = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    annotate::paint_line_style_preview(
                        window,
                        bounds,
                        current_line_style,
                        icon_color,
                    );
                },
            )
            .w(px(18.))
            .h(px(14.));
            let line_trigger = Button::new(SharedString::from(format!(
                "{id_prefix}-line-style-btn"
            )))
            .small()
            .ghost()
            .compact()
            .dropdown_caret(true)
            .tooltip(current_line_label.clone())
            .accessibility_label(current_line_label)
            .child(line_trigger_preview);

            let line_popover = Popover::new(SharedString::from(format!(
                "{id_prefix}-line-style-popover"
            )))
            .p_1()
            .trigger(line_trigger)
            .content(move |_, _, cx| {
                let popover_entity = cx.entity().clone();
                let item_icon_color = cx.theme().popover_foreground.to_rgb();
                let mut grid = v_flex()
                    .gap_0p5()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for row_styles in LineStyle::ALL.chunks(2) {
                    let mut row = h_flex().gap_0p5().items_center();
                    for &style in row_styles {
                        let on_select = on_select_line_style.clone();
                        let popover_entity = popover_entity.clone();
                        let label = line_style_label(style);
                        let selected = current_line_style == style;
                        let preview = canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                annotate::paint_line_style_preview(
                                    window,
                                    bounds,
                                    style,
                                    item_icon_color,
                                );
                            },
                        )
                        .w(px(28.))
                        .h(px(16.))
                        .flex_none();
                        row = row.child(
                            Button::new(SharedString::from(format!(
                                "{id_prefix}-line-{}",
                                style.as_str()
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
            });

            let current_path = controls.current_path;
            let next_path = current_path.toggle();
            let on_select_path = Rc::new(controls.on_select_path);
            let path_label = arrow_path_toggle_label(current_path);
            let path_preview = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    annotate::paint_arrow_path_preview(
                        window,
                        bounds,
                        current_path,
                        icon_color,
                    );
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

            let current_rect_style = controls.current_rect_style;
            let on_select_rect_style = Rc::new(controls.on_select_rect_style);
            let current_rect_label = rect_style_label(current_rect_style);
            let rect_trigger_preview = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    annotate::paint_rect_style_preview(
                        window,
                        bounds,
                        current_rect_style,
                        icon_color,
                    );
                },
            )
            .w(px(18.))
            .h(px(14.));
            let rect_trigger = Button::new(SharedString::from(format!(
                "{id_prefix}-rect-style-btn"
            )))
            .small()
            .ghost()
            .compact()
            .dropdown_caret(true)
            .tooltip(current_rect_label.clone())
            .accessibility_label(current_rect_label)
            .child(rect_trigger_preview);

            let rect_popover = Popover::new(SharedString::from(format!(
                "{id_prefix}-rect-style-popover"
            )))
            .p_1()
            .trigger(rect_trigger)
            .content(move |_, _, cx| {
                let popover_entity = cx.entity().clone();
                let item_icon_color = cx.theme().popover_foreground.to_rgb();
                let mut grid = v_flex()
                    .gap_0p5()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for row_styles in RectStyle::ALL.chunks(3) {
                    let mut row = h_flex().gap_0p5().items_center();
                    for &style in row_styles {
                        let on_select = on_select_rect_style.clone();
                        let popover_entity = popover_entity.clone();
                        let label = rect_style_label(style);
                        let selected = current_rect_style == style;
                        let preview = canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                annotate::paint_rect_style_preview(
                                    window,
                                    bounds,
                                    style,
                                    item_icon_color,
                                );
                            },
                        )
                        .w(px(24.))
                        .h(px(16.))
                        .flex_none();
                        row = row.child(
                            Button::new(SharedString::from(format!(
                                "{id_prefix}-rect-{}",
                                style.as_str()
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
            });

            let current_pen_style = controls.current_pen_style;
            let on_select_pen_style = Rc::new(controls.on_select_pen_style);
            let current_pen_label = pen_style_label(current_pen_style);
            let pen_trigger_preview = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    annotate::paint_pen_style_preview(
                        window,
                        bounds,
                        current_pen_style,
                        icon_color,
                    );
                },
            )
            .w(px(18.))
            .h(px(14.));
            let pen_trigger = Button::new(SharedString::from(format!(
                "{id_prefix}-pen-style-btn"
            )))
            .small()
            .ghost()
            .compact()
            .dropdown_caret(true)
            .tooltip(current_pen_label.clone())
            .accessibility_label(current_pen_label)
            .child(pen_trigger_preview);

            let pen_popover = Popover::new(SharedString::from(format!(
                "{id_prefix}-pen-style-popover"
            )))
            .p_1()
            .trigger(pen_trigger)
            .content(move |_, _, cx| {
                let popover_entity = cx.entity().clone();
                let item_icon_color = cx.theme().popover_foreground.to_rgb();
                let mut row = h_flex()
                    .gap_0p5()
                    .items_center()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for style in PenStyle::ALL {
                    let on_select = on_select_pen_style.clone();
                    let popover_entity = popover_entity.clone();
                    let label = pen_style_label(style);
                    let selected = current_pen_style == style;
                    let preview = canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            annotate::paint_pen_style_preview(
                                window,
                                bounds,
                                style,
                                item_icon_color,
                            );
                        },
                    )
                    .w(px(26.))
                    .h(px(16.))
                    .flex_none();
                    row = row.child(
                        Button::new(SharedString::from(format!(
                            "{id_prefix}-pen-{}",
                            style.as_str()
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
                row
            });

            let current_mosaic_style = controls.current_mosaic_style;
            let on_select_mosaic_style = Rc::new(controls.on_select_mosaic_style);
            let current_mosaic_label = mosaic_style_label(current_mosaic_style);
            let mosaic_trigger_preview = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    annotate::paint_mosaic_style_preview(
                        window,
                        bounds,
                        current_mosaic_style,
                        icon_color,
                    );
                },
            )
            .w(px(18.))
            .h(px(14.));
            let mosaic_trigger = Button::new(SharedString::from(format!(
                "{id_prefix}-mosaic-style-btn"
            )))
            .small()
            .ghost()
            .compact()
            .dropdown_caret(true)
            .tooltip(current_mosaic_label.clone())
            .accessibility_label(current_mosaic_label)
            .child(mosaic_trigger_preview);

            let mosaic_popover = Popover::new(SharedString::from(format!(
                "{id_prefix}-mosaic-style-popover"
            )))
            .p_1()
            .trigger(mosaic_trigger)
            .content(move |_, _, cx| {
                let popover_entity = cx.entity().clone();
                let item_icon_color = cx.theme().popover_foreground.to_rgb();
                let mut grid = v_flex()
                    .gap_0p5()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                for row_styles in MosaicStyle::ALL.chunks(2) {
                    let mut row = h_flex().gap_0p5().items_center();
                    for &style in row_styles {
                        let on_select = on_select_mosaic_style.clone();
                        let popover_entity = popover_entity.clone();
                        let label = mosaic_style_label(style);
                        let selected = current_mosaic_style == style;
                        let preview = canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                annotate::paint_mosaic_style_preview(
                                    window,
                                    bounds,
                                    style,
                                    item_icon_color,
                                );
                            },
                        )
                        .w(px(24.))
                        .h(px(16.))
                        .flex_none();
                        row = row.child(
                            Button::new(SharedString::from(format!(
                                "{id_prefix}-mosaic-{}",
                                style.as_str()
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
            });

            this.child(toolbar_divider(theme))
                .when(show_rect_style, |this| this.child(rect_popover))
                .when(show_arrow_style, |this| this.child(arrow_popover))
                .when(show_line_style, |this| this.child(line_popover))
                .when(show_pen_style, |this| this.child(pen_popover))
                .when(show_mosaic_style, |this| this.child(mosaic_popover))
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
