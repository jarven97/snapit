//! Pinned captures: borderless, always-on-top image windows.

use std::{
    cell::Cell,
    collections::{HashMap, hash_map::Entry},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, Context, DisplayId, FocusHandle, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderImage, ScrollEvent,
    ScrollHandle, SharedString, Size, Styled as _, Task, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, actions, px, size,
};

use snapit_capture::ImageSource;

use crate::controller::{Captured, Controller};
use crate::export::{ExportComposition, ExportResult};
use crate::ocr_view::inline::InlineOcrSession;
use crate::settings::AppSettings;

mod io;
mod ocr;
mod render;
mod shadow;
mod tiles;
pub use io::open_file;
pub(crate) use io::{open_file_with_hdr, png_has_hdr_cicp};
use shadow::*;
use tiles::*;

const CONTEXT: &str = "SnapItPin";
const ZOOM_RANGE: (f32, f32) = (0.1, 5.0);
const MIN_OPACITY: f32 = 0.2;
/// Pins opened away from their selection start at most this share of the display.
const MAX_INITIAL_SHARE: f32 = 0.6;
const MIN_SIDE: f32 = 24.;

actions!(
    snapit_pin,
    [
        EscapePin, ClosePin, CopyPin, CopyPinImage, SavePin, EditPin, RecognizePin, ZoomIn,
        ZoomOut, ResetZoom, Opacity100, Opacity80, Opacity60, Opacity40
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", EscapePin, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("w"), ClosePin, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("c"), CopyPin, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("s"), SavePin, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("="), ZoomIn, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("-"), ZoomOut, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("0"), ResetZoom, Some(CONTEXT)),
    ]);
}

/// Where a pin appears: over the selection it was made from, or centered.
pub struct Placement {
    pub display_id: Option<DisplayId>,
    pub bounds: Bounds<Pixels>,
}

pub(crate) fn image_source(
    composition: &ExportComposition,
) -> std::result::Result<Arc<ImageSource>, String> {
    let result = composition.result()?;
    match result.as_ref() {
        ExportResult::Sdr(image) => Ok(image.clone()),
        // HDR pins still use the existing full SDR preview until HDR pin
        // migration is implemented.
        ExportResult::Hdr(_) => Ok(Arc::new(ImageSource::Memory(composition.sdr_preview()?))),
    }
}

pub fn open(
    captured: Captured,
    image: Arc<ImageSource>,
    placement: Option<Placement>,
    cx: &mut App,
) {
    log::info!(
        "pin image: {}x{} source={} scale={:.2}",
        image.width(),
        image.height(),
        if image.is_disk() { "disk" } else { "memory" },
        captured.scale
    );
    let natural = size(
        px(image.width() as f32 / captured.scale),
        px(image.height() as f32 / captured.scale),
    );
    let display_size = display_id_size(placement.as_ref().and_then(|p| p.display_id), cx);
    let is_tall =
        natural.height > display_size.height * 0.8 && natural.height > natural.width * 1.5;
    let (display_id, content_bounds, zoom, scrollable) = match placement {
        Some(placement) => {
            if is_tall {
                let win_h = placement.bounds.size.height.min(display_size.height * 0.75);
                let bounds = Bounds::new(
                    placement.bounds.origin,
                    size(
                        placement.bounds.size.width.max(px(MIN_SIDE)),
                        win_h.max(px(MIN_SIDE)),
                    ),
                );
                (placement.display_id, bounds, 1.0, true)
            } else {
                (placement.display_id, placement.bounds, 1.0, false)
            }
        }
        None => {
            if is_tall {
                let zoom = ((display_size.width * 0.55) / natural.width).clamp(0.25, 1.0);
                let win_w = (natural.width * zoom).max(px(MIN_SIDE));
                let win_h = (natural.height * zoom)
                    .min(display_size.height * 0.75)
                    .max(px(MIN_SIDE));
                (
                    None,
                    Bounds::centered(None, size(win_w, win_h), cx),
                    zoom,
                    true,
                )
            } else {
                let zoom = ((display_size.width / natural.width)
                    .min(display_size.height / natural.height)
                    * MAX_INITIAL_SHARE)
                    .min(1.0);
                let size = scaled(natural, zoom);
                (None, Bounds::centered(None, size, cx), zoom, false)
            }
        }
    };
    let shadow = PinShadowInsets::for_enabled(AppSettings::get(cx).capture.pin_shadow);
    let window_bounds = shadow.expand_bounds(content_bounds);
    let expected_origin = window_bounds.origin;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(window_bounds)),
        titlebar: None,
        focus: true,
        show: !cfg!(target_os = "macos"),
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        display_id,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let task = cx.open_window(options, move |window, cx| {
        let layout = PinLayout {
            natural,
            zoom,
            scrollable,
            shadow,
        };
        let view = cx.new(|cx| PinView::new(captured, image, layout, window, cx));
        cx.new(|cx| {
            let mut root = gpui_kit::base::Root::new(view, window, cx);
            root.style().background = Some(gpui_kit::transparent_black().into());
            root
        })
    });
    cx.spawn(async move |cx| match task.await {
        Ok(handle) => {
            #[cfg(target_os = "macos")]
            crate::overlay::present_borderless_pin_window(handle.into(), expected_origin, cx);
            #[cfg(not(target_os = "macos"))]
            let _ = (handle, expected_origin, cx);
        }
        Err(err) => log::error!("failed to open pin window: {err:#}"),
    })
    .detach();
}

fn display_id_size(display_id: Option<DisplayId>, cx: &App) -> Size<Pixels> {
    display_id
        .and_then(|id| cx.displays().into_iter().find(|d| d.id() == id))
        .or_else(|| cx.primary_display())
        .map(|d| d.bounds().size)
        .unwrap_or_else(|| size(px(1440.), px(900.)))
}

fn scaled(natural: Size<Pixels>, zoom: f32) -> Size<Pixels> {
    size(
        (natural.width * zoom).max(px(MIN_SIDE)),
        (natural.height * zoom).max(px(MIN_SIDE)),
    )
}

pub struct PinView {
    captured: Captured,
    image: Arc<ImageSource>,
    tiles: Vec<PinTile>,
    tile_range: Range<usize>,
    tile_cache: HashMap<usize, Arc<RenderImage>>,
    tile_loads: TileLoadState,
    tile_layout_error: Option<String>,
    tile_revision: u64,
    tile_task: Option<Task<()>>,
    tile_worker_active: bool,
    requested_tile_range: Rc<Cell<Option<(usize, usize)>>>,
    viewport_geometry: Rc<Cell<Option<(f32, Pixels)>>>,
    content_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ocr: InlineOcrSession,
    ocr_text_window: Option<gpui_kit::AnyWindowHandle>,
    toast: Option<(SharedString, Instant)>,
    natural: Size<Pixels>,
    zoom: f32,
    opacity: f32,
    corner_radius: f32,
    shadow: PinShadowInsets,
    scrollable: bool,
    scroll_handle: ScrollHandle,
    focus_handle: FocusHandle,
}

struct PinLayout {
    natural: Size<Pixels>,
    zoom: f32,
    scrollable: bool,
    shadow: PinShadowInsets,
}

impl PinView {
    fn new(
        captured: Captured,
        image: Arc<ImageSource>,
        layout: PinLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let PinLayout {
            natural,
            zoom,
            scrollable,
            shadow,
        } = layout;
        crate::overlay::set_floating_window_level(window);
        let corner_radius = crate::overlay::configure_pin_window(window);
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let (width, height) = image.dimensions();
        let (tiles, tile_layout_error) = match describe_pin_tiles(width, height) {
            Ok(tiles) => (tiles, None),
            Err(err) => {
                let error = format!("{err:#}");
                log::error!("failed to describe pin tiles: {error}");
                (Vec::new(), Some(error))
            }
        };
        let mut view = Self {
            captured,
            image,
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
            content_bounds: Rc::new(Cell::new(None)),
            ocr: InlineOcrSession::default(),
            ocr_text_window: None,
            toast: None,
            natural,
            zoom,
            opacity: 1.0,
            corner_radius,
            shadow,
            scrollable,
            scroll_handle: ScrollHandle::new(),
            focus_handle,
        };
        let initial_range = visible_tile_range(
            width,
            height,
            view.captured.scale,
            zoom,
            0.0..shadow.inset_size(window.viewport_size()).height.as_f32(),
            TILE_OVERSCAN,
        );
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

    fn render_tile_range(&self, window: &Window) -> Range<usize> {
        let card_h = self.shadow.inset_size(window.viewport_size()).height.as_f32();
        let visible = if self.scrollable {
            let (visible_top, last_offset) = self
                .viewport_geometry
                .get()
                .unwrap_or((0.0, self.scroll_handle.offset().y));
            let offset_delta = self.scroll_handle.offset().y - last_offset;
            let visible_top = visible_top - offset_delta.as_f32();
            let height = self.scroll_handle.bounds().size.height.as_f32();
            let height = if height > 0.0 { height } else { card_h };
            visible_top..visible_top + height
        } else {
            0.0..card_h
        };
        visible_tile_range(
            self.image.width(),
            self.image.height(),
            self.captured.scale,
            self.zoom,
            visible,
            TILE_OVERSCAN,
        )
    }

    fn request_tile_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let key = (range.start, range.end);
        if self.requested_tile_range.get() == Some(key) {
            return;
        }
        self.requested_tile_range.set(Some(key));
        let view = cx.entity().downgrade();
        cx.defer(move |cx| {
            view.update(cx, |this, cx| this.set_tile_range(range, cx))
                .ok();
        });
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
                        this.update(cx, |this, _| this.tile_worker_active = false)
                            .ok();
                        break;
                    };

                    let image = image.clone();
                    let render = cx
                        .background_executor()
                        .spawn(async move { build_pin_tile(&image, tile) })
                        .await;
                    let render = match render {
                        Ok(render) => render,
                        Err(err) => {
                            let error = format!("{err:#}");
                            log::warn!("failed to load pin tile {}: {error}", tile.id);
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
                        this.update(cx, |this, _| this.tile_worker_active = false)
                            .ok();
                        break;
                    }
                }
            }),
        );
    }

    fn set_zoom(&mut self, zoom: f32, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        if (zoom - self.zoom).abs() < f32::EPSILON {
            return;
        }
        self.zoom = zoom;
        let mut next = scaled(self.natural, zoom);
        if self.scrollable {
            let max_h = window
                .display(cx)
                .map(|d| d.bounds().size.height)
                .unwrap_or_else(|| display_id_size(None, cx).height)
                * 0.85;
            next.height = next.height.min(max_h).max(px(MIN_SIDE));
        }
        window.resize(self.shadow.expand_size(next));
        cx.notify();
    }

    fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.opacity = opacity.clamp(MIN_OPACITY, 1.0);
        cx.notify();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        if self.inline_ocr_mouse_down(event.position, event.modifiers, cx) {
            cx.stop_propagation();
            return;
        }
        if event.click_count >= 2 {
            crate::overlay::close_window(window);
        } else {
            #[cfg(target_os = "windows")]
            crate::recording_bar::native_drag(window);
            #[cfg(not(target_os = "windows"))]
            window.start_window_move();
        }
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = event.pressed_button == Some(MouseButton::Left);
        if self.inline_ocr_mouse_move(event.position, pressed, cx) && pressed {
            cx.stop_propagation();
        }
    }

    fn on_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inline_ocr_mouse_up(cx) {
            cx.stop_propagation();
        }
    }

    fn on_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let opacity = |percent: u8| (self.opacity * 100.).round() as u8 == percent;
        let ocr_label = if self.ocr.is_active() {
            t!("pin.exit_ocr").to_string()
        } else {
            t!("pin.ocr").to_string()
        };
        NativeMenu::new()
            .menu(t!("pin.copy").to_string(), Box::new(CopyPinImage))
            .menu(t!("pin.save").to_string(), Box::new(SavePin))
            .menu(t!("pin.edit").to_string(), Box::new(EditPin))
            .menu(ocr_label, Box::new(RecognizePin))
            .separator()
            .submenu(
                t!("pin.opacity").to_string(),
                NativeMenu::new()
                    .menu_with_check("100%", opacity(100), Box::new(Opacity100))
                    .menu_with_check("80%", opacity(80), Box::new(Opacity80))
                    .menu_with_check("60%", opacity(60), Box::new(Opacity60))
                    .menu_with_check("40%", opacity(40), Box::new(Opacity40)),
            )
            .submenu(
                t!("pin.zoom").to_string(),
                NativeMenu::new()
                    .menu(t!("pin.zoom_in").to_string(), Box::new(ZoomIn))
                    .menu(t!("pin.zoom_out").to_string(), Box::new(ZoomOut))
                    .menu_with_check(
                        t!("pin.reset_zoom").to_string(),
                        (self.zoom - 1.0).abs() < 0.01,
                        Box::new(ResetZoom),
                    ),
            )
            .separator()
            .menu(t!("pin.close").to_string(), Box::new(ClosePin))
            .show(event.position, window, cx);
    }

    /// Scroll zooms; for tall scrollable pins, plain scroll moves through the
    /// image while Cmd/Ctrl+scroll zooms and Alt+scroll changes opacity.
    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(window.line_height()).y.as_f32();
        if delta == 0. {
            return;
        }
        if event.modifiers.alt {
            self.set_opacity(self.opacity + delta * 0.002, cx);
            cx.stop_propagation();
        } else if !self.scrollable || event.modifiers.platform || event.modifiers.control {
            self.set_zoom(self.zoom * (delta * 0.005).exp(), window, cx);
            cx.stop_propagation();
        }
    }

    fn copy_image(&mut self, cx: &mut Context<Self>) {
        let captured = self.captured.clone();
        Controller::global(cx).update(cx, |controller, cx| controller.copy_image(captured, cx));
    }

    fn save(&mut self, _: &SavePin, _: &mut Window, cx: &mut Context<Self>) {
        let captured = self.captured.clone();
        Controller::global(cx).update(cx, |controller, cx| controller.save_image(captured, cx));
    }

    fn edit(&mut self, _: &EditPin, window: &mut Window, cx: &mut Context<Self>) {
        self.exit_inline_ocr(cx);
        let image = self.image.as_ref().clone();
        let hdr = match self.captured.composition.result().ok().as_deref() {
            Some(ExportResult::Hdr(hdr)) => Some(hdr.image().clone()),
            _ => self.captured.composition.hdr_source().cloned(),
        };
        let scale = self.captured.scale;
        let display_id = window.display(cx).map(|d| d.id());
        crate::overlay::close_window(window);
        cx.defer(move |cx| {
            Controller::global(cx).update(cx, |controller, cx| {
                controller.open_image_editor_from_pin(image, hdr, scale, display_id, cx);
            });
        });
    }
}

#[cfg(test)]
mod tests;
