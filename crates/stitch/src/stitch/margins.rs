//! Fixed sticky header/footer margin detection and canvas re-slicing.

use anyhow::Result;
use image::RgbaImage;

use super::profile::{FrameProfile, slice_sad_u8};
use super::{INITIAL_MARGIN_VOTES, MARGIN_CHANGE_VOTES, Stitcher};

impl Stitcher {
    pub(super) fn votes_settled(votes: Option<(u32, u32)>, current: u32, tolerance: u32) -> bool {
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
    pub(super) fn update_fixed_margins(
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

    pub(super) fn next_margin_vote(votes: Option<(u32, u32)>, candidate: u32) -> Option<(u32, u32)> {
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


    /// Re-slice already-captured canvas rows when sticky margins change.
    pub(super) fn apply_fixed_margins(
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

}
