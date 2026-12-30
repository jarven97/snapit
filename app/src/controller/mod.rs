//! App-wide workflow: freeze → select → copy / save / recognize / record.
//!
//! The controller is a global entity so the tray, hotkeys, OCR panel, overlays
//! and the recording bar all drive the same state machine.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, ClipboardItem, Context, Entity,
    Global, Image, ImageFormat, Pixels, RenderImage, SharedString, Subscription, Task,
    TitlebarOptions, WeakEntity, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, px, size,
};
use snapit_capture::{HdrImage, ImageSource, RgbaImage, WatermarkSpec};
use snapit_ocr::{OcrEngine, OcrOptions};
use snapit_recorder::{
    ClickEffect, RecordFormat, RecordOptions, RecordTarget, Recorder, RecorderStart,
};
use snapit_scroll::{
    AutoScrollError, ScrollDirection, ScrollOptions, ScrollSession, ScrollSnapshot, ScrollStart,
    ScrollStatus,
};
use snapit_store::{EntryKind, ImageFormat as SaveFormat, WatermarkTarget};

use crate::annotate::{Layer, Shape};
use crate::appearance;
use crate::clipboard;
use crate::export::ExportComposition;
use crate::history_store::HistoryStore;
use crate::history_view;
use crate::hotkey::HotkeyAction;
use crate::ocr_view::OcrView;
use crate::overlay::{OverlayView, after_presented_frame};
use crate::permission_view::PermissionView;
use crate::permissions::{self, Permission};
use crate::pin;
use crate::recording_bar::{RecordingBar, recording_bar_bounds};
use crate::scroll_bar::{ScrollBar, ScrollPreview, scroll_bar_bounds, scroll_preview_bounds};
use crate::session::{self, CaptureIntent, CaptureSession, SessionCommand, SessionSlot};
use crate::settings::AppSettings;
use crate::settings_view::{self, SettingsPage, SettingsView};
use crate::update_view::UpdateView;


mod capture;
mod export;
pub(crate) use export::{InlineOcrResult, OcrFailure, OcrOutput, qr_payloads_text};
mod panels;
mod recording;
mod scroll;
mod scroll_annotate;
#[cfg(test)]
mod tests;

const RECORDING_TICK: Duration = Duration::from_millis(250);
const RECORDING_CLICK_TICK: Duration = Duration::from_millis(16);
const SCROLL_TICK: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollFinishAction {
    Copy,
    Save,
    Pin,
    Recognize,
    Edit,
}

#[derive(Clone, Debug, Default)]
pub enum OcrState {
    #[default]
    Idle,
    Running {
        image: Option<Arc<RgbaImage>>,
        render: Option<Arc<RenderImage>>,
    },
    Done {
        image: Option<Arc<RgbaImage>>,
        render: Option<Arc<RenderImage>>,
        blocks: Vec<snapit_ocr::TextBlock>,
        text: SharedString,
        qr_codes: Vec<snapit_ocr::QrCode>,
        engine: &'static str,
    },
    Failed {
        image: Option<Arc<RgbaImage>>,
        render: Option<Arc<RenderImage>>,
        error: SharedString,
        recovery: Option<crate::ocr_models::RapidOcrRecovery>,
        qr_codes: Vec<snapit_ocr::QrCode>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Busy {
    Capturing,
    Encoding,
}

struct ActiveSelection {
    session: Entity<CaptureSession>,
    /// `slot` keys each overlay to the session frame that fills it.
    overlays: Vec<OverlayWindow>,
    _subscription: Subscription,
}

#[derive(Clone)]
struct OverlayWindow {
    slot: usize,
    window: AnyWindowHandle,
    view: Entity<OverlayView>,
}

struct ActiveRecording {
    /// Distinguishes delayed callbacks from an older recording session.
    id: u64,
    /// `None` while the recorder is starting, or after stop while the encoder flushes.
    recorder: Option<Recorder>,
    start: Option<RecorderStart>,
    bar: Option<AnyWindowHandle>,
    /// The recorded display's overlay, kept on screen as the region highlight.
    frame: Option<OverlayWindow>,
    /// True when recording a single tracked OS window instead of a fixed region.
    window_mode: bool,
    /// Whether the live overlay should animate click effects during recording.
    live_click_effects: bool,
    /// The recorder has produced its first live frame and is capturing.
    started: bool,
    /// Kept here so the bar can name the container while the encoder owns the
    /// `Recorder`.
    format: RecordFormat,
    /// Where the `.part` file is renamed once encoding finishes.
    dest: PathBuf,
    /// The file the recorder is writing; removed if encoding fails.
    part: PathBuf,
}

struct ScrollAnnotationMode {
    origin_y: i64,
    resume_auto: bool,
    was_paused: bool,
    direction: ScrollDirection,
    requested_origin: Option<i64>,
}

struct ActiveScroll {
    id: u64,
    session: Option<ScrollSession>,
    start: Option<ScrollStart>,
    bar: Option<AnyWindowHandle>,
    saved_bar_bounds: Option<Bounds<Pixels>>,
    preview: Option<AnyWindowHandle>,
    frame: Option<OverlayWindow>,
    display_id: Option<gpui_kit::DisplayId>,
    display_bounds: Bounds<Pixels>,
    selection: Bounds<Pixels>,
    scale: f32,
    snapshot: Arc<ScrollSnapshot>,
    annotations: Layer,
    annotation_content_shift: u32,
    annotation_reset_pending: bool,
    annotation_auto_resume: bool,
    auto_scroll_intent: Option<ScrollDirection>,
    annotation_mode: Option<ScrollAnnotationMode>,
    preview_visible: bool,
    finishing: bool,
    pending_finish: Option<ScrollFinishAction>,
    last_warning: bool,
}

/// A cropped selection with one frozen composition shared by every export.
#[derive(Clone)]
pub struct Captured {
    pub clean_sdr: Arc<ImageSource>,
    pub composition: Arc<ExportComposition>,
    pub scale: f32,
}

impl Captured {
    pub(crate) fn from_parts(
        image: impl Into<ImageSource>,
        hdr: Option<HdrImage>,
        layout_scale: f32,
        shapes: Option<Arc<Vec<Shape>>>,
        watermark: WatermarkSpec,
    ) -> Self {
        Self::new(image, hdr, layout_scale, shapes, watermark)
    }

    fn new(
        image: impl Into<ImageSource>,
        hdr: Option<HdrImage>,
        layout_scale: f32,
        shapes: Option<Arc<Vec<Shape>>>,
        watermark: WatermarkSpec,
    ) -> Self {
        let scale = if layout_scale.is_finite() {
            layout_scale.max(0.1)
        } else {
            1.0
        };
        let clean_sdr = Arc::new(image.into());
        let composition = Arc::new(ExportComposition::new(
            clean_sdr.clone(),
            hdr.map(Arc::new),
            shapes.unwrap_or_default(),
            Arc::new(watermark),
            scale,
        ));
        Self {
            clean_sdr,
            composition,
            scale,
        }
    }

    pub fn frozen(png: Arc<Vec<u8>>, preview: Arc<RgbaImage>, scale: f32, hdr: bool) -> Self {
        Self {
            clean_sdr: Arc::new(ImageSource::Memory(preview.clone())),
            composition: Arc::new(ExportComposition::frozen(png, preview, hdr)),
            scale: scale.max(0.1),
        }
    }
}

enum ClipboardPayload {
    Image(Vec<u8>),
    /// History-owned PNG file: never deleted by clipboard lifecycle cleanup.
    SharedFile(PathBuf),
    /// Temp-dir PNG file owned by this copy: removed when superseded/replaced/failed.
    ManagedFile(PathBuf),
}

/// The app's singleton windows (settings / history / OCR results / permissions / update).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Ocr,
    Settings,
    History,
    Permissions,
    Update,
}

impl Panel {
    const COUNT: usize = 5;
    const ALL: [Self; Self::COUNT] = [
        Self::Ocr,
        Self::Settings,
        Self::History,
        Self::Permissions,
        Self::Update,
    ];
}

fn panel_title(panel: Panel) -> String {
    let key = match panel {
        Panel::Ocr => "controller.panel.ocr",
        Panel::Settings => "controller.panel.settings",
        Panel::History => "controller.panel.history",
        Panel::Permissions => "controller.panel.permissions",
        Panel::Update => "controller.panel.update",
    };
    t!(key).to_string()
}

#[derive(Default)]
struct PanelSlot {
    handle: Option<AnyWindowHandle>,
    pending: bool,
}

#[derive(Default)]
pub struct Controller {
    busy: Option<Busy>,
    /// Identifies the async operation allowed to release `busy`. Recording and
    /// scrolling own it directly and therefore leave this empty.
    busy_serial: u64,
    busy_owner: Option<u64>,
    panels: [PanelSlot; Panel::COUNT],
    settings_view: Option<WeakEntity<SettingsView>>,
    pending_settings_page: Option<SettingsPage>,
    selection: Option<ActiveSelection>,
    /// macOS: overlays already hidden with `orderOut` but whose GPUI teardown
    /// (~37 ms on the main thread) is deferred until the command's clipboard or
    /// file write has landed. Empty on Windows, where overlays are removed
    /// synchronously.
    pending_close: Vec<AnyWindowHandle>,
    recording: Option<ActiveRecording>,
    recording_serial: u64,
    scroll: Option<ActiveScroll>,
    scroll_serial: u64,
    image_editors: Vec<AnyWindowHandle>,
    watermark_editor: Option<AnyWindowHandle>,
    workflow_serial: u64,
    log_operation: Option<u64>,
    ocr: OcrState,
    ocr_revision: usize,
    ocr_engine_revision: u64,
    ocr_engine: Option<Arc<dyn OcrEngine>>,
    clipboard_file: Option<PathBuf>,
    /// Only the newest disk-backed copy may publish, replace the managed file,
    /// or announce completion. Older workers clean up only their own output.
    copy_serial: u64,
    /// Screen the user last captured/recorded on. Panel windows (and their
    /// notifications) open there instead of always landing on the primary
    /// display in a multi-monitor setup.
    last_display_id: Option<gpui_kit::DisplayId>,
    /// Capture requested from the permission panel once access is granted.
    pending_capture: Option<CaptureIntent>,
    /// Action pressed while a recording was stopping. Encoding keeps `busy`
    /// set for seconds, so it is started once the container is finalised.
    queued_capture: Option<CaptureIntent>,
    /// macOS: PID of the other application that held focus before capture
    /// began so closing the overlay returns focus instead of raising open
    /// SnapIt windows in the background.
    pending_restore_app: Option<i32>,
    /// The user chose to capture without element snapping for this run.
    element_permission_acknowledged: bool,
}

struct GlobalController(Entity<Controller>);

impl Global for GlobalController {}

impl Controller {
    pub fn init(cx: &mut App) -> Entity<Self> {
        let controller = cx.new(|_| Self {
            busy: None,
            busy_serial: 0,
            busy_owner: None,
            panels: Default::default(),
            settings_view: None,
            pending_settings_page: None,
            selection: None,
            pending_close: Vec::new(),
            recording: None,
            recording_serial: 0,
            scroll: None,
            scroll_serial: 0,
            image_editors: Vec::new(),
            watermark_editor: None,
            workflow_serial: 0,
            log_operation: None,
            ocr: OcrState::Idle,
            ocr_revision: 0,
            ocr_engine_revision: 0,
            ocr_engine: None,
            clipboard_file: None,
            copy_serial: 0,
            last_display_id: None,
            pending_capture: None,
            queued_capture: None,
            pending_restore_app: None,
            element_permission_acknowledged: false,
        });
        cx.set_global(GlobalController(controller.clone()));
        cx.on_window_closed(|cx, window_id| {
            // A window can close while this controller is mid-update, so
            // recompute after that update returns.
            cx.defer(move |cx| {
                Controller::global(cx).update(cx, |controller, cx| {
                    // Forget the slot: a closed panel must be recreated rather
                    // than "reactivated" through a handle that no longer has a
                    // window behind it.
                    for (panel, slot) in Panel::ALL.into_iter().zip(&mut controller.panels) {
                        if slot
                            .handle
                            .is_some_and(|handle| handle.window_id() == window_id)
                        {
                            slot.handle = None;
                            if panel == Panel::Ocr {
                                controller.ocr = OcrState::Idle;
                            }
                        }
                    }
                    controller
                        .image_editors
                        .retain(|handle| handle.window_id() != window_id);
                    if controller
                        .watermark_editor
                        .is_some_and(|handle| handle.window_id() == window_id)
                    {
                        controller.watermark_editor = None;
                    }
                    controller.sync_dock_visible(cx);
                });
            });
        })
        .detach();
        #[cfg(target_os = "macos")]
        controller.update(cx, |controller, cx| controller.prewarm_ocr(cx));
        controller
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalController>().0.clone()
    }

    pub fn ocr(&self) -> &OcrState {
        &self.ocr
    }

    pub fn ocr_revision(&self) -> usize {
        self.ocr_revision
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
            || self.selection.is_some()
            || self.recording.is_some()
            || self.scroll.is_some()
    }

    /// Start an owned async phase and return the token its completion must use.
    /// A late callback can never clear a newer operation's busy state.
    fn begin_busy(&mut self, state: Busy) -> u64 {
        self.busy_serial = self.busy_serial.wrapping_add(1);
        let owner = self.busy_serial;
        self.busy = Some(state);
        self.busy_owner = Some(owner);
        owner
    }

    fn finish_busy(&mut self, owner: u64) -> bool {
        if self.busy_owner != Some(owner) {
            return false;
        }
        self.busy_owner = None;
        self.busy = None;
        true
    }

    /// Hand the capture/selection phase over to recording or scrolling, which
    /// manage `busy` directly. Any older callback keeps its stale token but can
    /// no longer release the new workflow.
    fn handoff_busy(&mut self) {
        self.busy_owner = None;
    }

    fn retire_log_operation(&mut self) {
        if let Some(id) = self.log_operation.take() {
            crate::logging::retire_operation(id);
        }
    }

    fn retire_log_operation_after_update(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.log_operation.take() {
            cx.defer(move |_| {
                crate::logging::retire_operation(id);
            });
        }
    }

    /// Release a selection/capture only if no export replaced its owner.
    fn finish_selection_busy(&mut self, capture_busy: Option<u64>) {
        if capture_busy.is_some_and(|owner| self.busy_owner == Some(owner))
            && let Some(owner) = capture_busy
        {
            self.finish_busy(owner);
        }
    }

    fn next_copy_serial(&mut self) -> u64 {
        self.copy_serial = self.copy_serial.wrapping_add(1);
        self.copy_serial
    }

    fn copy_is_current(&self, serial: u64) -> bool {
        self.copy_serial == serial
    }

    fn clear_clipboard_file(&mut self, serial: u64) -> Option<PathBuf> {
        self.copy_is_current(serial)
            .then(|| self.clipboard_file.take())
            .flatten()
    }

    fn replace_clipboard_file(&mut self, serial: u64, path: PathBuf) -> Option<PathBuf> {
        if !self.copy_is_current(serial) {
            return None;
        }
        self.clipboard_file.replace(path)
    }

    fn begin_ocr_attempt(&mut self) -> usize {
        self.ocr_revision += 1;
        self.ocr_revision
    }

    /// Claim an OCR result before any history or clipboard side effect. The
    /// revision advances immediately so duplicate/late completions are rejected.
    fn accept_ocr_result(&mut self, revision: usize) -> bool {
        if self.ocr_revision != revision {
            return false;
        }
        self.ocr_revision += 1;
        true
    }

    pub(crate) fn inform(&mut self, text: String, cx: &mut Context<Self>) {
        log::info!("{text}");
        cx.notify();
    }

    pub(crate) fn fail(&mut self, text: String, cx: &mut Context<Self>) {
        log::error!("{text}");
        // Never chain a queued follow-up action onto a failed capture.
        self.queued_capture = None;
        cx.notify();
    }
}

fn timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H.%M.%S").to_string()
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

pub fn last_animation_format(cx: &App) -> RecordFormat {
    match AppSettings::get(cx).recording.animation_format.as_str() {
        "apng" => RecordFormat::Apng,
        _ => RecordFormat::Gif,
    }
}


/// Localized name of a container, for the bar and for notifications.
pub fn format_label(format: RecordFormat) -> String {
    match format {
        RecordFormat::Gif => t!("format.gif").to_string(),
        RecordFormat::Apng => t!("format.apng").to_string(),
        RecordFormat::Mp4 => t!("format.mp4").to_string(),
    }
}

/// The configured save directory if it still exists, else the platform default.
pub fn save_dir(cx: &App) -> PathBuf {
    AppSettings::get(cx)
        .capture
        .save_dir
        .clone()
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(default_save_dir)
}


fn default_save_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let home_vars = ["USERPROFILE", "HOME"];
    #[cfg(not(target_os = "windows"))]
    let home_vars = ["HOME", "USERPROFILE"];
    let home = home_vars
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|dir| dir.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    ["Pictures", "Desktop"]
        .iter()
        .map(|dir| home.join(dir))
        .find(|dir| dir.is_dir())
        .unwrap_or(home)
}

fn move_file(from: &Path, to: &Path) -> Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => {
            std::fs::remove_file(from)
                .with_context(|| format!("failed to remove {}", from.display()))?;
            return Ok(());
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            bail!(
                "refusing to overwrite existing recording {}: {err}",
                to.display()
            );
        }
        Err(_) => {}
    }
    let mut source =
        std::fs::File::open(from).with_context(|| format!("failed to open {}", from.display()))?;
    let mut destination = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .with_context(|| format!("failed to create {}", to.display()))?;
    let copied = (|| {
        std::io::copy(&mut source, &mut destination)
            .with_context(|| format!("failed to write {}", to.display()))?;
        destination
            .sync_all()
            .with_context(|| format!("failed to flush {}", to.display()))?;
        Ok::<_, anyhow::Error>(())
    })();
    drop(destination);
    if let Err(err) = copied {
        let _ = std::fs::remove_file(to);
        return Err(err);
    }
    std::fs::remove_file(from).with_context(|| format!("failed to remove {}", from.display()))?;
    Ok(())
}

fn discard_stale_recorder(recorder: Result<Recorder>, path: PathBuf) {
    match recorder {
        Ok(recorder) => {
            if let Err(err) = std::thread::Builder::new()
                .name("snapit-stale-recorder".into())
                .spawn(move || {
                    if let Err(err) = recorder.discard() {
                        log::warn!("failed to discard stale recorder: {err:#}");
                    }
                })
            {
                log::warn!("failed to start stale-recorder cleanup: {err:#}");
            }
        }
        Err(_) => {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// History kind for a finished recording, so GIFs and videos can sit side by
/// side in the list.
fn entry_kind(format: RecordFormat) -> EntryKind {
    match format {
        RecordFormat::Gif => EntryKind::Gif,
        RecordFormat::Apng => EntryKind::Apng,
        RecordFormat::Mp4 => EntryKind::Mp4,
    }
}

/// Where a recording is written while it runs, and the name it takes once the
/// encoder finishes. The `.part` file already sits in the final directory, so
/// publishing it is a rename instead of a copy out of the temp directory. A
/// save directory that cannot be written falls back to the temp directory.
static NEXT_RECORDING_FILE: AtomicU64 = AtomicU64::new(0);

fn recording_paths(cx: &App, format: RecordFormat) -> (PathBuf, PathBuf) {
    let extension = format.extension();
    let serial = NEXT_RECORDING_FILE.fetch_add(1, Ordering::Relaxed) + 1;
    let millis = chrono::Local::now().format("%Y-%m-%d %H.%M.%S%.3f");
    let name = format!(
        "SnapIt {millis}-{}-{serial}.{extension}",
        std::process::id()
    );
    let paths_in = |dir: PathBuf| {
        let dest = dir.join(&name);
        (dest.with_extension(format!("{extension}.part")), dest)
    };
    let (part, dest) = paths_in(save_dir(cx));
    // AVAssetWriter refuses to open an existing file, so probe writability
    // with a throwaway sibling instead of the recording path itself.
    let probe = part.with_extension("probe");
    let writable = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    std::fs::remove_file(&probe).ok();
    if writable {
        (part, dest)
    } else {
        log::warn!(
            "cannot record into {}; using the temporary directory",
            part.display()
        );
        paths_in(std::env::temp_dir())
    }
}

