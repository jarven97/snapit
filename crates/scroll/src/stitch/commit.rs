//! Frame splicing into paged canvas rows, minimum-difference seam search, and row reads.

use std::sync::Arc;

use anyhow::{Result, bail};
use image::RgbaImage;

use super::profile::{FrameProfile, interior_columns, raw_rows};
use super::{CommittedAnchor, Stitcher};

impl Stitcher {
    /// Splice `frame` whose active top lands at virtual `y` into `below`/`above`.
    pub(super) fn commit_frame(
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

    pub(super) fn best_seam_down(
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
    pub(super) fn canvas_row_into(&mut self, y: u32, dst: &mut [u8]) -> Result<()> {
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
    pub(super) fn canvas_row(&mut self, y: u32) -> Result<Vec<u8>> {
        let mut dst = vec![0u8; self.width as usize * 4];
        self.canvas_row_into(y, &mut dst)?;
        Ok(dst)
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

