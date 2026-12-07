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

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use crate::paged_rows::PagedRows;
use anyhow::{Context as _, Result, bail};
use image::RgbaImage;
use snapit_capture::DiskImage;

mod matcher;
mod profile;
mod sidebar;
#[cfg(test)]
mod tests;

pub(crate) use profile::{FrameProfile, PooledImage, sample_grid};
use matcher::estimate_shift;
use profile::{BandWeights, interior_columns, raw_rows, slice_sad_u8};
use sidebar::{
    SidebarLayout, SidebarScratch, build_sidebar_layout, copy_sidebar_row_slice,
    snap_sidebar_to_divider,
};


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
}

impl Default for StitchConfig {
    fn default() -> Self {
        Self { scale: 1.0 }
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

    pub(crate) fn active_height(&self) -> u32 {
        self.frame_height
            .saturating_sub(self.fixed_top + self.fixed_bottom)
    }

    pub(crate) fn preview_dirty(&self) -> bool {
        self.preview_dirty
    }

    pub fn content_shift(&self) -> u32 {
        self.above_rows
    }

    pub fn viewport_origin_y(&self) -> i64 {
        self.above_rows as i64 + self.viewport_y as i64
    }

    pub fn annotation_frame(&mut self) -> Result<Option<(RgbaImage, i64)>> {
        self.annotation_frame_at(self.viewport_origin_y())
    }

    pub fn annotation_frame_at(&mut self, origin: i64) -> Result<Option<(RgbaImage, i64)>> {
        if self.width == 0 || self.frame_height == 0 {
            return Ok(None);
        }
        let origin = origin.clamp(
            0,
            self.total_height().saturating_sub(self.frame_height) as i64,
        );
        let stride = self.width as usize * 4;
        let start_y = origin as u32;
        let end_y = start_y + self.frame_height;
        let active_start = self.fixed_top;
        let active_end = self.total_height() - self.fixed_bottom;
        let mut pixels = vec![0u8; self.frame_height as usize * stride];
        let mut dst_row = 0usize;

        if start_y < active_start {
            let take = active_start.min(end_y) - start_y;
            let src_off = start_y as usize * stride;
            let bytes = take as usize * stride;
            pixels[..bytes].copy_from_slice(&self.header_rows[src_off..src_off + bytes]);
            dst_row += take as usize;
        }
        let body_start = start_y.max(active_start);
        let body_end = end_y.min(active_end);
        if body_start < body_end {
            let take = body_end - body_start;
            let canvas_y = (body_start - active_start) as i32 - self.above_rows as i32;
            let dst_off = dst_row * stride;
            let bytes = take as usize * stride;
            self.rows
                .copy_to(canvas_y, take, &mut pixels[dst_off..dst_off + bytes])?;
            self.overlay_sidebars_on_active_rows(
                body_start - active_start,
                take,
                &mut pixels[dst_off..dst_off + bytes],
            );
            dst_row += take as usize;
        }
        if end_y > active_end {
            let foot_start = start_y.max(active_end);
            let take = end_y - foot_start;
            let src_off = (foot_start - active_end) as usize * stride;
            let dst_off = dst_row * stride;
            let bytes = take as usize * stride;
            pixels[dst_off..dst_off + bytes]
                .copy_from_slice(&self.footer_rows[src_off..src_off + bytes]);
        }
        Ok(RgbaImage::from_raw(self.width, self.frame_height, pixels).map(|image| (image, origin)))
    }

    pub fn preview_revision(&self) -> u64 {
        self.preview_revision
    }

    pub fn preview_tile(&self) -> Option<PreviewTile> {
        self.preview.clone()
    }

    pub fn preview_range(&self) -> (u32, u32) {
        self.preview_range
    }

    pub fn set_preview_range(&mut self, start: u32, rows: u32) {
        self.preview_follow = false;
        self.preview_window_rows = rows.max(1);
        let height = self.total_height();
        let start = if height == 0 {
            0
        } else {
            start.min(height.saturating_sub(1))
        };
        let rows = rows.max(1).min(height.saturating_sub(start).max(1));
        if self.preview_range != (start, rows) {
            self.preview_range = (start, rows);
            self.preview_dirty = true;
        }
    }

    pub fn set_preview_range_with_follow(&mut self, start: u32, rows: u32, follow: bool) {
        self.preview_follow = follow;
        self.preview_window_rows = rows.max(1);
        if follow {
            self.sync_live_preview_range();
        } else {
            self.set_preview_range(start, rows);
        }
    }

    fn sync_live_preview_range(&mut self) {
        let total = self.total_height();
        if total == 0 {
            return;
        }
        let window = self
            .preview_window_rows
            .max(self.frame_height.saturating_mul(2))
            .max(1)
            .min(total);
        let vp_top = self
            .viewport_origin_y()
            .clamp(0, total.saturating_sub(1) as i64) as u32;
        let vp_bottom = vp_top.saturating_add(self.frame_height).min(total);
        let (start, rows) = if vp_bottom >= total {
            let start = total.saturating_sub(window);
            (start, total - start)
        } else if vp_top == 0 {
            (0, window)
        } else {
            let pad = window.saturating_sub(self.frame_height) / 2;
            let start = vp_top.saturating_sub(pad).min(total.saturating_sub(window));
            (start, window.min(total - start))
        };
        if self.preview_range != (start, rows) {
            self.preview_range = (start, rows);
            self.preview_dirty = true;
        }
    }

    pub fn refresh_preview(&mut self) -> Result<()> {
        if !self.preview_dirty || self.width == 0 {
            return Ok(());
        }
        let total = self.total_height();
        let start = self.preview_range.0.min(total.saturating_sub(1));
        let rows = self
            .preview_range
            .1
            .max(1)
            .min(total.saturating_sub(start).max(1));
        let prev_w = self.width.clamp(1, PREVIEW_MAX_WIDTH);
        let prev_tile = self.preview.clone();
        let dirty_range = self.preview_dirty_range.take();
        let image = Arc::new(self.render_preview_slice_with_reuse(
            prev_w,
            start,
            start + rows,
            prev_tile.as_ref(),
            dirty_range,
        )?);
        self.preview_revision = NEXT_PREVIEW_REVISION.fetch_add(1, Ordering::Relaxed);
        self.preview = Some(PreviewTile {
            id: 0,
            revision: self.preview_revision,
            source_start: start,
            source_rows: rows,
            total_height: total,
            image,
        });
        self.preview_dirty = false;
        Ok(())
    }

    /// Feed one captured SDR RGBA frame. Returns what changed.
    pub fn feed(&mut self, image: RgbaImage) -> FeedOutcome {
        self.feed_shared(Arc::new(PooledImage::unpooled(image)), true)
    }

    pub(crate) fn feed_shared(
        &mut self,
        image: Arc<PooledImage>,
        refresh_preview: bool,
    ) -> FeedOutcome {
        let (w, h) = image.dimensions();
        let grid = if w == 0 || h == 0 {
            [0; 64]
        } else {
            sample_grid(image.as_raw(), w as usize, h as usize)
        };
        self.feed_shared_with_grid(image, grid, refresh_preview)
    }

    pub(crate) fn feed_shared_with_grid(
        &mut self,
        image: Arc<PooledImage>,
        grid: [u32; 64],
        refresh_preview: bool,
    ) -> FeedOutcome {
        let (w, h) = image.dimensions();
        if w == 0 || h == 0 {
            return FeedOutcome::Unchanged;
        }
        if self.committed.is_some()
            && self.prev.as_ref().is_some_and(|prev| {
                prev.profile.grid == grid && prev.image.as_raw() == image.as_raw()
            })
        {
            return FeedOutcome::Unchanged;
        }
        let curr = Arc::new(FrameProfile::from_image_with_grid(
            &image,
            self.config.scale,
            grid,
        ));
        self.feed_profile(image, curr, refresh_preview)
    }

    pub(crate) fn feed_profile(
        &mut self,
        image: Arc<PooledImage>,
        curr: Arc<FrameProfile>,
        refresh_preview: bool,
    ) -> FeedOutcome {
        let (w, h) = (curr.width, curr.height);
        if w == 0 || h == 0 {
            return FeedOutcome::Unchanged;
        }
        if self.committed.is_none() {
            return match self.initialize(image, curr) {
                Ok(()) => FeedOutcome::Initial,
                Err(error) => FeedOutcome::Failed(format!("{error:#}")),
            };
        }

        if w != self.width || h != self.frame_height {
            log::warn!(
                "scroll frame dimension changed {}x{} -> {}x{}; aborting session",
                self.width,
                self.frame_height,
                w,
                h
            );
            return FeedOutcome::DimensionsChanged {
                expected: (self.width, self.frame_height),
                actual: (w, h),
            };
        }
        if self.prev.as_ref().is_some_and(|prev| {
            prev.profile.grid == curr.grid && prev.image.as_raw() == image.as_raw()
        }) {
            return FeedOutcome::Unchanged;
        }

        self.frames += 1;
        let (eff_top, eff_bottom) =
            if let Some(prev_profile) = self.prev.as_ref().map(|p| p.profile.clone()) {
                match self.update_fixed_margins(&prev_profile, &curr, &image) {
                    Ok(margins) => margins,
                    Err(error) => return FeedOutcome::Failed(format!("{error:#}")),
                }
            } else {
                (self.fixed_top, self.fixed_bottom)
            };

        let active_top = self.fixed_top;
        let active_bottom = self.frame_height - self.fixed_bottom;
        let active_h = active_bottom.saturating_sub(active_top);
        let search_top = eff_top.max(active_top);
        let search_bottom = (self.frame_height - eff_bottom).min(active_bottom);
        let (eff_left, eff_right) =
            if let Some(prev_profile) = self.prev.as_ref().map(|p| p.profile.clone()) {
                match self.update_fixed_sidebars(
                    &prev_profile,
                    &curr,
                    &image,
                    search_top,
                    search_bottom,
                ) {
                    Ok(sidebars) => sidebars,
                    Err(error) => return FeedOutcome::Failed(format!("{error:#}")),
                }
            } else {
                (self.fixed_left, self.fixed_right)
            };
        let fine_x = curr.fine_x_range(eff_left, eff_right);
        let prev_weights = self.prev.as_mut().map(|prev| prev.weights_for(&fine_x));
        let committed_weights = self
            .committed
            .as_mut()
            .map(|anchor| anchor.weights_for(&fine_x));
        let committed_expected_dy = self
            .last_dy
            .zip(self.prev.as_ref())
            .zip(self.committed.as_ref())
            .map(|((dy, prev), comm)| (prev.y - comm.y).saturating_add(dy));
        let prev_offset = self
            .prev
            .as_ref()
            .zip(self.committed.as_ref())
            .map_or(0, |(prev, comm)| (prev.y - comm.y).abs());
        let prefer_prev = prev_offset > active_h as i32 / 2
            || committed_expected_dy.is_some_and(|dy| dy.abs() > active_h as i32 * 75 / 100);

        let (base_y, shift) = if prefer_prev {
            let prev_match = self.prev.as_ref().zip(prev_weights.as_ref()).map(|(prev, weights)| {
                (
                    prev.y,
                    estimate_shift(
                        &prev.profile,
                        &curr,
                        search_top,
                        search_bottom,
                        &fine_x,
                        self.last_dy,
                        weights,
                    ),
                )
            });
            match prev_match {
                Some((prev_y, Ok(dy))) => {
                    if let Some((prev_profile, prev_image)) =
                        self.prev.as_ref().map(|p| (p.profile.clone(), p.image.clone()))
                        && let Err(error) = self.commit_frame(prev_profile, &prev_image, prev_y)
                    {
                        return FeedOutcome::Failed(format!("{error:#}"));
                    }
                    (prev_y, dy)
                }
                Some((_, Err(prev_warn))) => {
                    let committed_match = self.committed.as_ref().zip(committed_weights.as_ref()).map(
                        |(anchor, weights)| {
                            (
                                anchor.y,
                                estimate_shift(
                                    &anchor.profile,
                                    &curr,
                                    search_top,
                                    search_bottom,
                                    &fine_x,
                                    committed_expected_dy,
                                    weights,
                                ),
                            )
                        },
                    );
                    match committed_match {
                        Some((anchor_y, Ok(dy))) => (anchor_y, dy),
                        Some((_, Err(committed_warn))) => {
                            let warning = if prev_warn == ScrollWarning::LowTexture
                                && committed_warn == ScrollWarning::LowTexture
                            {
                                ScrollWarning::LowTexture
                            } else {
                                ScrollWarning::TooFast
                            };
                            log::debug!("scroll match warning: {warning:?}");
                            return FeedOutcome::Warning(warning);
                        }
                        None => return FeedOutcome::Warning(prev_warn),
                    }
                }
                None => unreachable!(),
            }
        } else {
            // Try matching against committed anchor first (zero drift); if out of
            // overlap range, match against previous frame and commit previous first.
            let committed_match =
                self.committed
                    .as_ref()
                    .zip(committed_weights.as_ref())
                    .map(|(anchor, weights)| {
                        let match_res = estimate_shift(
                            &anchor.profile,
                            &curr,
                            search_top,
                            search_bottom,
                            &fine_x,
                            committed_expected_dy,
                            weights,
                        );
                        (anchor.y, match_res)
                    });

            match committed_match {
                Some((anchor_y, Ok(dy))) => {
                    let reverses_direction = self.last_dy.is_some_and(|prev_dy| {
                        prev_dy != 0
                            && self.prev.as_ref().is_some_and(|prev| {
                                let step = (anchor_y + dy) - prev.y;
                                step != 0 && step.signum() != prev_dy.signum()
                            })
                    });
                    if reverses_direction
                        && let Some((prev_y, Ok(p_dy))) =
                            self.prev.as_ref().zip(prev_weights.as_ref()).map(|(prev, weights)| {
                                (
                                    prev.y,
                                    estimate_shift(
                                        &prev.profile,
                                        &curr,
                                        search_top,
                                        search_bottom,
                                        &fine_x,
                                        self.last_dy,
                                        weights,
                                    ),
                                )
                            })
                        && self
                            .last_dy
                            .is_some_and(|prev_dy| p_dy != 0 && p_dy.signum() == prev_dy.signum())
                    {
                        if let Some((prev_profile, prev_image)) =
                            self.prev.as_ref().map(|p| (p.profile.clone(), p.image.clone()))
                            && let Err(error) = self.commit_frame(prev_profile, &prev_image, prev_y)
                        {
                            return FeedOutcome::Failed(format!("{error:#}"));
                        }
                        (prev_y, p_dy)
                    } else {
                        (anchor_y, dy)
                    }
                }
                Some((_, Err(committed_warn))) => {
                    let prev_match =
                        self.prev.as_ref().zip(prev_weights.as_ref()).map(|(prev, weights)| {
                            (
                                prev.y,
                                estimate_shift(
                                    &prev.profile,
                                    &curr,
                                    search_top,
                                    search_bottom,
                                    &fine_x,
                                    self.last_dy,
                                    weights,
                                ),
                            )
                        });
                    match prev_match {
                        Some((prev_y, Ok(dy))) => {
                            if let Some((prev_profile, prev_image)) =
                                self.prev.as_ref().map(|p| (p.profile.clone(), p.image.clone()))
                                && let Err(error) =
                                    self.commit_frame(prev_profile, &prev_image, prev_y)
                            {
                                return FeedOutcome::Failed(format!("{error:#}"));
                            }
                            (prev_y, dy)
                        }
                        Some((_, Err(prev_warn))) => {
                            let warning = if prev_warn == ScrollWarning::LowTexture
                                && committed_warn == ScrollWarning::LowTexture
                            {
                                ScrollWarning::LowTexture
                            } else {
                                ScrollWarning::TooFast
                            };
                            log::debug!("scroll match warning: {warning:?}");
                            return FeedOutcome::Warning(warning);
                        }
                        None => return FeedOutcome::Warning(committed_warn),
                    }
                }
                None => unreachable!(),
            }
        };

        if shift == 0 {
            self.prev = Some(PendingAnchor::new(curr, image, base_y));
            return FeedOutcome::Unchanged;
        }

        let next_y = base_y + shift;
        let step_from_prev = next_y - self.viewport_y;
        let before_h = self.total_height();
        let pending_direction = self
            .prev
            .as_ref()
            .zip(self.committed.as_ref())
            .map(|(prev, committed)| (prev.y - committed.y).signum())
            .filter(|direction| *direction != 0);
        if pending_direction
            .is_some_and(|direction| step_from_prev != 0 && direction != step_from_prev.signum())
        {
            let (prev_profile, prev_image, prev_y) = {
                let previous = self.prev.as_ref().expect("checked pending anchor");
                (previous.profile.clone(), previous.image.clone(), previous.y)
            };
            if let Err(error) = self.commit_frame(prev_profile, &prev_image, prev_y) {
                return FeedOutcome::Failed(format!("{error:#}"));
            }
        }
        if step_from_prev > 0 {
            self.direction = ScrollDirection::Down;
            self.last_dy = Some(step_from_prev);
        } else if step_from_prev < 0 {
            self.direction = ScrollDirection::Up;
            self.last_dy = Some(step_from_prev);
        }
        self.viewport_y = next_y;

        // Hysteresis: wait until enough scroll accumulates relative to the
        // committed anchor before splicing pixels into the canvas.
        let commit_threshold = (active_h as i32 / 3).clamp(48, 480);
        let anchor_y = self.committed.as_ref().map_or(0, |a| a.y);
        let delta_from_anchor = next_y - anchor_y;

        if delta_from_anchor.abs() >= commit_threshold {
            if let Err(error) = self.commit_frame(curr.clone(), &image, next_y) {
                return FeedOutcome::Failed(format!("{error:#}"));
            }
        } else {
            // Even before committing a brand new anchor, update footer if we
            // are at the bottommost position so preview/end stays fresh.
            if next_y + active_h as i32 >= self.below_rows as i32 {
                self.update_footer(&image);
                if self.fixed_bottom > 0 {
                    let footer_start = self.total_height() - self.fixed_bottom;
                    if let Err(error) =
                        self.refresh_preview_range(footer_start, self.total_height())
                    {
                        return FeedOutcome::Failed(format!("{error:#}"));
                    }
                }
            }
            if next_y <= -(self.above_rows as i32) {
                self.update_header(&image);
                if self.fixed_top > 0
                    && let Err(error) = self.refresh_preview_range(0, self.fixed_top)
                {
                    return FeedOutcome::Failed(format!("{error:#}"));
                }
            }
        }

        self.prev = Some(PendingAnchor::new(curr, image, next_y));
        if self.preview_follow {
            self.sync_live_preview_range();
        }
        if refresh_preview && let Err(error) = self.refresh_preview() {
            return FeedOutcome::Failed(format!("{error:#}"));
        }

        let after_h = self.total_height();
        if after_h != before_h {
            FeedOutcome::Stitched {
                dy: step_from_prev,
                total_height: after_h,
            }
        } else {
            FeedOutcome::Moved { dy: step_from_prev }
        }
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
        self.rows = PagedRows::new(first.width);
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

    fn votes_settled(votes: Option<(u32, u32)>, current: u32, tolerance: u32) -> bool {
        let Some((v, n)) = votes else {
            return false;
        };
        if n < MARGIN_CHANGE_VOTES {
            return false;
        }
        if v == 0 || current == 0 {
            v == current
        } else {
            v.abs_diff(current) <= tolerance
        }
    }

    /// Update consensus on fixed top/bottom sticky bars. Only textured static
    /// bands qualify so plain whitespace is never misclassified.
    /// Returns temporary `(search_top, search_bottom)` margins to shield shift
    /// estimation even on the very first moving frame.
    fn update_fixed_margins(
        &mut self,
        prev: &FrameProfile,
        curr: &FrameProfile,
        curr_image: &RgbaImage,
    ) -> Result<(u32, u32)> {
        if self.frames > 24
            && Self::votes_settled(self.cand_top_votes, self.fixed_top, 4)
            && Self::votes_settled(self.cand_bottom_votes, self.fixed_bottom, 4)
            && self.margin_recheck_skip < 3
        {
            self.margin_recheck_skip += 1;
            return Ok((self.fixed_top, self.fixed_bottom));
        }
        self.margin_recheck_skip = 0;

        let h = self.frame_height as usize;
        if h < 96 || prev.fine_w == 0 {
            return Ok((self.fixed_top, self.fixed_bottom));
        }
        let max_band = (h * 35 / 100).min(h / 2 - 24);
        if max_band < 8 {
            return Ok((self.fixed_top, self.fixed_bottom));
        }
        let fine_x = curr.fine_x_range(self.fixed_left, self.fixed_right);
        let fine_x = if fine_x.is_empty() {
            0..prev.fine_w
        } else {
            fine_x
        };
        let fx0 = fine_x.start;
        let fx1 = fine_x.end;
        let fine_span = (fx1 - fx0).max(1);
        // Quick strided check across the frame so static periods do not compute
        // full-height row differences.
        let mut sampled_moving = 0usize;
        let mut sampled_total = 0usize;
        for y in (0..h).step_by(4) {
            let p_row = &prev.fine_luma[y * prev.fine_w + fx0..y * prev.fine_w + fx1];
            let c_row = &curr.fine_luma[y * curr.fine_w + fx0..y * curr.fine_w + fx1];
            if slice_sad_u8(p_row, c_row) as f32 / fine_span as f32 > 5.0 {
                sampled_moving += 1;
            }
            sampled_total += 1;
        }
        if sampled_moving * 6 < sampled_total {
            return Ok((self.fixed_top, self.fixed_bottom));
        }

        let row_diff_at = |y: usize| -> f32 {
            let p_row = &prev.fine_luma[y * prev.fine_w + fx0..y * prev.fine_w + fx1];
            let c_row = &curr.fine_luma[y * curr.fine_w + fx0..y * curr.fine_w + fx1];
            slice_sad_u8(p_row, c_row) as f32 / fine_span as f32
        };

        // Top sticky scan: stop at 4 consecutive moving rows. Include textured
        // static rows plus up to 8 uniform padding/border rows immediately
        // before motion starts.
        let mut cand_top = 0usize;
        let mut seen_texture = false;
        let mut last_textured = 0usize;
        let mut consecutive_moving = 0usize;
        for y in 0..max_band {
            let diff = row_diff_at(y);
            if diff > 5.0 {
                consecutive_moving += 1;
                if consecutive_moving >= 4 {
                    break;
                }
            } else {
                consecutive_moving = 0;
                if diff <= 2.5 {
                    if curr.has_sticky_row_texture(y, &fine_x) {
                        seen_texture = true;
                        last_textured = y + 1;
                        cand_top = y + 1;
                    } else if seen_texture && y + 1 - last_textured <= 8 {
                        cand_top = y + 1;
                    }
                }
            }
        }
        if cand_top > 0 && !curr.band_has_vertical_texture_in(0, cand_top, &fine_x) {
            cand_top = 0;
        }

        // Bottom sticky scan: symmetric upward scan.
        let mut cand_bottom = 0usize;
        seen_texture = false;
        last_textured = 0;
        consecutive_moving = 0;
        for offset in 0..max_band {
            let y = h - 1 - offset;
            let diff = row_diff_at(y);
            if diff > 5.0 {
                consecutive_moving += 1;
                if consecutive_moving >= 4 {
                    break;
                }
            } else {
                consecutive_moving = 0;
                if diff <= 2.5 {
                    if curr.has_sticky_row_texture(y, &fine_x) {
                        seen_texture = true;
                        last_textured = offset + 1;
                        cand_bottom = offset + 1;
                    } else if seen_texture && offset + 1 - last_textured <= 8 {
                        cand_bottom = offset + 1;
                    }
                }
            }
        }
        if cand_bottom > 0 && !curr.band_has_vertical_texture_in(h - cand_bottom, h, &fine_x) {
            cand_bottom = 0;
        }

        let cand_top = cand_top as u32;
        let cand_bottom = cand_bottom as u32;

        let previous_top_votes = self.cand_top_votes;
        let previous_bottom_votes = self.cand_bottom_votes;
        self.cand_top_votes = Self::next_margin_vote(self.cand_top_votes, cand_top);
        self.cand_bottom_votes = Self::next_margin_vote(self.cand_bottom_votes, cand_bottom);
        if self.cand_top_votes != previous_top_votes
            || self.cand_bottom_votes != previous_bottom_votes
        {
            log::debug!(
                "scroll fixed margin votes: top={:?} bottom={:?} (fixed={:?})",
                self.cand_top_votes,
                self.cand_bottom_votes,
                (self.fixed_top, self.fixed_bottom)
            );
        }

        let top_votes = if self.fixed_top == 0 {
            INITIAL_MARGIN_VOTES
        } else {
            MARGIN_CHANGE_VOTES
        };
        let bottom_votes = if self.fixed_bottom == 0 {
            INITIAL_MARGIN_VOTES
        } else {
            MARGIN_CHANGE_VOTES
        };
        let next_top = match self.cand_top_votes {
            Some((v, n)) if n >= top_votes => v,
            _ => self.fixed_top,
        };
        let next_bottom = match self.cand_bottom_votes {
            Some((v, n)) if n >= bottom_votes => v,
            _ => self.fixed_bottom,
        };

        let min_active = (self.frame_height / 3).max(64);
        if (next_top != self.fixed_top || next_bottom != self.fixed_bottom)
            && next_top + next_bottom + min_active <= self.frame_height
        {
            self.flush_pending()?;
            self.apply_fixed_margins(next_top, next_bottom, curr_image)?;
        }

        let eff_top = self.fixed_top.max(cand_top);
        let eff_bottom = self.fixed_bottom.max(cand_bottom);
        if eff_top + eff_bottom + min_active <= self.frame_height {
            Ok((eff_top, eff_bottom))
        } else {
            Ok((self.fixed_top, self.fixed_bottom))
        }
    }

    fn next_margin_vote(votes: Option<(u32, u32)>, candidate: u32) -> Option<(u32, u32)> {
        Self::next_margin_vote_tol(votes, candidate, 4)
    }

    fn next_margin_vote_tol(
        votes: Option<(u32, u32)>,
        candidate: u32,
        tolerance: u32,
    ) -> Option<(u32, u32)> {
        if let Some((v, n)) = votes {
            let compatible = if v == 0 || candidate == 0 {
                v == candidate
            } else {
                v.abs_diff(candidate) <= tolerance
            };
            if compatible {
                return Some((v, (n + 1).min(MARGIN_CHANGE_VOTES)));
            }
        }
        Some((candidate, 1))
    }

    fn next_sidebar_vote(
        votes: Option<(u32, u32)>,
        candidate: u32,
        tolerance: u32,
    ) -> Option<(u32, u32)> {
        if let Some((v, n)) = votes {
            let compatible = if v == 0 || candidate == 0 {
                v == candidate
            } else {
                v.abs_diff(candidate) <= tolerance
            };
            if compatible {
                let stored = if v > 0 && candidate > 0 {
                    v.min(candidate)
                } else {
                    v
                };
                return Some((stored, (n + 1).min(MARGIN_CHANGE_VOTES)));
            }
        }
        Some((candidate, 1))
    }

    /// Detect fixed vertical sidebars (left navigation / right outline) that stay
    /// static while the center active band scrolls vertically. Only textured
    /// static sidebars qualify so uniform page margins are left untouched.
    fn update_fixed_sidebars(
        &mut self,
        prev: &FrameProfile,
        curr: &FrameProfile,
        curr_image: &RgbaImage,
        search_top: u32,
        search_bottom: u32,
    ) -> Result<(u32, u32)> {
        let active_h = search_bottom.saturating_sub(search_top) as usize;
        if self.width < 160 || active_h < 48 || prev.fine_w < 32 {
            return Ok((self.fixed_left, self.fixed_right));
        }

        let side_tol = (prev.fine_step as u32 * 2).max(12);
        if self.frames > 24
            && Self::votes_settled(self.cand_left_votes, self.fixed_left, side_tol)
            && Self::votes_settled(self.cand_right_votes, self.fixed_right, side_tol)
            && self.sidebar_recheck_skip < 3
        {
            self.sidebar_recheck_skip += 1;
            return Ok((self.fixed_left, self.fixed_right));
        }
        self.sidebar_recheck_skip = 0;

        let fine_w = prev.fine_w;
        if self.col_moved_hits.len() != fine_w {
            self.col_moved_hits.resize(fine_w, 0);
        }
        if self.col_static_streak.len() != fine_w {
            self.col_static_streak.resize(fine_w, 0);
        }
        let step_y = (active_h / 96).max(1);
        let top_u = search_top as usize;
        let bot_u = search_bottom as usize;
        let aligned_top = {
            let rem = top_u % step_y;
            if rem == 0 {
                top_u
            } else {
                top_u + step_y - rem
            }
        };
        let y_start = if aligned_top < bot_u && (bot_u - aligned_top).div_ceil(step_y) >= 4 {
            aligned_top
        } else {
            top_u
        };
        let has_init = self.initial_fine_luma.len() == curr.fine_luma.len();
        let mut sampled_rows = 0usize;
        let mut scratch = std::mem::take(&mut self.sidebar_scratch);
        scratch.reset(fine_w);
        let col_diff_sum = &mut scratch.col_diff_sum;
        let col_moved_rows = &mut scratch.col_moved_rows;
        let col_init_diff_sum = &mut scratch.col_init_diff_sum;
        let col_init_moved_rows = &mut scratch.col_init_moved_rows;
        let col_vert_sum = &mut scratch.col_vert_sum;
        let col_vert_edges = &mut scratch.col_vert_edges;
        let col_horiz_edges = &mut scratch.col_horiz_edges;
        let prev_moving = &mut scratch.prev_moving;
        let mut prev_sample_row: Option<usize> = None;

        for y in (y_start..bot_u).step_by(step_y) {
            let p_row = &prev.fine_luma[y * fine_w..(y + 1) * fine_w];
            let c_row = &curr.fine_luma[y * fine_w..(y + 1) * fine_w];
            for fx in 0..fine_w {
                let d = p_row[fx].abs_diff(c_row[fx]);
                col_diff_sum[fx] += u32::from(d);
                if d >= 12 {
                    col_moved_rows[fx] += 1;
                }
                if fx > 0 && c_row[fx].abs_diff(c_row[fx - 1]) >= 10 {
                    col_horiz_edges[fx] += 1;
                }
            }
            if has_init {
                let i_row = &self.initial_fine_luma[y * fine_w..(y + 1) * fine_w];
                for fx in 0..fine_w {
                    let d = i_row[fx].abs_diff(c_row[fx]);
                    col_init_diff_sum[fx] += u32::from(d);
                    if d >= 12 {
                        col_init_moved_rows[fx] += 1;
                    }
                }
            }
            if let Some(py) = prev_sample_row {
                let prev_c_row = &curr.fine_luma[py * fine_w..(py + 1) * fine_w];
                for fx in 0..fine_w {
                    let vd = c_row[fx].abs_diff(prev_c_row[fx]);
                    col_vert_sum[fx] += u32::from(vd);
                    if vd >= 10 {
                        col_vert_edges[fx] += 1;
                    }
                }
            }
            prev_sample_row = Some(y);
            sampled_rows += 1;
        }
        if sampled_rows < 4 {
            self.sidebar_scratch = scratch;
            return Ok((self.fixed_left, self.fixed_right));
        }

        let mut moving_cols = 0usize;
        for fx in 0..fine_w {
            let col_diff = col_diff_sum[fx] as f32 / sampled_rows as f32;
            let moving = col_diff > 4.0 || col_moved_rows[fx] * 100 >= sampled_rows * 8;
            prev_moving[fx] = moving;
            if moving {
                moving_cols += 1;
            }
        }
        if moving_cols * 20 < fine_w * 3 {
            self.sidebar_scratch = scratch;
            return Ok((self.fixed_left, self.fixed_right));
        }
        for fx in 0..fine_w {
            if prev_moving[fx] {
                self.col_moved_hits[fx] = self.col_moved_hits[fx].saturating_add(1).min(20);
                self.col_static_streak[fx] = 0;
            } else if col_diff_sum[fx] as f32 / sampled_rows as f32 <= 1.5
                && col_moved_rows[fx] == 0
            {
                self.col_static_streak[fx] = self.col_static_streak[fx].saturating_add(1);
                let reset_streak = if self.col_moved_hits[fx] >= 8 {
                    24
                } else if self.col_moved_hits[fx] >= 5 {
                    12
                } else {
                    6
                };
                if self.col_static_streak[fx] >= reset_streak {
                    self.col_moved_hits[fx] = 0;
                }
            }
        }

        let vert_pairs = (sampled_rows - 1).max(1) as f32;
        let min_vert_edges = (sampled_rows / 16).max(3);
        let max_side_fine = (fine_w * 42 / 100).min(fine_w.saturating_sub(24) / 2);
        let pad_cols = (((16.0 * self.config.scale) / prev.fine_step.max(1) as f32).ceil()
            as usize)
            .clamp(3, 8);
        let col_diff = |fx: usize| col_diff_sum[fx] as f32 / sampled_rows as f32;
        let col_init_diff = |fx: usize| col_init_diff_sum[fx] as f32 / sampled_rows as f32;
        let proven_static = |fx: usize| {
            let needed = if self.col_moved_hits[fx] >= 8 {
                24
            } else if self.col_moved_hits[fx] >= 5 {
                12
            } else {
                6
            };
            self.col_static_streak[fx] >= needed
        };
        let init_moving = |fx: usize| {
            has_init
                && !proven_static(fx)
                && (col_init_diff(fx) > 5.0 || col_init_moved_rows[fx] * 100 >= sampled_rows * 10)
        };
        let confirmed_moving = |fx: usize| {
            prev_moving[fx] || init_moving(fx) || self.col_moved_hits[fx] >= 2
        };
        let strongly_moving = |fx: usize| {
            col_diff(fx) > 8.0
                || col_moved_rows[fx] * 100 >= sampled_rows * 15
                || (has_init
                    && !proven_static(fx)
                    && col_init_moved_rows[fx] * 100 >= sampled_rows * 18)
                || self.col_moved_hits[fx] >= 3
        };
        let is_static = |fx: usize| {
            !confirmed_moving(fx)
                && col_diff(fx) <= 2.5
                && (!has_init || proven_static(fx) || col_init_diff(fx) <= 3.0)
                && col_moved_rows[fx] * 100 < sampled_rows * 5
        };
        let col_has_texture = |fx: usize| {
            (col_vert_sum[fx] as f32 / vert_pairs) >= 1.2 && col_vert_edges[fx] >= min_vert_edges
        };

        let mut cand_left_fine = 0usize;
        let mut left_static_end_fine = 0usize;
        let mut left_textured_cols = 0usize;
        let mut left_horiz_cols = 0usize;
        let mut last_textured = 0usize;
        let mut consecutive_moving = 0usize;
        for (fx, &horiz_edges) in col_horiz_edges.iter().enumerate().take(max_side_fine) {
            if strongly_moving(fx) {
                break;
            }
            if confirmed_moving(fx) {
                consecutive_moving += 1;
                if consecutive_moving >= 2 {
                    break;
                }
            } else {
                consecutive_moving = 0;
                if is_static(fx) {
                    left_static_end_fine = fx + 1;
                    if col_has_texture(fx) {
                        left_textured_cols += 1;
                        if horiz_edges >= 3 {
                            left_horiz_cols += 1;
                        }
                        last_textured = fx + 1;
                        cand_left_fine = fx + 1;
                    } else if left_textured_cols > 0 && fx + 1 - last_textured <= pad_cols {
                        if horiz_edges >= 3 {
                            left_horiz_cols += 1;
                        }
                        cand_left_fine = fx + 1;
                    }
                }
            }
        }
        if left_textured_cols < 3 || left_horiz_cols < 2 {
            cand_left_fine = 0;
        }

        let mut cand_right_fine = 0usize;
        let mut right_static_end_fine = 0usize;
        let mut right_textured_cols = 0usize;
        let mut right_horiz_cols = 0usize;
        last_textured = 0;
        consecutive_moving = 0;
        for offset in 0..max_side_fine {
            let fx = fine_w - 1 - offset;
            if strongly_moving(fx) {
                break;
            }
            if confirmed_moving(fx) {
                consecutive_moving += 1;
                if consecutive_moving >= 2 {
                    break;
                }
            } else {
                consecutive_moving = 0;
                if is_static(fx) {
                    right_static_end_fine = offset + 1;
                    if col_has_texture(fx) {
                        right_textured_cols += 1;
                        if col_horiz_edges[fx] >= 3 {
                            right_horiz_cols += 1;
                        }
                        last_textured = offset + 1;
                        cand_right_fine = offset + 1;
                    } else if right_textured_cols > 0 && offset + 1 - last_textured <= pad_cols {
                        if col_horiz_edges[fx] >= 3 {
                            right_horiz_cols += 1;
                        }
                        cand_right_fine = offset + 1;
                    }
                }
            }
        }
        if right_textured_cols < 3 || right_horiz_cols < 2 {
            cand_right_fine = 0;
        }

        let min_sidebar_px = (24.0 * self.config.scale).round() as u32;
        let mut cand_left = if cand_left_fine > 0 {
            let px = (prev.fine_origin_x + cand_left_fine * prev.fine_step).min(self.width as usize)
                as u32;
            if px >= min_sidebar_px { px } else { 0 }
        } else {
            0
        };
        let mut cand_right = if cand_right_fine > 0 {
            let boundary_x = prev.fine_origin_x + (fine_w - cand_right_fine) * prev.fine_step;
            let px = self.width.saturating_sub(boundary_x as u32);
            if px >= min_sidebar_px { px } else { 0 }
        } else {
            0
        };

        let max_side_px = ((self.width as usize * 42) / 100).min(self.width as usize / 2);
        let max_extend = (220.0 * self.config.scale).round() as usize;
        if cand_left > 0 && left_static_end_fine > 0 {
            let x_lo = (cand_left as usize)
                .saturating_sub(prev.fine_step * 2)
                .max(min_sidebar_px as usize);
            let static_limit = (prev.fine_origin_x
                + left_static_end_fine.saturating_sub(1) * prev.fine_step)
                .min(max_side_px);
            let x_hi = static_limit
                .max(cand_left as usize)
                .min(max_side_px)
                .min(cand_left as usize + max_extend);
            if x_lo < x_hi
                && let Some(snapped) = snap_sidebar_to_divider(
                    curr_image,
                    search_top,
                    search_bottom,
                    x_lo,
                    x_hi,
                    false,
                )
            {
                cand_left = (snapped as u32).clamp(min_sidebar_px, max_side_px as u32);
            }
        }
        if cand_right > 0 && right_static_end_fine > 0 {
            let cur_boundary = self.width.saturating_sub(cand_right) as usize;
            let x_hi = (cur_boundary + prev.fine_step * 2)
                .min(self.width as usize - min_sidebar_px as usize);
            let static_boundary = (prev.fine_origin_x
                + (fine_w.saturating_sub(right_static_end_fine) + 1).min(fine_w)
                    * prev.fine_step)
                .max(self.width as usize - max_side_px);
            let x_lo = static_boundary
                .min(cur_boundary)
                .max(self.width as usize - max_side_px)
                .max(cur_boundary.saturating_sub(max_extend));
            if x_lo < x_hi
                && let Some(snapped) = snap_sidebar_to_divider(
                    curr_image,
                    search_top,
                    search_bottom,
                    x_lo,
                    x_hi,
                    true,
                )
            {
                cand_right = self
                    .width
                    .saturating_sub(snapped as u32)
                    .clamp(min_sidebar_px, max_side_px as u32);
            }
        }

        // Anti-flapping guard: keep an already-locked sidebar stable unless
        // columns inside that region genuinely start moving.
        if self.fixed_left > 0 && cand_left == 0 {
            let existing_left_fine = (self.fixed_left as usize)
                .saturating_sub(prev.fine_origin_x)
                .div_ceil(prev.fine_step.max(1))
                .min(fine_w);
            if existing_left_fine >= 3 {
                let moved_inside = (0..existing_left_fine)
                    .filter(|&fx| confirmed_moving(fx))
                    .count();
                if moved_inside <= 1 {
                    cand_left = self.fixed_left;
                }
            }
        }
        if self.fixed_right > 0 && cand_right == 0 {
            let boundary_x = self.width.saturating_sub(self.fixed_right) as usize;
            let start_fx = boundary_x
                .saturating_sub(prev.fine_origin_x)
                / prev.fine_step.max(1);
            let start_fx = start_fx.min(fine_w);
            let existing_right_fine = fine_w.saturating_sub(start_fx);
            if existing_right_fine >= 3 {
                let moved_inside = (start_fx..fine_w)
                    .filter(|&fx| confirmed_moving(fx))
                    .count();
                if moved_inside <= 1 {
                    cand_right = self.fixed_right;
                }
            }
        }

        let prev_left_votes = self.cand_left_votes;
        let prev_right_votes = self.cand_right_votes;
        self.cand_left_votes = Self::next_sidebar_vote(self.cand_left_votes, cand_left, side_tol);
        self.cand_right_votes =
            Self::next_sidebar_vote(self.cand_right_votes, cand_right, side_tol);
        if self.cand_left_votes != prev_left_votes || self.cand_right_votes != prev_right_votes {
            log::debug!(
                "scroll fixed sidebar votes: left={:?} right={:?} (fixed={:?}, tol={side_tol})",
                self.cand_left_votes,
                self.cand_right_votes,
                (self.fixed_left, self.fixed_right)
            );
        }

        self.sidebar_scratch = scratch;

        let left_needed = if self.fixed_left == 0 {
            INITIAL_SIDEBAR_VOTES
        } else {
            MARGIN_CHANGE_VOTES
        };
        let right_needed = if self.fixed_right == 0 {
            INITIAL_SIDEBAR_VOTES
        } else {
            MARGIN_CHANGE_VOTES
        };
        let next_left = match self.cand_left_votes {
            Some((v, n)) if n >= left_needed => v,
            _ => self.fixed_left,
        };
        let next_right = match self.cand_right_votes {
            Some((v, n)) if n >= right_needed => v,
            _ => self.fixed_right,
        };

        let min_active_w = (self.width / 3).max(96);
        if (next_left != self.fixed_left || next_right != self.fixed_right)
            && next_left + next_right + min_active_w <= self.width
        {
            self.flush_pending()?;
            self.apply_fixed_sidebars(next_left, next_right, curr_image)?;
        }

        let eff_left = self.fixed_left.max(cand_left);
        let eff_right = self.fixed_right.max(cand_right);
        if eff_left + eff_right + min_active_w <= self.width {
            Ok((eff_left, eff_right))
        } else {
            Ok((self.fixed_left, self.fixed_right))
        }
    }

    fn apply_fixed_sidebars(
        &mut self,
        new_left: u32,
        new_right: u32,
        curr: &RgbaImage,
    ) -> Result<()> {
        self.fixed_left = new_left;
        self.fixed_right = new_right;
        self.apply_fixed_sidebars_quiet(curr)?;
        let left_info = self
            .left_sidebar
            .as_ref()
            .map_or((0, 0, 0), |s| (s.width, s.top_h, s.bottom_h));
        let right_info = self
            .right_sidebar
            .as_ref()
            .map_or((0, 0, 0), |s| (s.width, s.top_h, s.bottom_h));
        log::info!(
            "scroll fixed sidebars updated: left={left_info:?} right={right_info:?} (active_w={})",
            self.width - self.fixed_left - self.fixed_right
        );
        self.rebuild_all_preview_tiles()
    }

    fn apply_fixed_sidebars_quiet(&mut self, curr: &RgbaImage) -> Result<()> {
        let active_top = self.fixed_top;
        let active_bottom = self.frame_height - self.fixed_bottom;
        self.preview_dirty_range = Some((0, u32::MAX));
        self.sidebar_recheck_skip = 0;
        self.left_sidebar = if self.fixed_left > 0 {
            Some(build_sidebar_layout(
                curr,
                0,
                self.fixed_left as usize,
                active_top,
                active_bottom,
            ))
        } else {
            None
        };
        self.right_sidebar = if self.fixed_right > 0 {
            Some(build_sidebar_layout(
                curr,
                (self.width - self.fixed_right) as usize,
                self.width as usize,
                active_top,
                active_bottom,
            ))
        } else {
            None
        };
        Ok(())
    }

    fn overlay_sidebars_on_active_rows(
        &self,
        start_active_idx: u32,
        row_count: u32,
        buf: &mut [u8],
    ) {
        if (self.left_sidebar.is_none() && self.right_sidebar.is_none()) || row_count == 0 {
            return;
        }
        let total_active = self.above_rows + self.below_rows;
        let stride = self.width as usize * 4;
        if stride == 0 {
            return;
        }
        let rows_in_buf = (buf.len() / stride).min(row_count as usize);

        for i in 0..rows_in_buf {
            let active_idx = start_active_idx + i as u32;
            let row = &mut buf[i * stride..(i + 1) * stride];
            if let Some(left) = &self.left_sidebar
                && left.width > 0
            {
                let bytes = (left.width as usize * 4).min(stride);
                copy_sidebar_row_slice(left, active_idx, total_active, bytes, &mut row[..bytes]);
            }
            if let Some(right) = &self.right_sidebar
                && right.width > 0
            {
                let left_bytes = self
                    .left_sidebar
                    .as_ref()
                    .map_or(0, |l| l.width as usize * 4)
                    .min(stride);
                let bytes = (right.width as usize * 4).min(stride.saturating_sub(left_bytes));
                if bytes > 0 {
                    let off = stride - bytes;
                    copy_sidebar_row_slice(right, active_idx, total_active, bytes, &mut row[off..]);
                }
            }
        }
    }

    /// Re-slice already-captured canvas rows when sticky margins change.
    fn apply_fixed_margins(
        &mut self,
        new_top: u32,
        new_bottom: u32,
        curr: &RgbaImage,
    ) -> Result<()> {
        let old_top = self.fixed_top;
        let old_bottom = self.fixed_bottom;
        let old_active_h = self.frame_height.saturating_sub(old_top + old_bottom);
        let at_canvas_top =
            self.committed.is_none() || self.viewport_y <= -(self.above_rows as i32);
        let at_canvas_bottom = self.committed.is_none()
            || self.viewport_y + old_active_h as i32 >= self.below_rows as i32;
        let stride = curr.width() as usize * 4;

        if new_top > old_top {
            let take = (new_top - old_top).min(self.above_rows + self.below_rows);
            if take > 0 {
                let from_above = take.min(self.above_rows);
                if at_canvas_top {
                    self.rows.trim_top_with_origin_shift(take, from_above)?;
                    self.above_rows -= from_above;
                    self.below_rows -= take - from_above;
                    self.fixed_top += take;
                    if from_above > 0 {
                        self.rebase_anchors(from_above as i32);
                    }
                    self.update_header(curr);
                } else {
                    let mut preserved = self
                        .rows
                        .read_rows(-(self.above_rows as i32), take)?
                        .into_raw();
                    self.overlay_sidebars_on_active_rows(0, take, &mut preserved);
                    self.rows.trim_top_with_origin_shift(take, from_above)?;
                    self.above_rows -= from_above;
                    self.below_rows -= take - from_above;
                    self.fixed_top += take;
                    if from_above > 0 {
                        self.rebase_anchors(from_above as i32);
                    }
                    self.header_rows.extend_from_slice(&preserved);
                }
            }
        } else if new_top < old_top {
            let restored = old_top - new_top;
            let exposed =
                self.header_rows[new_top as usize * stride..old_top as usize * stride].to_vec();
            self.rows.prepend_up(-(self.above_rows as i32), &exposed)?;
            self.above_rows += restored;
            self.fixed_top = new_top;
            self.rebase_anchors(-(restored as i32));
            if at_canvas_top {
                self.update_header(curr);
            } else {
                self.header_rows.truncate(new_top as usize * stride);
            }
        }
        if new_bottom > old_bottom {
            let take = (new_bottom - old_bottom).min(self.below_rows);
            if take > 0 {
                if at_canvas_bottom {
                    self.rows.trim_bottom(take)?;
                    self.below_rows -= take;
                    self.fixed_bottom += take;
                    self.update_footer(curr);
                } else {
                    let mut preserved = self
                        .rows
                        .read_rows((self.below_rows - take) as i32, take)?
                        .into_raw();
                    let start_active = self.above_rows + self.below_rows - take;
                    self.overlay_sidebars_on_active_rows(start_active, take, &mut preserved);
                    self.rows.trim_bottom(take)?;
                    self.below_rows -= take;
                    self.fixed_bottom += take;
                    let mut next_footer = preserved;
                    next_footer.extend_from_slice(&self.footer_rows);
                    self.footer_rows = next_footer;
                }
            }
        } else if new_bottom < old_bottom {
            let restored = old_bottom - new_bottom;
            let exposed = self.footer_rows[..restored as usize * stride].to_vec();
            self.rows.append_down(self.below_rows as i32, &exposed)?;
            self.below_rows += restored;
            self.fixed_bottom = new_bottom;
            if at_canvas_bottom {
                self.update_footer(curr);
            } else {
                self.footer_rows.drain(..restored as usize * stride);
            }
        }
        log::info!(
            "scroll fixed margins updated: top={} bottom={} (active_h={})",
            self.fixed_top,
            self.fixed_bottom,
            self.frame_height - self.fixed_top - self.fixed_bottom
        );
        if self.fixed_left > 0 || self.fixed_right > 0 {
            self.apply_fixed_sidebars_quiet(curr)?;
        }
        self.margin_recheck_skip = 0;
        self.preview_dirty_range = Some((0, u32::MAX));
        if self.preview_follow {
            self.sync_live_preview_range();
        }
        self.rebuild_all_preview_tiles()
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

    /// Splice `frame` whose active top lands at virtual `y` into `below`/`above`.
    fn commit_frame(
        &mut self,
        frame: Arc<FrameProfile>,
        image: &RgbaImage,
        y: i32,
    ) -> Result<()> {
        let active_top = self.fixed_top;
        let active_bottom = self.frame_height - self.fixed_bottom;
        let active_h = active_bottom.saturating_sub(active_top);
        if active_h == 0 {
            return Ok(());
        }
        let stride = frame.row_bytes();
        let top_extent = -(self.above_rows as i32);
        let bottom_extent = self.below_rows as i32;
        let y_end = y + active_h as i32;

        // Rubber-band / in-bounds protection: if entirely inside already-stitched
        // span, move anchor without adding duplicate rows.
        if y >= top_extent && y_end <= bottom_extent {
            self.committed = Some(CommittedAnchor::new(frame, y));
            return Ok(());
        }

        let mut did_splice = false;

        // Downward growth: y_end > bottom_extent
        if y_end > bottom_extent {
            if y > bottom_extent {
                bail!("scroll frame has no downward overlap: y={y} canvas_bottom={bottom_extent}");
            }
            let overlap_start = y.max(top_extent);
            let overlap_end = bottom_extent;
            let seam_y = if overlap_end > overlap_start + 8 {
                self.best_seam_down(image, y, active_top, overlap_start, overlap_end)?
            } else {
                bottom_extent
            };
            // Overwrite existing `below` rows from `seam_y.max(0)`..`bottom_extent`,
            // then append new rows `bottom_extent`..`y_end`.
            let overwrite_start = seam_y.max(0);
            if overwrite_start < bottom_extent {
                let src_start = (overwrite_start - y) as u32 + active_top;
                let src_end = (bottom_extent - y) as u32 + active_top;
                let raw = raw_rows(image, src_start, src_end);
                self.rows.write_rows(
                    overwrite_start,
                    (bottom_extent - overwrite_start) as u32,
                    raw,
                )?;
            }
            let src_start = (bottom_extent - y) as u32 + active_top;
            let src_end = (y_end - y) as u32 + active_top;
            let raw = raw_rows(image, src_start, src_end);
            self.rows.append_down(bottom_extent, raw)?;
            self.below_rows += (y_end - bottom_extent) as u32;
            self.update_footer(image);
            let dirty_start = self.active_to_canvas(overwrite_start.max(0));
            let dirty_end = self.active_to_canvas(y_end);
            self.refresh_preview_range(dirty_start, dirty_end)?;
            if self.fixed_bottom > 0 {
                let footer_start = self.total_height() - self.fixed_bottom;
                self.refresh_preview_range(footer_start, self.total_height())?;
            }
            did_splice = true;
        }

        // Upward growth: y < top_extent
        if y < top_extent {
            let allow_new = (top_extent - y) as u32;
            if y_end < top_extent {
                bail!(
                    "scroll frame has no upward overlap: frame_bottom={y_end} canvas_top={top_extent}"
                );
            }
            // Guard against macOS top rubber-band solid background: require at
            // least 24 px or non-trivial texture in the newly exposed top band.
            let allow_y = top_extent - allow_new as i32;
            let newly_exposed_has_texture = {
                let start_r = (allow_y.max(y) - y) as u32 + active_top;
                let end_r = (top_extent.min(y_end) - y) as u32 + active_top;
                frame.row_grad[start_r as usize..end_r as usize]
                    .iter()
                    .any(|&g| g >= 1.5)
            };
            if self.upward_established || allow_new >= 24 || newly_exposed_has_texture {
                self.upward_established = true;
                let overlap_start = top_extent;
                let overlap_end = y_end.min(bottom_extent);
                let seam_y = if overlap_end > overlap_start + 8 {
                    self.best_seam_up(image, y, active_top, overlap_start, overlap_end)?
                } else {
                    top_extent
                };

                // Overwrite existing rows in [top_extent .. seam_y] (which may
                // span `above` and/or top of `below`).
                if top_extent < seam_y {
                    let src_start = (top_extent - y) as u32 + active_top;
                    let src_end = (seam_y - y) as u32 + active_top;
                    self.rows.write_rows(
                        top_extent,
                        (seam_y - top_extent) as u32,
                        raw_rows(image, src_start, src_end),
                    )?;
                }
                // Prepend the newly exposed rows in top-to-bottom order.
                let mut pixels = Vec::with_capacity(allow_new as usize * stride);
                for cy in allow_y..top_extent {
                    let src_row = (cy - y) as u32 + active_top;
                    pixels.extend_from_slice(raw_rows(image, src_row, src_row + 1));
                }
                self.rows.prepend_up(top_extent, &pixels)?;
                self.above_rows += allow_new;
                if !self.preview_follow {
                    self.preview_range.0 = self.preview_range.0.saturating_add(allow_new);
                }
                self.update_header(image);
                if self.preview_follow {
                    self.sync_live_preview_range();
                }
                self.rebuild_all_preview_tiles()?;
                did_splice = true;
            }
        }

        if did_splice {
            self.committed = Some(CommittedAnchor::new(frame, y));
            if self.preview_follow {
                self.sync_live_preview_range();
            }
        }
        Ok(())
    }

    fn active_to_canvas(&self, y: i32) -> u32 {
        let active_index = if y < 0 {
            (self.above_rows as i64 + i64::from(y)).clamp(0, self.above_rows as i64) as u32
        } else {
            (self.above_rows as i64 + i64::from(y))
                .clamp(0, (self.above_rows + self.below_rows) as i64) as u32
        };
        self.fixed_top.saturating_add(active_index)
    }

    fn best_seam_down(
        &mut self,
        frame: &RgbaImage,
        frame_y: i32,
        active_top: u32,
        overlap_start: i32,
        overlap_end: i32,
    ) -> Result<i32> {
        let span = overlap_end - overlap_start;
        let lo = overlap_start + span * 3 / 10;
        let hi = (overlap_start + span * 7 / 10).max(lo + 1);
        let mut best_y = (lo + hi) / 2;
        let mut best_diff = u64::MAX;
        let step_x = (self.width as usize / 64).max(1);
        let mut interior = interior_columns(self.width as usize, self.config.scale);
        let narrowed_start = interior.start.max(self.fixed_left as usize);
        let narrowed_end = interior
            .end
            .min(self.width.saturating_sub(self.fixed_right) as usize);
        if narrowed_end > narrowed_start + 16 {
            interior = narrowed_start..narrowed_end;
        }
        let stride = self.width as usize * 4;
        let band_rows = (hi - lo) as usize;
        const MAX_SEAM_BATCH_BYTES: usize = 4 * 1024 * 1024;
        let batch = if band_rows.saturating_mul(stride) <= MAX_SEAM_BATCH_BYTES {
            let mut buf = vec![0u8; band_rows * stride];
            self.rows.copy_to(lo, band_rows as u32, &mut buf)?;
            Some(buf)
        } else {
            None
        };
        let mut existing = if batch.is_none() {
            vec![0u8; stride]
        } else {
            Vec::new()
        };
        let mut eval_row = |cy: i32| -> Result<u64> {
            let src_row = (cy - frame_y) as u32 + active_top;
            let src = raw_rows(frame, src_row, src_row + 1);
            let row_slice: &[u8] = if let Some(ref buf) = batch {
                let off = (cy - lo) as usize * stride;
                &buf[off..off + stride]
            } else {
                self.rows.copy_to(cy, 1, &mut existing)?;
                &existing
            };
            Ok(sampled_row_diff(row_slice, src, step_x, interior.clone()))
        };
        if hi - lo > 64 {
            let step_y = ((hi - lo) / 64).max(1);
            for cy in (lo..hi).step_by(step_y as usize) {
                let diff = eval_row(cy)?;
                if diff < best_diff {
                    best_diff = diff;
                    best_y = cy;
                }
            }
            let refine_lo = (best_y - step_y).max(lo);
            let refine_hi = (best_y + step_y + 1).min(hi);
            for cy in refine_lo..refine_hi {
                let diff = eval_row(cy)?;
                if diff < best_diff {
                    best_diff = diff;
                    best_y = cy;
                }
            }
        } else {
            for cy in lo..hi {
                let diff = eval_row(cy)?;
                if diff < best_diff {
                    best_diff = diff;
                    best_y = cy;
                }
            }
        }
        log::debug!(
            "scroll seam y={best_y} diff={best_diff} overlap={overlap_start}..{overlap_end} interior={}..{}",
            interior.start,
            interior.end
        );
        Ok(best_y)
    }

    fn best_seam_up(
        &mut self,
        frame: &RgbaImage,
        frame_y: i32,
        active_top: u32,
        overlap_start: i32,
        overlap_end: i32,
    ) -> Result<i32> {
        // Same mid-overlap minimum-difference search.
        self.best_seam_down(frame, frame_y, active_top, overlap_start, overlap_end)
    }

    /// Read one full-canvas row (0..total_height) into `dst`.
    fn canvas_row_into(&mut self, y: u32, dst: &mut [u8]) -> Result<()> {
        let stride = self.width as usize * 4;
        let y = y as usize;
        let h_top = self.fixed_top as usize;
        if y < h_top {
            let off = y * stride;
            dst.copy_from_slice(&self.header_rows[off..off + stride]);
            return Ok(());
        }
        let y = y - h_top;
        let above_len = self.above_rows as usize;
        if y < above_len {
            let row = -(above_len as i64) + y as i64;
            self.rows.copy_to(row as i32, 1, dst)?;
            self.overlay_sidebars_on_active_rows(y as u32, 1, dst);
            return Ok(());
        }
        let y = y - above_len;
        let below_len = self.below_rows as usize;
        if y < below_len {
            self.rows.copy_to(y as i32, 1, dst)?;
            self.overlay_sidebars_on_active_rows((above_len + y) as u32, 1, dst);
            return Ok(());
        }
        let y = y - below_len;
        let off = y * stride;
        dst.copy_from_slice(&self.footer_rows[off..off + stride]);
        Ok(())
    }

    /// Read one full-canvas row (0..total_height) without assembling the full
    /// output buffer.
    #[cfg(test)]
    fn canvas_row(&mut self, y: u32) -> Result<Vec<u8>> {
        let mut dst = vec![0u8; self.width as usize * 4];
        self.canvas_row_into(y, &mut dst)?;
        Ok(dst)
    }

    #[cfg(test)]
    fn render_preview_slice(
        &mut self,
        prev_w: u32,
        source_y0: u32,
        source_y1: u32,
    ) -> Result<RgbaImage> {
        self.render_preview_slice_with_reuse(prev_w, source_y0, source_y1, None, Some((0, u32::MAX)))
    }

    fn render_preview_slice_with_reuse(
        &mut self,
        prev_w: u32,
        source_y0: u32,
        source_y1: u32,
        reuse: Option<&PreviewTile>,
        dirty_range: Option<(u32, u32)>,
    ) -> Result<RgbaImage> {
        let total_height = self.total_height();
        if total_height == 0 {
            return Ok(RgbaImage::new(prev_w, 1));
        }
        let source_y0 = source_y0.min(total_height - 1);
        let source_y1 = source_y1.max(source_y0 + 1).min(total_height);
        let full_w = self.width as usize;
        let source_h = source_y1 - source_y0;
        let tile_h =
            ((source_h as u64 * prev_w as u64).div_ceil(full_w.max(1) as u64) as u32).max(1);
        let prev_stride = prev_w as usize * 4;
        let mut rgba = vec![0u8; prev_stride * tile_h as usize];

        let mut src_x_offsets = Vec::with_capacity(prev_w as usize);
        for px in 0..prev_w {
            let src_x =
                ((px as u64 * full_w as u64) / prev_w as u64).min((full_w - 1) as u64) as usize;
            src_x_offsets.push(src_x * 4);
        }

        let tail_chrome = self.fixed_bottom.saturating_add(
            self.left_sidebar
                .as_ref()
                .map_or(0, |s| s.bottom_h)
                .max(self.right_sidebar.as_ref().map_or(0, |s| s.bottom_h)),
        );
        let reusable = reuse.filter(|old| {
            old.image.width() == prev_w && old.source_rows > 0 && old.total_height >= tail_chrome
        });

        let mut src_row = std::mem::take(&mut self.preview_row_scratch);
        src_row.resize(full_w * 4, 0);
        let mut cached_source_y = None;
        for dy in 0..tile_h {
            let source_y = source_y0
                + ((dy as u64 * full_w.max(1) as u64 / prev_w as u64) as u32).min(source_h - 1);
            let dst_off = dy as usize * prev_stride;
            let dst_slice = &mut rgba[dst_off..dst_off + prev_stride];

            let in_dirty = dirty_range.is_some_and(|(d0, d1)| source_y >= d0 && source_y < d1);
            if !in_dirty
                && let Some(old) = reusable
                && source_y >= old.source_start
                && source_y < old.source_start + old.source_rows
                && source_y < old.total_height.saturating_sub(tail_chrome)
                && source_y < total_height.saturating_sub(tail_chrome)
            {
                let old_tile_h = old.image.height();
                let guess = (((source_y - old.source_start) as u64 * prev_w as u64)
                    / full_w.max(1) as u64) as u32;
                let mut copied = false;
                for cand_dy in [guess, guess.saturating_add(1)] {
                    if cand_dy < old_tile_h {
                        let old_src_y = old.source_start
                            + ((cand_dy as u64 * full_w.max(1) as u64 / prev_w as u64) as u32)
                                .min(old.source_rows - 1);
                        if old_src_y == source_y {
                            let src_off = cand_dy as usize * prev_stride;
                            dst_slice
                                .copy_from_slice(&old.image.as_raw()[src_off..src_off + prev_stride]);
                            copied = true;
                            break;
                        }
                    }
                }
                if copied {
                    continue;
                }
            }

            if cached_source_y != Some(source_y) {
                if let Err(error) = self.canvas_row_into(source_y, &mut src_row) {
                    self.preview_row_scratch = src_row;
                    return Err(error);
                }
                cached_source_y = Some(source_y);
            }
            for (px, &s) in src_x_offsets.iter().enumerate() {
                let d = px * 4;
                dst_slice[d..d + 4].copy_from_slice(&src_row[s..s + 4]);
            }
        }
        self.preview_row_scratch = src_row;
        RgbaImage::from_raw(prev_w, tile_h, rgba).context("preview tile buffer size mismatch")
    }

    fn rebuild_all_preview_tiles(&mut self) -> Result<()> {
        self.preview_dirty_range = Some((0, u32::MAX));
        self.preview_dirty = true;
        self.refresh_preview()
    }

    fn refresh_preview_range(&mut self, start: u32, end: u32) -> Result<()> {
        self.preview_dirty = true;
        self.preview_dirty_range = Some(match self.preview_dirty_range {
            Some((cur_start, cur_end)) => (cur_start.min(start), cur_end.max(end)),
            None => (start, end),
        });
        Ok(())
    }
}

fn sampled_row_diff(a: &[u8], b: &[u8], step_x: usize, interior: std::ops::Range<usize>) -> u64 {
    let mut sum = 0u64;
    let pixels = a.len().min(b.len()) / 4;
    let start = interior.start.min(pixels);
    let end = interior.end.min(pixels).max(start);
    for x in (start..end).step_by(step_x.max(1)) {
        let p = x * 4;
        sum += u64::from(a[p].abs_diff(b[p]))
            + u64::from(a[p + 1].abs_diff(b[p + 1]))
            + u64::from(a[p + 2].abs_diff(b[p + 2]));
    }
    sum
}

