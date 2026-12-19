use super::*;
use super::canvas::apply_align_op;

impl WatermarkEditor {
    pub(super) fn select_element(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_id == id {
            return;
        }
        self.selected_id = id;
        self.slider_undo_snapshot = None;
        self.gesture = None;
        self.snap_guides.clear();
        self.sync_controls(window, cx);
        cx.notify();
    }

    pub(super) fn next_element_position(&self) -> (f32, f32) {
        if self.preset.elements.is_empty() {
            return (0.0, 0.0);
        }
        if let Some(preview) = &self.preview {
            let (ox, oy) = preview.origin;
            let (_, h) = preview.logical_size;
            return (ox.round(), (oy + h + 12.0).round());
        }
        let max_y = self
            .preset
            .elements
            .iter()
            .map(|el| el.y)
            .fold(f32::NEG_INFINITY, f32::max);
        (0.0, max_y + 36.0)
    }

    pub(super) fn add_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preset.elements.len() >= WatermarkPreset::MAX_ELEMENTS {
            return;
        }
        self.push_undo_snapshot();
        let id = self.preset.next_element_id();
        let (x, y) = self.next_element_position();
        let mut element = WatermarkElement::new_text(id.clone(), "SnapIt");
        element.x = x;
        element.y = y;
        self.preset.elements.push(element);
        self.selected_id = Some(id);
        self.error = None;
        self.sync_controls(window, cx);
        self.text_focus.focus(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn apply_starter(
        &mut self,
        starter: WatermarkStarter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_undo_snapshot();
        let next = starter.preset();
        self.preset.elements = next.elements;
        self.preset.rotation_degrees = next.rotation_degrees;
        self.preset.scale = next.scale;
        self.selected_id = self.preset.elements.first().map(|el| el.id.clone());
        self.error = None;
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn insert_text_variable(&mut self, token: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(element) = self.selected_element() else {
            return;
        };
        if element.kind != WatermarkKind::Text {
            return;
        }
        self.push_undo_snapshot();
        self.syncing_controls = true;
        self.text_input.update(cx, |input, cx| {
            input.insert(token.to_string(), window, cx);
        });
        let updated = self.text_input.read(cx).value().to_string();
        self.syncing_controls = false;
        if let Some(element) = self.selected_element_mut() {
            element.text.content = updated;
        }
        self.error = None;
        self.refresh_preview(cx);
    }

    pub(super) fn duplicate_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preset.elements.len() >= WatermarkPreset::MAX_ELEMENTS {
            return;
        }
        let Some(index) = self.selected_index() else {
            return;
        };
        self.push_undo_snapshot();
        let mut cloned = self.preset.elements[index].clone();
        cloned.id = self.preset.next_element_id();
        cloned.x = (cloned.x + 16.0).clamp(-4096.0, 4096.0);
        cloned.y = (cloned.y + 16.0).clamp(-4096.0, 4096.0);
        let new_id = cloned.id.clone();
        self.preset.elements.insert(index + 1, cloned);
        self.selected_id = Some(new_id);
        self.error = None;
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn move_selected_layer(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let target = index as isize + delta;
        if target < 0 || target >= self.preset.elements.len() as isize {
            return;
        }
        self.push_undo_snapshot();
        self.preset.elements.swap(index, target as usize);
        self.refresh_preview(cx);
    }

    pub(super) fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        self.push_undo_snapshot();
        self.preset.elements.remove(index);
        self.selected_id = if self.preset.elements.is_empty() {
            None
        } else {
            let next_index = index.min(self.preset.elements.len() - 1);
            Some(self.preset.elements[next_index].id.clone())
        };
        self.gesture = None;
        self.snap_guides.clear();
        self.error = None;
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn nudge_selected(&mut self, dx: f32, dy: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_element().is_none() {
            return;
        }
        self.push_undo_snapshot();
        if let Some(element) = self.selected_element_mut() {
            element.x = (element.x + dx).clamp(-4096.0, 4096.0);
            element.y = (element.y + dy).clamp(-4096.0, 4096.0);
        }
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn align_all(&mut self, op: AlignOp, window: &mut Window, cx: &mut Context<Self>) {
        if self.preset.elements.len() < 2 {
            return;
        }
        let Some(preview) = &self.preview else {
            return;
        };
        let scale = self.preset.scale.max(0.1);
        let sizes: Vec<(f32, f32)> = self
            .preset
            .elements
            .iter()
            .map(|el| {
                preview
                    .element_bounds
                    .iter()
                    .find(|(id, _)| id == &el.id)
                    .map_or((48.0, 24.0), |(_, b)| (b.width / scale, b.height / scale))
            })
            .collect();
        self.push_undo_snapshot();
        apply_align_op(&mut self.preset.elements, &sizes, op);
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn import_image_paths(&mut self, paths: &[std::path::PathBuf], dir: &Path) {
        let mut last_id = None;
        for path in paths {
            if self.preset.elements.len() >= WatermarkPreset::MAX_ELEMENTS {
                break;
            }
            match crate::watermark_preview::import_watermark_image(path, dir) {
                Ok((source, natural_w, _)) => {
                    self.pending_assets.track(dir, source.clone());
                    if last_id.is_none() {
                        self.push_undo_snapshot();
                    }
                    let id = self.preset.next_element_id();
                    let (x, y) = next_staggered_offset(self);
                    let width = initial_image_width(natural_w);
                    let mut element = WatermarkElement::new_image(id.clone(), source, width);
                    element.x = x;
                    element.y = y;
                    self.preset.elements.push(element);
                    last_id = Some(id);
                    self.error = None;
                }
                Err(err) => {
                    let message = format!("{err:#}");
                    log::warn!("watermark image import failed: {message}");
                    self.error = Some(message);
                    break;
                }
            }
        }
        if let Some(id) = last_id {
            self.selected_id = Some(id);
        }
    }

    pub(super) fn on_drop_files(
        &mut self,
        dropped: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dropped.paths().is_empty() {
            return;
        }
        let dir = self.host.watermark_dir(cx);
        self.import_image_paths(dropped.paths(), &dir);
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
    }

    pub(super) fn paste_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let dir = self.host.watermark_dir(cx);
        let mut changed = false;
        for entry in item.entries() {
            if self.preset.elements.len() >= WatermarkPreset::MAX_ELEMENTS {
                break;
            }
            match entry {
                ClipboardEntry::Image(image) => {
                    match crate::watermark_preview::import_watermark_image_bytes(&image.bytes, &dir)
                    {
                        Ok((source, natural_w, _)) => {
                            self.pending_assets.track(&dir, source.clone());
                            if !changed {
                                self.push_undo_snapshot();
                            }
                            let id = self.preset.next_element_id();
                            let (x, y) = next_staggered_offset(self);
                            let mut element = WatermarkElement::new_image(
                                id.clone(),
                                source,
                                initial_image_width(natural_w),
                            );
                            element.x = x;
                            element.y = y;
                            self.preset.elements.push(element);
                            self.selected_id = Some(id);
                            self.error = None;
                            changed = true;
                        }
                        Err(err) => {
                            self.error = Some(format!("{err:#}"));
                        }
                    }
                }
                ClipboardEntry::ExternalPaths(ExternalPaths(paths)) => {
                    let before = self.preset.elements.len();
                    self.import_image_paths(paths, &dir);
                    if self.preset.elements.len() != before {
                        changed = true;
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if changed || self.error.is_some() {
            self.sync_controls(window, cx);
            self.refresh_preview(cx);
        }
    }

}

pub(super) fn add_images(editor: Entity<WatermarkEditor>, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some(t!("settings.watermark.image.pick").to_string().into()),
    });
    cx.spawn(async move |cx| {
        let Some(paths) = picked.await.ok().and_then(Result::ok).flatten() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        cx.update(|cx| {
            let dir = editor.read(cx).host.watermark_dir(cx);
            let window_handle = editor.read(cx).window_handle;
            let _ = window_handle.update(cx, |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.import_image_paths(&paths, &dir);
                    editor.sync_controls(window, cx);
                    editor.refresh_preview(cx);
                });
            });
        });
    })
    .detach();
}

pub(super) fn replace_image(editor: Entity<WatermarkEditor>, element_id: String, cx: &mut App) {
    let editor = editor.downgrade();
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(t!("settings.watermark.image.pick").to_string().into()),
    });
    cx.spawn(async move |cx| {
        let Some(path) = picked
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .and_then(|paths| paths.into_iter().next())
        else {
            return;
        };
        let Ok(dir) = editor.read_with(cx, |editor, cx| editor.host.watermark_dir(cx)) else {
            return;
        };
        let import = cx.background_spawn({
            let path = path.clone();
            let dir = dir.clone();
            async move { crate::watermark_preview::import_watermark_image(&path, &dir) }
        });
        let result = import.await;
        if let Ok((source, _, _)) = &result
            && editor
                .update(cx, |editor, _| {
                    editor.pending_assets.track(&dir, source.clone());
                })
                .is_err()
        {
            let _ = std::fs::remove_file(dir.join(source));
            return;
        }
        cx.update(|cx| {
            let Ok(window_handle) = editor.update(cx, |editor, _| editor.window_handle) else {
                return;
            };
            if !window_handle
                .update(cx, |_, window, cx| {
                    editor
                        .update(cx, |editor, cx| match result {
                            Ok((source, natural_w, _)) => {
                                editor.push_undo_snapshot();
                                if let Some(element) = editor
                                    .preset
                                    .elements
                                    .iter_mut()
                                    .find(|el| el.id == element_id)
                                {
                                    element.kind = WatermarkKind::Image;
                                    element.image.source = source;
                                    element.image.width = initial_image_width(natural_w);
                                    element.scale = 1.0;
                                }
                                editor.error = None;
                                editor.sync_controls(window, cx);
                                editor.refresh_preview(cx);
                            }
                            Err(err) => {
                                let message = format!("{err:#}");
                                log::warn!("watermark image import failed: {message}");
                                editor.error = Some(message);
                                cx.notify();
                            }
                        })
                        .is_ok()
                })
                .is_ok_and(|applied| applied)
            {
                let _ = editor.update(cx, |editor, _| {
                    let retained = watermark_retained_references(
                        &editor.preset,
                        &editor.undo_stack,
                        &editor.redo_stack,
                        editor.slider_undo_snapshot.as_ref(),
                    );
                    editor.pending_assets.cleanup(&retained);
                });
            }
        });
    })
    .detach();
}

pub(super) fn next_staggered_offset(editor: &WatermarkEditor) -> (f32, f32) {
    if editor.preset.elements.is_empty() {
        return (0.0, 0.0);
    }
    let count = editor.preset.elements.len() as f32;
    let (_, base_y) = editor.next_element_position();
    ((count - 1.0) * 8.0, base_y)
}

pub(super) fn initial_image_width(natural_width: u32) -> f32 {
    if natural_width <= 160 {
        (natural_width as f32).clamp(16.0, 160.0)
    } else {
        120.0
    }
}

