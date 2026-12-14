//! Fullscreen, borderless, topmost window showing one monitor's frozen frame.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gpui_kit::component::{
    ActiveTheme as _,
    color_picker::{ColorPickerEvent, ColorPickerState},
    slider::{SliderEvent, SliderState, SliderValue},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, Bounds, BoxShadow, ClipboardItem, Context,
    CursorStyle, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _, Pixels, Point,
    Render, RenderImage, ScrollDelta, ScrollEvent, SharedString, Size, Styled as _,
    StyledImage as _, Subscription, UTF16Selection, WeakEntity, Window, actions, canvas, div, fill,
    img, point, prelude::FluentBuilder as _, px, rgb, size,
};

use crate::annotate::{self, Layer};
use crate::capture_toolbar;
use crate::controller::Controller;
use crate::session::{
    AnnotationPick, CaptureIntent, CaptureSession, CropKey, ResizeHandle, SessionCommand,
};
use crate::settings::AppSettings;
use snapit_capture::RgbaImage;
use snapit_recorder::{ActiveClick, ClickEffect, RecordFormat};
use snapit_store::{
    AnnotationTool, ToolbarItem, WatermarkPreset, WatermarkTarget,
};

mod ime;
mod input;
mod ocr;
mod paint;
mod platform_window;
mod render;
mod render_scroll;
#[cfg(test)]
mod tests;
mod toolbar;

#[cfg(target_os = "macos")]
use platform_window::{control_key_held, macos_window};
#[cfg(target_os = "windows")]
use platform_window::windows_window;

const CONTEXT: &str = "SnapItOverlay";
const TYPING_CONTEXT: &str = "SnapItOverlayTyping";

/// Run after the window has presented a frame with its current content.
pub(crate) fn after_presented_frame(
    window: &mut Window,
    _cx: &mut App,
    callback: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let pending = Rc::new(RefCell::new(Some(callback)));
    window.on_next_frame(move |window, _cx| {
        let pending = pending.clone();
        window.on_next_frame(move |window, cx| {
            if let Some(callback) = pending.borrow_mut().take() {
                callback(window, cx);
            }
        });
        #[cfg(target_os = "macos")]
        macos_window::request_native_display(window, _cx);
    });
    #[cfg(target_os = "macos")]
    macos_window::request_native_display(window, _cx);
}

/// Color magnifier: a 13 × 13 block of physical pixels at 9 px per cell.
const MAGNIFIER_CELLS: u32 = 13;
const MAGNIFIER_CELL: f32 = 9.0;
const MAGNIFIER_PAD: f32 = 6.0;
const MAGNIFIER_GAP: f32 = 14.0;
/// How long the "color copied" pill stays on screen.
const TOAST_DURATION: Duration = Duration::from_millis(1400);
/// Palette and slider drags emit a Change per frame; only the settled value
/// is written to config.toml.
const STYLE_PERSIST_DELAY: Duration = Duration::from_millis(250);

actions!(
    snapit_overlay,
    [
        Cancel,
        ConfirmSelection,
        CopySelection,
        SaveSelection,
        PinSelection,
        RecognizeSelection,
        ScrollCapture,
        RecordAnimation,
        RecordVideo,
        EditSelection,
        UndoAnnotations,
        RedoAnnotations,
        ClearAnnotations,
        SelectFullScreen,
        CopyColor
    ]
);

pub fn init(cx: &mut App) {
    #[cfg(target_os = "macos")]
    macos_window::install();
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("enter", ConfirmSelection, Some(CONTEXT)),
        KeyBinding::new("f", SelectFullScreen, Some(CONTEXT)),
        KeyBinding::new("c", CopyColor, Some(CONTEXT)),
        KeyBinding::new("e", EditSelection, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("c"), CopySelection, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("s"), SaveSelection, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("z"), UndoAnnotations, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("shift-z"), RedoAnnotations, Some(CONTEXT)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-y", RedoAnnotations, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(TYPING_CONTEXT)),
        KeyBinding::new("enter", ConfirmSelection, Some(TYPING_CONTEXT)),
        KeyBinding::new(crate::shortcut!("z"), UndoAnnotations, Some(TYPING_CONTEXT)),
        KeyBinding::new(
            crate::shortcut!("shift-z"),
            RedoAnnotations,
            Some(TYPING_CONTEXT),
        ),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-y", RedoAnnotations, Some(TYPING_CONTEXT)),
    ]);
}

/// 在 `gpui_kit::application()` 查询键盘布局（TIS）之前初始化 `GPUIApplication` 单例，
/// 避免 NonactivatingPanel（`WindowKind::PopUp`）的 macOS 输入法组合失效。
#[cfg(target_os = "macos")]
pub fn ensure_macos_application() {
    macos_window::ensure_application();
}

/// 窗口层级全部保持在 `NSPopUpMenuWindowLevel`（101）以下，避免遮挡弹出菜单与第三方输入法，
/// 同时高于菜单栏（`NSMainMenuWindowLevel` = 24）与状态栏（25）：
/// 选区浮层（27）> Pin / 录制条 / 滚动条（26）> 录制/滚动边框（25）> 菜单栏（24）。
///
/// 系统原生中文输入法由 `macos_window::install()` 在 `GPUIView` 上实现 `NSTextInputClient`
/// 可选方法 `- (NSInteger)windowLevel` 向 `NSTextInputContext` / TSM 上报真实窗口层级，
/// 从而自动浮在 27 层选区浮层上方，无需降低浮层露出现有菜单栏。
#[cfg(target_os = "macos")]
const OVERLAY_WINDOW_LEVEL: isize = 27;
#[cfg(target_os = "macos")]
const FLOATING_WINDOW_LEVEL: isize = 26;
#[cfg(target_os = "macos")]
const RECORDING_OUTLINE_WINDOW_LEVEL: isize = 25;

/// 将 Pin / 录制条 / 滚动条等浮动 PopUp 窗放到 `FLOATING_WINDOW_LEVEL`（低于选区浮层
/// 且远低于弹出菜单层级，避免使用 GPUI PopUp 默认的 101）。
pub(crate) fn set_floating_window_level(window: &mut Window) {
    #[cfg(target_os = "macos")]
    macos_window::set_window_level(window, FLOATING_WINDOW_LEVEL);
    #[cfg(target_os = "windows")]
    windows_window::raise_topmost(window);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = window;
}

/// 配置贴图（Pin）浮窗的原生外观：去掉系统阴影并返回与当前操作系统对齐的圆角半径
/// （macOS 10pt、Windows 11 8px、Windows 10 及其他 0px）。
pub(crate) fn configure_pin_window(window: &mut Window) -> f32 {
    #[cfg(target_os = "macos")]
    {
        macos_window::configure_pin_window(window)
    }
    #[cfg(target_os = "windows")]
    {
        windows_window::configure_pin_window(window)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = window;
        0.0
    }
}

/// 预建浮层在冻结帧到达前先以零 alpha 上屏（仅 macOS），让 GPUI 提前建好
/// surface，又不闪出窗口底色。Windows 的窗口在首帧之前就已显示，所以它在
/// 冻结完成后才创建浮层。
#[cfg(target_os = "macos")]
pub fn pre_place(window: &mut Window, cx: &mut App) {
    macos_window::pre_place(window, cx);
}

/// 返回当前鼠标所在的显示器 ID（仅 macOS），用于双屏唤醒时仅聚焦鼠标所在屏。
pub fn mouse_display_id() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        macos_window::mouse_display_id()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// 记录当前最前方的其它应用 PID（当 SnapIt 自身不是最前应用时）。
pub fn frontmost_other_app() -> Option<i32> {
    #[cfg(target_os = "macos")]
    {
        macos_window::frontmost_other_app()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// 仅激活 SnapIt 自身（macOS 不携带 NSApplicationActivateAllWindows），避免把
/// 后台已打开的设置/历史/编辑等窗口一并拉到屏幕最前。
#[cfg(target_os = "macos")]
pub fn activate_app_single_window() {
    macos_window::activate_app_single_window();
}

/// 截图/录制结束后，将焦点交还原先的前台应用，避免 AppKit 自动把 SnapIt
/// 其它未关闭窗口提升为 key window 盖到用户工作窗口之上。
pub fn restore_frontmost_app(pid: i32) {
    #[cfg(target_os = "macos")]
    macos_window::restore_frontmost_app(pid);
    #[cfg(not(target_os = "macos"))]
    let _ = pid;
}

/// 立即把浮层从屏幕移除，但不销毁 GPUI 窗口。复制/保存时主线程销毁全屏
/// overlay 要花约 37 ms（Metal layer + renderer drop），排在剪贴板写入前面；
/// 先 orderOut 让浮层视觉上瞬间消失，并解除 delegate 与 tracking area 避免
/// 后续再向已摘除窗口投递失活或鼠标事件，等写入完成再真正 remove_window。
#[cfg(target_os = "macos")]
pub fn hide(window: &mut Window) {
    macos_window::hide(window);
}

/// 关闭并销毁窗口。在 macOS 上 `Window::remove_window()` 会把原生 `[NSWindow close]`
/// 延迟到下一轮 foreground 任务，期间 AppKit 仍可能向已从 GPUI 移除的 `WindowId`
/// 发送鼠标跟踪或失活回调（导致 `window not found` 错误日志）。先同步摘除
/// delegate/firstResponder/trackingAreas 并 `orderOut:`，再调用 `remove_window()`。
pub fn close_window(window: &mut Window) {
    #[cfg(target_os = "macos")]
    macos_window::hide(window);
    window.remove_window();
}


pub struct OverlayView {
    session: Entity<CaptureSession>,
    frame_ix: usize,
    focus_handle: FocusHandle,
    color_picker: Entity<ColorPickerState>,
    /// One slider per drawable tool. Ranges stay fixed, so switching tools
    /// never rebuilds a `SliderState` (which would drop an in-flight Release).
    size_sliders: Vec<Entity<SliderState>>,
    /// Last values pushed into the controls, so render only writes on change.
    color_shown: u32,
    size_shown: [f32; AnnotationTool::ALL.len()],
    /// Invalidates queued debounced writes when a newer edit arrives.
    persist_generation: u64,
    /// Whether the inline annotation style bar is expanded.
    style_open: bool,
    /// Resize handle under the idle cursor, used for the window cursor style.
    hover_handle: Option<ResizeHandle>,
    /// An annotation is under the idle cursor: a press would pick it.
    hover_shape: bool,
    /// Last pointer position in this overlay, for the color magnifier.
    pointer: Option<Point<Pixels>>,
    /// Everything the mosaic needs from the frozen screenshot, kept between
    /// frames. Shared with the canvas paint closure, which only has `&App` and
    /// runs on every pointer move: cropping the region costs milliseconds per
    /// frame and averaging its blocks costs a few more.
    paint_cache: Arc<Mutex<PaintCache>>,
    /// Selection-sized SDR watermark layer, rebuilt only when the region or
    /// watermark configuration changes.
    watermark_preview: RefCell<Option<SelectionWatermarkCache>>,
    /// Transient "color copied" confirmation and when it was shown.
    toast: Option<(SharedString, Instant)>,
    /// The overlay has become the recording indicator: only this outline is
    /// drawn, everything else (frozen frame, mask, toolbar) stays off screen.
    recording: Option<Bounds<Pixels>>,
    recording_click_effect: Option<ClickEffect>,
    recording_clicks: Vec<ActiveClick>,
    scroll_annotation: Option<WeakEntity<Controller>>,
    scroll_pause_render: Option<(u64, Arc<RenderImage>)>,
    _scroll_subscription: Option<Subscription>,
    /// Colors the live recording/scroll outline in warning color when active.
    live_warning: bool,
    /// Toolbar top-left after the user dragged it; `None` keeps the automatic
    /// placement below/above/beside the selection.
    toolbar_position: Option<Point<Pixels>>,
    /// Exact rendered toolbar bounds, used for zero-jump drag start and clamping.
    toolbar_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Exact rendered style-row bounds, used to place it without moving the toolbar.
    style_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// In-progress toolbar drag.
    toolbar_drag: Option<ToolbarDrag>,
    /// In-place OCR session directly over the committed selection.
    ocr: crate::ocr_view::inline::InlineOcrSession,
    #[cfg(target_os = "macos")]
    typing_ime_active: bool,
    _subscription: Subscription,
    _color_subscription: Subscription,
    _size_subscriptions: Vec<Subscription>,
}

const TOOLBAR_HEIGHT: f32 = 36.;
const STYLE_ROW_HEIGHT: f32 = TOOLBAR_HEIGHT;
const STYLE_ROW_GAP: f32 = 4.;
const STYLE_ROW_WIDTH: f32 = 220.;
/// Estimate of the one-row toolbar (seven annotation tools, scroll capture, two
/// record buttons, crop/edit popup and the capture actions), used to
/// right-align it and keep it inside the viewport.
const TOOLBAR_WIDTH: f32 = 541.;
const TOOLBAR_GAP: f32 = 8.;

/// The frozen region's pixels and the block colours sampled from them, kept
/// between painted frames.
#[derive(Default)]
struct PaintCache {
    crop: Option<(CropKey, RgbaImage)>,
    mosaics: annotate::MosaicCache,
}

#[derive(Clone)]
struct SelectionWatermarkPreview {
    image: Arc<RenderImage>,
    /// Normalized position and size relative to the selection bounds (`0.0..=1.0`).
    left_ratio: f32,
    top_ratio: f32,
    width_ratio: f32,
    height_ratio: f32,
}

struct SelectionWatermarkCache {
    key: (CropKey, WatermarkPreset),
    result: std::result::Result<Option<SelectionWatermarkPreview>, String>,
}

#[derive(Clone, Copy)]
struct ToolbarDrag {
    /// Pointer position minus the toolbar origin when the press began.
    grab: Point<Pixels>,
    /// Press position, for the movement threshold that separates a drag from a
    /// button click.
    press: Point<Pixels>,
    /// The pointer moved far enough to start moving the toolbar.
    active: bool,
}


#[cfg(test)]
use paint::{selection_outline_rects, shade_rects};
#[cfg(test)]
use toolbar::{clamp_toolbar_origin, style_row_origin, style_row_size_from_measurement, toolbar_origin};

impl OverlayView {
    pub fn new(
        session: Entity<CaptureSession>,
        frame_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(target_os = "macos")]
        macos_window::set_window_level(window, OVERLAY_WINDOW_LEVEL);
        #[cfg(target_os = "windows")]
        if let Some((x, y, width, height)) = session
            .read(cx)
            .frame(frame_ix)
            .map(|frame| frame.monitor_physical_rect())
        {
            windows_window::place_fullscreen(window, x, y, width, height);
        }
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let subscription = cx.observe(&session, |_, _, cx| cx.notify());
        let (style_color, defaults) = {
            let annotations = session.read(cx).annotations();
            (annotations.style().color, annotations.config().clone())
        };
        let color_picker = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(Hsla::from(rgb(style_color)))
        });
        let color_subscription =
            cx.subscribe(&color_picker, |this, _, event: &ColorPickerEvent, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let color = capture_toolbar::color_to_rgb(*color);
                if let Some(controller) = this.scroll_controller() {
                    controller.update(cx, |controller, cx| {
                        controller.set_scroll_annotation_color(color, cx)
                    });
                } else {
                    this.session
                        .update(cx, |session, cx| session.set_annotation_color(color, cx));
                }
                this.schedule_style_persist(cx);
            });
        let mut size_sliders = Vec::new();
        let mut size_subscriptions = Vec::new();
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
            let size_subscription =
                cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| {
                    let (value, release) = match event {
                        SliderEvent::Change(SliderValue::Single(value)) => (*value, false),
                        SliderEvent::Release(SliderValue::Single(value)) => (*value, true),
                        _ => return,
                    };
                    let active = this
                        .scroll_layer(cx)
                        .map(|layer| layer.active_tool().style_index())
                        .unwrap_or_else(|| {
                            this.session
                                .read(cx)
                                .annotations()
                                .active_tool()
                                .style_index()
                        });
                    if active != ix {
                        return;
                    }
                    if let Some(controller) = this.scroll_controller() {
                        controller.update(cx, |controller, cx| {
                            controller.set_scroll_annotation_size(value, cx)
                        });
                    } else {
                        this.session
                            .update(cx, |session, cx| session.set_annotation_size(value, cx));
                    }
                    if release {
                        this.flush_style_persist(cx);
                    } else {
                        // Keyboard/a11y changes never emit Release; the debounce
                        // still saves them a moment later.
                        this.schedule_style_persist(cx);
                    }
                });
            size_sliders.push(state);
            size_subscriptions.push(size_subscription);
        }
        Self {
            session,
            frame_ix,
            focus_handle,
            color_picker,
            size_sliders,
            color_shown: style_color,
            size_shown,
            persist_generation: 0,
            style_open: false,
            hover_handle: None,
            hover_shape: false,
            pointer: None,
            paint_cache: Arc::new(Mutex::new(PaintCache::default())),
            watermark_preview: RefCell::new(None),
            toast: None,
            recording: None,
            recording_click_effect: None,
            recording_clicks: Vec::new(),
            scroll_annotation: None,
            scroll_pause_render: None,
            _scroll_subscription: None,
            live_warning: false,
            toolbar_position: None,
            toolbar_bounds: Rc::new(Cell::new(None)),
            style_bounds: Rc::new(Cell::new(None)),
            toolbar_drag: None,
            ocr: Default::default(),
            #[cfg(target_os = "macos")]
            typing_ime_active: false,
            _subscription: subscription,
            _color_subscription: color_subscription,
            _size_subscriptions: size_subscriptions,
        }
    }

    /// Debounce palette/slider drags. Every queued write carries a generation
    /// so a newer edit (or the slider Release) cancels the earlier one.
    pub(super) fn schedule_style_persist(&mut self, cx: &mut Context<Self>) {
        self.persist_generation = self.persist_generation.wrapping_add(1);
        // Restyling a picked shape changes no defaults: skip the disk write.
        if self
            .scroll_layer(cx)
            .is_some_and(|layer| layer.selected().is_some())
        {
            return;
        }
        let generation = self.persist_generation;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(STYLE_PERSIST_DELAY).await;
            this.update(cx, |this, cx| {
                if this.persist_generation == generation {
                    this.flush_style_persist(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn flush_style_persist(&mut self, cx: &mut Context<Self>) {
        // Always flush on release/exit: a default edited just before a shape
        // was picked may still be waiting in its debounce window.
        self.persist_generation = self.persist_generation.wrapping_add(1);
        if let Some(controller) = self.scroll_controller() {
            controller.update(cx, |controller, cx| {
                controller.persist_scroll_annotation_defaults(cx)
            });
        } else {
            self.session
                .update(cx, |session, cx| session.persist_annotation_defaults(cx));
        }
    }

    /// Keep the palette chip and the active tool's slider in sync with the
    /// shape the toolbar is currently editing. `set_value` preserves the
    /// slider's drag state, so this is safe during a drag.
    pub(super) fn sync_style_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (style, active_tool) = if let Some(layer) = self.scroll_layer(cx) {
            (layer.style(), layer.active_tool())
        } else {
            let annotations = self.session.read(cx).annotations();
            (annotations.style(), annotations.active_tool())
        };
        let ix = active_tool.style_index();
        if self.color_shown != style.color {
            self.color_shown = style.color;
            let color = Hsla::from(rgb(style.color));
            self.color_picker
                .update(cx, |state, cx| state.set_value(color, window, cx));
        }
        if self.size_shown[ix] != style.size {
            self.size_shown[ix] = style.size;
            self.size_sliders[ix].update(cx, |state, cx| {
                state.set_value(style.size, window, cx);
            });
        }
    }

    /// Reveal the window once its frame is ready, with keyboard focus when
    /// `make_key` is set.
    pub fn activate(&mut self, make_key: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        #[cfg(target_os = "macos")]
        {
            // 预建时窗口是零 alpha、还没有画过冻结帧；必须等首帧完成呈现并回到
            // RunLoop 后再恢复 alpha，否则同一 tick 里直接设 alpha=1 会闪一帧。
            let asked = Instant::now();
            after_presented_frame(window, cx, move |window, _| {
                let showing = Instant::now();
                macos_window::reveal(window, make_key);
                log::info!(
                    target: "timing",
                    "overlay reveal: presented {:.1} ms after activate, reveal {:.1} ms (make_key={make_key})",
                    asked.elapsed().as_secs_f64() * 1e3,
                    showing.elapsed().as_secs_f64() * 1e3
                );
            });
        }
        #[cfg(not(target_os = "macos"))]
        {
            if make_key {
                window.activate_window();
            }
        }
    }

    /// Turn the overlay into the live recording indicator: drop the frozen
    /// frame, the dim mask and the toolbar so the screen shows through, keep
    /// only the outline of `selection`, and let the pointer reach the app
    /// being recorded.
    pub fn enter_recording(
        &mut self,
        selection: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recording = Some(selection);
        self.recording_click_effect = None;
        self.recording_clicks.clear();
        self.live_warning = false;
        self.style_open = false;
        self.toast = None;
        self.hover_handle = None;
        self.hover_shape = false;
        self.pointer = None;
        self.toolbar_bounds.set(None);
        self.style_bounds.set(None);
        self.sync_typing_window(false, window, cx);
        // The window root paints the theme background behind this view; with
        // the frozen frame gone it would cover the whole live screen.
        gpui_kit::base::Root::update(window, cx, |root, _, cx| {
            root.style().background = Some(gpui_kit::transparent_black().into());
            cx.notify();
        });
        #[cfg(target_os = "macos")]
        macos_window::set_window_level(window, RECORDING_OUTLINE_WINDOW_LEVEL);
        crate::recording_bar::make_recording_window(window);
        cx.notify();
    }

    pub fn enter_scroll_annotation(
        &mut self,
        controller: Entity<Controller>,
        selection: Bounds<Pixels>,
        toolbar_origin: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recording = Some(selection);
        self.live_warning = false;
        self.style_open = false;
        self.toast = None;
        self.hover_handle = None;
        self.hover_shape = false;
        self.pointer = None;
        self.toolbar_bounds.set(None);
        self.style_bounds.set(None);
        self.toolbar_position = toolbar_origin;
        self.toolbar_drag = None;
        self._scroll_subscription = Some(cx.observe(&controller, |_, _, cx| cx.notify()));
        self.scroll_annotation = Some(controller.downgrade());
        #[cfg(target_os = "macos")]
        {
            macos_window::set_window_level(window, OVERLAY_WINDOW_LEVEL);
            macos_window::activate_app_single_window();
        }
        crate::recording_bar::make_interactive_window(window);
        self.focus_handle.focus(window, cx);
        window.activate_window();
        cx.notify();
    }

    pub fn exit_scroll_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._scroll_subscription = None;
        self.scroll_annotation = None;
        self.scroll_pause_render = None;
        self.style_open = false;
        self.color_picker
            .update(cx, |state, cx| state.set_open(false, cx));
        self.toolbar_position = None;
        self.toolbar_bounds.set(None);
        self.style_bounds.set(None);
        self.toolbar_drag = None;
        self.sync_typing_window(false, window, cx);
        self.focus_handle.focus(window, cx);
        #[cfg(target_os = "macos")]
        macos_window::set_window_level(window, RECORDING_OUTLINE_WINDOW_LEVEL);
        crate::recording_bar::make_recording_window(window);
        cx.notify();
    }

    pub(super) fn request(&mut self, command: SessionCommand, cx: &mut Context<Self>) {
        if command != SessionCommand::Cancel
            && self.session.read(cx).committed_selection().is_none()
        {
            return;
        }
        // Exiting the capture must not lose a style edit still in its debounce.
        self.style_open = false;
        self.flush_style_persist(cx);
        self.session
            .update(cx, |session, cx| session.request(command, cx));
    }

    pub(super) fn scroll_controller(&self) -> Option<Entity<Controller>> {
        self.scroll_annotation.as_ref()?.upgrade()
    }

    pub(super) fn scroll_layer(&self, cx: &App) -> Option<Layer> {
        self.scroll_controller()?
            .read(cx)
            .scroll_annotations()
            .cloned()
    }

    pub(super) fn scroll_local(&self, position: Point<Pixels>, cx: &App) -> Option<[f32; 2]> {
        let selection = self.recording?;
        if !selection.contains(&position) {
            return None;
        }
        let controller = self.scroll_controller()?;
        let (origin_y, scale, _, _) = controller.read(cx).scroll_annotation_state()?;
        Some([
            ((position.x - selection.origin.x).as_f32()).clamp(0.0, selection.size.width.as_f32()),
            ((position.y - selection.origin.y).as_f32() + origin_y as f32 / scale).clamp(
                0.0,
                selection.size.height.as_f32() + origin_y as f32 / scale,
            ),
        ])
    }

    pub(super) fn typing(&self, cx: &App) -> bool {
        self.scroll_layer(cx)
            .map(|layer| layer.is_typing())
            .unwrap_or_else(|| self.session.read(cx).annotations().is_typing())
    }

    pub(super) fn sync_typing_window(&mut self, typing: bool, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            if self.typing_ime_active == typing {
                return;
            }
            self.typing_ime_active = typing;
            macos_window::sync_typing_ime(window, typing, cx);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (typing, window, cx);
    }

    /// A committed region ends the pre-selection helpers: the color loupe and
    /// the `C` / `F` keys no longer respond. Every other shortcut (Enter,
    /// copy/save/undo, Delete, Esc) keeps working on the finished selection.
    pub(super) fn selection_committed(&self, cx: &App) -> bool {
        self.session.read(cx).committed_selection().is_some()
    }

    /// Copy the pixel under the cursor as `#RRGGBB` (`C` before a selection).
    pub(super) fn copy_color(&mut self, cx: &mut Context<Self>) {
        if self.typing(cx) || self.selection_committed(cx) {
            return;
        }
        let session = self.session.read(cx);
        let Some(frame) = session.frame(self.frame_ix) else {
            return;
        };
        let display = frame.display_bounds().size;
        let position = self
            .pointer
            .or_else(|| {
                session
                    .committed_selection()
                    .filter(|selection| selection.frame_ix() == self.frame_ix)
                    .map(|selection| {
                        let bounds = selection.bounds();
                        point(
                            bounds.origin.x + bounds.size.width / 2.0,
                            bounds.origin.y + bounds.size.height / 2.0,
                        )
                    })
            })
            .unwrap_or_else(|| point(display.width / 2.0, display.height / 2.0));
        let Some(sample) = frame.color_sample(position, 1) else {
            return;
        };
        let hex = format!("#{:06X}", sample.center);
        cx.write_to_clipboard(ClipboardItem::new_string(hex.clone()));
        self.show_toast(t!("overlay.color_copied", color = hex).to_string(), cx);
    }

    /// Show a short-lived message on this overlay. A newer toast resets the
    /// timer, so an older timer never clears a message the user just saw.
    pub(super) fn show_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast = Some((text.into(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(TOAST_DURATION).await;
            this.update(cx, |this, cx| {
                let expired = this
                    .toast
                    .as_ref()
                    .is_some_and(|(_, shown)| shown.elapsed() >= TOAST_DURATION);
                if expired {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

}
