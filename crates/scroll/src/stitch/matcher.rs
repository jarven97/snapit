use super::ScrollWarning;
use super::profile::{BandWeights, COARSE_STRIDE, FrameProfile, slice_sad_u8};

const MAX_FINE_ROWS: usize = 64;
const MAX_COARSE_CANDIDATES: usize = 10;
const MAX_MATCH_MAD: f32 = 7.5;
const MIN_INLIER_RATIO: f32 = 0.88;
const INLIER_THRESHOLD: u8 = 12;

#[derive(Clone, Copy, Debug)]
struct FineScore {
    mad: f32,
    inlier: f32,
    textured_mad: f32,
    textured_inlier: f32,
    trimmed_mad: f32,
    trimmed_inlier: f32,
    trimmed_grad_share: f32,
    textured_rows: usize,
    vert_textured_rows: usize,
    worst_scrolling_band_mad: f32,
    worst_scrolling_band_inlier: f32,
}

impl FineScore {
    fn qualifies_trimmed(&self) -> bool {
        self.textured_rows >= 6
            && self.vert_textured_rows >= 2
            && self.trimmed_grad_share >= 0.60
            && self.trimmed_mad <= 4.5
            && self.trimmed_inlier >= 0.93
    }

    fn effective_mad(&self) -> f32 {
        if self.qualifies_trimmed() {
            self.mad.min(self.trimmed_mad + 0.75)
        } else {
            self.mad
        }
    }

    fn standard_ok(&self) -> bool {
        self.vert_textured_rows >= 2
            && self.mad <= MAX_MATCH_MAD
            && self.inlier >= MIN_INLIER_RATIO
            && self.textured_mad <= 15.0
            && self.textured_inlier >= 0.78
            && self.worst_scrolling_band_mad <= 18.0
            && self.worst_scrolling_band_inlier >= 0.72
    }
}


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

fn coarse_band_scores(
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

fn coarse_band_scores_two_step(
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

fn coarse_minima(scores: &[(i32, f32)], limit: usize) -> Vec<(i32, f32)> {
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

fn select_coarse_candidates(scores: &[(i32, f32)], c_normal_max: i32) -> Vec<(i32, f32)> {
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

struct FineSearch<'a> {
    prev: &'a FrameProfile,
    curr: &'a FrameProfile,
    active_top: i32,
    active_bottom: i32,
    max_shift: i32,
    weights: &'a BandWeights,
    cache: Vec<(i32, Option<FineScore>)>,
}

impl<'a> FineSearch<'a> {
    fn new(
        prev: &'a FrameProfile,
        curr: &'a FrameProfile,
        active_top: i32,
        active_bottom: i32,
        max_shift: i32,
        weights: &'a BandWeights,
    ) -> Self {
        Self {
            prev,
            curr,
            active_top,
            active_bottom,
            max_shift,
            weights,
            cache: Vec::with_capacity(64),
        }
    }

    fn score_at(&mut self, dy: i32) -> Option<FineScore> {
        if let Some(&(_, cached)) = self.cache.iter().find(|&&(d, _)| d == dy) {
            return cached;
        }
        let score = score_fine_shift(
            self.prev,
            self.curr,
            self.active_top,
            self.active_bottom,
            dy,
            self.weights,
        );
        self.cache.push((dy, score));
        score
    }

    fn refine_one(&mut self, c_dy: i32) -> Option<(i32, FineScore)> {
        let center = c_dy * COARSE_STRIDE as i32;
        let lo = (center - COARSE_STRIDE as i32).max(-self.max_shift);
        let hi = (center + COARSE_STRIDE as i32).min(self.max_shift);
        let mut best_local: Option<(i32, FineScore)> = None;
        for dy in lo..=hi {
            if let Some(score) = self.score_at(dy)
                && best_local.is_none_or(|(_, b)| score.effective_mad() < b.effective_mad())
            {
                best_local = Some((dy, score));
            }
        }
        best_local
    }

    fn refine_all(&mut self, candidates: &[(i32, f32)]) -> Vec<(i32, FineScore)> {
        let mut fine_results = Vec::with_capacity(candidates.len());
        for &(c_dy, _) in candidates {
            if let Some(best) = self.refine_one(c_dy) {
                fine_results.push(best);
            }
        }
        fine_results
    }
}

fn narrow_strict_ok(score: FineScore) -> bool {
    score.mad <= 3.5
        && score.inlier >= 0.94
        && score.textured_rows >= 8
        && score.vert_textured_rows >= 4
        && score.textured_mad <= 5.0
        && score.textured_inlier >= 0.92
        && score.worst_scrolling_band_mad <= 6.5
        && score.worst_scrolling_band_inlier >= 0.88
}

/// Estimate vertical displacement `dy` of `curr` relative to `prev` within
/// `[active_top .. active_bottom]` and horizontally across `fine_x`.
///
/// Convention: `dy > 0` means the user scrolled **down** (content moved up on
/// screen, so `curr` sits `dy` pixels below `prev` on the stitched canvas).
pub(super) fn estimate_shift(
    prev: &FrameProfile,
    curr: &FrameProfile,
    active_top: u32,
    active_bottom: u32,
    fine_x: &std::ops::Range<usize>,
    last_dy: Option<i32>,
    prev_weights: &BandWeights,
) -> Result<i32, ScrollWarning> {
    let active_h = active_bottom.saturating_sub(active_top) as i32;
    if active_h < 32 || fine_x.len() < 8 {
        return Err(ScrollWarning::LowTexture);
    }

    // Check whether the active band actually has enough vertical texture to match.
    let textured_rows = (active_top as usize..active_bottom as usize)
        .filter(|&y| curr.row_vert_grad_in(y, fine_x) >= 1.0)
        .take(6)
        .count();
    if textured_rows < 6 {
        return Err(ScrollWarning::LowTexture);
    }

    let min_overlap = (active_h / 10).clamp(32, 120);
    let max_shift = (active_h * 90 / 100).min(active_h - min_overlap);
    if max_shift < 4 {
        return Err(ScrollWarning::LowTexture);
    }

    // Coarse search on 4x downsampled luma over both signs: [-max_c ..= +max_c].
    let c_top = (active_top as usize / COARSE_STRIDE) as i32;
    let c_bot = (active_bottom as usize / COARSE_STRIDE).min(prev.coarse_h) as i32;
    let c_active_h = c_bot - c_top;
    if c_active_h < 6 {
        return Err(ScrollWarning::LowTexture);
    }
    let c_max = (max_shift / COARSE_STRIDE as i32).max(1);
    let mut fine_search = FineSearch::new(
        prev,
        curr,
        active_top as i32,
        active_bottom as i32,
        max_shift,
        prev_weights,
    );

    // Momentum-guided narrow-window fast path for steady scrolling.
    if let Some(pred) = last_dy
        && pred != 0
        && pred.abs() <= active_h * 80 / 100
    {
        let c_pred = (pred as f32 / COARSE_STRIDE as f32).round() as i32;
        let half_win = (c_pred.abs() / 3).clamp(16, 48);
        let win_lo = (c_pred - half_win).max(-c_max);
        let win_hi = (c_pred + half_win).min(c_max);
        let narrow_coarse = coarse_band_scores(
            prev,
            curr,
            c_top,
            c_bot,
            win_lo,
            win_hi,
            prev_weights,
        );
        let narrow_cands = coarse_minima(&narrow_coarse, 5);
        if let Some(&(cand0_c, cand0_coarse_score)) = narrow_cands.first() {
            let cand0_fine = fine_search.refine_one(cand0_c);
            let cand0_sharp = cand0_fine.is_some_and(|(best_dy, best_score)| {
                narrow_strict_ok(best_score)
                    && [-2, 2].into_iter().any(|delta| {
                        let probe = best_dy + delta;
                        (-max_shift..=max_shift).contains(&probe)
                            && fine_search
                                .score_at(probe)
                                .is_some_and(|s| s.mad >= best_score.mad + 1.5)
                    })
            });

            if cand0_sharp
                && let Some((best_dy, best_score)) = cand0_fine
            {
                let best_eff = best_score.effective_mad();
                let mut conflict = false;
                for &(other_c, other_coarse) in &narrow_cands[1..] {
                    // Any refined dy from `other_c` stays within `other_c * 4 ± 4`; if
                    // `|other_c * 4 - best_dy| <= 7`, it cannot reach `|dy - best_dy| >= 12`.
                    if (other_c * COARSE_STRIDE as i32 - best_dy).abs() <= 7
                        || other_coarse > cand0_coarse_score * 3.0 + 15.0
                    {
                        continue;
                    }
                    if let Some((other_dy, other_score)) = fine_search.refine_one(other_c)
                        && (other_dy - best_dy).abs() >= 12
                        && (other_score.effective_mad() <= best_eff + 2.0
                            || other_score.textured_mad <= best_score.textured_mad + 3.0)
                    {
                        conflict = true;
                        break;
                    }
                }
                if !conflict {
                    return Ok(best_dy);
                }
            } else {
                let mut narrow_fine = Vec::with_capacity(narrow_cands.len());
                if let Some(first) = cand0_fine {
                    narrow_fine.push(first);
                }
                for &(c_dy, _) in &narrow_cands[1..] {
                    if let Some(res) = fine_search.refine_one(c_dy) {
                        narrow_fine.push(res);
                    }
                }
                narrow_fine.sort_by(|a, b| a.1.effective_mad().total_cmp(&b.1.effective_mad()));
                if let Some(&(best_dy, best_score)) = narrow_fine.first()
                    && narrow_strict_ok(best_score)
                {
                    let best_eff = best_score.effective_mad();
                    let unique_in_window = !narrow_fine.iter().any(|&(dy, s)| {
                        (dy - best_dy).abs() >= 12
                            && (s.effective_mad() <= best_eff + 2.0
                                || s.textured_mad <= best_score.textured_mad + 3.0)
                    });
                    let sharp_peak = [-2, 2].into_iter().any(|delta| {
                        let probe = best_dy + delta;
                        (-max_shift..=max_shift).contains(&probe)
                            && fine_search
                                .score_at(probe)
                                .is_some_and(|s| s.mad >= best_score.mad + 1.5)
                    });
                    if unique_in_window && sharp_peak {
                        return Ok(best_dy);
                    }
                }
            }
        }
    }

    let (coarse_scores, median_coarse_score) = if c_max >= 32 {
        coarse_band_scores_two_step(prev, curr, c_top, c_bot, -c_max, c_max, prev_weights)
    } else {
        let scores = coarse_band_scores(prev, curr, c_top, c_bot, -c_max, c_max, prev_weights);
        if scores.is_empty() {
            return Err(ScrollWarning::TooFast);
        }
        let mut raw_coarse: Vec<f32> = scores.iter().map(|&(_, s)| s).collect();
        let mid = raw_coarse.len() / 2;
        let (_, median_ref, _) = raw_coarse.select_nth_unstable_by(mid, f32::total_cmp);
        let median = *median_ref;
        (scores, median)
    };
    if coarse_scores.is_empty() {
        return Err(ScrollWarning::TooFast);
    }

    let normal_limit = active_h * 80 / 100;
    let c_normal_max = normal_limit / COARSE_STRIDE as i32;
    let candidates = select_coarse_candidates(&coarse_scores, c_normal_max);
    let mut fine_results = fine_search.refine_all(&candidates);

    if fine_results.is_empty() {
        return Err(ScrollWarning::TooFast);
    }

    fine_results.sort_by(|a, b| a.1.effective_mad().total_cmp(&b.1.effective_mad()));

    let normal_ok = |s: &FineScore| {
        let standard_ok = s.standard_ok();
        let trimmed_ok = s.qualifies_trimmed();
        let sharp_aa_ok = s.textured_rows >= 6
            && s.vert_textured_rows >= 2
            && s.mad <= 10.5
            && s.inlier >= 0.84
            && s.textured_mad <= 18.0
            && s.textured_inlier >= 0.75
            && s.worst_scrolling_band_mad <= 22.0
            && s.worst_scrolling_band_inlier >= 0.68
            && median_coarse_score >= 12.0
            && median_coarse_score >= s.mad * 2.5;
        standard_ok || trimmed_ok || sharp_aa_ok
    };

    // Prefer an accepted normal-range match (large overlap) before considering
    // tiny-overlap extreme shifts (> 80% of viewport), so a localized hover change
    // or transient partial glitch never causes an extreme jump or false TooFast.
    if let Some(&(best_dy, best_score)) = fine_results
        .iter()
        .find(|&&(dy, ref s)| dy.abs() <= normal_limit && normal_ok(s))
    {
        let best_eff = best_score.effective_mad();
        let near_ties: Vec<(i32, FineScore)> = fine_results
            .iter()
            .copied()
            .filter(|(dy, score)| {
                dy.abs() <= normal_limit
                    && (*dy == best_dy
                        || ((score.standard_ok() || score.qualifies_trimmed())
                            && score.effective_mad() <= best_eff + 1.5
                            && score.textured_mad <= best_score.textured_mad + 2.0
                            && score.worst_scrolling_band_mad
                                <= best_score.worst_scrolling_band_mad + 3.0))
            })
            .collect();

        if near_ties.len() > 1
            && near_ties.iter().any(|(dy, _)| (dy - best_dy).abs() >= 12)
            && let Some(prev_dy) = last_dy
            && let Some(chosen) = near_ties.iter().copied().min_by(|(dy_a, s_a), (dy_b, s_b)| {
                let cost_a = s_a.effective_mad() + ((*dy_a - prev_dy).abs() as f32) * 0.004;
                let cost_b = s_b.effective_mad() + ((*dy_b - prev_dy).abs() as f32) * 0.004;
                cost_a.total_cmp(&cost_b)
            })
        {
            return Ok(chosen.0);
        }

        return Ok(best_dy);
    }

    let (best_dy, best_score) = fine_results[0];
    let best_eff = best_score.effective_mad();
    let accepted = if best_dy.abs() > normal_limit {
        let strong_match = (best_score.mad <= 5.0
            && best_score.inlier >= 0.92
            && best_score.textured_mad <= 6.0
            && best_score.worst_scrolling_band_mad <= 12.0
            && best_score.worst_scrolling_band_inlier >= 0.80)
            || (best_score.trimmed_grad_share >= 0.65
                && best_score.trimmed_mad <= 3.5
                && best_score.trimmed_inlier >= 0.95);
        let unique = !fine_results.iter().any(|&(dy, s)| {
            (dy - best_dy).abs() >= 12
                && (s.standard_ok() || s.qualifies_trimmed())
                && s.effective_mad() < best_eff + 3.0
        });
        best_score.textured_rows >= 6
            && best_score.vert_textured_rows >= 2
            && strong_match
            && unique
    } else {
        false
    };

    if !accepted {
        log::debug!(
            "scroll estimate rejected: best_dy={best_dy} mad={:.2} inlier={:.3} trimmed_mad={:.2} trimmed_inlier={:.3} trimmed_grad_share={:.2} textured_rows={} median_coarse={:.2} max_shift={max_shift} active_h={active_h}",
            best_score.mad,
            best_score.inlier,
            best_score.trimmed_mad,
            best_score.trimmed_inlier,
            best_score.trimmed_grad_share,
            best_score.textured_rows,
            median_coarse_score
        );
        return Err(ScrollWarning::TooFast);
    }

    Ok(best_dy)
}

fn score_fine_shift(
    prev: &FrameProfile,
    curr: &FrameProfile,
    active_top: i32,
    active_bottom: i32,
    dy: i32,
    weights: &BandWeights,
) -> Option<FineScore> {
    let ov_start = active_top.max(active_top + dy);
    let ov_end = active_bottom.min(active_bottom + dy);
    let ov_len = ov_end - ov_start;
    let fx0 = weights.fine_x.start;
    let fx1 = weights.fine_x.end;
    let span_w = fx1.saturating_sub(fx0);
    if ov_len < 16 || span_w < 8 {
        return None;
    }

    // Collect up to MAX_FINE_ROWS stratified rows across the overlap, keeping
    // the highest-gradient row within each bucket so text/edges drive alignment.
    let buckets = MAX_FINE_ROWS.min(ov_len as usize);
    let mut weighted_err = 0.0_f32;
    let mut weight_sum = 0.0_f32;
    let mut inliers = 0usize;
    let mut samples = 0usize;
    let mut textured_rows = 0usize;
    let mut vert_textured_rows = 0usize;

    let use_bands = span_w >= 64;
    let mut band_weighted_err = [0.0_f32; 8];
    let mut band_weight_sum = [0.0_f32; 8];
    let mut band_inliers = [0usize; 8];
    let mut band_samples = [0usize; 8];
    let mut band_grad = [0u64; 8];
    let mut band_edge_total = [0usize; 8];
    let mut band_edge_static = [0usize; 8];
    let mut band_same_inliers = [0usize; 8];

    for b in 0..buckets {
        let r0 = ov_start + (b as i32 * ov_len) / buckets as i32;
        let r1 = (ov_start + ((b + 1) as i32 * ov_len) / buckets as i32).max(r0 + 1);
        let mut pick_y = r0;
        let mut best_w = -1.0_f32;
        let mut best_hg = -1.0_f32;
        for y in r0..r1 {
            let mw = weights.row_match_weight[y as usize];
            let hg = weights.row_grad[y as usize];
            if mw > best_w || (mw == best_w && hg > best_hg) {
                best_w = mw;
                best_hg = hg;
                pick_y = y;
            }
        }
        let py = pick_y as usize;
        let cy = (pick_y - dy) as usize;
        let row_mw = weights.row_match_weight[py];
        let row_hg = weights.row_grad[py];
        if row_hg >= 1.5 {
            textured_rows += 1;
        }
        if row_mw >= 1.0 {
            vert_textured_rows += 1;
        }
        let p_row = &prev.fine_luma[py * prev.fine_w..(py + 1) * prev.fine_w];
        let prev_y = py.saturating_sub(1);
        let p_above = &prev.fine_luma[prev_y * prev.fine_w..(prev_y + 1) * prev.fine_w];
        let next_y = (py + 1).min(prev.height as usize - 1);
        let p_below = &prev.fine_luma[next_y * prev.fine_w..(next_y + 1) * prev.fine_w];
        let c_row = &curr.fine_luma[cy * curr.fine_w..(cy + 1) * curr.fine_w];
        let c_same_row = &curr.fine_luma[py * curr.fine_w..(py + 1) * curr.fine_w];
        let w = row_mw.max(row_hg * 0.25).max(0.5);

        if use_bands {
            let mut row_err = 0u32;
            for band in 0..8 {
                let bx0 = fx0 + band * span_w / 8;
                let bx1 = fx0 + (band + 1) * span_w / 8;
                let band_len = bx1 - bx0;
                let mut b_err = 0u32;
                let mut b_inl = 0usize;
                let mut b_grad = 0u64;
                for x in bx0..bx1 {
                    let pa = p_row[x];
                    let d = pa.abs_diff(c_row[x]);
                    b_err += u32::from(d);
                    if d <= INLIER_THRESHOLD {
                        b_inl += 1;
                    }
                    let same_static = pa.abs_diff(c_same_row[x]) <= INLIER_THRESHOLD;
                    if same_static {
                        band_same_inliers[band] += 1;
                    }
                    let v_edge = pa.abs_diff(p_above[x]).max(pa.abs_diff(p_below[x]));
                    b_grad += u64::from(v_edge);
                    if v_edge >= 12 || (x > fx0 && pa.abs_diff(p_row[x - 1]) >= 12) {
                        band_edge_total[band] += 1;
                        if same_static {
                            band_edge_static[band] += 1;
                        }
                    }
                }
                row_err += b_err;
                inliers += b_inl;
                samples += band_len;
                band_weighted_err[band] += (b_err as f32 / band_len as f32) * w;
                band_weight_sum[band] += w;
                band_inliers[band] += b_inl;
                band_samples[band] += band_len;
                band_grad[band] += b_grad;
            }
            weighted_err += (row_err as f32 / span_w as f32) * w;
            weight_sum += w;
        } else {
            let mut row_err = 0u32;
            for (&pa, &ca) in p_row[fx0..fx1].iter().zip(&c_row[fx0..fx1]) {
                let d = pa.abs_diff(ca);
                row_err += u32::from(d);
                if d <= INLIER_THRESHOLD {
                    inliers += 1;
                }
                samples += 1;
            }
            weighted_err += (row_err as f32 / span_w as f32) * w;
            weight_sum += w;
        }
    }

    if samples == 0 || weight_sum <= 0.0 {
        return None;
    }
    let mad = weighted_err / weight_sum;
    let inlier = inliers as f32 / samples as f32;
    let (
        textured_mad,
        textured_inlier,
        trimmed_mad,
        trimmed_inlier,
        trimmed_grad_share,
        worst_scrolling_band_mad,
        worst_scrolling_band_inlier,
    ) = if use_bands {
        let mut order: [usize; 8] = [0, 1, 2, 3, 4, 5, 6, 7];
        order.sort_by(|&a, &b| {
            let mad_a = band_weighted_err[a] / band_weight_sum[a].max(1.0);
            let mad_b = band_weighted_err[b] / band_weight_sum[b].max(1.0);
            mad_a.total_cmp(&mad_b)
        });
        let total_grad: u64 = band_grad.iter().sum();
        let min_band_grad = (total_grad / 24).max(1);
        let mut tex_err = 0.0_f32;
        let mut tex_w = 0.0_f32;
        let mut tex_inl = 0usize;
        let mut tex_samples = 0usize;
        if total_grad > 0 {
            for band in 0..8 {
                if band_grad[band] >= min_band_grad {
                    tex_err += band_weighted_err[band];
                    tex_w += band_weight_sum[band];
                    tex_inl += band_inliers[band];
                    tex_samples += band_samples[band];
                }
            }
        }
        let tx_mad = if tex_w > 0.0 { tex_err / tex_w } else { mad };
        let tx_inlier = if tex_samples > 0 {
            tex_inl as f32 / tex_samples as f32
        } else {
            inlier
        };

        let trimmable = |band: usize| {
            band_edge_total[band] > 0
                && band_samples[band] > 0
                && band_edge_static[band] * 100 >= band_edge_total[band] * 75
                && band_same_inliers[band] * 100 >= band_samples[band] * 85
        };
        let mut worst_scroll_mad = 0.0_f32;
        let mut worst_scroll_inlier = 1.0_f32;
        let mut any_scroll_band = false;
        if total_grad > 0 {
            for band in 0..8 {
                if band_grad[band] >= min_band_grad && !trimmable(band) && band_samples[band] > 0 {
                    let b_mad = band_weighted_err[band] / band_weight_sum[band].max(1.0);
                    let b_inl = band_inliers[band] as f32 / band_samples[band] as f32;
                    worst_scroll_mad = worst_scroll_mad.max(b_mad);
                    worst_scroll_inlier = worst_scroll_inlier.min(b_inl);
                    any_scroll_band = true;
                }
            }
        }
        let worst_scroll_mad = if any_scroll_band {
            worst_scroll_mad
        } else {
            mad
        };
        let worst_scroll_inlier = if any_scroll_band {
            worst_scroll_inlier
        } else {
            inlier
        };

        let mut kept_err = 0.0_f32;
        let mut kept_w = 0.0_f32;
        let mut kept_inl = 0usize;
        let mut kept_samples = 0usize;
        let mut kept_grad = 0u64;
        for (idx, &band) in order.iter().enumerate() {
            if idx >= 6 && trimmable(band) {
                continue;
            }
            kept_err += band_weighted_err[band];
            kept_w += band_weight_sum[band];
            kept_inl += band_inliers[band];
            kept_samples += band_samples[band];
            kept_grad += band_grad[band];
        }
        let t_mad = if kept_w > 0.0 { kept_err / kept_w } else { mad };
        let t_inlier = if kept_samples > 0 {
            kept_inl as f32 / kept_samples as f32
        } else {
            inlier
        };
        let t_grad = if total_grad > 0 {
            kept_grad as f32 / total_grad as f32
        } else {
            0.0
        };
        (
            tx_mad,
            tx_inlier,
            t_mad,
            t_inlier,
            t_grad,
            worst_scroll_mad,
            worst_scroll_inlier,
        )
    } else {
        (mad, inlier, mad, inlier, 0.0, mad, inlier)
    };

    Some(FineScore {
        mad,
        inlier,
        textured_mad,
        textured_inlier,
        trimmed_mad,
        trimmed_inlier,
        trimmed_grad_share,
        textured_rows,
        vert_textured_rows,
        worst_scrolling_band_mad,
        worst_scrolling_band_inlier,
    })
}

