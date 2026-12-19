//! Pure, cross-platform scrolling-screenshot stitcher and paged row store.
//! Contains zero OS or display-capture dependencies so both native desktop
//! sessions (`snapit-scroll`) and `wasm32` targets share identical stitching.

use std::sync::Arc;

use snapit_core::RgbaImage;

pub mod paged_rows;
pub mod stitch;

pub use stitch::{
    FeedOutcome, PreviewTile, ScrollDirection, ScrollWarning, StitchConfig, Stitcher,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollStatus {
    #[default]
    Starting,
    Capturing,
    AutoScrolling,
    Paused,
    ReachedEnd,
    StoppedByUser,
    Failed,
}

#[derive(Clone, Debug, Default)]
pub struct ScrollSnapshot {
    pub width: u32,
    pub height: u32,
    pub frame_height: u32,
    pub frames: usize,
    pub started: bool,
    pub auto_scrolling: bool,
    pub paused: bool,
    pub status: ScrollStatus,
    pub error: Option<String>,
    pub warning: Option<ScrollWarning>,
    pub direction: ScrollDirection,
    pub auto_direction: ScrollDirection,
    pub content_shift: u32,
    pub preview_revision: u64,
    pub preview: Option<PreviewTile>,
    pub preview_range: (u32, u32),
    pub viewport_origin_y: i64,
    pub pause_frame: Option<Arc<RgbaImage>>,
    pub pause_revision: u64,
}
