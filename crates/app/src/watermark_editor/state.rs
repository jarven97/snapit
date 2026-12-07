use super::*;
use super::canvas::build_stamp_preview;

impl WatermarkEditor {
    pub(super) fn selected_index(&self) -> Option<usize> {
        let selected_id = self.selected_id.as_deref()?;
        self.preset
            .elements
            .iter()
            .position(|element| element.id == selected_id)
    }

    pub(super) fn selected_element(&self) -> Option<&WatermarkElement> {
        let index = self.selected_index()?;
        self.preset.elements.get(index)
    }

    pub(super) fn selected_element_mut(&mut self) -> Option<&mut WatermarkElement> {
        let index = self.selected_index()?;
        self.preset.elements.get_mut(index)
    }

    pub(super) fn push_undo_snapshot(&mut self) {
        self.push_specific_undo(self.preset.clone());
    }

    pub(super) fn push_specific_undo(&mut self, snapshot: WatermarkPreset) {
        if self.undo_stack.last() == Some(&snapshot) {
            return;
        }
        self.undo_stack.push(snapshot);
        if self.undo_stack.len() > MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub(super) fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(previous) = self.undo_stack.pop() else {
            return;
        };
        self.redo_stack.push(self.preset.clone());
        self.preset = previous;
        self.slider_undo_snapshot = None;
        self.ensure_valid_selection();
        self.gesture = None;
        self.layout_drag = None;
        self.snap_guides.clear();
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        self.undo_stack.push(self.preset.clone());
        self.preset = next;
        self.slider_undo_snapshot = None;
        self.ensure_valid_selection();
        self.gesture = None;
        self.layout_drag = None;
        self.snap_guides.clear();
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn ensure_valid_selection(&mut self) {
        if let Some(id) = &self.selected_id
            && self.preset.elements.iter().any(|el| &el.id == id)
        {
            return;
        }
        self.selected_id = self.preset.elements.first().map(|el| el.id.clone());
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        let watermark = &AppSettings::get(cx).watermark;
        match self.template_id.as_deref() {
            Some(id) => watermark.templates.get(id).is_none_or(|template| {
                self.preset != template.preset || self.fallback_name.trim() != template.name
            }),
            None => !self.preset.elements.is_empty() || !self.fallback_name.trim().is_empty(),
        }
    }

    pub(super) fn apply_draft(
        &mut self,
        template_id: Option<String>,
        name: String,
        preset: WatermarkPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.template_id = template_id;
        self.fallback_name = name;
        self.preset = preset;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.slider_undo_snapshot = None;
        self.gesture = None;
        self.error = None;
        self.name_error = None;
        self.selected_id = self.preset.elements.first().map(|el| el.id.clone());
        self.ensure_valid_selection();
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
        if self.mode == EditorMode::Layout {
            self.refresh_layout_preview(cx);
        }
        cx.notify();
    }

    pub(super) fn load_saved_template(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(template) = AppSettings::get(cx).watermark.templates.get(id).cloned() else {
            return;
        };
        self.apply_draft(
            Some(id.to_string()),
            template.name,
            template.preset,
            window,
            cx,
        );
    }

    pub(super) fn apply_template_action(
        &mut self,
        action: TemplateAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            TemplateAction::Load(id) => self.load_saved_template(&id, window, cx),
            TemplateAction::New => {
                let name = AppSettings::get(cx)
                    .watermark
                    .unique_template_name("Watermark");
                self.apply_draft(None, name, WatermarkStarter::Blank.preset(), window, cx);
            }
            TemplateAction::Duplicate => {
                let preset = self.preset.clone();
                let name = AppSettings::get(cx)
                    .watermark
                    .next_duplicate_name(&self.fallback_name);
                self.apply_draft(None, name, preset, window, cx);
            }
            TemplateAction::Delete(id) => {
                AppSettings::update(cx, |config| {
                    config.watermark.delete_template(&id);
                });
                self.load_saved_template(WatermarkConfig::DEFAULT_TEMPLATE_ID, window, cx);
            }
        }
    }

    pub(super) fn confirm_discard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: TemplateAction,
    ) {
        if !self.is_dirty(cx) {
            self.apply_template_action(action, window, cx);
            return;
        }
        // The select committed the new highlight before emitting Confirm. If the
        // user cancels, put it back on the template that is actually loaded.
        self.sync_controls(window, cx);
        let editor = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let editor = editor.clone();
            let action = action.clone();
            alert
                .title(t!("settings.watermark.editor.unsaved_title").to_string())
                .description(t!("settings.watermark.editor.unsaved_desc").to_string())
                .show_cancel(true)
                .ok_text(t!("settings.watermark.editor.discard").to_string())
                .on_ok(move |_, window, cx| {
                    editor.update(cx, |this, cx| {
                        this.apply_template_action(action.clone(), window, cx);
                    });
                    true
                })
        });
    }

    pub(super) fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.template_id.clone() else {
            return;
        };
        if id == WatermarkConfig::DEFAULT_TEMPLATE_ID {
            return;
        }
        let name = self.fallback_name.clone();
        let editor = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let editor = editor.clone();
            let id = id.clone();
            alert
                .title(
                    t!(
                        "settings.watermark.template.delete_title",
                        name = name.clone()
                    )
                    .to_string(),
                )
                .description(t!("settings.watermark.template.delete_desc").to_string())
                .confirm()
                .ok_text(t!("settings.watermark.template.delete").to_string())
                .on_ok(move |_, window, cx| {
                    editor.update(cx, |this, cx| {
                        this.apply_template_action(TemplateAction::Delete(id.clone()), window, cx);
                    });
                    true
                })
        });
    }

    pub(super) fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing_controls = true;
        if self.name_input.read(cx).value() != self.fallback_name {
            self.name_input.update(cx, |input, cx| {
                input.set_value(self.fallback_name.clone(), window, cx);
            });
        }
        let selected_value = self.template_id.clone().unwrap_or_default();
        if self.template_select.read(cx).selected_value() != Some(&selected_value) {
            self.template_select.update(cx, |state, cx| {
                state.set_selected_value(&selected_value, window, cx);
            });
        }
        if self.mode == EditorMode::Layout {
            let slider_values = [self.preset.rotation_degrees, self.preset.scale];
            for (index, value) in slider_values.into_iter().enumerate() {
                self.sliders[index].update(cx, |slider, cx| {
                    if (slider.value().end() - value).abs() > 0.0001 {
                        slider.set_value(value, window, cx);
                    }
                });
            }
        } else if let Some(element) = self.selected_element().cloned() {
            if self.text_input.read(cx).value() != element.text.content {
                self.text_input.update(cx, |input, cx| {
                    input.set_value(element.text.content.clone(), window, cx);
                });
            }
            let sync_picker = |picker: &Entity<ColorPickerState>,
                               rgb_u32: u32,
                               window: &mut Window,
                               cx: &mut Context<Self>| {
                let target_color = Hsla::from(rgb(rgb_u32));
                if picker.read(cx).value() != Some(target_color) {
                    picker.update(cx, |state, cx| state.set_value(target_color, window, cx));
                }
            };
            sync_picker(&self.color, element.text.color, window, cx);
            sync_picker(&self.stroke_color, element.text.stroke_color, window, cx);
            sync_picker(
                &self.background_color,
                element.text.background_color,
                window,
                cx,
            );

            let slider_values = [
                element.rotation_degrees,
                self.preset.scale,
                element.opacity,
                element.text.background_opacity,
                element.image.corner_radius,
            ];
            for (index, value) in slider_values.into_iter().enumerate() {
                self.sliders[index].update(cx, |slider, cx| {
                    if (slider.value().end() - value).abs() > 0.0001 {
                        slider.set_value(value, window, cx);
                    }
                });
            }

            let numbers = [
                element.text.font_size as f64,
                element.image.width as f64,
                element.x as f64,
                element.y as f64,
                element.text.stroke_width as f64,
            ];
            for (index, value) in numbers.into_iter().enumerate() {
                if (self.shown_numbers[index] - value).abs() > 0.001 {
                    self.shown_numbers[index] = value;
                    self.number_inputs[index].update(cx, |input, cx| {
                        input.set_value(format_number(value), window, cx);
                    });
                }
            }
        } else {
            let slider_values = [self.preset.rotation_degrees, self.preset.scale];
            for (index, value) in slider_values.into_iter().enumerate() {
                self.sliders[index].update(cx, |slider, cx| {
                    if (slider.value().end() - value).abs() > 0.0001 {
                        slider.set_value(value, window, cx);
                    }
                });
            }
        }
        let layout_numbers = [
            (5, self.preset.margin_x as f64),
            (6, self.preset.margin_y as f64),
            (7, self.preset.tile_spacing_x as f64),
            (8, self.preset.tile_spacing_y as f64),
        ];
        for (index, value) in layout_numbers {
            if (self.shown_numbers[index] - value).abs() > 0.001 {
                self.shown_numbers[index] = value;
                self.number_inputs[index].update(cx, |input, cx| {
                    input.set_value(format_number(value), window, cx);
                });
            }
        }
        self.syncing_controls = false;
    }

    pub(super) fn set_mode(&mut self, mode: EditorMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.gesture = None;
        self.layout_drag = None;
        self.slider_undo_snapshot = None;
        self.snap_guides.clear();
        self.sync_controls(window, cx);
        if mode == EditorMode::Layout {
            self.refresh_layout_preview(cx);
        }
        self.canvas_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        self.requested_preview_revision = self.requested_preview_revision.wrapping_add(1);
        self.preview_pending = true;
        self.preview_error = None;
        if !self.preview_worker_running {
            self.preview_worker_running = true;
            self.preview_task = Some(cx.spawn(
                async move |this: WeakEntity<Self>, cx: &mut AsyncApp| loop {
                    let next = this.update(cx, |editor, cx| {
                        let revision = editor.requested_preview_revision;
                        let preset = editor.preset.clone();
                        let image_dir = AppSettings::watermark_dir(cx).to_path_buf();
                        (revision, preset, image_dir)
                    });
                    let Ok((revision, preset, image_dir)) = next else {
                        break;
                    };
                    let result = cx
                        .background_spawn(async move { build_stamp_preview(&preset, &image_dir) })
                        .await;
                    let keep_going = this.update(cx, |editor, cx| {
                        let up_to_date = editor.requested_preview_revision == revision;
                        if up_to_date {
                            editor.preview_pending = false;
                            editor.preview_worker_running = false;
                        }
                        match result {
                            Ok(preview) => {
                                editor.preview_revision = revision;
                                editor.preview = Some(preview);
                                editor.preview_error = None;
                            }
                            Err(error) if up_to_date => {
                                log::warn!("watermark stamp preview failed: {error}");
                                editor.preview_error = Some(error);
                            }
                            Err(_) => {}
                        }
                        cx.notify();
                        !up_to_date
                    });
                    if !matches!(keep_going, Ok(true)) {
                        break;
                    }
                },
            ));
        }
        if self.mode == EditorMode::Layout {
            self.refresh_layout_preview(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn refresh_layout_preview(&mut self, cx: &mut Context<Self>) {
        self.requested_layout_preview_revision =
            self.requested_layout_preview_revision.wrapping_add(1);
        self.layout_preview_error = None;
        if !self.layout_preview_worker_running {
            self.layout_preview_worker_running = true;
            self.layout_preview_task = Some(cx.spawn(
                async move |this: WeakEntity<Self>, cx: &mut AsyncApp| loop {
                    let next = this.update(cx, |editor, cx| {
                        let revision = editor.requested_layout_preview_revision;
                        let target = editor.target;
                        let mut preset = editor.preset.clone();
                        preset.normalize_element_origins();
                        preset.sanitize();
                        let image_dir = AppSettings::watermark_dir(cx).to_path_buf();
                        (revision, target, preset, image_dir)
                    });
                    let Ok((revision, target, preset, image_dir)) = next else {
                        break;
                    };
                    let result = cx
                        .background_spawn(async move {
                            crate::settings_view::build_watermark_preview_scaled(
                                target,
                                &preset,
                                &image_dir,
                                PREVIEW_SCALE,
                            )
                        })
                        .await;
                    let keep_going = this.update(cx, |editor, cx| {
                        let up_to_date = editor.requested_layout_preview_revision == revision;
                        if up_to_date {
                            editor.layout_preview_worker_running = false;
                        }
                        match result {
                            Ok(image) => {
                                editor.layout_preview_revision = revision;
                                editor.layout_preview = Some(image);
                                editor.layout_preview_error = None;
                            }
                            Err(error) if up_to_date => {
                                log::warn!("watermark layout preview failed: {error}");
                                editor.layout_preview_error = Some(error);
                            }
                            Err(_) => {}
                        }
                        cx.notify();
                        !up_to_date
                    });
                    if !matches!(keep_going, Ok(true)) {
                        break;
                    }
                },
            ));
        }
        cx.notify();
    }

    pub(super) fn set_number(&mut self, field: NumberField, value: f64) {
        let value = value as f32;
        match field {
            NumberField::MarginX => {
                self.preset.margin_x = value.clamp(0.0, 2048.0);
                return;
            }
            NumberField::MarginY => {
                self.preset.margin_y = value.clamp(0.0, 2048.0);
                return;
            }
            NumberField::TileSpacingX => {
                self.preset.tile_spacing_x = value.clamp(8.0, 4096.0);
                return;
            }
            NumberField::TileSpacingY => {
                self.preset.tile_spacing_y = value.clamp(8.0, 4096.0);
                return;
            }
            _ => {}
        }
        let Some(element) = self.selected_element_mut() else {
            return;
        };
        match field {
            NumberField::FontSize => {
                element.text.font_size = value.clamp(8.0, 256.0);
                element.scale = 1.0;
            }
            NumberField::ImageWidth => {
                element.image.width = value.clamp(8.0, 2048.0);
                element.scale = 1.0;
            }
            NumberField::OffsetX => element.x = value.clamp(-4096.0, 4096.0),
            NumberField::OffsetY => element.y = value.clamp(-4096.0, 4096.0),
            NumberField::StrokeWidth => element.text.stroke_width = value.clamp(0.0, 12.0),
            NumberField::MarginX
            | NumberField::MarginY
            | NumberField::TileSpacingX
            | NumberField::TileSpacingY => {}
        }
    }

    pub(super) fn set_slider(&mut self, field: SliderField, value: f32) {
        if self.mode == EditorMode::Layout {
            match field {
                SliderField::Rotation => self.preset.rotation_degrees = value.clamp(-180.0, 180.0),
                SliderField::Scale => self.preset.scale = value.clamp(0.1, 8.0),
                _ => {}
            }
            return;
        }
        if let Some(element) = self.selected_element_mut() {
            match field {
                SliderField::Rotation => element.rotation_degrees = value.clamp(-180.0, 180.0),
                SliderField::Scale => self.preset.scale = value.clamp(0.1, 8.0),
                SliderField::Opacity => element.opacity = value.clamp(0.0, 1.0),
                SliderField::BackgroundOpacity => {
                    element.text.background_opacity = value.clamp(0.0, 1.0)
                }
                SliderField::CornerRadius => element.image.corner_radius = value.clamp(0.0, 50.0),
            }
        } else {
            match field {
                SliderField::Rotation => self.preset.rotation_degrees = value.clamp(-180.0, 180.0),
                SliderField::Scale => self.preset.scale = value.clamp(0.1, 8.0),
                _ => {}
            }
        }
    }


    pub(super) fn preview_is_fresh(&self) -> bool {
        self.preview.is_some()
            && !self.preview_pending
            && self.preview_revision == self.requested_preview_revision
            && self.preview_error.is_none()
    }

    pub(super) fn can_save(&self) -> bool {
        preset_is_valid(&self.preset) && self.preview_is_fresh()
    }

    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.preview_is_fresh() {
            cx.notify();
            return false;
        }
        if self.preset.elements.is_empty() {
            self.error = Some(t!("settings.watermark.elements.required").to_string());
            cx.notify();
            return false;
        }
        for element in &self.preset.elements {
            if element.kind == WatermarkKind::Text && element.text.content.trim().is_empty() {
                self.error = Some(t!("settings.watermark.text.required").to_string());
                cx.notify();
                return false;
            }
            if element.kind == WatermarkKind::Image && element.image.source.trim().is_empty() {
                self.error = Some(t!("settings.watermark.image.required").to_string());
                cx.notify();
                return false;
            }
        }
        let name = self.fallback_name.trim().to_string();
        if name.is_empty() {
            self.name_error = Some(t!("settings.watermark.template.name_required").to_string());
            cx.notify();
            return false;
        }
        if AppSettings::get(cx)
            .watermark
            .template_name_exists(&name, self.template_id.as_deref())
        {
            self.name_error =
                Some(t!("settings.watermark.template.name_exists", name = name).to_string());
            cx.notify();
            return false;
        }
        self.name_error = None;

        let design = self.preset.clone();
        let template_id = self.template_id.clone();
        let mut saved_id = template_id.clone();
        AppSettings::update(cx, |config| {
            if let Some(id) = template_id.as_deref() {
                config.watermark.rename_template(id, name.clone());
            }
            saved_id = Some(
                config
                    .watermark
                    .save_template_design(template_id, name, design),
            );
        });
        self.template_id = saved_id.clone();
        if let Some(id) = saved_id.as_deref()
            && let Some(saved) = AppSettings::get(cx).watermark.templates.get(id).cloned()
        {
            self.fallback_name = saved.name;
            self.preset = saved.preset;
            self.sync_controls(window, cx);
        }
        let retained = AppSettings::get(cx)
            .watermark
            .templates
            .values()
            .flat_map(|template| watermark_image_references(&template.preset))
            .collect();
        self.pending_assets.cleanup(&retained);
        log::info!(
            "watermark stamp design saved: target={} template={:?} elements={}",
            self.target.as_str(),
            self.template_id,
            self.preset.elements.len()
        );
        true
    }

}
