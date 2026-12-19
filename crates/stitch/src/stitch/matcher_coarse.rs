//! Coarse-band shift scoring and local-minimum candidate selection.

use super::matcher::MAX_COARSE_CANDIDATES;
use super::profile::{BandWeights, FrameProfile, slice_sad_u8};

fn eval_coarse_shift(
    prev: &FrameProfile,
    curr: &FrameProfile,
    coarse_x: &std::ops::Range<usize>,
    c_top: i32,
    c_bot: i32,
    c_dy: i32,
    weights: &BandWeights,
) -> Option<(i32, f32)> {
    let coarse_span = coarse_x.len().max(1);
    let ov_start = c_top.max(c_top + c_dy);
    let ov_end = c_bot.min(c_bot + c_dy);
    let ov_len = ov_end - ov_start;
    if ov_len < 4 {
        return None;
    }
    let mut weighted_err = 0.0_f32;
    let mut weight_sum = 0.0_f32;
    let row_step = (ov_len / 64).max(1) as usize;
    for y in (ov_start..ov_end).step_by(row_step) {
        let py = y as usize;
        let cy = (y - c_dy) as usize;
        let w = weights.coarse_weight[py].max(0.25);
        let p_row =
            &prev.coarse_luma[py * prev.coarse_w + coarse_x.start..py * prev.coarse_w + coarse_x.end];
        let c_row =
            &curr.coarse_luma[cy * curr.coarse_w + coarse_x.start..cy * curr.coarse_w + coarse_x.end];
        let err = slice_sad_u8(p_row, c_row);
        weighted_err += (err as f32 / coarse_span as f32) * w;
        weight_sum += w;
    }
    (weight_sum > 0.0).then(|| (c_dy, weighted_err / weight_sum))
}

pub(super) fn coarse_band_scores(
    prev: &FrameProfile,
    curr: &FrameProfile,
    c_top: i32,
    c_bot: i32,
    c_lo: i32,
    c_hi: i32,
    weights: &BandWeights,
) -> Vec<(i32, f32)> {
    let coarse_x = prev.coarse_x_range(&weights.fine_x);
    let mut scores = Vec::with_capacity((c_hi - c_lo + 1).max(0) as usize);
    for c_dy in c_lo..=c_hi {
        if let Some(entry) = eval_coarse_shift(prev, curr, &coarse_x, c_top, c_bot, c_dy, weights) {
            scores.push(entry);
        }
    }
    scores
}

pub(super) fn coarse_band_scores_two_step(
    prev: &FrameProfile,
    curr: &FrameProfile,
    c_top: i32,
    c_bot: i32,
    c_lo: i32,
    c_hi: i32,
    weights: &BandWeights,
) -> (Vec<(i32, f32)>, f32) {
    let coarse_x = prev.coarse_x_range(&weights.fine_x);
    let mut scores = Vec::with_capacity(((c_hi - c_lo).max(0) as usize) / 2 + 2);
    let mut c_dy = c_lo;
    while c_dy <= c_hi {
        if let Some(entry) = eval_coarse_shift(prev, curr, &coarse_x, c_top, c_bot, c_dy, weights) {
            scores.push(entry);
        }
        c_dy += 2;
    }
    if (c_hi - c_lo) % 2 != 0
        && let Some(entry) = eval_coarse_shift(prev, curr, &coarse_x, c_top, c_bot, c_hi, weights)
    {
        scores.push(entry);
    }
    if scores.is_empty() {
        return (Vec::new(), 0.0);
    }

    let mut raw: Vec<f32> = scores.iter().map(|&(_, s)| s).collect();
    let mid = raw.len() / 2;
    let (_, median_ref, _) = raw.select_nth_unstable_by(mid, f32::total_cmp);
    let median_score = *median_ref;

    let mut ranked: Vec<(usize, f32)> = scores
        .iter()
        .enumerate()
        .map(|(i, &(_, s))| (i, s))
        .collect();
    ranked.sort_by(|a, b| a.1.total_cmp(&b.1));

    let mut neighbors = Vec::new();
    for (idx, _) in ranked.into_iter().take(32) {
        let base_dy = scores[idx].0;
        for delta in [-1, 1] {
            let n_dy = base_dy + delta;
            if (c_lo..=c_hi).contains(&n_dy) {
                neighbors.push(n_dy);
            }
        }
    }
    for i in 0..scores.len() {
        let (base_dy, s) = scores[i];
        let left_ok = i == 0 || s <= scores[i - 1].1;
        let right_ok = i + 1 == scores.len() || s <= scores[i + 1].1;
        if left_ok && right_ok {
            for delta in [-1, 1] {
                let n_dy = base_dy + delta;
                if (c_lo..=c_hi).contains(&n_dy) {
                    neighbors.push(n_dy);
                }
            }
        }
    }
    neighbors.sort_unstable();
    neighbors.dedup();

    let mut pass2 = Vec::new();
    for n_dy in neighbors {
        if scores.binary_search_by_key(&n_dy, |&(d, _)| d).is_err()
            && let Some(entry) =
                eval_coarse_shift(prev, curr, &coarse_x, c_top, c_bot, n_dy, weights)
        {
            pass2.push(entry);
        }
    }
    if !pass2.is_empty() {
        scores.extend(pass2);
        scores.sort_unstable_by_key(|&(d, _)| d);
    }
    (scores, median_score)
}

pub(super) fn coarse_minima(scores: &[(i32, f32)], limit: usize) -> Vec<(i32, f32)> {
    let mut candidates = Vec::new();
    for i in 0..scores.len() {
        let (dy, score) = scores[i];
        let left_ok = i == 0 || score <= scores[i - 1].1;
        let right_ok = i + 1 == scores.len() || score <= scores[i + 1].1;
        if left_ok && right_ok {
            candidates.push((dy, score));
        }
    }
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    candidates.truncate(limit);
    candidates
}

pub(super) fn select_coarse_candidates(scores: &[(i32, f32)], c_normal_max: i32) -> Vec<(i32, f32)> {
    let mut normal = Vec::new();
    let mut extreme = Vec::new();
    for i in 0..scores.len() {
        let (dy, score) = scores[i];
        let left_ok = i == 0 || score <= scores[i - 1].1;
        let right_ok = i + 1 == scores.len() || score <= scores[i + 1].1;
        if left_ok && right_ok {
            if dy.abs() <= c_normal_max {
                normal.push((dy, score));
            } else {
                extreme.push((dy, score));
            }
        }
    }
    normal.sort_by(|a, b| a.1.total_cmp(&b.1));
    normal.truncate(MAX_COARSE_CANDIDATES);
    extreme.sort_by(|a, b| a.1.total_cmp(&b.1));
    extreme.truncate(4);
    normal.extend(extreme);
    normal
}

