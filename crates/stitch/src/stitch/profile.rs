use std::sync::Arc;

use image::RgbaImage;

pub(super) const FINE_MAX_WIDTH: usize = 384;
pub(super) const COARSE_STRIDE: usize = 4;

/// Optional pixel-buffer recycler so native frame capture pools can reclaim
/// RGBA buffers when a stitched frame is dropped.
pub trait FrameBufferRecycler: Send + Sync {
    fn recycle(&self, buffer: Vec<u8>);
}

pub struct PooledImage {
    image: Option<RgbaImage>,
    pool: Option<Arc<dyn FrameBufferRecycler>>,
}

impl PooledImage {
    pub fn new(image: RgbaImage, pool: Option<Arc<dyn FrameBufferRecycler>>) -> Self {
        Self {
            image: Some(image),
            pool,
        }
    }

    pub fn unpooled(image: RgbaImage) -> Self {
        Self {
            image: Some(image),
            pool: None,
        }
    }
}

impl std::ops::Deref for PooledImage {
    type Target = RgbaImage;

    fn deref(&self) -> &Self::Target {
        self.image.as_ref().expect("pooled image live until drop")
    }
}

impl Drop for PooledImage {
    fn drop(&mut self) {
        if let (Some(img), Some(pool)) = (self.image.take(), &self.pool) {
            pool.recycle(img.into_raw());
        }
    }
}

pub struct FrameProfile {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) grid: [u32; 64],
    pub(super) fine_origin_x: usize,
    pub(super) fine_step: usize,
    pub(super) fine_w: usize,
    pub(super) fine_luma: Vec<u8>,
    pub(super) row_grad: Vec<f32>,
    pub(super) row_vert_grad: Vec<f32>,
    pub(super) row_edge_columns: Vec<u32>,
    pub(super) coarse_w: usize,
    pub(super) coarse_h: usize,
    pub(super) coarse_luma: Vec<u8>,
    pub(super) coarse_vert_grad: Vec<f32>,
}

impl FrameProfile {
    #[cfg(test)]
    pub(super) fn from_image(image: RgbaImage, scale: f32) -> Self {
        let (w, h) = image.dimensions();
        let grid = sample_grid(image.as_raw(), w as usize, h as usize);
        Self::from_image_with_grid(&image, scale, grid)
    }

    pub fn from_image_with_grid(image: &RgbaImage, scale: f32, grid: [u32; 64]) -> Self {
        let (width, height) = image.dimensions();
        let w = width as usize;
        let h = height as usize;
        let raw = image.as_raw();

        let interior = interior_columns(w, scale);
        let interior_w = interior.end - interior.start;

        let fine_step = (interior_w / FINE_MAX_WIDTH).max(1);
        let fine_w = interior_w.div_ceil(fine_step).max(1);
        let mut fine_luma = vec![0u8; fine_w * h];
        let mut row_grad = vec![0.0_f32; h];
        let mut row_vert_grad = vec![0.0_f32; h];
        let mut row_edge_columns = vec![0u32; h];
        if w == 0 || h == 0 || interior_w == 0 {
            return Self {
                width,
                height,
                grid,
                fine_origin_x: interior.start,
                fine_step,
                fine_w,
                fine_luma,
                row_grad,
                row_vert_grad,
                row_edge_columns,
                coarse_w: 0,
                coarse_h: 0,
                coarse_luma: Vec::new(),
                coarse_vert_grad: Vec::new(),
            };
        }

        let extract_band = |y_start: usize,
                            luma_band: &mut [u8],
                            grad_band: &mut [f32],
                            edge_band: &mut [u32]| {
            let rows = grad_band.len();
            let src_step = fine_step * 4;
            let first_px_off = interior.start * 4;
            for dy in 0..rows {
                let y = y_start + dy;
                let row_off = y * w * 4 + first_px_off;
                let dst_row = &mut luma_band[dy * fine_w..(dy + 1) * fine_w];
                let mut prev_l = 0i32;
                let mut grad_sum = 0u32;
                let mut edge_columns = 0u32;
                let mut p = row_off;
                for (ix, slot) in dst_row.iter_mut().enumerate() {
                    let l = luma(raw[p], raw[p + 1], raw[p + 2]);
                    *slot = l;
                    if ix > 0 {
                        let delta = (i32::from(l) - prev_l).unsigned_abs();
                        grad_sum += delta;
                        if delta >= 12 {
                            edge_columns += 1;
                        }
                    }
                    prev_l = i32::from(l);
                    p += src_step;
                }
                edge_band[dy] = edge_columns;
                if fine_w > 1 {
                    grad_band[dy] = grad_sum as f32 / (fine_w - 1) as f32;
                }
            }
        };

        #[cfg(all(feature = "parallel", not(target_family = "wasm")))]
        if h >= 256 {
            let threads = snapit_core::parallel::worker_count(h);
            let rows_per_band = h.div_ceil(threads).max(1);
            std::thread::scope(|scope| {
                for (band_idx, ((luma_band, grad_band), edge_band)) in fine_luma
                    .chunks_mut(rows_per_band * fine_w)
                    .zip(row_grad.chunks_mut(rows_per_band))
                    .zip(row_edge_columns.chunks_mut(rows_per_band))
                    .enumerate()
                {
                    let y_start = band_idx * rows_per_band;
                    scope.spawn(move || {
                        extract_band(y_start, luma_band, grad_band, edge_band);
                    });
                }
            });
        } else {
            extract_band(0, &mut fine_luma, &mut row_grad, &mut row_edge_columns);
        }
        #[cfg(not(all(feature = "parallel", not(target_family = "wasm"))))]
        {
            extract_band(0, &mut fine_luma, &mut row_grad, &mut row_edge_columns);
        }

        let inv_fine_w = 1.0_f32 / fine_w as f32;
        for y in 1..h {
            let prev = &fine_luma[(y - 1) * fine_w..y * fine_w];
            let curr = &fine_luma[y * fine_w..(y + 1) * fine_w];
            row_vert_grad[y] = slice_sad_u8(prev, curr) as f32 * inv_fine_w;
        }

        let coarse_w = fine_w.div_ceil(COARSE_STRIDE).max(1);
        let coarse_h = h.div_ceil(COARSE_STRIDE).max(1);
        let mut coarse_luma = vec![0u8; coarse_w * coarse_h];
        let mut coarse_vert_grad = vec![0.0_f32; coarse_h];
        for cy in 0..coarse_h {
            let y0 = cy * COARSE_STRIDE;
            let y1 = (y0 + COARSE_STRIDE).min(h);
            let mut vert_max = 0.0_f32;
            for y in y0..y1 {
                let vg = row_vert_grad[y].max(if y + 1 < h { row_vert_grad[y + 1] } else { 0.0 });
                vert_max = vert_max.max(row_grad[y].min(vg));
            }
            coarse_vert_grad[cy] = vert_max;
            let full_y = y1 - y0 == COARSE_STRIDE;
            for cx in 0..coarse_w {
                let x0 = cx * COARSE_STRIDE;
                let x1 = (x0 + COARSE_STRIDE).min(fine_w);
                if full_y && x1 - x0 == 4 {
                    let mut sum = 0u32;
                    for y in y0..y1 {
                        let r = y * fine_w + x0;
                        sum += u32::from(fine_luma[r])
                            + u32::from(fine_luma[r + 1])
                            + u32::from(fine_luma[r + 2])
                            + u32::from(fine_luma[r + 3]);
                    }
                    coarse_luma[cy * coarse_w + cx] = (sum >> 4) as u8;
                } else {
                    let mut sum = 0u32;
                    let mut count = 0u32;
                    for y in y0..y1 {
                        let row = &fine_luma[y * fine_w..];
                        for &v in &row[x0..x1] {
                            sum += u32::from(v);
                            count += 1;
                        }
                    }
                    coarse_luma[cy * coarse_w + cx] = (sum / count.max(1)) as u8;
                }
            }
        }

        Self {
            width,
            height,
            grid,
            fine_origin_x: interior.start,
            fine_step,
            fine_w,
            fine_luma,
            row_grad,
            row_vert_grad,
            row_edge_columns,
            coarse_w,
            coarse_h,
            coarse_luma,
            coarse_vert_grad,
        }
    }

    pub(super) fn fine_x_range(&self, fixed_left: u32, fixed_right: u32) -> std::ops::Range<usize> {
        if fixed_left == 0 && fixed_right == 0 {
            return 0..self.fine_w;
        }
        let step = self.fine_step.max(1);
        let start_px = (fixed_left as usize).max(self.fine_origin_x);
        let max_px = self.fine_origin_x + self.fine_w * step;
        let end_px = (self.width as usize)
            .saturating_sub(fixed_right as usize)
            .min(max_px);
        let fx0 = start_px.saturating_sub(self.fine_origin_x).div_ceil(step);
        let fx1 = end_px.saturating_sub(self.fine_origin_x) / step;
        let fx0 = fx0.min(self.fine_w);
        let fx1 = fx1.clamp(fx0, self.fine_w);
        if fx1 - fx0 >= 16 {
            fx0..fx1
        } else {
            0..self.fine_w
        }
    }

    pub(super) fn coarse_x_range(&self, fine_x: &std::ops::Range<usize>) -> std::ops::Range<usize> {
        let cx0 = (fine_x.start / COARSE_STRIDE).min(self.coarse_w);
        let cx1 = fine_x.end.div_ceil(COARSE_STRIDE).clamp(cx0, self.coarse_w);
        if cx1 - cx0 >= 4 {
            cx0..cx1
        } else {
            0..self.coarse_w
        }
    }

    pub(super) fn row_vert_grad_in(&self, y: usize, fine_x: &std::ops::Range<usize>) -> f32 {
        if y == 0 || y >= self.height as usize || fine_x.is_empty() {
            return 0.0;
        }
        if fine_x.start == 0 && fine_x.end == self.fine_w {
            return self.row_vert_grad[y];
        }
        let span = fine_x.len();
        let prev_row =
            &self.fine_luma[(y - 1) * self.fine_w + fine_x.start..(y - 1) * self.fine_w + fine_x.end];
        let curr_row = &self.fine_luma[y * self.fine_w + fine_x.start..y * self.fine_w + fine_x.end];
        slice_sad_u8(prev_row, curr_row) as f32 / span as f32
    }

    #[allow(dead_code)]
    pub(super) fn matches_grid(&self, other: &Self) -> bool {
        self.grid == other.grid
    }

    pub(super) fn has_broad_texture(&self, y: usize) -> bool {
        self.row_grad[y] >= 1.0 && self.row_edge_columns[y] * 12 >= self.fine_w as u32
    }

    pub(super) fn has_sticky_row_texture(&self, y: usize, fine_x: &std::ops::Range<usize>) -> bool {
        let has_horiz = if fine_x.start == 0 && fine_x.end == self.fine_w {
            self.has_broad_texture(y)
        } else {
            let span = fine_x.len();
            if span <= 1 {
                false
            } else {
                let row = &self.fine_luma[y * self.fine_w + fine_x.start..y * self.fine_w + fine_x.end];
                let mut grad_sum = 0u32;
                let mut edge_cols = 0u32;
                for pair in row.windows(2) {
                    let delta = u32::from(pair[1].abs_diff(pair[0]));
                    grad_sum += delta;
                    if delta >= 12 {
                        edge_cols += 1;
                    }
                }
                (grad_sum as f32 / (span - 1) as f32) >= 1.0 && edge_cols * 12 >= span as u32
            }
        };
        if !has_horiz {
            return false;
        }
        self.row_vert_grad_in(y, fine_x) >= 1.0
            || (y + 1 < self.height as usize && self.row_vert_grad_in(y + 1, fine_x) >= 1.0)
    }

    /// Reject pure vertical stripes (e.g. git-graph branch rails) whose columns
    /// have high horizontal contrast but zero vertical variation across rows.
    pub(super) fn band_has_vertical_texture_in(
        &self,
        y0: usize,
        y1: usize,
        fine_x: &std::ops::Range<usize>,
    ) -> bool {
        let start = y0.max(1);
        let end = y1.min(self.height as usize);
        if end <= start {
            return false;
        }
        let span = end - start;
        let textured = (start..end)
            .filter(|&y| self.row_vert_grad_in(y, fine_x) >= 1.5)
            .count();
        if span < 12 {
            textured >= 2
        } else {
            textured >= 3 && textured * 4 >= span
        }
    }

    pub(super) fn row_bytes(&self) -> usize {
        self.width as usize * 4
    }
}

pub(super) fn raw_rows(image: &RgbaImage, y0: u32, y1: u32) -> &[u8] {
    let stride = image.width() as usize * 4;
    let start = y0 as usize * stride;
    let end = (y1 as usize * stride).min(image.as_raw().len());
    &image.as_raw()[start..end]
}

pub(super) fn interior_columns(width: usize, scale: f32) -> std::ops::Range<usize> {
    let margin_l = ((4.0 * scale).round() as usize).min(width / 16);
    let margin_r = ((20.0 * scale).round() as usize).min(width / 6);
    let start = margin_l;
    let end = width.saturating_sub(margin_r).max(start + 1).min(width);
    start..end
}

fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((u16::from(r) * 77 + u16::from(g) * 150 + u16::from(b) * 29) >> 8) as u8
}

/// Sum of absolute differences (`sum(|a[i] - b[i]|)`) with NEON/SSE2 SIMD fast paths.
pub(crate) fn slice_sad_u8(a: &[u8], b: &[u8]) -> u32 {
    let len = a.len().min(b.len());
    #[cfg_attr(not(any(target_arch = "aarch64", target_arch = "x86_64")), allow(unused_mut))]
    let mut offset = 0usize;
    let mut sum = 0u32;

    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::{vabdq_u8, vaddvq_u32, vdupq_n_u32, vld1q_u8, vpadalq_u16, vpaddlq_u8};
        let simd_len = len & !15;
        // SAFETY: `aarch64` guarantees NEON; `offset + 16 <= simd_len <= len`.
        unsafe {
            let mut acc = vdupq_n_u32(0);
            let ap = a.as_ptr();
            let bp = b.as_ptr();
            while offset < simd_len {
                let va = vld1q_u8(ap.add(offset));
                let vb = vld1q_u8(bp.add(offset));
                let diff = vabdq_u8(va, vb);
                acc = vpadalq_u16(acc, vpaddlq_u8(diff));
                offset += 16;
            }
            sum += vaddvq_u32(acc);
        }
    }

    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{__m128i, _mm_add_epi64, _mm_cvtsi128_si64, _mm_loadu_si128, _mm_sad_epu8, _mm_setzero_si128, _mm_srli_si128};
        let simd_len = len & !15;
        // SAFETY: `x86_64` guarantees SSE2; `offset + 16 <= simd_len <= len`.
        unsafe {
            let mut acc = _mm_setzero_si128();
            let ap = a.as_ptr();
            let bp = b.as_ptr();
            while offset < simd_len {
                let va = _mm_loadu_si128(ap.add(offset).cast::<__m128i>());
                let vb = _mm_loadu_si128(bp.add(offset).cast::<__m128i>());
                acc = _mm_add_epi64(acc, _mm_sad_epu8(va, vb));
                offset += 16;
            }
            let lo = _mm_cvtsi128_si64(acc) as u64;
            let hi = _mm_cvtsi128_si64(_mm_srli_si128::<8>(acc)) as u64;
            sum += (lo + hi) as u32;
        }
    }

    for (&x, &y) in a[offset..len].iter().zip(&b[offset..len]) {
        sum += u32::from(x.abs_diff(y));
    }
    sum
}

pub fn sample_grid(raw: &[u8], w: usize, h: usize) -> [u32; 64] {
    let mut grid = [0u32; 64];
    if w == 0 || h == 0 {
        return grid;
    }
    for gy in 0..8 {
        let y = ((gy * 2 + 1) * h / 16).min(h - 1);
        for gx in 0..8 {
            let x = ((gx * 2 + 1) * w / 16).min(w - 1);
            let p = (y * w + x) * 4;
            grid[gy * 8 + gx] =
                (u32::from(raw[p]) << 16) | (u32::from(raw[p + 1]) << 8) | u32::from(raw[p + 2]);
        }
    }
    grid
}


pub(super) struct BandWeights {
    pub(super) fine_x: std::ops::Range<usize>,
    pub(super) row_grad: Vec<f32>,
    pub(super) row_match_weight: Vec<f32>,
    pub(super) coarse_weight: Vec<f32>,
}

impl BandWeights {
    pub(super) fn new(profile: &FrameProfile, fine_x: &std::ops::Range<usize>) -> Self {
        let h = profile.height as usize;
        if fine_x.start == 0 && fine_x.end == profile.fine_w {
            let row_match_weight: Vec<f32> = (0..h)
                .map(|y| {
                    let vg = profile.row_vert_grad[y].max(if y + 1 < h {
                        profile.row_vert_grad[y + 1]
                    } else {
                        0.0
                    });
                    profile.row_grad[y].min(vg)
                })
                .collect();
            return Self {
                fine_x: fine_x.clone(),
                row_grad: profile.row_grad.clone(),
                row_match_weight,
                coarse_weight: profile.coarse_vert_grad.clone(),
            };
        }

        let fx0 = fine_x.start.min(profile.fine_w);
        let fx1 = fine_x.end.clamp(fx0, profile.fine_w);
        let span = fx1 - fx0;
        let mut row_grad = vec![0.0_f32; h];
        let mut row_vert_grad = vec![0.0_f32; h];
        if span > 0 {
            for y in 0..h {
                let row = &profile.fine_luma[y * profile.fine_w + fx0..y * profile.fine_w + fx1];
                if span > 1 {
                    let grad_sum: u32 = row.windows(2).map(|p| u32::from(p[1].abs_diff(p[0]))).sum();
                    row_grad[y] = grad_sum as f32 / (span - 1) as f32;
                }
                if y > 0 {
                    let prev_row =
                        &profile.fine_luma[(y - 1) * profile.fine_w + fx0..(y - 1) * profile.fine_w + fx1];
                    row_vert_grad[y] = slice_sad_u8(prev_row, row) as f32 / span as f32;
                }
            }
        }

        let row_match_weight: Vec<f32> = (0..h)
            .map(|y| {
                let vg = row_vert_grad[y].max(if y + 1 < h {
                    row_vert_grad[y + 1]
                } else {
                    0.0
                });
                row_grad[y].min(vg)
            })
            .collect();

        let mut coarse_weight = vec![0.0_f32; profile.coarse_h];
        for (cy, slot) in coarse_weight.iter_mut().enumerate() {
            let y0 = cy * COARSE_STRIDE;
            let y1 = (y0 + COARSE_STRIDE).min(h);
            let mut max_w = 0.0_f32;
            for &mw in &row_match_weight[y0..y1] {
                max_w = max_w.max(mw);
            }
            *slot = max_w;
        }

        Self {
            fine_x: fx0..fx1,
            row_grad,
            row_match_weight,
            coarse_weight,
        }
    }
}

