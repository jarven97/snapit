//! Frame ingestion, dual-anchor shift estimation, and commit hysteresis.

use std::sync::Arc;

use image::RgbaImage;

use super::matcher::estimate_shift;
use super::profile::{FrameProfile, PooledImage, sample_grid};
use super::{FeedOutcome, PendingAnchor, ScrollDirection, ScrollWarning, Stitcher};

impl Stitcher {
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

}
