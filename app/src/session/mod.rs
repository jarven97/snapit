//! A frozen-screen selection session shared by every overlay window.

mod annotate_ops;
mod cross_display;
mod export;
mod frame;
mod hover;
mod selection;
#[cfg(test)]
mod tests;

use std::time::Instant;

use gpui_kit::{Context, EventEmitter};
use snapit_recorder::RecordFormat;
use snapit_store::AnnotationConfig;

use crate::annotate::Layer;

pub use self::annotate_ops::AnnotationPick;
pub use self::export::CropKey;
pub use self::frame::{
    CapturedFrame, SessionFrame, SessionSlot, capture_shots, render_image, render_shot,
};
pub use self::selection::{ResizeHandle, Selection};

use self::export::Composed;
#[cfg(target_os = "macos")]
use self::hover::PendingHover;
use self::hover::{ElementCache, Hover};

/// Selections smaller than this (in logical px) count as a click.
const MIN_SELECTION: f32 = 4.0;
/// Accessibility elements with a side below this (logical px) are not snapped
/// to; their parent in the chain is used instead.
const MIN_ELEMENT_SIZE: f32 = 16.0;
/// Accessibility queries are throttled while the pointer sweeps across
/// elements, so a fast drag does not issue an IPC round-trip per pixel.
const ELEMENT_QUERY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// What the user asked to do with the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionCommand {
    Copy,
    Save,
    Pin,
    Recognize,
    Scroll,
    Record(RecordFormat),
    Edit,
    Cancel,
}

/// What a capture was started for. Anything but `Choose` acts as soon as a
/// region is selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureIntent {
    #[default]
    Choose,
    Recognize,
    Scroll,
    Record(RecordFormat),
}

impl CaptureIntent {
    fn command(self) -> Option<SessionCommand> {
        match self {
            Self::Choose => None,
            Self::Recognize => Some(SessionCommand::Recognize),
            Self::Scroll => Some(SessionCommand::Scroll),
            Self::Record(format) => Some(SessionCommand::Record(format)),
        }
    }

    pub fn hint(self) -> String {
        match self {
            Self::Choose => t!("session.hint.choose").to_string(),
            Self::Recognize => t!("session.hint.recognize").to_string(),
            Self::Scroll => t!("session.hint.scroll").to_string(),
            Self::Record(_) => t!("session.hint.record").to_string(),
        }
    }
}

pub struct CaptureSession {
    /// One entry per overlay window; `frames` is filled after the freeze.
    slots: Vec<SessionSlot>,
    frames: Vec<Option<SessionFrame>>,
    /// The selection being dragged or resized, or the last committed region.
    selection: Option<Selection>,
    /// Earlier committed regions while Shift-dragging several areas. Combined
    /// with `selection` in the order they were added.
    extra_selections: Vec<Selection>,
    /// Shift is held: clicking adds or removes regions instead of replacing
    /// the current one, and releasing Shift finishes the collection.
    collecting: bool,
    /// The finished collection composited into one image, so the toolbar and
    /// annotations work on the combined result.
    composed: Option<Composed>,
    intent: CaptureIntent,
    annotations: Layer,
    window_snap: bool,
    element_snap: bool,
    /// Element/window rectangle highlighted under the cursor.
    hover: Option<Hover>,
    /// Sign of the last wheel scroll, paired with `hover_outward` to detect a
    /// reversal. The first scroll in either direction widens the preview.
    hover_scroll: Option<f32>,
    /// Last accepted wheel level change. Trackpad momentum otherwise advances
    /// several semantic levels from one gesture.
    hover_wheel_at: Option<Instant>,
    /// The dial's current direction: true widens toward the parent, false
    /// narrows toward the child. A reversal flips it, and it then stays put
    /// until the wheel reverses again, so scrolling one way keeps narrowing.
    hover_outward: bool,
    /// Accessibility result for the window currently under the cursor.
    element_cache: Option<ElementCache>,
    /// Accessibility lookup in flight; stale results are dropped by generation.
    #[cfg(target_os = "macos")]
    pending_hover: Option<PendingHover>,
    #[cfg(target_os = "macos")]
    hover_generation: u64,
    /// The highlight is only the window, waiting for the element chain.
    hover_provisional: bool,
}

impl EventEmitter<SessionCommand> for CaptureSession {}

impl CaptureSession {
    pub fn new(
        slots: Vec<SessionSlot>,
        intent: CaptureIntent,
        window_snap: bool,
        element_snap: bool,
        annotation_defaults: AnnotationConfig,
    ) -> Self {
        let frames = slots.iter().map(|_| None).collect();
        Self {
            slots,
            frames,
            selection: None,
            extra_selections: Vec::new(),
            collecting: false,
            composed: None,
            intent,
            annotations: Layer::new(annotation_defaults),
            window_snap,
            element_snap,
            hover: None,
            hover_scroll: None,
            hover_wheel_at: None,
            hover_outward: true,
            element_cache: None,
            #[cfg(target_os = "macos")]
            pending_hover: None,
            #[cfg(target_os = "macos")]
            hover_generation: 0,
            hover_provisional: false,
        }
    }

    pub fn intent(&self) -> CaptureIntent {
        self.intent
    }

    pub fn slots(&self) -> &[SessionSlot] {
        &self.slots
    }

    pub fn frame(&self, ix: usize) -> Option<&SessionFrame> {
        self.frames.get(ix)?.as_ref()
    }

    /// Attach the freeze to the pre-placed slots. Monitors are matched to
    /// slots by platform display id, then by capture order; a slot left empty
    /// (its display failed to freeze) stays frameless and is closed by the
    /// caller.
    pub fn set_frames(&mut self, frames: Vec<CapturedFrame>, cx: &mut Context<Self>) {
        let mut frames: Vec<Option<CapturedFrame>> = frames.into_iter().map(Some).collect();
        for slot_ix in 0..self.slots.len() {
            let slot = self.slots[slot_ix];
            let matched = frames.iter().position(|frame| {
                frame
                    .as_ref()
                    .is_some_and(|frame| slot.matches(frame.shot.monitor().id))
            });
            if let Some(frame) = matched.and_then(|frame_ix| frames[frame_ix].take()) {
                self.place(slot_ix, frame);
            }
        }
        let mut remaining = frames.into_iter().flatten();
        for slot_ix in 0..self.slots.len() {
            if self.frames[slot_ix].is_some() {
                continue;
            }
            let Some(frame) = remaining.next() else {
                break;
            };
            self.place(slot_ix, frame);
        }
        cx.notify();
    }

    fn place(&mut self, slot_ix: usize, frame: CapturedFrame) {
        let frame = SessionFrame::new(frame, &self.slots[slot_ix]);
        self.frames[slot_ix] = Some(frame);
    }

    pub fn request(&mut self, command: SessionCommand, cx: &mut Context<Self>) {
        cx.emit(command);
    }

}
