use image::RgbaImage;

use super::profile::raw_rows;

pub(super) struct SidebarLayout {
    pub(super) width: u32,
    pub(super) top_h: u32,
    pub(super) bottom_h: u32,
    pub(super) top_rows: Vec<u8>,
    pub(super) fill_row: Vec<u8>,
    pub(super) bottom_rows: Vec<u8>,
}

#[derive(Default)]
pub(super) struct SidebarScratch {
    pub(super) col_diff_sum: Vec<u32>,
    pub(super) col_moved_rows: Vec<usize>,
    pub(super) col_init_diff_sum: Vec<u32>,
    pub(super) col_init_moved_rows: Vec<usize>,
    pub(super) col_vert_sum: Vec<u32>,
    pub(super) col_vert_edges: Vec<usize>,
    pub(super) col_horiz_edges: Vec<usize>,
    pub(super) prev_moving: Vec<bool>,
}

impl SidebarScratch {
    pub(super) fn reset(&mut self, len: usize) {
        self.col_diff_sum.resize(len, 0);
        self.col_diff_sum.fill(0);
        self.col_moved_rows.resize(len, 0);
        self.col_moved_rows.fill(0);
        self.col_init_diff_sum.resize(len, 0);
        self.col_init_diff_sum.fill(0);
        self.col_init_moved_rows.resize(len, 0);
        self.col_init_moved_rows.fill(0);
        self.col_vert_sum.resize(len, 0);
        self.col_vert_sum.fill(0);
        self.col_vert_edges.resize(len, 0);
        self.col_vert_edges.fill(0);
        self.col_horiz_edges.resize(len, 0);
        self.col_horiz_edges.fill(0);
        self.prev_moving.resize(len, false);
        self.prev_moving.fill(false);
    }
}

fn extract_sidebar_rows(
    frame: &RgbaImage,
    x_start: usize,
    x_end: usize,
    y_start: u32,
    y_end: u32,
) -> Vec<u8> {
    let span_bytes = x_end.saturating_sub(x_start) * 4;
    if span_bytes == 0 || y_end <= y_start {
        return Vec::new();
    }
    let mut out = Vec::with_capacity((y_end - y_start) as usize * span_bytes);
    let x_off = x_start * 4;
    for y in y_start..y_end {
        let row = raw_rows(frame, y, y + 1);
        out.extend_from_slice(&row[x_off..x_off + span_bytes]);
    }
    out
}

/// Analyze a fixed sidebar (`[x_start .. x_end]` over `active_top .. active_bottom`)
/// and split it into top-anchored rows, a middle background+divider fill row,
/// and bottom-anchored rows so bottom controls land at the bottom of long stitches.
pub(super) fn build_sidebar_layout(
    frame: &RgbaImage,
    x_start: usize,
    x_end: usize,
    active_top: u32,
    active_bottom: u32,
) -> SidebarLayout {
    let x_end = x_end.min(frame.width() as usize);
    let x_start = x_start.min(x_end);
    let span = x_end - x_start;
    let active_h = active_bottom.saturating_sub(active_top);
    if span == 0 || active_h == 0 {
        return SidebarLayout {
            width: span as u32,
            top_h: 0,
            bottom_h: 0,
            top_rows: Vec::new(),
            fill_row: Vec::new(),
            bottom_rows: Vec::new(),
        };
    }

    let step_y = (active_h / 64).max(1);
    let mut hist_count = vec![0u32; 4096];
    let mut hist_sum = vec![[0u64; 3]; 4096];
    let inner_start = if span > 6 { x_start + 3 } else { x_start };
    let inner_end = if span > 6 { x_end - 3 } else { x_end };
    let mut sampled_ys = Vec::with_capacity(64);

    let mut y = active_top;
    while y < active_bottom {
        sampled_ys.push(y);
        let row = raw_rows(frame, y, y + 1);
        for x in inner_start..inner_end {
            let p = x * 4;
            let r = row[p];
            let g = row[p + 1];
            let b = row[p + 2];
            let key = (usize::from(r >> 4) << 8) | (usize::from(g >> 4) << 4) | usize::from(b >> 4);
            hist_count[key] += 1;
            hist_sum[key][0] += u64::from(r);
            hist_sum[key][1] += u64::from(g);
            hist_sum[key][2] += u64::from(b);
        }
        y = y.saturating_add(step_y);
    }

    let mut best_key = 0usize;
    let mut best_count = 0u32;
    for (key, &count) in hist_count.iter().enumerate() {
        if count > best_count {
            best_count = count;
            best_key = key;
        }
    }
    let global_bg = if best_count > 0 {
        let sum = hist_sum[best_key];
        [
            (sum[0] / u64::from(best_count)) as u8,
            (sum[1] / u64::from(best_count)) as u8,
            (sum[2] / u64::from(best_count)) as u8,
            255,
        ]
    } else {
        let first = raw_rows(frame, active_top, active_top + 1);
        let p = x_start * 4;
        [first[p], first[p + 1], first[p + 2], 255]
    };

    // Per-column dominant background preserves multi-pane sidebars and dividers.
    let mut col_bg_row = Vec::with_capacity(span * 4);
    let mut col_counts = [0u16; 4096];
    let mut col_sums = [[0u32; 3]; 4096];
    let mut touched = Vec::with_capacity(64);
    let sample_count = sampled_ys.len().max(1);
    for x in x_start..x_end {
        let p = x * 4;
        touched.clear();
        for &sy in &sampled_ys {
            let row = raw_rows(frame, sy, sy + 1);
            let r = row[p];
            let g = row[p + 1];
            let b = row[p + 2];
            let key = (usize::from(r >> 4) << 8) | (usize::from(g >> 4) << 4) | usize::from(b >> 4);
            if col_counts[key] == 0 {
                touched.push(key);
            }
            col_counts[key] += 1;
            col_sums[key][0] += u32::from(r);
            col_sums[key][1] += u32::from(g);
            col_sums[key][2] += u32::from(b);
        }
        let mut c_best_key = 0usize;
        let mut c_best_count = 0u16;
        for &key in &touched {
            let count = col_counts[key];
            if count > c_best_count {
                c_best_count = count;
                c_best_key = key;
            }
        }
        let mut px = if usize::from(c_best_count) * 100 >= sample_count * 45 && c_best_count > 0 {
            let sum = col_sums[c_best_key];
            [
                (sum[0] / u32::from(c_best_count)) as u8,
                (sum[1] / u32::from(c_best_count)) as u8,
                (sum[2] / u32::from(c_best_count)) as u8,
                255,
            ]
        } else {
            global_bg
        };
        for &key in &touched {
            col_counts[key] = 0;
            col_sums[key] = [0; 3];
        }

        let near_edge = x - x_start < 3 || x_end - 1 - x < 3;
        if near_edge && let Some(&first_y) = sampled_ys.first() {
            let first_row = raw_rows(frame, first_y, first_y + 1);
            let ref_px = [
                first_row[p],
                first_row[p + 1],
                first_row[p + 2],
                first_row[p + 3],
            ];
            let uniform = sampled_ys.iter().all(|&sy| {
                let row = raw_rows(frame, sy, sy + 1);
                row[p].abs_diff(ref_px[0]) <= 6
                    && row[p + 1].abs_diff(ref_px[1]) <= 6
                    && row[p + 2].abs_diff(ref_px[2]) <= 6
            });
            if uniform {
                px = ref_px;
            }
        }
        col_bg_row.extend_from_slice(&px);
    }

    let inner_span = inner_end.saturating_sub(inner_start).max(1);
    let step_x = (inner_span / 128).max(1);
    let active_len = active_h as usize;
    let mut is_bg = Vec::with_capacity(active_len);
    for r in 0..active_len {
        let row = raw_rows(frame, active_top + r as u32, active_top + r as u32 + 1);
        let mut matched = 0usize;
        let mut total = 0usize;
        for x in (inner_start..inner_end).step_by(step_x) {
            let p = x * 4;
            let bg_p = (x - x_start) * 4;
            total += 1;
            if row[p].abs_diff(col_bg_row[bg_p]) <= 12
                && row[p + 1].abs_diff(col_bg_row[bg_p + 1]) <= 12
                && row[p + 2].abs_diff(col_bg_row[bg_p + 2]) <= 12
            {
                matched += 1;
            }
        }
        is_bg.push(total > 0 && matched * 100 >= total * 97);
    }

    let first_content = is_bg.iter().position(|&b| !b);
    let last_content = is_bg.iter().rposition(|&b| !b);
    let (top_h, bottom_h, fill_row) = match (first_content, last_content) {
        (None, _) | (_, None) => (0u32, 0u32, col_bg_row),
        (Some(fc), Some(lc)) => {
            let trail_len = active_len - 1 - lc;
            let mut runs = Vec::new();
            let mut run_start: Option<usize> = None;
            for (r, &bg) in is_bg.iter().enumerate().take(lc + 1).skip(fc) {
                if bg && run_start.is_none() {
                    run_start = Some(r);
                } else if !bg && let Some(rs) = run_start.take() {
                    runs.push((rs, r));
                }
            }

            let longest = runs.iter().copied().max_by_key(|(rs, re)| re - rs);
            let sig_gap = (active_len / 12).max(32);
            if let Some((bs, be)) = longest
                && be - bs >= sig_gap
                && active_len > be
            {
                let mid = active_top + ((bs + be) / 2) as u32;
                let fill = extract_sidebar_rows(frame, x_start, x_end, mid, mid + 1);
                (bs as u32, (active_len - be) as u32, fill)
            } else if trail_len >= (active_len / 16).max(24) {
                let mid = active_top + (lc + 1 + trail_len / 2) as u32;
                let fill = extract_sidebar_rows(frame, x_start, x_end, mid, mid + 1);
                ((lc + 1) as u32, 0u32, fill)
            } else {
                let target = active_len * 3 / 4;
                let pick_run = |lo: usize, hi: usize| {
                    runs.iter()
                        .copied()
                        .filter(|&(rs, re)| re > lo && rs < hi)
                        .max_by(|&(a_s, a_e), &(b_s, b_e)| {
                            (a_e - a_s).cmp(&(b_e - b_s)).then_with(|| {
                                let a_dist = ((a_s + a_e) / 2).abs_diff(target);
                                let b_dist = ((b_s + b_e) / 2).abs_diff(target);
                                b_dist.cmp(&a_dist)
                            })
                        })
                };
                if let Some((rs, re)) = pick_run(active_len * 55 / 100, active_len * 92 / 100)
                    .or_else(|| pick_run(active_len * 20 / 100, active_len * 95 / 100))
                {
                    let fill = if re - rs >= 2 {
                        let mid = active_top + ((rs + re) / 2) as u32;
                        extract_sidebar_rows(frame, x_start, x_end, mid, mid + 1)
                    } else {
                        col_bg_row
                    };
                    (rs as u32, (active_len - re) as u32, fill)
                } else {
                    let th = target.min(active_len) as u32;
                    (th, active_h - th, col_bg_row)
                }
            }
        }
    };

    let top_rows = extract_sidebar_rows(frame, x_start, x_end, active_top, active_top + top_h);
    let bottom_rows = extract_sidebar_rows(
        frame,
        x_start,
        x_end,
        active_bottom.saturating_sub(bottom_h),
        active_bottom,
    );
    SidebarLayout {
        width: span as u32,
        top_h,
        bottom_h,
        top_rows,
        fill_row,
        bottom_rows,
    }
}

pub(super) fn copy_sidebar_row_slice(
    layout: &SidebarLayout,
    active_idx: u32,
    total_active: u32,
    bytes: usize,
    dst: &mut [u8],
) {
    let row_bytes = layout.width as usize * 4;
    if bytes == 0 || row_bytes < bytes {
        return;
    }
    if active_idx < layout.top_h {
        let off = active_idx as usize * row_bytes;
        if off + bytes <= layout.top_rows.len() {
            dst[..bytes].copy_from_slice(&layout.top_rows[off..off + bytes]);
            return;
        }
    }
    let bot_start = total_active.saturating_sub(layout.bottom_h);
    if layout.bottom_h > 0 && active_idx >= bot_start {
        let off = (active_idx - bot_start) as usize * row_bytes;
        if off + bytes <= layout.bottom_rows.len() {
            dst[..bytes].copy_from_slice(&layout.bottom_rows[off..off + bytes]);
            return;
        }
    }
    if bytes <= layout.fill_row.len() {
        dst[..bytes].copy_from_slice(&layout.fill_row[..bytes]);
    }
}

pub(super) fn snap_sidebar_to_divider(
    image: &RgbaImage,
    search_top: u32,
    search_bottom: u32,
    x_lo: usize,
    x_hi: usize,
    from_right: bool,
) -> Option<usize> {
    const SAMPLE_ROWS: usize = 32;
    let w = image.width() as usize;
    let span = search_bottom.saturating_sub(search_top) as usize;
    if span <= 16 || w < 16 || x_lo < 3 || x_lo >= x_hi || x_hi + 3 >= w {
        return None;
    }

    let raw = image.as_raw();
    let stride = w * 4;
    let mut ys = [0u32; SAMPLE_ROWS];
    for (i, slot) in ys.iter_mut().enumerate() {
        *slot = search_top + (i as u32 * (span as u32 - 1)) / (SAMPLE_ROWS as u32 - 1);
    }

    let col_median = |x: usize, tol: u8| -> ([u8; 3], usize) {
        let mut rs = [0u8; SAMPLE_ROWS];
        let mut gs = [0u8; SAMPLE_ROWS];
        let mut bs = [0u8; SAMPLE_ROWS];
        for (i, &y) in ys.iter().enumerate() {
            let p = y as usize * stride + x * 4;
            rs[i] = raw[p];
            gs[i] = raw[p + 1];
            bs[i] = raw[p + 2];
        }
        rs.sort_unstable();
        gs.sort_unstable();
        bs.sort_unstable();
        let med = [rs[SAMPLE_ROWS / 2], gs[SAMPLE_ROWS / 2], bs[SAMPLE_ROWS / 2]];
        let mut uniform = 0usize;
        for &y in &ys {
            let p = y as usize * stride + x * 4;
            if raw[p].abs_diff(med[0]) <= tol
                && raw[p + 1].abs_diff(med[1]) <= tol
                && raw[p + 2].abs_diff(med[2]) <= tol
            {
                uniform += 1;
            }
        }
        (med, uniform)
    };

    let min_uniform = (SAMPLE_ROWS * 85).div_ceil(100);
    let max_rgb_diff = |a: [u8; 3], b: [u8; 3]| -> u8 {
        a[0].abs_diff(b[0])
            .max(a[1].abs_diff(b[1]))
            .max(a[2].abs_diff(b[2]))
    };
    let l1_rgb_diff = |a: [u8; 3], b: [u8; 3]| -> u16 {
        u16::from(a[0].abs_diff(b[0]))
            + u16::from(a[1].abs_diff(b[1]))
            + u16::from(a[2].abs_diff(b[2]))
    };

    let is_divider_line = |x: usize| -> Option<[u8; 3]> {
        let (med, uniform) = col_median(x, 6);
        if uniform < min_uniform {
            return None;
        }
        let mut contrasted = 0usize;
        for &y in &ys {
            let row = y as usize * stride;
            let pc = row + x * 4;
            let pl = row + (x - 3) * 4;
            let pr = row + (x + 3) * 4;
            let col_px = [raw[pc], raw[pc + 1], raw[pc + 2]];
            let left_px = [raw[pl], raw[pl + 1], raw[pl + 2]];
            let right_px = [raw[pr], raw[pr + 1], raw[pr + 2]];
            if max_rgb_diff(col_px, left_px) >= 8 && max_rgb_diff(col_px, right_px) >= 8 {
                contrasted += 1;
            }
        }
        (contrasted >= min_uniform).then_some(med)
    };

    // Pass 1: crisp 1-2 px full-height vertical divider line.
    let total = x_hi - x_lo + 1;
    for step in 0..total {
        let x = if from_right { x_hi - step } else { x_lo + step };
        if let Some(med) = is_divider_line(x) {
            if !from_right {
                let mut outer_end = x;
                for extra in 1..=2 {
                    let nx = x + extra;
                    if nx <= x_hi + 2 {
                        let (nmed, nuni) = col_median(nx, 6);
                        if nuni >= min_uniform && max_rgb_diff(nmed, med) <= 6 {
                            outer_end = nx;
                            continue;
                        }
                    }
                    break;
                }
                return Some(outer_end + 1);
            } else {
                let mut outer_start = x;
                for extra in 1..=2 {
                    let nx = x - extra;
                    if nx + 2 >= x_lo {
                        let (nmed, nuni) = col_median(nx, 6);
                        if nuni >= min_uniform && max_rgb_diff(nmed, med) <= 6 {
                            outer_start = nx;
                            continue;
                        }
                    }
                    break;
                }
                return Some(outer_start);
            }
        }
    }

    // Pass 2: borderless vertical background step between sidebar and main pane.
    for step in 0..total {
        let x = if from_right { x_hi - step } else { x_lo + step };
        let (med_l, uni_l) = col_median(x - 2, 5);
        let (med_r, uni_r) = col_median(x + 2, 5);
        if uni_l >= min_uniform && uni_r >= min_uniform && max_rgb_diff(med_l, med_r) >= 4 {
            let (inner_med, outer_med) = if from_right {
                (med_r, med_l)
            } else {
                (med_l, med_r)
            };
            for sub in 0..=4 {
                let bx = if from_right { x + 2 - sub } else { x - 2 + sub };
                let (bmed, _) = col_median(bx, 6);
                if l1_rgb_diff(bmed, outer_med) < l1_rgb_diff(bmed, inner_med) {
                    return Some(if from_right { bx + 1 } else { bx });
                }
            }
        }
    }

    None
}
