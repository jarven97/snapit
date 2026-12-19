//! Shared cross-platform GPUI UI crate for SnapIt (`apps/desktop` & `apps/web`).
//!
//! All views in `snapit-ui` depend strictly on pure cross-platform crates
//! (`snapit-core`, `snapit-annotate`, `snapit-stitch`, `snapit-codec`,
//! `snapit-platform`, `snapit-store`) — zero OS-specific APIs.

#[macro_use]
extern crate rust_i18n;

rust_i18n::i18n!("locales", fallback = "en");

#[macro_export]
macro_rules! shortcut {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

pub mod assets;
pub mod capture_toolbar;
pub mod frame_source;
pub mod history_view;
pub mod host;
pub mod i18n;
pub mod image_editor;
pub mod overlay_view;
pub mod pin_view;
pub mod record_session;
pub mod recording_bar;
pub mod scroll_bar;
pub mod scroll_session;
pub mod settings_view;
pub mod studio_panels;
pub mod studio_view;
pub mod watermark_editor;
pub mod watermark_preview;

pub use assets::AppAssets;
pub use frame_source::{FrameGrabber, crop_logical_region};
pub use host::{
    DefaultSnapItUiHost, HistoryCapabilities, ImageEditorCapabilities, SnapItUiHost,
};
pub use overlay_view::{CaptureMode, OverlayCallbacks, SnapItOverlayView, VideoRecorderDriver};
pub use pin_view::{
    PinCardCallbacks, PinCardDrag, PinnedCard, build_pinned_card, render_pin_card,
};
pub use record_session::LiveRecordSession;
pub use scroll_session::LiveScrollSession;
pub use snapit_store::{WatermarkPreset, WatermarkTarget};
pub use studio_panels::{
    StudioPanelRequest, StudioState, StudioTab, build_history_view, build_image_editor,
    build_settings_view, build_watermark_editor,
};
pub use studio_view::SnapItStudioView;
