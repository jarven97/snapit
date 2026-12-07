//! Fixed vertical sidebar detection, voting, layout updates, and row compositing.

use anyhow::Result;
use image::RgbaImage;

use super::profile::FrameProfile;
use super::sidebar::{build_sidebar_layout, copy_sidebar_row_slice, snap_sidebar_to_divider};
use super::{INITIAL_SIDEBAR_VOTES, MARGIN_CHANGE_VOTES, Stitcher};

impl Stitcher {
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
    pub(super) fn update_fixed_sidebars(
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

    pub(super) fn apply_fixed_sidebars(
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

    pub(super) fn apply_fixed_sidebars_quiet(&mut self, curr: &RgbaImage) -> Result<()> {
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

    pub(super) fn overlay_sidebars_on_active_rows(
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

}
