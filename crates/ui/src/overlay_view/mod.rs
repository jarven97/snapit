//! Shared GPUI capture, annotation, live scroll-stitch, and live GIF/APNG recording overlay.

mod live_bars;
mod sessions;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    App, Bounds, Context, CursorStyle, ImageSource, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _,
    Pixels, Point, Render, RenderImage, Size, Styled as _, StyledImage as _, Task, Window, canvas,
    div, hsla, img, point, prelude::FluentBuilder as _, px, rgb, size,
};
use snapit_annotate::{COLORS, Layer, MosaicCache, MosaicSource, Tool};
use snapit_codec::RecordFormat;
use snapit_core::{MonitorInfo, Region, RgbaImage, Screenshot, WindowInfo};
use snapit_platform::{ExportFormat, SnapItHost, SnapWindowRect};
use snapit_store::{AnnotationConfig, ToolbarConfig, ToolbarItem};

use crate::capture_toolbar::{self, CaptureToolbarOptions};
use crate::frame_source::FrameGrabber;
use crate::record_session::LiveRecordSession;
use crate::scroll_session::LiveScrollSession;

/// Initial capture mode requested when opening [`SnapItOverlayView`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Screenshot,
    Scroll,
    RecordGif,
    RecordApng,
    RecordVideo,
}

/// Optional host-provided driver for real video recording (e.g. browser `MediaRecorder`
/// over the cropped live canvas stream on WebAssembly).
pub trait VideoRecorderDriver: Send + Sync {
    /// Start recording the given logical `region` (with backing `scale`).
    /// Returns the active format label (e.g. `"WEBM"` or `"MP4"`).
    fn start(&self, region: Bounds<Pixels>, scale: f32) -> Result<String, String>;
    fn set_paused(&self, paused: bool) -> Result<(), String>;
    /// Stop recording and trigger export/download with `filename_stem` (without extension).
    fn stop(&self, filename_stem: &str) -> Result<String, String>;
    fn cancel(&self);
}

pub type OverlayCaptureCallback =
    Arc<dyn Fn(RgbaImage, Bounds<Pixels>, f32, &mut Window, &mut App) + Send + Sync>;
pub type OverlayCloseCallback = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;
pub type OverlayToastCallback = Arc<dyn Fn(String, &mut Window, &mut App) + Send + Sync>;
pub type OverlayLiveCaptureCallback = Arc<dyn Fn(bool) + Send + Sync>;
pub type OverlayAutoScrollCallback = Arc<dyn Fn(Point<Pixels>, f32) + Send + Sync>;

/// Host shell callbacks invoked by [`SnapItOverlayView`] on completion or toast updates.
pub struct OverlayCallbacks {
    pub on_pin: OverlayCaptureCallback,
    pub on_capture: Option<OverlayCaptureCallback>,
    pub on_close: OverlayCloseCallback,
    pub on_toast: OverlayToastCallback,
    pub video_recorder: Option<Arc<dyn VideoRecorderDriver>>,
    /// Optional hook notified when live continuous frame capture (scroll / recording) starts or stops.
    pub on_live_capture_changed: Option<OverlayLiveCaptureCallback>,
    /// Optional hook to inject a synthetic wheel scroll at `(point, delta_y)` for auto-scrolling.
    pub on_auto_scroll: Option<OverlayAutoScrollCallback>,
}

pub(super) struct LiveVideoSession {
    pub region: Bounds<Pixels>,
    pub paused: bool,
    pub elapsed: std::time::Duration,
    pub max_duration: std::time::Duration,
    pub format_label: String,
}

pub(super) enum ActiveSession {
    Still,
    Scroll(Box<LiveScrollSession>),
    Record(LiveRecordSession),
    Video(LiveVideoSession),
}

/// Full-screen SnapIt overlay Entity supporting Still Capture + Annotation,
/// Live Scroll Stitching (`snapit-stitch`), and Live GIF/APNG Recording (`snapit-codec`).
pub struct SnapItOverlayView {
    pub(super) host: Arc<dyn SnapItHost>,
    pub(super) grabber: FrameGrabber,
    pub(super) callbacks: OverlayCallbacks,
    requested_mode: CaptureMode,
    pub(super) screenshot: Screenshot,
    backdrop: Arc<RenderImage>,
    from_live_canvas: bool,
    pub(super) viewport: Size<Pixels>,
    pub(super) scale: f32,
    windows: Vec<SnapWindowRect>,
    hovered_window: Option<usize>,
    pub(super) selection: Option<Bounds<Pixels>>,
    selecting_origin: Option<Point<Pixels>>,
    pub(super) active_tool: Option<Tool>,
    active_color_idx: usize,
    pub(super) annotation_config: AnnotationConfig,
    pub(super) toolbar_config: ToolbarConfig,
    pub(super) layer: Layer,
    mosaics: Rc<RefCell<MosaicCache>>,
    drawing_annotation: bool,
    pub(super) stamp: u64,
    pub(super) session: ActiveSession,
    pub(super) _tick_task: Option<Task<()>>,
}

impl SnapItOverlayView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        host: Arc<dyn SnapItHost>,
        grabber: FrameGrabber,
        callbacks: OverlayCallbacks,
        requested_mode: CaptureMode,
        viewport: Size<Pixels>,
        windows: Vec<SnapWindowRect>,
        stamp: u64,
    ) -> Self {
        let logical_w = viewport.width.as_f32().round().max(320.0) as u32;
        let logical_h = viewport.height.as_f32().round().max(200.0) as u32;
        let (rgba, from_live_canvas) =
            grabber().unwrap_or_else(|| (RgbaImage::new(logical_w, logical_h), false));
        let scale = (rgba.width() as f32 / logical_w as f32).max(0.5);
        let backdrop = snapit_annotate::rgba_to_render_image(&rgba);
        let monitor = MonitorInfo::new(1, "SnapIt", 0, 0, logical_w, logical_h, scale, true);
        let snap_windows: Vec<WindowInfo> = windows
            .iter()
            .map(|w| {
                WindowInfo::new(
                    Region::new(
                        w.bounds.origin.x.as_f32(),
                        w.bounds.origin.y.as_f32(),
                        w.bounds.size.width.as_f32(),
                        w.bounds.size.height.as_f32(),
                    ),
                    w.id,
                    1,
                )
            })
            .collect();
        let screenshot = Screenshot::from_rgba(monitor, rgba, snap_windows);
        let annotation_config = AnnotationConfig::default();

        Self {
            host,
            grabber,
            callbacks,
            requested_mode,
            screenshot,
            backdrop,
            from_live_canvas,
            viewport,
            scale,
            windows,
            hovered_window: None,
            selection: None,
            selecting_origin: None,
            active_tool: None,
            active_color_idx: 0,
            layer: Layer::new(annotation_config.clone()),
            annotation_config,
            toolbar_config: ToolbarConfig::default(),
            mosaics: Rc::new(RefCell::new(MosaicCache::default())),
            drawing_annotation: false,
            stamp,
            session: ActiveSession::Still,
            _tick_task: None,
        }
    }

    pub fn from_live_canvas(&self) -> bool {
        self.from_live_canvas
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._tick_task = None;
        self.set_live_capture(false);
        if matches!(self.session, ActiveSession::Video(_))
            && let Some(driver) = &self.callbacks.video_recorder
        {
            driver.cancel();
        }
        self.session = ActiveSession::Still;
        (self.callbacks.on_close)(window, cx);
    }

    pub(super) fn active_rect(&self) -> Option<Bounds<Pixels>> {
        self.selection.or_else(|| {
            self.hovered_window
                .and_then(|ix| self.windows.get(ix))
                .map(|w| w.bounds)
        })
    }

    /// Returns the committed selection for rendering the still-screenshot
    /// toolbar and annotation canvas. Mirrors desktop `OverlayView`: never
    /// shown while actively dragging a selection or when in Scroll/Record mode
    /// (which transitions to its dedicated live bar upon mouse-up).
    fn committed_still_selection(&self) -> Option<Bounds<Pixels>> {
        if !should_show_still_toolbar(self.selecting_origin.is_some(), self.requested_mode) {
            return None;
        }
        self.selection
    }

    pub(super) fn select_tool(&mut self, tool: Tool) {
        self.active_tool = Some(tool);
        self.layer.set_tool(tool);
        self.layer.set_color(COLORS[self.active_color_idx]);
    }

    fn select_color(&mut self, idx: usize) {
        if let Some(&color) = COLORS.get(idx) {
            self.active_color_idx = idx;
            self.layer.set_color(color);
        }
    }

    fn bake_selection(&mut self) -> Option<(RgbaImage, Bounds<Pixels>)> {
        self.layer.commit();
        let sel = self.selection.or_else(|| self.active_rect())?;
        let region = Region::new(
            sel.origin.x.as_f32(),
            sel.origin.y.as_f32(),
            sel.size.width.as_f32(),
            sel.size.height.as_f32(),
        );
        let mut cropped = self.screenshot.crop(region)?;
        let scale = self.screenshot.pixels_per_unit();
        snapit_annotate::bake(&mut cropped, self.layer.committed(), scale);
        Some((cropped, sel))
    }

    fn handle_toolbar_item(
        &mut self,
        item: ToolbarItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tool_key) = item.as_annotation_tool() {
            self.select_tool(Tool::from_key(tool_key));
            cx.notify();
            return;
        }
        match item {
            ToolbarItem::Undo => {
                self.layer.undo();
                cx.notify();
            }
            ToolbarItem::Clear => {
                self.layer.clear();
                cx.notify();
            }
            ToolbarItem::Scroll => self.start_scroll_mode(window, cx),
            ToolbarItem::RecordAnimation => self.start_record_mode(RecordFormat::Gif, window, cx),
            ToolbarItem::RecordVideo => self.start_video_mode(window, cx),
            ToolbarItem::Pin => {
                if let Some((baked, sel)) = self.bake_selection() {
                    let scale = self.screenshot.pixels_per_unit();
                    if let Some(on_capture) = &self.callbacks.on_capture {
                        on_capture(baked.clone(), sel, scale, window, cx);
                    }
                    (self.callbacks.on_pin)(baked, sel, scale, window, cx);
                    (self.callbacks.on_close)(window, cx);
                }
            }
            ToolbarItem::Save | ToolbarItem::Copy => {
                if let Some((baked, sel)) = self.bake_selection() {
                    let scale = self.screenshot.pixels_per_unit();
                    if let Some(on_capture) = &self.callbacks.on_capture {
                        on_capture(baked.clone(), sel, scale, window, cx);
                    }
                    match snapit_core::encode_png(&baked) {
                        Ok(bytes) => {
                            let res = if item == ToolbarItem::Copy {
                                self.host.copy_png(&bytes)
                            } else {
                                let filename = format!("snapit-capture-{}.png", self.stamp);
                                self.host.export_bytes(&filename, ExportFormat::Png, &bytes)
                            };
                            let msg = match res {
                                Ok(ok) => ok,
                                Err(err) => err.to_string(),
                            };
                            (self.callbacks.on_toast)(msg, window, cx);
                            (self.callbacks.on_close)(window, cx);
                        }
                        Err(err) => {
                            (self.callbacks.on_toast)(
                                format!("PNG encode failed: {err}"),
                                window,
                                cx,
                            );
                        }
                    }
                }
            }
            ToolbarItem::Cancel => self.cancel(window, cx),
            _ => {}
        }
    }

    fn handle_still_mouse_down(&mut self, pos: Point<Pixels>) {
        if let (Some(sel), Some(_)) = (self.selection, self.active_tool)
            && sel.contains(&pos)
        {
            let lx = (pos.x - sel.origin.x).as_f32();
            let ly = (pos.y - sel.origin.y).as_f32();
            self.layer.pointer_down(lx, ly);
            self.drawing_annotation = true;
            return;
        }
        self.layer.clear();
        self.active_tool = None;
        self.drawing_annotation = false;
        self.selecting_origin = Some(pos);
        self.selection = Some(Bounds::new(pos, size(px(1.0), px(1.0))));
    }

    fn handle_still_mouse_move(&mut self, pos: Point<Pixels>, constrain: bool) -> bool {
        if self.drawing_annotation
            && let Some(sel) = self.selection
        {
            let lx = (pos.x - sel.origin.x).as_f32();
            let ly = (pos.y - sel.origin.y).as_f32();
            self.layer.pointer_move_constrained(lx, ly, constrain);
            return true;
        }
        if let Some(origin) = self.selecting_origin {
            let x0 = origin.x.min(pos.x);
            let y0 = origin.y.min(pos.y);
            let x1 = origin.x.max(pos.x);
            let y1 = origin.y.max(pos.y);
            self.selection = Some(Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0)));
            return true;
        }
        if self.selection.is_none() {
            let next = self.windows.iter().position(|w| w.bounds.contains(&pos));
            if next != self.hovered_window {
                self.hovered_window = next;
                return true;
            }
        }
        false
    }

    fn handle_still_mouse_up(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.drawing_annotation {
            self.layer.pointer_up();
            self.drawing_annotation = false;
            return true;
        }
        if let Some(origin) = self.selecting_origin.take() {
            let too_small = self
                .selection
                .is_none_or(|b| b.size.width.as_f32() < 8.0 || b.size.height.as_f32() < 8.0);
            if too_small {
                if let Some(win) = self.windows.iter().find(|w| w.bounds.contains(&origin)) {
                    self.selection = Some(win.bounds);
                } else {
                    self.selection = None;
                }
            }
            if self.selection.is_some() {
                match self.requested_mode {
                    CaptureMode::Scroll => self.start_scroll_mode(window, cx),
                    CaptureMode::RecordGif => self.start_record_mode(RecordFormat::Gif, window, cx),
                    CaptureMode::RecordApng => {
                        self.start_record_mode(RecordFormat::Apng, window, cx)
                    }
                    CaptureMode::RecordVideo => self.start_video_mode(window, cx),
                    CaptureMode::Screenshot => {}
                }
            }
            return true;
        }
        false
    }
}

impl Render for SnapItOverlayView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.session {
            ActiveSession::Scroll(scroll) => {
                return self.render_live_scroll(scroll, cx).into_any_element();
            }
            ActiveSession::Record(rec) => {
                return self.render_live_record(rec, cx).into_any_element();
            }
            ActiveSession::Video(video) => {
                return self.render_live_video(video, cx).into_any_element();
            }
            ActiveSession::Still => {}
        }

        let backdrop = Arc::clone(&self.backdrop);
        let active_rect = self.active_rect();
        let locked_selection = self.selection;
        let still_selection = self.committed_still_selection();
        let active_color_idx = self.active_color_idx;
        let viewport = self.viewport;
        let scale = self.scale;
        let dim = hsla(0.0, 0.0, 0.0, 0.48);

        let hovered_label = self
            .hovered_window
            .and_then(|ix| self.windows.get(ix))
            .map(|w| w.title.clone());

        let annotation_canvas = still_selection.map(|sel| {
            let source_img = Arc::new(self.screenshot.image().clone());
            let layer = self.layer.clone();
            let stamp = self.stamp;
            let mosaics = self.mosaics.clone();
            canvas(
                move |_, _, _| (),
                move |_, _, window, cx| {
                    let mut cache = mosaics.borrow_mut();
                    let source = MosaicSource::source_at_with_ratio(
                        &source_img,
                        stamp,
                        [-sel.origin.x.as_f32(), -sel.origin.y.as_f32()],
                        scale,
                    );
                    let clip = [0.0, 0.0, sel.size.width.as_f32(), sel.size.height.as_f32()];
                    snapit_annotate::paint_layer_zoomed_clipped(
                        &layer,
                        sel.origin,
                        scale,
                        1.0,
                        clip,
                        Some(source),
                        &mut cache,
                        window,
                        cx,
                    );
                },
            )
            .absolute()
            .inset_0()
            .size_full()
        });

        let weak = cx.entity().downgrade();
        let toolbar_el = still_selection.map(|sel| {
            // Mirrors desktop SnapIt's `toolbar_origin` and `render_toolbar`:
            // TOOLBAR_HEIGHT = 36, TOOLBAR_WIDTH = 541, TOOLBAR_GAP = 8.
            let toolbar_h = px(36.0);
            let toolbar_w = px(541.0);
            let gap = px(8.0);
            let bottom = sel.origin.y + sel.size.height;
            let sel_right = sel.origin.x + sel.size.width;
            let toolbar_y = if bottom + toolbar_h + gap <= viewport.height {
                bottom + gap
            } else if sel.origin.y >= toolbar_h + gap {
                sel.origin.y - toolbar_h - gap
            } else {
                (bottom - toolbar_h - gap).max(px(0.0))
            };
            let anchor_right = sel_right >= toolbar_w;

            let on_item_click: capture_toolbar::ItemClickFn =
                Rc::new(move |item, _, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.handle_toolbar_item(item, window, cx);
                    });
                });

            let theme = cx.theme();
            let toolbar = capture_toolbar::render_capture_toolbar(
                CaptureToolbarOptions {
                    toolbar_id: "snapit-shared-overlay-toolbar",
                    id_prefix: "snapit-shared",
                    config: &self.toolbar_config,
                    current_tool: self.active_tool,
                    multi_count: None,
                    can_undo: self.layer.can_undo(),
                    capture_actions_disabled: false,
                    include_scroll_only: false,
                    anim_format_label: Some("GIF"),
                    allow_wrap: false,
                    show_empty_more: false,
                    more_open: None,
                    on_item_click,
                    slot_hooks: None,
                },
                theme,
            );

            v_flex()
                .id("snapit-overlay-toolbar-wrap")
                .occlude()
                .cursor_default()
                .absolute()
                .top(toolbar_y)
                .items_start()
                .when(anchor_right, |this| {
                    this.right((viewport.width - sel_right).max(px(0.0)))
                })
                .when(!anchor_right, |this| {
                    this.left(sel.origin.x.max(px(0.0)))
                })
                .gap_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(capture_toolbar::toolbar_card(theme).p_1().child(toolbar))
                .when(self.active_tool.is_some(), |this| {
                    this.child(
                        capture_toolbar::toolbar_card(theme)
                            .px_2()
                            .py_1()
                            .child(
                                h_flex().items_center().gap_1p5().children(
                                    COLORS.into_iter().enumerate().map(|(idx, hex)| {
                                        let is_active = idx == active_color_idx;
                                        div()
                                            .id(("snapit-color-swatch", idx))
                                            .size(px(16.0))
                                            .rounded_full()
                                            .bg(rgb(hex))
                                            .border_2()
                                            .border_color(if is_active {
                                                rgb(0x38bdf8)
                                            } else {
                                                rgb(0x475569)
                                            })
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.select_color(idx);
                                                    cx.notify();
                                                    cx.stop_propagation();
                                                }),
                                            )
                                    }),
                                ),
                            ),
                    )
                })
        });

        let hint_text = match self.requested_mode {
            CaptureMode::Scroll => "Select a window or drag a region to start Scroll Capture",
            CaptureMode::RecordGif => "Select a window or drag a region to start GIF Recording",
            CaptureMode::RecordApng => "Select a window or drag a region to start APNG Recording",
            CaptureMode::RecordVideo => "Select a window or drag a region to start Video Recording",
            CaptureMode::Screenshot => {
                "Hover a window to snap, click to lock, or drag to select region"
            }
        };

        div()
            .id("snapit-capture-overlay")
            .occlude()
            .absolute()
            .inset_0()
            .size_full()
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.handle_still_mouse_down(event.position);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.handle_still_mouse_move(event.position, event.modifiers.shift) {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| {
                    if this.handle_still_mouse_up(window, cx) {
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .child(
                img(ImageSource::Render(backdrop))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .when_none(&active_rect, |this| {
                this.child(div().absolute().inset_0().bg(dim))
            })
            .when_some(active_rect, |this, rect| {
                let top_h = rect.origin.y.max(px(0.0));
                let left_w = rect.origin.x.max(px(0.0));
                let right_x = rect.origin.x + rect.size.width;
                let bottom_y = rect.origin.y + rect.size.height;
                let phys_w = (rect.size.width.as_f32() * scale).round() as u32;
                let phys_h = (rect.size.height.as_f32() * scale).round() as u32;
                let badge = match (&hovered_label, locked_selection.is_some()) {
                    (Some(title), false) => format!("{title} • {phys_w}×{phys_h} px"),
                    _ => format!("{phys_w}×{phys_h} px"),
                };
                let badge_y = (rect.origin.y - px(26.0)).max(px(6.0));

                this.child(div().absolute().left_0().top_0().right_0().h(top_h).bg(dim))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(bottom_y)
                            .right_0()
                            .bottom_0()
                            .bg(dim),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(rect.origin.y)
                            .w(left_w)
                            .h(rect.size.height)
                            .bg(dim),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(right_x)
                            .top(rect.origin.y)
                            .right_0()
                            .h(rect.size.height)
                            .bg(dim),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(rect.origin.x)
                            .top(rect.origin.y)
                            .w(rect.size.width)
                            .h(rect.size.height)
                            .border_2()
                            .border_color(rgb(0x3b82f6)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(rect.origin.x.max(px(8.0)))
                            .top(badge_y)
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(hsla(222.0 / 360.0, 0.45, 0.12, 0.92))
                            .text_xs()
                            .text_color(rgb(0xf8fafc))
                            .child(badge),
                    )
            })
            .when_some(annotation_canvas, |this, el| this.child(el))
            .when_some(toolbar_el, |this, el| this.child(el))
            .when_none(&locked_selection, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_4()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            h_flex()
                                .px_3()
                                .py_1p5()
                                .gap_3()
                                .items_center()
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(0x334155))
                                .bg(hsla(222.0 / 360.0, 0.45, 0.11, 0.92))
                                .text_xs()
                                .text_color(rgb(0xf8fafc))
                                .shadow_lg()
                                .child(hint_text)
                                .child(
                                    div()
                                        .id("snapit-hint-cancel")
                                        .px_2()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(rgb(0xef4444))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                this.cancel(window, cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child("Cancel (Esc)"),
                                ),
                        ),
                )
            })
            .into_any_element()
    }
}

/// Still-screenshot toolbar visibility gate: hidden during an active drag and
/// hidden whenever `requested_mode` will immediately transition to a dedicated
/// Scroll or Recording live bar on mouse-up.
fn should_show_still_toolbar(selecting: bool, mode: CaptureMode) -> bool {
    !selecting && mode == CaptureMode::Screenshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_toolbar_is_hidden_during_drag_and_in_scroll_or_record_modes() {
        assert!(should_show_still_toolbar(false, CaptureMode::Screenshot));
        assert!(!should_show_still_toolbar(true, CaptureMode::Screenshot));
        assert!(!should_show_still_toolbar(true, CaptureMode::Scroll));
        assert!(!should_show_still_toolbar(false, CaptureMode::Scroll));
        assert!(!should_show_still_toolbar(true, CaptureMode::RecordGif));
        assert!(!should_show_still_toolbar(false, CaptureMode::RecordGif));
        assert!(!should_show_still_toolbar(false, CaptureMode::RecordApng));
        assert!(!should_show_still_toolbar(false, CaptureMode::RecordVideo));
    }
}
