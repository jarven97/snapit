use super::*;

impl Controller {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_image_editor(
        &mut self,
        image: ImageSource,
        hdr: Option<Arc<HdrImage>>,
        scale: f32,
        display_id: Option<gpui_kit::DisplayId>,
        shapes: Arc<Vec<Shape>>,
        initial_crop_mode: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_image_editor_inner(
            image,
            hdr,
            scale,
            display_id,
            shapes,
            initial_crop_mode,
            false,
            cx,
        );
    }

    pub(crate) fn open_image_editor_from_history(
        &mut self,
        image: ImageSource,
        scale: f32,
        display_id: Option<gpui_kit::DisplayId>,
        cx: &mut Context<Self>,
    ) {
        self.open_image_editor_inner(
            image,
            None,
            scale,
            display_id,
            Arc::new(Vec::new()),
            true,
            true,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_image_editor_inner(
        &mut self,
        image: ImageSource,
        hdr: Option<Arc<HdrImage>>,
        scale: f32,
        display_id: Option<gpui_kit::DisplayId>,
        shapes: Arc<Vec<Shape>>,
        initial_crop_mode: bool,
        already_recorded: bool,
        cx: &mut Context<Self>,
    ) {
        // The editor does not read the controller while it is constructed, so
        // open it synchronously and handle failure before this update returns.
        // Deferring used to silently lose the image after teardown.
        self.pending_restore_app = None;
        match crate::image_editor::open(
            image,
            hdr,
            scale,
            display_id,
            shapes,
            initial_crop_mode,
            already_recorded,
            cx,
        ) {
            Ok(handle) => {
                self.image_editors.push(handle);
                self.sync_dock_visible(cx);
                #[cfg(target_os = "macos")]
                crate::overlay::activate_app_single_window();
                #[cfg(not(target_os = "macos"))]
                cx.activate(true);
            }
            Err(err) => {
                log::error!("failed to open scroll editor: {err:#}");
                self.fail(
                    t!(
                        "controller.scroll_failed",
                        error = format!("editor: {err:#}")
                    )
                    .to_string(),
                    cx,
                );
            }
        }
    }

    pub fn open_watermark_editor(
        &mut self,
        target: snapit_store::WatermarkTarget,
        template_id: Option<String>,
        initial_preset: snapit_store::WatermarkPreset,
        display_id: Option<gpui_kit::DisplayId>,
        cx: &mut Context<Self>,
    ) {
        let previous = self.watermark_editor.take();
        let controller = cx.entity();
        cx.defer(move |cx| {
            if let Some(prev) = previous {
                prev.update(cx, |_, window, _| crate::overlay::close_window(window))
                    .ok();
            }
            match crate::watermark_editor::open_window(
                target,
                template_id,
                initial_preset,
                display_id,
                cx,
            ) {
                Ok(handle) => {
                    controller.update(cx, |this, cx| {
                        this.pending_restore_app = None;
                        this.watermark_editor = Some(handle);
                        this.sync_dock_visible(cx);
                    });
                    #[cfg(target_os = "macos")]
                    crate::overlay::activate_app_single_window();
                    #[cfg(not(target_os = "macos"))]
                    cx.activate(true);
                }
                Err(err) => {
                    log::error!("failed to open watermark editor: {err:#}");
                }
            }
        });
    }

    /// macOS: the Dock icon is visible only while a panel or editor window is open.
    pub(super) fn sync_dock_visible(&self, cx: &mut App) {
        let open = cx.windows();
        let any_panel = self.panels.iter().any(|slot| {
            slot.handle.is_some_and(|handle| {
                open.iter()
                    .any(|window| window.window_id() == handle.window_id())
            })
        });
        let any_editor = self.image_editors.iter().any(|handle| {
            open.iter()
                .any(|window| window.window_id() == handle.window_id())
        });
        let has_watermark_editor = self.watermark_editor.is_some_and(|handle| {
            open.iter()
                .any(|window| window.window_id() == handle.window_id())
        });
        appearance::set_dock_visible(any_panel || any_editor || has_watermark_editor, cx);
    }

    /// Retitle open panels after the UI language changes.
    pub fn refresh_titles(&self, cx: &mut App) {
        for (panel, slot) in Panel::ALL.into_iter().zip(&self.panels) {
            let Some(handle) = slot.handle else {
                continue;
            };
            let title = panel_title(panel);
            handle
                .update(cx, |_, window, _| window.set_window_title(&title))
                .ok();
        }
        let editor_title = t!("image_editor.title").to_string();
        for handle in &self.image_editors {
            handle
                .update(cx, |_, window, _| window.set_window_title(&editor_title))
                .ok();
        }
        if let Some(handle) = self.watermark_editor {
            let watermark_title = t!("settings.watermark.editor.title").to_string();
            handle
                .update(cx, |_, window, _| window.set_window_title(&watermark_title))
                .ok();
        }
    }

    /// Focus Settings directly on `page`, opening it if needed.
    pub fn open_settings_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        let live: Vec<_> = cx
            .windows()
            .iter()
            .map(|window| window.window_id())
            .collect();
        let slot = &mut self.panels[Panel::Settings as usize];
        if slot
            .handle
            .is_some_and(|handle| !live.contains(&handle.window_id()))
        {
            slot.handle = None;
            self.settings_view = None;
        }
        if let Some(handle) = slot.handle.take()
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            slot.handle = Some(handle);
            self.pending_restore_app = None;
            if let Some(view) = self.settings_view.as_ref().and_then(WeakEntity::upgrade) {
                view.update(cx, |view, cx| view.select_page(page, cx));
            }
            #[cfg(target_os = "macos")]
            crate::overlay::activate_app_single_window();
            #[cfg(not(target_os = "macos"))]
            cx.activate(true);
            cx.notify();
            return;
        }
        self.pending_settings_page = Some(page);
        self.open_panel(Panel::Settings, cx);
    }

    /// Focus `panel`'s window, opening it if needed.
    pub fn open_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        // Trust the live window list, not the slot: a window that was closed a
        // moment ago can still leave its handle behind, and "reactivating" it
        // would silently drop the open request (no panel, no refresh).
        let live: Vec<_> = cx
            .windows()
            .iter()
            .map(|window| window.window_id())
            .collect();
        let slot = &mut self.panels[panel as usize];
        if slot
            .handle
            .is_some_and(|handle| !live.contains(&handle.window_id()))
        {
            slot.handle = None;
            if panel == Panel::Settings {
                self.settings_view = None;
            }
        }
        if let Some(handle) = slot.handle.take()
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            slot.handle = Some(handle);
            self.pending_restore_app = None;
            #[cfg(target_os = "macos")]
            crate::overlay::activate_app_single_window();
            #[cfg(not(target_os = "macos"))]
            cx.activate(true);
            // The panel keeps the previous run's content; tell its view the
            // controller changed so a repeated capture refreshes in place
            // instead of waiting for the next result to land.
            cx.notify();
            return;
        }
        if slot.pending {
            return;
        }
        slot.pending = true;
        let controller = cx.entity();
        let display_id = self.last_display_id;
        let initial_settings_page = (panel == Panel::Settings)
            .then(|| self.pending_settings_page.take())
            .flatten()
            .unwrap_or_default();
        // `open_window` renders immediately and the views read the controller,
        // so it must run after this update has released the controller.
        cx.defer(move |cx| {
            let opened =
                open_panel_window(panel, controller.clone(), display_id, initial_settings_page, cx)
                    .inspect_err(|err| log::error!("failed to open {panel:?} window: {err:#}"))
                    .ok();
            controller.update(cx, |this, cx| {
                this.pending_restore_app = None;
                let slot = &mut this.panels[panel as usize];
                slot.pending = false;
                if let Some((handle, settings_view)) = opened {
                    slot.handle = Some(handle);
                    if panel == Panel::Settings {
                        this.settings_view = settings_view;
                    }
                } else {
                    slot.handle = None;
                }
                this.sync_dock_visible(cx);
            });
            #[cfg(target_os = "macos")]
            crate::overlay::activate_app_single_window();
            #[cfg(not(target_os = "macos"))]
            cx.activate(true);
        });
    }

}

fn open_panel_window(
    panel: Panel,
    controller: Entity<Controller>,
    display_id: Option<gpui_kit::DisplayId>,
    initial_settings_page: SettingsPage,
    cx: &mut App,
) -> Result<(AnyWindowHandle, Option<WeakEntity<SettingsView>>)> {
    let (window_size, min_size) = match panel {
        Panel::Ocr => (size(px(480.), px(420.)), size(px(360.), px(280.))),
        Panel::Settings => (size(px(860.), px(640.)), size(px(620.), px(440.))),
        Panel::History => (size(px(640.), px(640.)), size(px(480.), px(360.))),
        Panel::Permissions => (size(px(520.), px(360.)), size(px(420.), px(280.))),
        Panel::Update => (size(px(520.), px(460.)), size(px(420.), px(360.))),
    };
    // `WindowBounds::centered` hardcodes `None` for the display, which resolves
    // to the primary screen. Centre on the display we were told about and pass
    // the same id to the window, otherwise panels and their notifications show
    // up on the wrong monitor.
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            display_id,
            window_size,
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(panel_title(panel).into()),
            ..Default::default()
        }),
        window_min_size: Some(min_size),
        display_id,
        ..Default::default()
    };
    let opened = match panel {
        Panel::Ocr => {
            let handle = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| OcrView::new(controller, window, cx))
            })?
            .0;
            (handle, None)
        }
        Panel::Settings => {
            let (handle, view) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| SettingsView::new_with_page(initial_settings_page, window, cx))
            })?;
            (handle, Some(view.downgrade()))
        }
        Panel::History => {
            let handle = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| HistoryView::new(window, cx))
            })?
            .0;
            (handle, None)
        }
        Panel::Permissions => {
            let handle = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| PermissionView::new(controller, window, cx))
            })?
            .0;
            (handle, None)
        }
        Panel::Update => {
            let handle = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| UpdateView::new(window, cx))
            })?
            .0;
            (handle, None)
        }
    };
    Ok(opened)
}

