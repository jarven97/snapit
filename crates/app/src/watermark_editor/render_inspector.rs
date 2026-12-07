use super::*;
use super::elements::replace_image;

impl WatermarkEditor {
    pub(super) fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected_element().cloned();
        let editor = cx.entity();

        v_flex()
            .w(px(300.))
            .flex_none()
            .h_full()
            .min_h_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .p_3()
            .gap_3()
            .overflow_y_scrollbar()
            .map(|panel| match selected {
                Some(element) => match element.kind {
                    WatermarkKind::Text => panel
                        .child(
                            v_flex()
                                .gap_1()
                                .child(
                                    Label::new(t!("settings.watermark.text_content").to_string())
                                        .text_sm(),
                                )
                                .child(
                                    Textarea::new(&self.text_input)
                                        .h(px(62.))
                                        .w_full()
                                        .aria_label(
                                            t!("settings.watermark.text_content").to_string(),
                                        ),
                                )
                                .child(h_flex().items_center().gap_1().flex_wrap().children(
                                    TEMPLATE_VARIABLES.into_iter().map(|token| {
                                        Button::new(format!("var-{token}"))
                                            .xsmall()
                                            .ghost()
                                            .label(token)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.insert_text_variable(token, window, cx);
                                            }))
                                    }),
                                )),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            Label::new(
                                                t!("settings.watermark.font_size").to_string(),
                                            )
                                            .text_sm(),
                                        )
                                        .child(self.compact_number_input(
                                            0,
                                            t!("settings.watermark.font_size").to_string(),
                                            px(84.),
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            ColorPicker::new(&self.color)
                                                .with_size(px(24.))
                                                .accessibility_label(
                                                    t!("settings.watermark.color").to_string(),
                                                ),
                                        )
                                        .child(
                                            Button::new("watermark-text-bold")
                                                .xsmall()
                                                .outline()
                                                .selected(element.text.bold)
                                                .toggled(element.text.bold)
                                                .icon(LucideIcon::Bold)
                                                .tooltip(
                                                    t!("settings.watermark.text.bold").to_string(),
                                                )
                                                .accessibility_label(
                                                    t!("settings.watermark.text.bold").to_string(),
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.push_undo_snapshot();
                                                    if let Some(el) = this.selected_element_mut() {
                                                        el.text.bold = !el.text.bold;
                                                    }
                                                    this.refresh_preview(cx);
                                                })),
                                        ),
                                ),
                        )
                        .child(self.slider_field(
                            2,
                            t!("settings.watermark.opacity").to_string().into(),
                            element.opacity,
                            cx,
                        ))
                        .child(self.slider_field(
                            0,
                            t!("settings.watermark.rotation").to_string().into(),
                            element.rotation_degrees,
                            cx,
                        ))
                        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    Label::new(t!("settings.watermark.text.shadow").to_string())
                                        .text_sm(),
                                )
                                .child(
                                    Switch::new("watermark-text-shadow")
                                        .small()
                                        .checked(element.text.shadow)
                                        .accessibility_label(
                                            t!("settings.watermark.text.shadow").to_string(),
                                        )
                                        .on_change(cx.listener(|this, next: &bool, _, cx| {
                                            this.push_undo_snapshot();
                                            if let Some(el) = this.selected_element_mut() {
                                                el.text.shadow = *next;
                                            }
                                            this.refresh_preview(cx);
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    Label::new(t!("settings.watermark.text.stroke").to_string())
                                        .text_sm(),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(self.compact_number_input(
                                            4,
                                            t!("settings.watermark.text.stroke").to_string(),
                                            px(84.),
                                        ))
                                        .child(
                                            ColorPicker::new(&self.stroke_color)
                                                .with_size(px(22.))
                                                .accessibility_label(
                                                    t!("settings.watermark.text.stroke_color")
                                                        .to_string(),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    Label::new(
                                        t!("settings.watermark.text.background").to_string(),
                                    )
                                    .text_sm(),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .when(element.text.background, |row| {
                                            row.child(
                                                ColorPicker::new(&self.background_color)
                                                    .with_size(px(22.))
                                                    .accessibility_label(
                                                        t!("settings.watermark.text.background")
                                                            .to_string(),
                                                    ),
                                            )
                                        })
                                        .child(
                                            Switch::new("watermark-text-background")
                                                .small()
                                                .checked(element.text.background)
                                                .accessibility_label(
                                                    t!("settings.watermark.text.background")
                                                        .to_string(),
                                                )
                                                .on_change(cx.listener(
                                                    |this, next: &bool, _, cx| {
                                                        this.push_undo_snapshot();
                                                        if let Some(el) =
                                                            this.selected_element_mut()
                                                        {
                                                            el.text.background = *next;
                                                        }
                                                        this.refresh_preview(cx);
                                                    },
                                                )),
                                        ),
                                ),
                        )
                        .when(element.text.background, |this| {
                            this.child(
                                self.slider_field(
                                    3,
                                    t!("settings.watermark.text.background_opacity")
                                        .to_string()
                                        .into(),
                                    element.text.background_opacity,
                                    cx,
                                ),
                            )
                        })
                        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
                        .child(self.xy_row()),
                    WatermarkKind::Image => panel
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(if element.image.source.trim().is_empty() {
                                            t!("settings.watermark.image.none").to_string()
                                        } else {
                                            element.image.source.clone()
                                        }),
                                )
                                .child(
                                    Button::new("watermark-replace-image")
                                        .small()
                                        .outline()
                                        .label(t!("settings.watermark.image.replace").to_string())
                                        .on_click({
                                            let editor = editor.clone();
                                            let element_id = element.id.clone();
                                            move |_, _, cx| {
                                                replace_image(
                                                    editor.clone(),
                                                    element_id.clone(),
                                                    cx,
                                                );
                                            }
                                        }),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    Label::new(t!("settings.watermark.image_width_px").to_string())
                                        .text_sm(),
                                )
                                .child(self.compact_number_input(
                                    1,
                                    t!("settings.watermark.image_width_px").to_string(),
                                    px(110.),
                                )),
                        )
                        .child(
                            self.slider_field(
                                4,
                                t!("settings.watermark.image.corner_radius")
                                    .to_string()
                                    .into(),
                                element.image.corner_radius,
                                cx,
                            ),
                        )
                        .child(self.slider_field(
                            2,
                            t!("settings.watermark.opacity").to_string().into(),
                            element.opacity,
                            cx,
                        ))
                        .child(self.slider_field(
                            0,
                            t!("settings.watermark.rotation").to_string().into(),
                            element.rotation_degrees,
                            cx,
                        ))
                        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
                        .child(self.xy_row()),
                },
                None => panel
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t!("settings.watermark.editor.whole_desc").to_string()),
                    )
                    .child(
                        self.slider_field(
                            0,
                            t!("settings.watermark.editor.whole_rotation")
                                .to_string()
                                .into(),
                            self.preset.rotation_degrees,
                            cx,
                        ),
                    )
                    .child(
                        self.slider_field(
                            1,
                            t!("settings.watermark.editor.whole_scale")
                                .to_string()
                                .into(),
                            self.preset.scale,
                            cx,
                        ),
                    ),
            })
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
            )
            .into_any_element()
    }

    pub(super) fn xy_row(&self) -> AnyElement {
        h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .items_center()
                    .gap_1()
                    .child(Label::new("X").text_xs())
                    .child(self.compact_number_input(
                        2,
                        t!("settings.watermark.offset_x").to_string(),
                        px(92.),
                    )),
            )
            .child(
                h_flex()
                    .flex_1()
                    .items_center()
                    .gap_1()
                    .child(Label::new("Y").text_xs())
                    .child(self.compact_number_input(
                        3,
                        t!("settings.watermark.offset_y").to_string(),
                        px(92.),
                    )),
            )
            .into_any_element()
    }

    pub(super) fn compact_number_input(&self, index: usize, label: String, width: Pixels) -> AnyElement {
        NumberInput::new(&self.number_inputs[index])
            .small()
            .w(width)
            .accessibility_label(label)
            .into_any_element()
    }

    pub(super) fn slider_field(&self, index: usize, label: SharedString, value: f32, cx: &App) -> AnyElement {
        let field = SLIDER_FIELDS[index];
        let caption = match field {
            SliderField::Opacity | SliderField::BackgroundOpacity => {
                format!("{:.0}%", value * 100.0)
            }
            SliderField::Scale => format!("{value:.1}×"),
            SliderField::Rotation => format!("{value:.0}°"),
            SliderField::CornerRadius => {
                if value >= 49.5 {
                    t!("settings.watermark.image.corner_circle").to_string()
                } else {
                    format!("{value:.0}%")
                }
            }
        };
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(Label::new(label).text_sm())
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(caption),
                    ),
            )
            .child(Slider::new(&self.sliders[index]).w_full())
            .into_any_element()
    }
}
