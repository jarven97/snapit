//! Dedicated image editor window for stitched long screenshots and captured
//! selections: tile-rendered canvas (supports > 16384 px GPU height), 2D free
//! crop, full 7-tool annotations + IME text, zoom, and Copy/Save/Pin/OCR.

mod geometry;
mod input;
mod ocr;
mod render;
mod render_chrome;
#[cfg(test)]
mod tests;

use std::{
    cell::Cell,
    collections::{HashMap, hash_map::Entry},
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Context as _;
use gpui_kit::component::{
    TitleBar,
    color_picker::{ColorPickerEvent, ColorPickerState},
    slider::{SliderEvent, SliderState, SliderValue},
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context, DisplayId, Entity,
    FocusHandle, Hsla, KeyBinding, Pixels, Point, RenderImage, ScrollHandle, SharedString,
    Subscription, Task, WeakEntity, Window, WindowBounds, WindowOptions, actions, px, rgb, size,
};
use snapit_capture::{DiskImage, HdrImage, ImageSource, WatermarkSpec};
use snapit_store::{AnnotationTool, WatermarkTarget};

use crate::annotate::{self, Layer, Shape};
use crate::appearance;
use crate::capture_toolbar;
use crate::controller::{Captured, Controller};
use crate::settings::AppSettings;

use self::geometry::{
    CropDrag, CropRect, EditorTile, PanDrag, TileLoadState, build_tile, crop_and_shift_shapes,
    describe_tiles, retain_visible_tiles, visible_tile_range,
};

const CONTEXT: &str = "ImageEditor";
const TILE_OVERSCAN: usize = 1;
const TILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TILE_ROWS: u32 = 2048;
const MAX_TILE_ATTEMPTS: u8 = 3;
const MIN_CROP_SIZE_PX: u32 = 16;
const MIN_ZOOM: f32 = 0.15;
const MAX_ZOOM: f32 = 4.0;
const VIEWPORT_PADDING_PX: f32 = 24.0;
const TOAST_DURATION: Duration = Duration::from_millis(1600);

actions!(
    image_editor,
    [
        CopyResult,
        SaveResult,
        UndoEdit,
        RedoEdit,
        CancelEditor,
        ZoomIn,
        ZoomOut,
        FitWidth,
        ActualSize
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(crate::shortcut!("c"), CopyResult, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("s"), SaveResult, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("z"), UndoEdit, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("shift-z"), RedoEdit, Some(CONTEXT)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-y", RedoEdit, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("="), ZoomIn, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("-"), ZoomOut, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("0"), ActualSize, Some(CONTEXT)),
        KeyBinding::new("escape", CancelEditor, Some(CONTEXT)),
    ]);
}

#[allow(clippy::too_many_arguments)]
pub fn open(
    image: ImageSource,
    hdr: Option<Arc<HdrImage>>,
    scale: f32,
    display_id: Option<DisplayId>,
    shapes: Arc<Vec<Shape>>,
    initial_crop_mode: bool,
    already_recorded: bool,
    cx: &mut App,
) -> Task<anyhow::Result<AnyWindowHandle>> {
    let window_size = size(px(920.), px(720.));
    let min_size = size(px(720.), px(520.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            display_id,
            window_size,
            cx,
        ))),
        window_min_size: Some(min_size),
        display_id,
        ..TitleBar::window_options()
    };
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            ImageEditorView::new(
                image,
                hdr,
                scale,
                shapes,
                initial_crop_mode,
                already_recorded,
                window,
                cx,
            )
        })
    });
    cx.spawn(async move |_| Ok(task.await?.0))
}

pub fn open_file(
    path: PathBuf,
    scale: f32,
    hdr: bool,
    display_id: Option<DisplayId>,
    cx: &mut App,
) {
    let load = cx.background_spawn(async move {
        let context = || t!("image_editor.read_failed", path = path.display()).to_string();
        let is_hdr = if hdr {
            true
        } else {
            crate::pin::png_has_hdr_cicp(&path).with_context(context)?
        };
        if is_hdr {
            let png = Arc::new(std::fs::read(&path).with_context(context)?);
            match snapit_capture::decode_hdr_png_preview(&png) {
                Ok(Some(preview)) => Ok(ImageSource::Memory(Arc::new(preview))),
                Ok(None) => Ok(ImageSource::Disk(Arc::new(
                    DiskImage::from_png(&path).with_context(context)?,
                ))),
                Err(err) => Err(err).with_context(context),
            }
        } else {
            Ok(ImageSource::Disk(Arc::new(
                DiskImage::from_png(&path).with_context(context)?,
            )))
        }
    });
    cx.spawn(async move |cx| {
        let loaded = load.await;
        cx.update(|cx| match loaded {
            Ok(image) => Controller::global(cx).update(cx, |controller, cx| {
                controller.open_image_editor_from_history(image, scale, display_id, cx);
            }),
            Err(err) => Controller::global(cx)
                .update(cx, |controller, cx| controller.fail(format!("{err:#}"), cx)),
        })
    })
    .detach();
}

pub struct ImageEditorView {
    image: Arc<ImageSource>,
    hdr: Option<Arc<HdrImage>>,
    scale: f32,
    tiles: Vec<EditorTile>,
    tile_range: Range<usize>,
    tile_cache: HashMap<usize, Arc<RenderImage>>,
    tile_loads: TileLoadState,
    tile_layout_error: Option<String>,
    tile_revision: u64,
    tile_task: Option<Task<()>>,
    tile_worker_active: bool,
    requested_tile_range: Rc<Cell<Option<(usize, usize)>>>,
    viewport_geometry: Rc<Cell<Option<(f32, Pixels)>>>,
    annotations: Layer,
    color_picker: Entity<ColorPickerState>,
    size_sliders: Vec<Entity<SliderState>>,
    color_shown: u32,
    size_shown: [f32; AnnotationTool::ALL.len()],
    style_open: bool,
    mosaics: Arc<Mutex<annotate::MosaicCache>>,
    crop: CropRect,
    crop_mode: bool,
    crop_drag: Option<CropDrag>,
    pan_mode: bool,
    space_panning: bool,
    pan_drag: Option<PanDrag>,
    zoom: f32,
    scroll_handle: ScrollHandle,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus_handle: FocusHandle,
    toast: Option<(SharedString, Instant)>,
    recorded_in_history: bool,
    ocr: crate::ocr_view::inline::InlineOcrSession,
    ocr_text_window: Option<gpui_kit::AnyWindowHandle>,
    ocr_crop: Option<CropRect>,
    _subscriptions: Vec<Subscription>,
}

impl ImageEditorView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        image: ImageSource,
        hdr: Option<Arc<HdrImage>>,
        scale: f32,
        shapes: Arc<Vec<Shape>>,
        initial_crop_mode: bool,
        already_recorded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scale = if scale.is_finite() && scale > 0.1 {
            scale
        } else {
            1.0
        };
        let (width, height) = image.dimensions();
        let (tiles, tile_layout_error) = match describe_tiles(width, height) {
            Ok(tiles) => (tiles, None),
            Err(err) => {
                let error = format!("{err:#}");
                log::error!("failed to describe scroll editor tiles: {error}");
                (Vec::new(), Some(error))
            }
        };
        let logical_w = (width as f32 / scale).max(1.0);
        let logical_h = (height as f32 / scale).max(1.0);
        let fit_zoom = if logical_h <= logical_w * 2.0 {
            (840.0 / logical_w).min(560.0 / logical_h).clamp(0.15, 1.0)
        } else {
            (700.0 / logical_w).clamp(0.2, 1.0)
        };
        let defaults = AppSettings::get(cx).annotations.clone();
        let annotations = Layer::from_shapes(defaults.clone(), shapes);
        let style_color = annotations.style().color;

        let color_picker = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(Hsla::from(rgb(style_color)))
        });
        let mut subscriptions = vec![
            appearance::follow_system_theme(window),
            cx.subscribe(&color_picker, |this, _, event: &ColorPickerEvent, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let rgb_color = capture_toolbar::color_to_rgb(*color);
                this.annotations.set_color(rgb_color);
                this.persist_defaults(cx);
                cx.notify();
            }),
        ];

        let mut size_sliders = Vec::new();
        let mut size_shown = [0.0; AnnotationTool::ALL.len()];
        for (ix, key) in AnnotationTool::ALL.into_iter().enumerate() {
            let (min, max) = key.size_range();
            let value = defaults.get(key).size as f32;
            size_shown[ix] = value;
            let state = cx.new(|_| {
                SliderState::new()
                    .min(min as f32)
                    .max(max as f32)
                    .step(1.)
                    .default_value(value)
            });
            subscriptions.push(
                cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| {
                    let (value, release) = match event {
                        SliderEvent::Change(SliderValue::Single(v)) => (*v, false),
                        SliderEvent::Release(SliderValue::Single(v)) => (*v, true),
                        _ => return,
                    };
                    if this.annotations.active_tool().style_index() != ix {
                        return;
                    }
                    this.annotations.set_size(value);
                    if release {
                        this.persist_defaults(cx);
                    }
                    cx.notify();
                }),
            );
            size_sliders.push(state);
        }

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let weak = cx.weak_entity();
        subscriptions.push(window.on_focus_out(&focus_handle, cx, {
            let weak = weak.clone();
            move |_, _, cx| {
                weak.update(cx, |this, cx| {
                    if this.space_panning || this.pan_drag.is_some() {
                        this.space_panning = false;
                        this.pan_drag = None;
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
        window.on_window_should_close(cx, move |_window, cx| {
            weak.update(cx, |this, cx| this.remember_if_unrecorded(cx))
                .ok();
            true
        });
        subscriptions.push(cx.on_release(|this: &mut Self, cx: &mut App| {
            this.remember_if_unrecorded(cx);
        }));

        let mut view = Self {
            image: Arc::new(image),
            hdr,
            scale,
            tiles,
            tile_range: 0..0,
            tile_cache: HashMap::new(),
            tile_loads: TileLoadState::default(),
            tile_layout_error,
            tile_revision: 0,
            tile_task: None,
            tile_worker_active: false,
            requested_tile_range: Rc::new(Cell::new(None)),
            viewport_geometry: Rc::new(Cell::new(None)),
            annotations,
            color_picker,
            size_sliders,
            color_shown: style_color,
            size_shown,
            style_open: false,
            mosaics: Arc::new(Mutex::new(annotate::MosaicCache::default())),
            crop: CropRect::full(width, height),
            crop_mode: initial_crop_mode,
            crop_drag: None,
            pan_mode: false,
            space_panning: false,
            pan_drag: None,
            zoom: fit_zoom,
            scroll_handle: ScrollHandle::new(),
            canvas_bounds: Rc::new(Cell::new(None)),
            focus_handle,
            toast: None,
            recorded_in_history: already_recorded,
            ocr: Default::default(),
            ocr_text_window: None,
            ocr_crop: None,
            _subscriptions: subscriptions,
        };
        let initial_range = if view.tiles.is_empty() {
            0..0
        } else {
            visible_tile_range(
                width,
                height,
                scale,
                fit_zoom,
                0.0..window.viewport_size().height.as_f32(),
                TILE_OVERSCAN,
            )
        };
        view.set_tile_range(initial_range, cx);
        view
    }

    fn set_tile_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let start = range.start.min(self.tiles.len());
        let end = range.end.clamp(start, self.tiles.len());
        let range = start..end;
        if range == self.tile_range {
            return;
        }
        self.tile_range = range;
        self.tile_revision = self.tile_revision.wrapping_add(1);
        retain_visible_tiles(&mut self.tile_cache, &self.tile_range);
        self.tile_loads.retain(&self.tile_range);
        cx.notify();
        self.start_tile_worker(cx);
    }

    fn retry_tile(&mut self, tile_id: usize, cx: &mut Context<Self>) {
        if !self.tile_range.contains(&tile_id) || !self.tile_loads.retry(tile_id) {
            return;
        }
        cx.notify();
        self.start_tile_worker(cx);
    }

    fn render_tile_range(&self, image_height: u32) -> Range<usize> {
        let Some((visible_top, last_offset)) = self.viewport_geometry.get() else {
            return self.tile_range.clone();
        };
        let offset_delta = self.scroll_handle.offset().y - last_offset;
        // Prepaint bounds already include the scroll offset. Predict its next
        // position so a fast scroll gets placeholders before the deferred update.
        let visible_top = visible_top - offset_delta.as_f32();
        visible_tile_range(
            self.image.width(),
            image_height,
            self.scale,
            self.zoom,
            visible_top..visible_top + self.scroll_handle.bounds().size.height.as_f32(),
            TILE_OVERSCAN,
        )
    }

    fn start_tile_worker(&mut self, cx: &mut Context<Self>) {
        if self.tile_worker_active
            || !self.tiles[self.tile_range.clone()].iter().any(|tile| {
                self.tile_loads.can_attempt(tile.id, self.tile_revision)
                    && !self.tile_cache.contains_key(&tile.id)
            })
        {
            return;
        }

        self.tile_worker_active = true;
        let image = self.image.clone();
        self.tile_task = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                loop {
                    let next = this
                        .update(cx, |this, _| {
                            let tile = this.tiles[this.tile_range.clone()].iter().copied().find(
                                |tile| {
                                    this.tile_loads.can_attempt(tile.id, this.tile_revision)
                                        && !this.tile_cache.contains_key(&tile.id)
                                },
                            )?;
                            Some((this.tile_revision, tile))
                        })
                        .ok()
                        .flatten();
                    let Some((revision, tile)) = next else {
                        this.update(cx, |this, _| {
                            this.tile_worker_active = false;
                        })
                        .ok();
                        break;
                    };

                    let image = image.clone();
                    let render = cx
                        .background_executor()
                        .spawn(async move { build_tile(&image, tile) })
                        .await;
                    let render = match render {
                        Ok(render) => render,
                        Err(err) => {
                            let error = format!("{err:#}");
                            log::warn!("failed to load editor tile {}: {error}", tile.id);
                            this.update(cx, |this, cx| {
                                let visible = this.tile_range.contains(&tile.id);
                                this.tile_loads.fail(tile.id, revision, error);
                                if !visible {
                                    this.tile_loads.retain(&this.tile_range);
                                }
                                if visible && this.tile_revision == revision {
                                    cx.notify();
                                }
                            })
                            .ok();
                            continue;
                        }
                    };
                    let keep_going = this
                        .update(cx, |this, cx| {
                            if this.tile_revision != revision || !this.tile_range.contains(&tile.id)
                            {
                                // Keep one sequential worker and let it pick up
                                // the latest range instead of converting this stale tile.
                                return true;
                            }
                            if let Entry::Vacant(entry) = this.tile_cache.entry(tile.id) {
                                entry.insert(render);
                                this.tile_loads.loaded(tile.id);
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        this.update(cx, |this, _| {
                            this.tile_worker_active = false;
                        })
                        .ok();
                        break;
                    }
                }
            }),
        );
    }

    fn persist_defaults(&self, cx: &mut App) {
        if self.annotations.selected().is_some() {
            return;
        }
        let defaults = self.annotations.config().clone();
        AppSettings::update(cx, |config| {
            config.annotations.apply_style_defaults(&defaults);
        });
    }

    fn sync_style_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let style = self.annotations.style();
        let ix = self.annotations.active_tool().style_index();
        if self.color_shown != style.color {
            self.color_shown = style.color;
            let color = Hsla::from(rgb(style.color));
            self.color_picker
                .update(cx, |state, cx| state.set_value(color, window, cx));
        }
        if self.size_shown[ix] != style.size {
            self.size_shown[ix] = style.size;
            self.size_sliders[ix].update(cx, |state, cx| state.set_value(style.size, window, cx));
        }
    }

    fn show_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast = Some((text.into(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(TOAST_DURATION).await;
            this.update(cx, |this, cx| {
                if this
                    .toast
                    .as_ref()
                    .is_some_and(|(_, at)| at.elapsed() >= TOAST_DURATION)
                {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn to_logical(&self, window_pos: Point<Pixels>) -> Option<[f32; 2]> {
        let bounds = self.canvas_bounds.get()?;
        let x = ((window_pos.x - bounds.origin.x).as_f32() / self.zoom).max(0.0);
        let y = ((window_pos.y - bounds.origin.y).as_f32() / self.zoom).max(0.0);
        let max_x = self.image.width() as f32 / self.scale;
        let max_y = self.image.height() as f32 / self.scale;
        Some([x.min(max_x), y.min(max_y)])
    }

    fn to_pixel_coords(&self, window_pos: Point<Pixels>) -> Option<[i32; 2]> {
        let bounds = self.canvas_bounds.get()?;
        let (img_w, img_h) = self.image.dimensions();
        let x =
            (((window_pos.x - bounds.origin.x).as_f32() / self.zoom) * self.scale).round() as i32;
        let y =
            (((window_pos.y - bounds.origin.y).as_f32() / self.zoom) * self.scale).round() as i32;
        Some([x.clamp(0, img_w as i32), y.clamp(0, img_h as i32)])
    }

    fn is_cropped(&self) -> bool {
        let (img_w, img_h) = self.image.dimensions();
        self.crop.is_cropped(img_w, img_h)
    }

    fn export_captured(&mut self, cx: &App) -> anyhow::Result<Captured> {
        self.annotations.commit();
        let watermark_cfg = AppSettings::get(cx).watermark.clone();
        let watermark = if watermark_cfg.target_enabled(WatermarkTarget::Screenshot) {
            watermark_cfg
                .preset(WatermarkTarget::Screenshot)
                .ok_or_else(|| anyhow::anyhow!("watermark template is unavailable"))
                .and_then(|preset| {
                    crate::export::watermark_spec(preset, AppSettings::watermark_dir(cx))
                })?
        } else {
            WatermarkSpec::default()
        };
        let content = crop_and_shift_shapes(
            &self.image,
            self.hdr.as_deref(),
            self.annotations.committed(),
            self.scale,
            self.crop,
        )?;
        Ok(Captured::from_parts(
            content.image,
            content.hdr,
            self.scale,
            content.shapes,
            watermark,
        ))
    }

    fn export_captured_for_history(&mut self, cx: &App) -> anyhow::Result<Captured> {
        match self.export_captured(cx) {
            Ok(captured) => Ok(captured),
            Err(err) => {
                log::warn!("scroll editor watermark skipped for history save: {err:#}");
                self.annotations.commit();
                let content = crop_and_shift_shapes(
                    &self.image,
                    self.hdr.as_deref(),
                    self.annotations.committed(),
                    self.scale,
                    self.crop,
                )?;
                Ok(Captured::from_parts(
                    content.image,
                    content.hdr,
                    self.scale,
                    content.shapes,
                    WatermarkSpec::default(),
                ))
            }
        }
    }

    fn remember_if_unrecorded(&mut self, cx: &mut App) {
        if self.recorded_in_history {
            return;
        }
        match self.export_captured_for_history(cx) {
            Ok(captured) => {
                self.recorded_in_history = true;
                cx.defer(move |cx| {
                    Controller::global(cx).update(cx, |controller, cx| {
                        controller.remember(&captured, cx);
                    });
                });
            }
            Err(err) => {
                log::warn!("failed to record scroll editor image into history on close: {err:#}");
            }
        }
    }

    fn copy_result(&mut self, cx: &mut Context<Self>) {
        match self.export_captured(cx) {
            Ok(captured) => {
                self.recorded_in_history = true;
                let (w, h) = captured.clean_sdr.dimensions();
                Controller::global(cx).update(cx, |controller, cx| {
                    controller.remember_and_copy(captured, cx);
                });
                self.show_toast(
                    t!("image_editor.copied", width = w, height = h).to_string(),
                    cx,
                );
            }
            Err(err) => self.show_toast(format!("{err:#}"), cx),
        }
    }

    fn save_result(&mut self, cx: &mut Context<Self>) {
        match self.export_captured(cx) {
            Ok(captured) => {
                self.recorded_in_history = true;
                Controller::global(cx).update(cx, |controller, cx| {
                    controller.remember_and_save(captured, cx);
                });
            }
            Err(err) => self.show_toast(format!("{err:#}"), cx),
        }
    }

    fn pin_result(&mut self, cx: &mut Context<Self>) {
        match self.export_captured(cx) {
            Ok(captured) => {
                self.recorded_in_history = true;
                Controller::global(cx).update(cx, |controller, cx| {
                    controller.remember_and_pin(captured, cx);
                });
            }
            Err(err) => self.show_toast(format!("{err:#}"), cx),
        }
    }

    fn ocr_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_inline_ocr(window, cx);
    }

}
