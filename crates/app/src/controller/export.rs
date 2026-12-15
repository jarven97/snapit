use super::*;

#[derive(Clone, Debug)]
pub(crate) struct OcrOutput {
    pub blocks: Vec<snapit_ocr::TextBlock>,
    pub text: String,
    pub qr_codes: Vec<snapit_ocr::QrCode>,
    pub engine: &'static str,
}

#[derive(Clone, Debug)]
pub(crate) struct OcrFailure {
    pub message: String,
    pub recovery: Option<crate::ocr_models::RapidOcrRecovery>,
    pub qr_codes: Vec<snapit_ocr::QrCode>,
}

pub(crate) type InlineOcrResult = std::result::Result<OcrOutput, OcrFailure>;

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
        let options = ocr_options(cx);
        if options.backend == snapit_ocr::OcrBackend::RapidOcr {
            log::info!("ocr: skipping startup prewarm for RapidOCRLite (on-demand subprocess)");
            return;
        }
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
                        (SaveFormat::Webp, _) => "WebP (8-bit lossless)",
                    };
                    log::info!("save branch: {branch} hdr_available={hdr_available}");
                    let result = match (format, hdr_available) {
                        (SaveFormat::Png, true) | (SaveFormat::Png, false) => {
                            composition.write_png(&path).map_err(anyhow::Error::msg)
                        }
                        (SaveFormat::Jpg, _) => composition
                            .write_jpeg(&path, quality)
                            .map_err(anyhow::Error::msg),
                        (SaveFormat::Webp, _) => {
                            composition.write_webp(&path).map_err(anyhow::Error::msg)
                        }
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

    /// Run OCR on `clean_sdr` in the background using the cached OCR engine
    /// (caching it back on completion) and optionally recording the capture to
    /// history. Shared by inline OCR in `OverlayView` and `ImageEditorView`.
    pub(crate) fn start_inline_ocr(
        &mut self,
        clean_sdr: Arc<ImageSource>,
        history_entry: Option<(Arc<crate::export::ExportComposition>, f32)>,
        cx: &mut Context<Self>,
    ) -> Task<InlineOcrResult> {
        let engine = self.ocr_engine.clone();
        let options = ocr_options(cx);
        let (width, height) = clean_sdr.dimensions();
        let started = Instant::now();
        let backend_setting = options.backend.as_str();
        let language_setting = AppSettings::get(cx).ocr.language.clone();
        let engine_revision = self.ocr_engine_revision;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    run_ocr_and_qr_job(&clean_sdr, engine, &options)
                })
                .await;

            match result {
                Ok(OcrJobOutcome { engine, output }) => {
                    log::info!(
                        "ocr (inline): engine={} size={width}x{height} lines={} chars={} qr={} in {:.1} ms",
                        output.engine,
                        output.blocks.len(),
                        output.text.chars().count(),
                        output.qr_codes.len(),
                        ms(started.elapsed()),
                    );
                    let history_text = history_text_for_ocr(&output.text, &output.qr_codes);
                    this.update(cx, |this, cx| {
                        if this.ocr_engine_revision == engine_revision
                            && let Some(engine) = engine
                        {
                            this.ocr_engine = Some(engine);
                        }
                        if let Some((composition, scale)) = history_entry {
                            HistoryStore::global(cx).update(cx, |history, cx| {
                                history.add_image(composition, scale, Some(history_text), cx)
                            });
                        }
                    })
                    .ok();
                    Ok(output)
                }
                Err(failure) => {
                    log::error!(
                        "ocr (inline) failed (size={width}x{height}, backend={backend_setting}, language={language_setting}, qr={}, recovery={:?}) in {:.1} ms: {}",
                        failure.qr_codes.len(),
                        failure.recovery,
                        ms(started.elapsed()),
                        failure.message,
                    );
                    if let Some((composition, scale)) = history_entry {
                        let history_text = (!failure.qr_codes.is_empty())
                            .then(|| qr_payloads_text(&failure.qr_codes));
                        this.update(cx, |_, cx| {
                            HistoryStore::global(cx).update(cx, |history, cx| {
                                history.add_image(composition, scale, history_text, cx)
                            });
                        })
                        .ok();
                    }
                    Err(failure)
                }
            }
        })
    }

    pub(crate) fn recognize_crop(&mut self, crop: snapit_capture::RgbaImage, cx: &mut Context<Self>) {
        let image = Arc::new(crop);
        let render = Some(session::render_image(&image));
        let source = Arc::new(ImageSource::Memory(image.clone()));
        self.run_panel_ocr(source, Some(image), render, None, cx);
    }

    pub(super) fn recognize(&mut self, captured: Captured, cx: &mut Context<Self>) {
        let Captured {
            clean_sdr,
            composition,
            scale,
            ..
        } = captured;
        let preview = match clean_sdr.as_ref() {
            ImageSource::Memory(img) => Some(img.clone()),
            ImageSource::Disk(_) => None,
        };
        let render = preview.as_ref().map(|img| session::render_image(img));
        self.run_panel_ocr(clean_sdr, preview, render, Some((composition, scale)), cx);
    }

    fn run_panel_ocr(
        &mut self,
        clean_sdr: Arc<ImageSource>,
        preview: Option<Arc<snapit_capture::RgbaImage>>,
        render: Option<Arc<gpui_kit::RenderImage>>,
        history_entry: Option<(Arc<crate::export::ExportComposition>, f32)>,
        cx: &mut Context<Self>,
    ) {
        self.ocr = OcrState::Running {
            image: preview.clone(),
            render: render.clone(),
        };
        let revision = self.begin_ocr_attempt();
        self.open_panel(Panel::Ocr, cx);
        let engine = self.ocr_engine.clone();
        let options = ocr_options(cx);
        let (width, height) = clean_sdr.dimensions();
        let started = Instant::now();
        let backend_setting = options.backend.as_str();
        let language_setting = AppSettings::get(cx).ocr.language.clone();
        let engine_revision = self.ocr_engine_revision;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    run_ocr_and_qr_job(&clean_sdr, engine, &options)
                })
                .await;
            this.update(cx, |this, cx| {
                if !this.accept_ocr_result(revision) {
                    return;
                }
                let text = match &result {
                    Ok(outcome) => Some(history_text_for_ocr(&outcome.output.text, &outcome.output.qr_codes)),
                    Err(failure) if !failure.qr_codes.is_empty() => {
                        Some(qr_payloads_text(&failure.qr_codes))
                    }
                    Err(_) => None,
                };
                if let Some((composition, scale)) = history_entry {
                    HistoryStore::global(cx).update(cx, |history, cx| {
                        history.add_image(composition, scale, text, cx)
                    });
                }
                this.ocr = match result {
                    Ok(OcrJobOutcome { engine, output }) => {
                        if this.ocr_engine_revision == engine_revision
                            && let Some(engine) = engine
                        {
                            this.ocr_engine = Some(engine);
                        }
                        let text: SharedString = output.text.into();
                        let qr_codes = output.qr_codes;
                        let name = output.engine;
                        log::info!(
                            "ocr: engine={name} size={width}x{height} lines={} chars={} qr={} in {:.1} ms",
                            output.blocks.len(),
                            text.chars().count(),
                            qr_codes.len(),
                            ms(started.elapsed()),
                        );
                        let copy_payload = if !text.is_empty() {
                            Some(text.to_string())
                        } else if !qr_codes.is_empty() {
                            Some(qr_payloads_text(&qr_codes))
                        } else {
                            None
                        };
                        if let Some(payload) = copy_payload {
                            cx.write_to_clipboard(ClipboardItem::new_string(payload));
                        }
                        OcrState::Done {
                            image: preview,
                            render,
                            blocks: output.blocks,
                            text,
                            qr_codes,
                            engine: name,
                        }
                    }
                    Err(failure) => {
                        log::error!(
                            "ocr failed (size={width}x{height}, backend={backend_setting}, language={language_setting}, qr={}, recovery={:?}) in {:.1} ms: {}",
                            failure.qr_codes.len(),
                            failure.recovery,
                            ms(started.elapsed()),
                            failure.message,
                        );
                        OcrState::Failed {
                            image: preview,
                            render,
                            error: failure.message.into(),
                            recovery: failure.recovery,
                            qr_codes: failure.qr_codes,
                        }
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

}

struct OcrJobOutcome {
    engine: Option<Arc<dyn OcrEngine>>,
    output: OcrOutput,
}

type OcrTextRun = (Option<Arc<dyn OcrEngine>>, &'static str, Vec<snapit_ocr::TextBlock>);

fn run_ocr_text(
    clean_sdr: &ImageSource,
    cached_engine: Option<Arc<dyn OcrEngine>>,
    options: &OcrOptions,
) -> Result<OcrTextRun> {
    let run_rows = |engine: &dyn OcrEngine| {
        snapit_ocr::recognize_rows(engine, clean_sdr.width(), clean_sdr.height(), |start, rows| {
            clean_sdr.read_rows(start, rows)
        })
    };
    let use_subprocess = match options.backend {
        snapit_ocr::OcrBackend::RapidOcr => true,
        #[cfg(not(target_os = "macos"))]
        snapit_ocr::OcrBackend::Auto if cached_engine.is_none() => {
            let system = options.clone().with_backend(snapit_ocr::OcrBackend::System);
            match snapit_ocr::engine_with(&system) {
                Ok(engine) => {
                    let engine: Arc<dyn OcrEngine> = Arc::from(engine);
                    return Ok((Some(engine.clone()), engine.name(), run_rows(engine.as_ref())?));
                }
                Err(err) => {
                    log::warn!("system OCR unavailable ({err:#}); falling back to RapidOCRLite subprocess");
                    true
                }
            }
        }
        _ => false,
    };
    if use_subprocess {
        let engine = snapit_ocr::RapidOcrSubprocessEngine::spawn_current_exe()?;
        return Ok((None, engine.name(), run_rows(&engine)?));
    }
    let engine = match cached_engine {
        Some(engine) => engine,
        None => Arc::from(snapit_ocr::engine_with(options)?),
    };
    Ok((Some(engine.clone()), engine.name(), run_rows(engine.as_ref())?))
}

fn run_ocr_and_qr_job(
    clean_sdr: &ImageSource,
    cached_engine: Option<Arc<dyn OcrEngine>>,
    options: &OcrOptions,
) -> std::result::Result<OcrJobOutcome, OcrFailure> {
    let (text_res, qr_codes) = std::thread::scope(|scope| {
        let qr_handle = scope.spawn(|| detect_qr_from_source(clean_sdr));
        let text_res = run_ocr_text(clean_sdr, cached_engine, options);
        let qr_codes = qr_handle.join().unwrap_or_default();
        (text_res, qr_codes)
    });

    match text_res {
        Ok((engine, name, blocks)) => {
            let text = snapit_ocr::blocks_to_text(&blocks);
            Ok(OcrJobOutcome {
                engine,
                output: OcrOutput {
                    blocks,
                    text,
                    qr_codes,
                    engine: name,
                },
            })
        }
        Err(err) => Err(OcrFailure {
            message: format!("{err:#}"),
            recovery: crate::ocr_models::detect_recovery(options.backend),
            qr_codes,
        }),
    }
}

fn detect_qr_from_source(source: &ImageSource) -> Vec<snapit_ocr::QrCode> {
    match source {
        ImageSource::Memory(img) => snapit_ocr::detect_qr(img),
        ImageSource::Disk(_) => {
            snapit_ocr::detect_qr_rows(source.width(), source.height(), |start, rows| {
                source.read_rows(start, rows)
            })
            .unwrap_or_else(|err| {
                log::warn!("qr (rows) failed: {err:#}");
                Vec::new()
            })
        }
    }
}

pub(crate) fn qr_payloads_text(qr_codes: &[snapit_ocr::QrCode]) -> String {
    qr_codes.iter().map(|qr| qr.payload.as_str()).collect::<Vec<_>>().join("\n")
}

fn history_text_for_ocr(text: &str, qr_codes: &[snapit_ocr::QrCode]) -> String {
    if !text.is_empty() {
        text.to_string()
    } else if !qr_codes.is_empty() {
        qr_payloads_text(qr_codes)
    } else {
        String::new()
    }
}

fn ocr_options(cx: &App) -> OcrOptions {
    let ocr = &AppSettings::get(cx).ocr;
    OcrOptions::default()
        .with_backend(snapit_ocr::OcrBackend::parse(&ocr.engine).unwrap_or_default())
        .with_languages(settings_view::ocr_languages(&ocr.language))
}

/// Await a `prompt_for_new_path` answer; `None` when cancelled or failed.
async fn await_path<E: std::fmt::Display>(
    prompt: impl Future<Output = Result<Result<Option<PathBuf>>, E>>,
    this: &WeakEntity<Controller>,
    cx: &mut AsyncApp,
) -> Option<PathBuf> {
    let error = match prompt.await {
        Ok(Ok(path)) => return path,
        Ok(Err(err)) => format!("{err:#}"),
        Err(err) => format!("dialog channel closed: {err}"),
    };
    this.update(cx, |this, cx| {
        this.fail(t!("controller.save_dialog_failed", error = error).to_string(), cx);
    })
    .ok();
    None
}

