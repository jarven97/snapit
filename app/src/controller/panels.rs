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

    pub(crate) fn open_image_editor_from_pin(
        &mut self,
        image: ImageSource,
        hdr: Option<Arc<HdrImage>>,
        scale: f32,
        display_id: Option<gpui_kit::DisplayId>,
        cx: &mut Context<Self>,
    ) {
        self.open_image_editor_inner(
            image,
            hdr,
            scale,
            display_id,
            Arc::new(Vec::new()),
            false,
            true,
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
        let task = crate::image_editor::open(
            image,
            hdr,
            scale,
            display_id,
            shapes,
            initial_crop_mode,
            already_recorded,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(handle) => {
                    this.image_editors.push(handle);
                    this.sync_dock_visible(cx);
                    #[cfg(target_os = "macos")]
                    crate::overlay::activate_app_single_window();
                    #[cfg(not(target_os = "macos"))]
                    cx.activate(true);
                }
                Err(err) => {
                    log::error!("failed to open scroll editor: {err:#}");
                    this.fail(
                        t!(
                            "controller.scroll_failed",
                            error = format!("editor: {err:#}")
                        )
                        .to_string(),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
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
            let task = crate::watermark_editor::open_window(
                target,
                template_id,
                initial_preset,
                display_id,
                cx,
            );
            cx.spawn(async move |cx| match task.await {
                Ok(handle) => {
                    controller.update(cx, |this, cx| {
                        this.pending_restore_app = None;
                        this.watermark_editor = Some(handle);
                        this.sync_dock_visible(cx);
                    });
                    #[cfg(target_os = "macos")]
                    crate::overlay::activate_app_single_window();
                    #[cfg(not(target_os = "macos"))]
                    cx.update(|cx| cx.activate(true));
                }
                Err(err) => {
                    log::error!("failed to open watermark editor: {err:#}");
                }
            })
            .detach();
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
        self.pending_settings_page = Some(page);
        self.open_panel(Panel::Settings, cx);
    }

    /// Focus `panel`'s window, opening it if needed.
    pub fn open_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        let slot = &mut self.panels[panel as usize];
        if slot.pending {
            return;
        }
        slot.pending = true;
        let controller = cx.entity();
        let display_id = self.last_display_id;
        // Defer both the live-window check and window creation: if a panel
        // triggers `open_panel` from its own window (for example UpdateView's
        // "Check again" button or a menu action while the panel is key), GPUI
        // has temporarily taken that window out of `App::windows` while its
        // event handler runs, so inspecting `cx.windows()` synchronously would
        // misread it as closed and open a duplicate window.
        cx.defer(move |cx| {
            let (existing, settings_page, settings_view) = controller.update(cx, |this, cx| {
                let live: Vec<_> = cx
                    .windows()
                    .iter()
                    .map(|window| window.window_id())
                    .collect();
                let slot = &mut this.panels[panel as usize];
                if slot
                    .handle
                    .is_some_and(|handle| !live.contains(&handle.window_id()))
                {
                    slot.handle = None;
                    if panel == Panel::Settings {
                        this.settings_view = None;
                    }
                }
                let settings_page = (panel == Panel::Settings)
                    .then(|| this.pending_settings_page.take())
                    .flatten();
                let settings_view = (panel == Panel::Settings)
                    .then(|| this.settings_view.clone())
                    .flatten();
                (slot.handle, settings_page, settings_view)
            });
            if let Some(handle) = existing
                && handle
                    .update(cx, |_, window, _| window.activate_window())
                    .is_ok()
            {
                if let (Some(page), Some(view)) =
                    (settings_page, settings_view.and_then(|v| v.upgrade()))
                {
                    view.update(cx, |view, cx| view.select_page(page, cx));
                }
                controller.update(cx, |this, cx| {
                    this.panels[panel as usize].pending = false;
                    this.pending_restore_app = None;
                    cx.notify();
                });
                #[cfg(target_os = "macos")]
                crate::overlay::activate_app_single_window();
                #[cfg(not(target_os = "macos"))]
                cx.activate(true);
                return;
            }
            let task = open_panel_window(
                panel,
                controller.clone(),
                display_id,
                settings_page.unwrap_or_default(),
                cx,
            );
            cx.spawn(async move |cx| {
                let opened = task
                    .await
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
                cx.update(|cx| cx.activate(true));
            })
            .detach();
        });
    }

}

fn open_panel_window(
    panel: Panel,
    controller: Entity<Controller>,
    display_id: Option<gpui_kit::DisplayId>,
    initial_settings_page: SettingsPage,
    cx: &mut App,
) -> Task<Result<(AnyWindowHandle, Option<WeakEntity<SettingsView>>)>> {
    let (window_size, min_size) = match panel {
        Panel::Ocr => (size(px(760.), px(560.)), size(px(480.), px(360.))),
        Panel::Settings => (size(px(980.), px(660.)), size(px(760.), px(480.))),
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
    match panel {
        Panel::Ocr => {
            let task = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| OcrView::new(controller, window, cx))
            });
            cx.background_executor().spawn(async move {
                let (handle, _) = task.await?;
                Ok((handle, None))
            })
        }
        Panel::Settings => {
            let task = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| settings_view::new_with_page(initial_settings_page, window, cx))
            });
            cx.background_executor().spawn(async move {
                let (handle, view) = task.await?;
                Ok((handle, Some(view.downgrade())))
            })
        }
        Panel::History => {
            let task = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| history_view::new(window, cx))
            });
            cx.background_executor().spawn(async move {
                let (handle, _) = task.await?;
                Ok((handle, None))
            })
        }
        Panel::Permissions => {
            let task = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| PermissionView::new(controller, window, cx))
            });
            cx.background_executor().spawn(async move {
                let (handle, _) = task.await?;
                Ok((handle, None))
            })
        }
        Panel::Update => {
            let task = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| UpdateView::new(window, cx))
            });
            cx.background_executor().spawn(async move {
                let (handle, _) = task.await?;
                Ok((handle, None))
            })
        }
    }
}

