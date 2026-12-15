//! Pinned captures: borderless, always-on-top image windows.

use std::{
    cell::Cell,
    collections::{HashMap, hash_map::Entry},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui_kit::component::{
    ActiveTheme as _, native_menu::NativeMenu, scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, Context, DisplayId, FocusHandle,
    InteractiveElement as _, IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _, Pixels, Render, RenderImage,
    ScrollEvent, ScrollHandle, SharedString, Size, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Task, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions, actions, canvas, div, img, prelude::FluentBuilder as _, px, size,
};

use snapit_capture::ImageSource;

use crate::controller::{Captured, Controller};
use crate::export::{ExportComposition, ExportResult};
use crate::ocr_view::inline::InlineOcrSession;

mod io;
mod ocr;
mod tiles;
pub use io::open_file;
pub(crate) use io::{open_file_with_hdr, png_has_hdr_cicp};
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
    let (display_id, bounds, zoom, scrollable) = match placement {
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
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        display_id,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| PinView::new(captured, image, natural, zoom, scrollable, window, cx))
    });
    cx.spawn(async move |_| {
        if let Err(err) = task.await {
            log::error!("failed to open pin window: {err:#}");
        }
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
    toast: Option<(SharedString, Instant)>,
    natural: Size<Pixels>,
    zoom: f32,
    opacity: f32,
    corner_radius: f32,
    scrollable: bool,
    scroll_handle: ScrollHandle,
    focus_handle: FocusHandle,
}

impl PinView {
    fn new(
        captured: Captured,
        image: Arc<ImageSource>,
        natural: Size<Pixels>,
        zoom: f32,
        scrollable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            toast: None,
            natural,
            zoom,
            opacity: 1.0,
            corner_radius,
            scrollable,
            scroll_handle: ScrollHandle::new(),
            focus_handle,
        };
        let initial_range = visible_tile_range(
            width,
            height,
            view.captured.scale,
            zoom,
            0.0..window.viewport_size().height.as_f32(),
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
        let visible = if self.scrollable {
            let (visible_top, last_offset) = self
                .viewport_geometry
                .get()
                .unwrap_or((0.0, self.scroll_handle.offset().y));
            let offset_delta = self.scroll_handle.offset().y - last_offset;
            let visible_top = visible_top - offset_delta.as_f32();
            let height = self.scroll_handle.bounds().size.height.as_f32();
            let height = if height > 0.0 {
                height
            } else {
                window.viewport_size().height.as_f32()
            };
            visible_top..visible_top + height
        } else {
            0.0..window.viewport_size().height.as_f32()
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
        window.resize(next);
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

impl Render for PinView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let background = theme.background;
        let render_range = self.render_tile_range(window);
        self.request_tile_range(render_range.clone(), cx);
        self.start_tile_worker(cx);

        let content_w = if self.scrollable {
            self.natural.width * self.zoom
        } else {
            window.viewport_size().width
        };
        let content_h = self.natural.height * self.zoom;
        let scale = self.captured.scale;
        let zoom = self.zoom;
        let tile_elements = |range: Range<usize>| {
            range
                .filter_map(|id| {
                    self.tiles.get(id).map(|tile| {
                        let tile_h = px((tile.height as f32 / scale) * zoom);
                        div()
                            .id(SharedString::from(format!("pin-tile-{id}")))
                            .absolute()
                            .left_0()
                            .top(px((tile.y as f32 / scale) * zoom))
                            .w(content_w)
                            .h(tile_h)
                            .bg(background)
                            .when_some(self.tile_cache.get(&id), |tile, render| {
                                tile.child(
                                    img(render.clone()).size_full().object_fit(ObjectFit::Fill),
                                )
                            })
                    })
                })
                .collect::<Vec<_>>()
        };

        let viewport_geometry = self.viewport_geometry.clone();
        let content_bounds = self.content_bounds.clone();
        let scroll_handle = self.scroll_handle.clone();
        let scrollable = self.scrollable;
        let ocr_overlay = self
            .ocr
            .is_active()
            .then(|| self.render_inline_ocr_overlay(content_w, content_h, &theme, cx))
            .flatten();
        let ocr_bar = self.render_inline_ocr_bar(&theme, cx);
        let toast = self.render_toast(&theme);
        let retry_label = t!("permission.recheck").to_string();
        let error_elements = |range: Range<usize>| {
            range
                .filter_map(|id| {
                    let tile = self.tiles.get(id)?;
                    let error = self.tile_loads.error(id, self.tile_revision)?;
                    let message = format!("{error}\n{retry_label}");
                    Some(
                        div()
                            .id(SharedString::from(format!("pin-tile-error-{id}")))
                            .absolute()
                            .left_0()
                            .top(px((tile.y as f32 / scale) * zoom))
                            .w(content_w)
                            .h(px((tile.height as f32 / scale) * zoom))
                            .bg(background)
                            .border_1()
                            .border_color(theme.danger)
                            .overflow_hidden()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.retry_tile(id, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                div()
                                    .size_full()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap_1()
                                    .p_2()
                                    .text_xs()
                                    .text_color(theme.danger)
                                    .child(message),
                            ),
                    )
                })
                .collect::<Vec<_>>()
        };
        let geometry = || {
            let viewport_geometry = viewport_geometry.clone();
            let content_bounds = content_bounds.clone();
            let scroll_handle = scroll_handle.clone();
            div().absolute().inset_0().child(
                canvas(
                    move |bounds, _, _cx| {
                        content_bounds.set(Some(bounds));
                        let viewport = scroll_handle.bounds();
                        let visible_top = if scrollable {
                            (viewport.top() - bounds.top()).as_f32()
                        } else {
                            0.0
                        };
                        viewport_geometry.set(Some((visible_top, scroll_handle.offset().y)));
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
        };

        div()
            .id("pin")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .when(self.corner_radius > 0.0, |this| {
                this.rounded(px(self.corner_radius)).overflow_hidden()
            })
            .opacity(self.opacity)
            .when(self.ocr.is_active(), |this| this.cursor_default())
            .when(!self.ocr.is_active(), |this| this.cursor_move())
            .on_action(cx.listener(|this, _: &EscapePin, window, cx| {
                if this.ocr.is_active() {
                    this.exit_inline_ocr(cx);
                } else {
                    crate::overlay::close_window(window);
                }
            }))
            .on_action(
                cx.listener(|_, _: &ClosePin, window, _| crate::overlay::close_window(window)),
            )
            .on_action(cx.listener(|this, _: &CopyPin, _, cx| {
                if this.ocr.is_active() {
                    this.copy_inline_ocr_text(cx);
                } else {
                    this.copy_image(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyPinImage, _, cx| this.copy_image(cx)))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::edit))
            .on_action(cx.listener(|this, _: &RecognizePin, _, cx| this.toggle_inline_ocr(cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, w, cx| this.set_zoom(this.zoom * 1.25, w, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, w, cx| this.set_zoom(this.zoom / 1.25, w, cx)))
            .on_action(cx.listener(|this, _: &ResetZoom, w, cx| this.set_zoom(1.0, w, cx)))
            .on_action(cx.listener(|this, _: &Opacity100, _, cx| this.set_opacity(1.0, cx)))
            .on_action(cx.listener(|this, _: &Opacity80, _, cx| this.set_opacity(0.8, cx)))
            .on_action(cx.listener(|this, _: &Opacity60, _, cx| this.set_opacity(0.6, cx)))
            .on_action(cx.listener(|this, _: &Opacity40, _, cx| this.set_opacity(0.4, cx)))
            .on_key_down(cx.listener(|this, event, _, cx| this.inline_ocr_key_down(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_exit(cx.listener(|this, _: &MouseExitEvent, _, cx| {
                if this.ocr.clear_hover() {
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(if self.scrollable {
                let content = div()
                    .id("pin-content")
                    .relative()
                    .w(content_w)
                    .h(content_h)
                    .children(tile_elements(render_range.clone()))
                    .child(geometry())
                    .when_some(ocr_overlay, |this, overlay| this.child(overlay))
                    .children(error_elements(render_range));
                div()
                    .id("pin-scroll-wrap")
                    .size_full()
                    .relative()
                    .child(
                        div()
                            .id("pin-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .child(content),
                    )
                    .vertical_scrollbar(&self.scroll_handle)
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .children(tile_elements(render_range.clone()))
                    .child(geometry())
                    .when_some(ocr_overlay, |this, overlay| this.child(overlay))
                    .children(error_elements(render_range))
                    .into_any_element()
            })
            .when_some(ocr_bar, |this, bar| this.child(bar))
            .when_some(toast, |this, toast| this.child(toast))
            .when_some(self.tile_layout_error.as_ref(), |this, error| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(error.clone()),
                )
            })
    }
}


#[cfg(test)]
mod tests;
