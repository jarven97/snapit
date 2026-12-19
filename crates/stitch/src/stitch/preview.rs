//! Bounded live preview rendering, dirty-range reuse, and viewport annotation frames.

use std::sync::{Arc, atomic::Ordering};

use anyhow::{Context as _, Result};
use image::RgbaImage;

use super::{NEXT_PREVIEW_REVISION, PREVIEW_MAX_WIDTH, PreviewTile, Stitcher};

impl Stitcher {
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

    pub(super) fn sync_live_preview_range(&mut self) {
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


    #[cfg(test)]
    pub(super) fn render_preview_slice(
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

    pub(super) fn rebuild_all_preview_tiles(&mut self) -> Result<()> {
        self.preview_dirty_range = Some((0, u32::MAX));
        self.preview_dirty = true;
        self.refresh_preview()
    }

    pub(super) fn refresh_preview_range(&mut self, start: u32, end: u32) -> Result<()> {
        self.preview_dirty = true;
        self.preview_dirty_range = Some(match self.preview_dirty_range {
            Some((cur_start, cur_end)) => (cur_start.min(start), cur_end.max(end)),
            None => (start, end),
        });
        Ok(())
    }
}
