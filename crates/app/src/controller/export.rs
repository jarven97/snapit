use super::*;

impl Controller {
    pub fn reset_ocr_engine(&mut self) {
        self.ocr_engine_revision = self.ocr_engine_revision.wrapping_add(1);
        self.ocr_engine = None;
    }

    /// 后台预热 OCR 后端，支付 Vision 首次调用的模型编译开销。
    #[cfg(target_os = "macos")]
    pub fn prewarm_ocr(&mut self, cx: &mut Context<Self>) {
        if self.ocr_engine.is_some() {
            return;
        }
        let options = OcrOptions::default().with_languages(settings_view::ocr_languages(
            &AppSettings::get(cx).ocr.language,
        ));
        let revision = self.ocr_engine_revision;
        cx.spawn(async move |this, cx| {
            let engine = cx
                .background_spawn(async move {
                    let engine = snapit_ocr::engine_with(&options)?;
                    engine.prewarm()?;
                    Ok::<_, anyhow::Error>(engine)
                })
                .await;
            match engine {
                Ok(engine) => {
                    this.update(cx, |this, _| {
                        if this.ocr_engine_revision == revision {
                            this.ocr_engine.get_or_insert(Arc::from(engine));
                        }
                    })
                    .ok();
                }
                Err(err) => log::warn!("OCR prewarm failed: {err:#}"),
            }
        })
        .detach();
    }


    /// Auto-save a capture to history.
    pub(crate) fn remember(&mut self, captured: &Captured, cx: &mut Context<Self>) {
        HistoryStore::global(cx).update(cx, |history, cx| {
            history.add_image(captured.composition.clone(), captured.scale, None, cx)
        });
    }

    pub(crate) fn remember_and_copy(&mut self, captured: Captured, cx: &mut Context<Self>) {
        if captured.composition.clipboard_uses_file() {
            let history_task = HistoryStore::global(cx).update(cx, |history, cx| {
                history.can_record(cx).then(|| {
                    history.add_image_returning_path(
                        captured.composition.clone(),
                        captured.scale,
                        None,
                        cx,
                    )
                })
            });
            self.copy_image_inner(captured, history_task, cx);
        } else {
            self.remember(&captured, cx);
            self.copy_image_inner(captured, None, cx);
        }
    }

    pub(crate) fn remember_and_save(&mut self, captured: Captured, cx: &mut Context<Self>) {
        self.remember(&captured, cx);
        self.save_image(captured, cx);
    }

    pub(crate) fn remember_and_pin(&mut self, captured: Captured, cx: &mut Context<Self>) {
        self.remember(&captured, cx);
        self.open_pin_async(captured, None, cx);
    }

    pub(crate) fn recognize_captured(&mut self, captured: Captured, cx: &mut Context<Self>) {
        self.recognize(captured, cx);
    }

    pub(super) fn open_pin_async(
        &mut self,
        captured: Captured,
        placement: Option<pin::Placement>,
        cx: &mut Context<Self>,
    ) {
        let controller = cx.entity();
        let workflow = self.workflow_serial;
        cx.spawn(async move |this, cx| {
            let composition = captured.composition.clone();
            let image = cx
                .background_spawn(async move { pin::image_source(&composition) })
                .await;
            this.update(cx, |this, cx| {
                // `controller` and `this` are the same entity, which is leased
                // for this update. Reading it here panics with
                // "cannot read Controller while it is already being updated".
                if this.workflow_serial != workflow {
                    return;
                }
                match image {
                    Ok(image) => {
                        let controller = controller.clone();
                        cx.defer(move |cx| {
                            if controller.read(cx).workflow_serial == workflow {
                                pin::open(captured, image, placement, cx);
                            }
                        });
                    }
                    Err(err) => {
                        this.finish_pending_close(cx);
                        this.fail(t!("controller.pin_failed", error = err).to_string(), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Pin the newest image in history.
    pub fn pin_last(&mut self, cx: &mut Context<Self>) {
        let latest = {
            let store = HistoryStore::global(cx).read(cx);
            store.entries().next().map(|entry| {
                let (path, scale) = store.pin_source(entry);
                (path, scale, entry.hdr)
            })
        };
        match latest {
            Some((path, scale, hdr)) => pin::open_file_with_hdr(path, scale, hdr, cx),
            None => self.fail(t!("controller.pin_nothing").to_string(), cx),
        }
    }

    pub(crate) fn copy_image(&mut self, captured: Captured, cx: &mut Context<Self>) {
        self.copy_image_inner(captured, None, cx);
    }

    pub(super) fn copy_image_inner(
        &mut self,
        captured: Captured,
        history_task: Option<Task<Result<Option<PathBuf>>>>,
        cx: &mut Context<Self>,
    ) {
        let busy = self.begin_busy(Busy::Encoding);
        let copy_serial = self.next_copy_serial();
        let (width, height) = captured.clean_sdr.dimensions();
        let started = Instant::now();
        let clipboard_dir = clipboard::temp_clipboard_dir();
        cx.spawn(async move |this, cx| {
            let encoded = Instant::now();
            let payload = match history_task {
                Some(task) => match task.await {
                    Ok(Some(path)) => {
                        log::info!("copy: clipboard reusing history PNG file reference");
                        Ok(ClipboardPayload::SharedFile(path))
                    }
                    Ok(None) => cx
                        .background_spawn(async move {
                            let started = Instant::now();
                            log::info!(
                                "copy: clipboard temp SDR PNG file reference (history unavailable)"
                            );
                            let payload = captured
                                .composition
                                .write_clipboard_png(&clipboard_dir)
                                .map(ClipboardPayload::ManagedFile);
                            log::info!(
                                target: "timing",
                                "copy: {width}x{height} PNG encode {:.1} ms",
                                ms(started.elapsed())
                            );
                            payload
                        })
                        .await,
                    Err(err) => Err(format!("{err:#}")),
                },
                None => cx
                    .background_spawn(async move {
                        let started = Instant::now();
                        let hdr = captured.composition.has_hdr_original();
                        let payload = if captured.composition.clipboard_uses_file() {
                            log::info!("copy: clipboard temp SDR PNG file reference");
                            captured
                                .composition
                                .write_clipboard_png(&clipboard_dir)
                                .map(ClipboardPayload::ManagedFile)
                        } else {
                            if hdr {
                                log::info!("copy: clipboard HDR PNG (16-bit BT.2020/PQ)");
                            } else {
                                log::info!("copy: clipboard composed SDR PNG");
                            }
                            captured.composition.png().map(|png| {
                                ClipboardPayload::Image(
                                    Arc::try_unwrap(png).unwrap_or_else(|png| png.as_ref().clone()),
                                )
                            })
                        };
                        log::info!(
                            target: "timing",
                            "copy: {width}x{height} PNG encode {:.1} ms",
                            ms(started.elapsed())
                        );
                        payload
                    })
                    .await,
            };
            let encode = encoded.elapsed();
            this.update(cx, |this, cx| {
                if !this.copy_is_current(copy_serial) {
                    // A newer copy owns the pasteboard and managed backing file.
                    // This worker may clean only the temp path it generated itself;
                    // never delete a SharedFile owned by history.
                    if let Ok(ClipboardPayload::ManagedFile(path)) = payload {
                        clipboard::remove_clipboard_file(&path);
                    }
                    if this.finish_busy(busy) {
                        this.retire_log_operation();
                    }
                    return;
                }
                let writing = Instant::now();
                let result = match payload {
                    Ok(ClipboardPayload::Image(png)) => {
                        if let Some(previous) = this.clear_clipboard_file(copy_serial) {
                            clipboard::remove_clipboard_file(&previous);
                        }
                        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                            ImageFormat::Png,
                            png,
                        )));
                        Ok("image data")
                    }
                    Ok(ClipboardPayload::SharedFile(path)) => {
                        let copied = clipboard::copy_file_reference(&path, cx)
                            .map_err(|error| format!("{error:#}"));
                        if copied.is_ok()
                            && let Some(previous) = this.clear_clipboard_file(copy_serial)
                        {
                            clipboard::remove_clipboard_file(&previous);
                        }
                        copied.map(|kind| match kind {
                            clipboard::FileCopy::File => "file reference",
                            clipboard::FileCopy::PathText => "path text",
                        })
                    }
                    Ok(ClipboardPayload::ManagedFile(path)) => {
                        let copied = clipboard::copy_file_reference(&path, cx)
                            .map_err(|error| format!("{error:#}"));
                        if copied.is_ok() {
                            if let Some(previous) =
                                this.replace_clipboard_file(copy_serial, path.clone())
                            {
                                clipboard::remove_clipboard_file(&previous);
                            }
                        } else {
                            clipboard::remove_clipboard_file(&path);
                        }
                        copied.map(|kind| match kind {
                            clipboard::FileCopy::File => "file reference",
                            clipboard::FileCopy::PathText => "path text",
                        })
                    }
                    Err(err) => Err(err),
                };
                match result {
                    Ok(mode) => {
                        log::info!(
                            target: "timing",
                            "copy: clipboard filled as {mode} {:.1} ms after the command (worker result at {:.1} ms), write {:.1} ms",
                            ms(started.elapsed()),
                            ms(encode),
                            ms(writing.elapsed())
                        );
                        this.inform(
                            t!("controller.copy_done", width = width, height = height).to_string(),
                            cx,
                        );
                    }
                    Err(err) => this.fail(
                        t!("controller.copy_failed", error = format!("{err:#}")).to_string(),
                        cx,
                    ),
                }
                // The overlay was hidden at command time; destroy it only now
                // that the clipboard holds the image, so the ~37 ms teardown is
                // no longer on the critical path to a paste.
                if this.finish_busy(busy) {
                    this.retire_log_operation();
                }
                this.finish_pending_close(cx);
                if this.busy.is_none() {
                    this.resume_queued_capture(cx);
                }
            })
            .ok();
            log::debug!(target: "timing", "copy command handled in {:.1} ms", ms(started.elapsed()));
        })
        .detach();
    }

    pub(crate) fn save_image(&mut self, captured: Captured, cx: &mut Context<Self>) {
        self.save_image_inner(captured, false, cx);
    }

    /// Save after closing transient capture windows (selection overlays or
    /// scroll bars). On Windows, `remove_window()` sets `dialog_owner.closed`
    /// immediately while `DestroyWindow` runs asynchronously on the foreground
    /// executor; calling `prompt_for_new_path` synchronously would still see
    /// the closing window via `GetActiveWindow()` and abort/cancel the dialog.
    pub(super) fn save_image_after_close(&mut self, captured: Captured, cx: &mut Context<Self>) {
        self.save_image_inner(captured, cfg!(not(target_os = "macos")), cx);
    }

    pub(super) fn save_image_inner(
        &mut self,
        captured: Captured,
        wait_for_window_close: bool,
        cx: &mut Context<Self>,
    ) {
        let busy = self.begin_busy(Busy::Encoding);
        let Captured { composition, .. } = captured;
        let capture = &AppSettings::get(cx).capture;
        let (format, quality) = (capture.image_format, capture.jpeg_quality);
        let name = format!("SnapIt {}.{}", timestamp(), format.extension());
        let dir = save_dir(cx);
        let immediate_prompt = (!wait_for_window_close).then(|| {
            #[cfg(target_os = "macos")]
            crate::overlay::activate_app_single_window();
            #[cfg(not(target_os = "macos"))]
            cx.activate(true);
            cx.prompt_for_new_path(&dir, Some(&name))
        });
        cx.spawn(async move |this, cx| {
            let prompt = match immediate_prompt {
                Some(prompt) => prompt,
                None => {
                    // Let deferred `close_window` and Windows' async
                    // `DestroyWindow` + `WM_GPUI_CLOSE_ONE_WINDOW` settle so
                    // `GetActiveWindow()` no longer points at a closing overlay.
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                    cx.update(|cx| {
                        cx.activate(true);
                        cx.prompt_for_new_path(&dir, Some(&name))
                    })
                }
            };
            let Some(mut path) = await_path(prompt, &this, cx).await else {
                // Save dialog dismissed: nothing will follow to flush the
                // hidden overlays, so release them and the busy phase here.
                this.update(cx, |this, cx| {
                    this.restore_previous_app();
                    if this.finish_busy(busy) {
                        this.retire_log_operation();
                    }
                    this.finish_pending_close(cx);
                    if this.busy.is_none() {
                        this.resume_queued_capture(cx);
                    }
                })
                .ok();
                return;
            };
            let format = SaveFormat::from_path(&path).unwrap_or_else(|| {
                path.set_extension(format.extension());
                format
            });
            log::info!("save image: format={format:?} path={}", path.display());
            let saved = cx
                .background_spawn(async move {
                    let writing = Instant::now();
                    let hdr_available = composition.has_hdr_original();
                    let branch = match (format, hdr_available) {
                        (SaveFormat::Png, true) => "HDR PNG (16-bit + cICP)",
                        (SaveFormat::Png, false) => "SDR PNG (8-bit)",
                        (SaveFormat::Jpg, _) => "JPEG (8-bit)",
                    };
                    log::info!("save branch: {branch} hdr_available={hdr_available}");
                    let result = match (format, hdr_available) {
                        (SaveFormat::Png, true) | (SaveFormat::Png, false) => {
                            composition.write_png(&path).map_err(anyhow::Error::msg)
                        }
                        (SaveFormat::Jpg, _) => composition
                            .write_jpeg(&path, quality)
                            .map_err(anyhow::Error::msg),
                    };
                    log::info!(
                        "save result: {} ({:.1} ms) {}",
                        if result.is_ok() { "ok" } else { "FAILED" },
                        ms(writing.elapsed()),
                        if let Err(err) = &result {
                            format!("error={err:#}")
                        } else {
                            String::new()
                        }
                    );
                    result.map(|_| path)
                })
                .await;
            this.update(cx, |this, cx| {
                match saved {
                    Ok(path) => this.inform(
                        t!("controller.save_done", path = path.display()).to_string(),
                        cx,
                    ),
                    Err(err) => this.fail(
                        t!("controller.save_failed", error = format!("{err:#}")).to_string(),
                        cx,
                    ),
                }
                this.restore_previous_app();
                if this.finish_busy(busy) {
                    this.retire_log_operation();
                }
                this.finish_pending_close(cx);
                if this.busy.is_none() {
                    this.resume_queued_capture(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn recognize(&mut self, captured: Captured, cx: &mut Context<Self>) {
        let Captured {
            clean_sdr,
            composition,
            scale,
            ..
        } = captured;
        self.ocr = OcrState::Running;
        let revision = self.begin_ocr_attempt();
        self.open_panel(Panel::Ocr, cx);
        let engine = self.ocr_engine.clone();
        let options = OcrOptions::default().with_languages(settings_view::ocr_languages(
            &AppSettings::get(cx).ocr.language,
        ));
        let engine_revision = self.ocr_engine_revision;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let engine: Arc<dyn OcrEngine> = match engine {
                        Some(engine) => engine,
                        None => Arc::from(snapit_ocr::engine_with(&options)?),
                    };
                    let blocks = snapit_ocr::recognize_rows(
                        engine.as_ref(),
                        clean_sdr.width(),
                        clean_sdr.height(),
                        |start, rows| clean_sdr.read_rows(start, rows),
                    )?;
                    Ok::<_, anyhow::Error>((engine, blocks))
                })
                .await;
            this.update(cx, |this, cx| {
                if !this.accept_ocr_result(revision) {
                    // Superseded (or already completed): no history, clipboard,
                    // or OCR panel update for the stale attempt.
                    return;
                }
                let text = result
                    .as_ref()
                    .ok()
                    .map(|(_, blocks)| snapit_ocr::blocks_to_text(blocks));
                HistoryStore::global(cx).update(cx, |history, cx| {
                    history.add_image(composition, scale, text.clone(), cx)
                });
                this.ocr = match result {
                    Ok((engine, _)) => {
                        let name = engine.name();
                        if this.ocr_engine_revision == engine_revision {
                            this.ocr_engine = Some(engine);
                        }
                        let text: SharedString = text.unwrap_or_default().into();
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                        }
                        OcrState::Done { text, engine: name }
                    }
                    Err(err) => OcrState::Failed(format!("{err:#}").into()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

}

/// Await a `prompt_for_new_path` answer; `None` when cancelled or failed.
async fn await_path<E: std::fmt::Display>(
    prompt: impl Future<Output = Result<Result<Option<PathBuf>>, E>>,
    this: &WeakEntity<Controller>,
    cx: &mut AsyncApp,
) -> Option<PathBuf> {
    match prompt.await {
        Ok(Ok(path)) => path,
        Ok(Err(err)) => {
            this.update(cx, |this, cx| {
                this.fail(
                    t!("controller.save_dialog_failed", error = format!("{err:#}")).to_string(),
                    cx,
                )
            })
            .ok();
            None
        }
        Err(err) => {
            this.update(cx, |this, cx| {
                this.fail(
                    t!(
                        "controller.save_dialog_failed",
                        error = format!("dialog channel closed: {err}")
                    )
                    .to_string(),
                    cx,
                )
            })
            .ok();
            None
        }
    }
}

