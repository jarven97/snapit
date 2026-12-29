//! Real-time bidirectional vertical screenshot stitcher.
//!
//! Designed for live screen capture streams:
//! - Detects fixed sticky headers/footers (ignoring plain uniform whitespace)
//!   so sticky bars appear only once in the stitched result.
//! - Excludes scrollbar margins from motion matching while keeping full image width.
//! - Uses coarse-to-fine gradient-weighted MAD matching across both scroll
//!   directions (downward and upward), disambiguating repetitive patterns with
//!   scroll momentum.
//! - Maintains a dual-anchor commit model (`committed` + `prev`) to avoid
//!   micro-scroll drift while handling fast jumps cleanly.
//! - Places stitch seams in the minimum-difference row near the middle of the
//!   overlap band, avoiding drop shadows cast by sticky headers/footers.
//! - Absorbs macOS/Windows rubber-band bounce and publishes one bounded,
//!   downscaled preview of the currently visible canvas range.

use std::sync::{Arc, atomic::AtomicU64};

use crate::paged_rows::PagedRows;
use anyhow::Result;
use image::RgbaImage;
use snapit_core::DiskImage;

mod commit;
mod feed;
mod margins;
mod matcher;
mod matcher_coarse;
mod preview;
mod profile;
mod sidebar;
mod sidebar_state;
#[cfg(test)]
mod tests;

pub use profile::{FrameBufferRecycler, FrameProfile, PooledImage, sample_grid};
use profile::{BandWeights, raw_rows};
use sidebar::{SidebarLayout, SidebarScratch};

const PREVIEW_MAX_WIDTH: u32 = 320;
const INITIAL_MARGIN_VOTES: u32 = 3;
const INITIAL_SIDEBAR_VOTES: u32 = 4;
const MARGIN_CHANGE_VOTES: u32 = 8;
static NEXT_PREVIEW_REVISION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollDirection {
    #[default]
    Down,
    Up,
}

impl ScrollDirection {
    pub fn opposite(self) -> Self {
        match self {
            Self::Down => Self::Up,
            Self::Up => Self::Down,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollWarning {
    TooFast,
    LowTexture,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedOutcome {
    Initial,
    Unchanged,
    Moved {
        dy: i32,
    },
    Stitched {
        dy: i32,
        total_height: u32,
    },
    Warning(ScrollWarning),
    DimensionsChanged {
        expected: (u32, u32),
        actual: (u32, u32),
    },
    Failed(String),
}

/// One vertical slice of the downscaled live preview, with a stable id and
/// monotonic revision so UI views only re-upload changed tiles.
#[derive(Clone, Debug)]
pub struct PreviewTile {
    pub id: u64,
    pub revision: u64,
    pub source_start: u32,
    pub source_rows: u32,
    pub total_height: u32,
    pub image: Arc<RgbaImage>,
}

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct StitchConfig {
    /// Physical pixels per logical point.
    pub scale: f32,
    /// Whether cold stitched segments may spill to temporary disk files.
    pub spill_to_disk: bool,
}

impl Default for StitchConfig {
    fn default() -> Self {
        Self {
            scale: 1.0,
            spill_to_disk: cfg!(feature = "disk-spill"),
        }
    }
}

impl StitchConfig {
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self
    }

    pub fn with_spill_to_disk(mut self, enabled: bool) -> Self {
        self.spill_to_disk = enabled;
        self
    }
}


fn cached_band_weights(
    slot: &mut Option<Arc<BandWeights>>,
    profile: &FrameProfile,
    fine_x: &std::ops::Range<usize>,
) -> Arc<BandWeights> {
    if let Some(cached) = slot
        && &cached.fine_x == fine_x
    {
        return cached.clone();
    }
    let computed = Arc::new(BandWeights::new(profile, fine_x));
    *slot = Some(computed.clone());
    computed
}

#[derive(Clone)]
struct CommittedAnchor {
    profile: Arc<FrameProfile>,
    /// Virtual y coordinate (in canvas active-band space) where `profile`'s
    /// `active_top` currently lands.
    y: i32,
    weights_cache: Option<Arc<BandWeights>>,
}

impl CommittedAnchor {
    fn new(profile: Arc<FrameProfile>, y: i32) -> Self {
        Self {
            profile,
            y,
            weights_cache: None,
        }
    }

    fn weights_for(&mut self, fine_x: &std::ops::Range<usize>) -> Arc<BandWeights> {
        cached_band_weights(&mut self.weights_cache, &self.profile, fine_x)
    }
}

#[derive(Clone)]
struct PendingAnchor {
    profile: Arc<FrameProfile>,
    image: Arc<PooledImage>,
    /// Virtual y coordinate (in canvas active-band space) where `profile`'s
    /// `active_top` currently lands.
    y: i32,
    weights_cache: Option<Arc<BandWeights>>,
}

impl PendingAnchor {
    fn new(profile: Arc<FrameProfile>, image: Arc<PooledImage>, y: i32) -> Self {
        Self {
            profile,
            image,
            y,
            weights_cache: None,
        }
    }

    fn weights_for(&mut self, fine_x: &std::ops::Range<usize>) -> Arc<BandWeights> {
        cached_band_weights(&mut self.weights_cache, &self.profile, fine_x)
    }
}


pub struct Stitcher {
    config: StitchConfig,
    width: u32,
    frame_height: u32,
    fixed_top: u32,
    fixed_bottom: u32,
    cand_top_votes: Option<(u32, u32)>,
    cand_bottom_votes: Option<(u32, u32)>,
    fixed_left: u32,
    fixed_right: u32,
    cand_left_votes: Option<(u32, u32)>,
    cand_right_votes: Option<(u32, u32)>,
    left_sidebar: Option<SidebarLayout>,
    right_sidebar: Option<SidebarLayout>,
    initial_fine_luma: Vec<u8>,
    col_moved_hits: Vec<u8>,
    col_static_streak: Vec<u8>,
    sidebar_scratch: SidebarScratch,
    margin_recheck_skip: u8,
    sidebar_recheck_skip: u8,
    header_rows: Vec<u8>,
    footer_rows: Vec<u8>,
    rows: PagedRows,
    below_rows: u32,
    above_rows: u32,
    committed: Option<CommittedAnchor>,
    prev: Option<PendingAnchor>,
    viewport_y: i32,
    last_dy: Option<i32>,
    direction: ScrollDirection,
    upward_established: bool,
    frames: usize,
    preview_revision: u64,
    preview_range: (u32, u32),
    preview_follow: bool,
    preview_window_rows: u32,
    preview: Option<PreviewTile>,
    preview_dirty: bool,
    preview_dirty_range: Option<(u32, u32)>,
    preview_row_scratch: Vec<u8>,
}

impl Stitcher {
    pub fn new(config: StitchConfig) -> Self {
        Self {
            config,
            width: 0,
            frame_height: 0,
            fixed_top: 0,
            fixed_bottom: 0,
            cand_top_votes: None,
            cand_bottom_votes: None,
            fixed_left: 0,
            fixed_right: 0,
            cand_left_votes: None,
            cand_right_votes: None,
            left_sidebar: None,
            right_sidebar: None,
            initial_fine_luma: Vec::new(),
            col_moved_hits: Vec::new(),
            col_static_streak: Vec::new(),
            sidebar_scratch: SidebarScratch::default(),
            margin_recheck_skip: 0,
            sidebar_recheck_skip: 0,
            header_rows: Vec::new(),
            footer_rows: Vec::new(),
            rows: PagedRows::new(0),
            below_rows: 0,
            above_rows: 0,
            committed: None,
            prev: None,
            viewport_y: 0,
            last_dy: None,
            direction: ScrollDirection::Down,
            upward_established: false,
            frames: 0,
            preview_revision: 0,
            preview_range: (0, 1),
            preview_follow: false,
            preview_window_rows: 0,
            preview: None,
            preview_dirty: true,
            preview_dirty_range: Some((0, u32::MAX)),
            preview_row_scratch: Vec::new(),
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn frame_height(&self) -> u32 {
        self.frame_height
    }

    pub fn total_height(&self) -> u32 {
        self.fixed_top + self.above_rows + self.below_rows + self.fixed_bottom
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn direction(&self) -> ScrollDirection {
        self.direction
    }

    pub fn fixed_margins(&self) -> (u32, u32) {
        (self.fixed_top, self.fixed_bottom)
    }

    pub fn fixed_sidebars(&self) -> (u32, u32) {
        (self.fixed_left, self.fixed_right)
    }

    pub fn active_height(&self) -> u32 {
        self.frame_height
            .saturating_sub(self.fixed_top + self.fixed_bottom)
    }

    pub fn preview_dirty(&self) -> bool {
        self.preview_dirty
    }

    pub fn content_shift(&self) -> u32 {
        self.above_rows
    }

    pub fn viewport_origin_y(&self) -> i64 {
        self.above_rows as i64 + self.viewport_y as i64
    }


    /// Commit any un-spliced trailing/leading scroll delta (called after idle or
    /// right before assembling the final image).
    pub fn flush_pending(&mut self) -> Result<bool> {
        let Some(prev) = self.prev.as_ref() else {
            return Ok(false);
        };
        let committed_y = self.committed.as_ref().map_or(prev.y, |a| a.y);
        if prev.y == committed_y {
            return Ok(false);
        }
        let before = self.total_height();
        let profile = prev.profile.clone();
        let image = prev.image.clone();
        let y = prev.y;
        self.commit_frame(profile, &image, y)?;
        Ok(self.total_height() != before)
    }

    /// Assemble the complete stitched RGBA image. Intended for tests and small
    /// legacy callers; production uses `assemble_disk` to keep RAM bounded.
    pub fn assemble(&mut self) -> Result<Option<RgbaImage>> {
        self.flush_pending()?;
        if self.width == 0 || self.total_height() == 0 {
            return Ok(None);
        }
        let stride = self.width as usize * 4;
        let total_h = self.total_height();
        let mut out = Vec::with_capacity(total_h as usize * stride);
        out.extend_from_slice(&self.header_rows);
        let active_rows = self.above_rows + self.below_rows;
        if active_rows > 0 {
            let mut active = vec![0u8; active_rows as usize * stride];
            self.rows
                .copy_to(-(self.above_rows as i32), active_rows, &mut active)?;
            self.overlay_sidebars_on_active_rows(0, active_rows, &mut active);
            out.extend_from_slice(&active);
        }
        out.extend_from_slice(&self.footer_rows);
        Ok(RgbaImage::from_raw(self.width, total_h, out))
    }

    pub fn assemble_disk(&mut self) -> Result<Option<DiskImage>> {
        self.flush_pending()?;
        if self.width == 0 || self.total_height() == 0 {
            return Ok(None);
        }
        let output = DiskImage::create(self.width, self.total_height())?;
        if self.fixed_top > 0 {
            output.write_raw_rows_at(0, self.fixed_top, &self.header_rows)?;
        }
        let active_rows = self.above_rows + self.below_rows;
        if active_rows > 0 {
            let stride = self.width as usize * 4;
            let batch_rows = ((8 * 1024 * 1024 / stride.max(1)).max(1) as u32).min(active_rows);
            let mut buffer = vec![0u8; batch_rows as usize * stride];
            let top = -(self.above_rows as i32);
            for start in (0..active_rows).step_by(batch_rows as usize) {
                let rows = batch_rows.min(active_rows - start);
                let len = rows as usize * stride;
                self.rows
                    .copy_to(top + start as i32, rows, &mut buffer[..len])?;
                self.overlay_sidebars_on_active_rows(start, rows, &mut buffer[..len]);
                output.write_raw_rows_at(self.fixed_top + start, rows, &buffer[..len])?;
            }
        }
        if self.fixed_bottom > 0 {
            output.write_raw_rows_at(
                self.total_height() - self.fixed_bottom,
                self.fixed_bottom,
                &self.footer_rows,
            )?;
        }
        Ok(Some(output))
    }

    fn initialize(&mut self, first_image: Arc<PooledImage>, first: Arc<FrameProfile>) -> Result<()> {
        self.width = first.width;
        self.frame_height = first.height;
        self.frames = 1;
        self.rows = PagedRows::new(first.width).with_spill_to_disk(self.config.spill_to_disk);
        self.rows.append_down(0, first_image.as_raw())?;
        self.below_rows = first.height;
        self.above_rows = 0;
        self.header_rows.clear();
        self.footer_rows.clear();
        self.fixed_top = 0;
        self.fixed_bottom = 0;
        self.cand_top_votes = None;
        self.cand_bottom_votes = None;
        self.fixed_left = 0;
        self.fixed_right = 0;
        self.cand_left_votes = None;
        self.cand_right_votes = None;
        self.left_sidebar = None;
        self.right_sidebar = None;
        self.initial_fine_luma = first.fine_luma.clone();
        self.col_moved_hits = vec![0u8; first.fine_w];
        self.col_static_streak = vec![0u8; first.fine_w];
        self.viewport_y = 0;
        self.last_dy = None;
        self.upward_established = false;
        self.committed = Some(CommittedAnchor::new(first.clone(), 0));
        self.prev = Some(PendingAnchor::new(first, first_image, 0));
        self.margin_recheck_skip = 0;
        self.sidebar_recheck_skip = 0;
        self.preview_dirty_range = Some((0, u32::MAX));
        self.preview_dirty = true;
        self.refresh_preview()
    }


    fn rebase_anchors(&mut self, delta_y: i32) {
        if let Some(anchor) = &mut self.committed {
            anchor.y += delta_y;
        }
        if let Some(anchor) = &mut self.prev {
            anchor.y += delta_y;
        }
        self.viewport_y += delta_y;
    }

    fn update_header(&mut self, curr: &RgbaImage) {
        if self.fixed_top == 0 {
            self.header_rows.clear();
            return;
        }
        let rows = raw_rows(curr, 0, self.fixed_top);
        self.header_rows.clear();
        self.header_rows.extend_from_slice(rows);
    }

    fn update_footer(&mut self, curr: &RgbaImage) {
        if self.fixed_bottom == 0 {
            self.footer_rows.clear();
            return;
        }
        let start = self.frame_height - self.fixed_bottom;
        let rows = raw_rows(curr, start, self.frame_height);
        self.footer_rows.clear();
        self.footer_rows.extend_from_slice(rows);
    }

}
