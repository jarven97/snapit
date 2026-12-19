//! Pure coordinate mapping, hit-testing, marquee selection, crop clamping,
//! and scan-sweep animation math for the interactive OCR window.

use std::collections::BTreeSet;

use snapit_ocr::{TextBlock, TextBounds};

/// Rectangle in viewport-local logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl ViewRect {
    pub fn from_points(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        let min_x = x0.min(x1);
        let min_y = y0.min(y1);
        Self {
            x: min_x,
            y: min_y,
            w: (x0 - x1).abs(),
            h: (y0 - y1).abs(),
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }

    pub fn intersects(self, other: Self) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && other.w > 0.0
            && other.h > 0.0
            && self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    pub fn clamp_to(self, bounds: Self) -> Self {
        let x0 = self.x.clamp(bounds.x, bounds.right());
        let y0 = self.y.clamp(bounds.y, bounds.bottom());
        let x1 = self.right().clamp(bounds.x, bounds.right());
        let y1 = self.bottom().clamp(bounds.y, bounds.bottom());
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.0),
            h: (y1 - y0).max(0.0),
        }
    }
}

/// Aspect-fit an `img_w × img_h` image inside a `vp_w × vp_h` viewport,
/// centered with small padding so borders stay readable.
pub fn fit_image_rect(img_w: u32, img_h: u32, vp_w: f32, vp_h: f32) -> ViewRect {
    if img_w == 0 || img_h == 0 || vp_w <= 0.0 || vp_h <= 0.0 {
        return ViewRect::default();
    }
    let pad = 12.0f32.min(vp_w * 0.08).min(vp_h * 0.08);
    let avail_w = (vp_w - pad * 2.0).max(1.0);
    let avail_h = (vp_h - pad * 2.0).max(1.0);
    let scale = (avail_w / img_w as f32).min(avail_h / img_h as f32);
    let w = img_w as f32 * scale;
    let h = img_h as f32 * scale;
    ViewRect {
        x: (vp_w - w) * 0.5,
        y: (vp_h - h) * 0.5,
        w,
        h,
    }
}

/// Map a [`TextBounds`] (in image pixels) to viewport-local coordinates.
pub fn block_to_viewport(
    bounds: TextBounds,
    img_w: u32,
    img_h: u32,
    fitted: ViewRect,
) -> ViewRect {
    if img_w == 0 || img_h == 0 || fitted.w <= 0.0 || fitted.h <= 0.0 {
        return ViewRect::default();
    }
    let sx = fitted.w / img_w as f32;
    let sy = fitted.h / img_h as f32;
    ViewRect {
        x: fitted.x + bounds.x * sx,
        y: fitted.y + bounds.y * sy,
        w: (bounds.width * sx).max(2.0),
        h: (bounds.height * sy).max(2.0),
    }
}

/// Convert a viewport-local crop rectangle into clamped image pixel coordinates
/// `(x, y, width, height)`. Returns `None` if the crop is too small (`< 4px`).
pub fn viewport_rect_to_crop(
    sel: ViewRect,
    img_w: u32,
    img_h: u32,
    fitted: ViewRect,
) -> Option<(u32, u32, u32, u32)> {
    if img_w == 0 || img_h == 0 || fitted.w <= 0.0 || fitted.h <= 0.0 {
        return None;
    }
    let clamped = sel.clamp_to(fitted);
    if clamped.w < 4.0 || clamped.h < 4.0 {
        return None;
    }
    let sx = img_w as f32 / fitted.w;
    let sy = img_h as f32 / fitted.h;
    let x0 = ((clamped.x - fitted.x) * sx).floor().clamp(0.0, img_w as f32) as u32;
    let y0 = ((clamped.y - fitted.y) * sy).floor().clamp(0.0, img_h as f32) as u32;
    let x1 = ((clamped.right() - fitted.x) * sx)
        .ceil()
        .clamp(0.0, img_w as f32) as u32;
    let y1 = ((clamped.bottom() - fitted.y) * sy)
        .ceil()
        .clamp(0.0, img_h as f32) as u32;
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    if w < 4 || h < 4 {
        return None;
    }
    Some((x0, y0, w, h))
}

/// Return the topmost block index containing `(px, py)` in viewport coordinates.
/// Prefers smaller area when boxes overlap.
pub fn hit_test_block(
    px: f32,
    py: f32,
    blocks: &[TextBlock],
    img_w: u32,
    img_h: u32,
    fitted: ViewRect,
) -> Option<usize> {
    blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, block)| {
            let rect = block_to_viewport(block.bounds, img_w, img_h, fitted);
            rect.contains(px, py).then_some((idx, rect.w * rect.h))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(idx, _)| idx)
}

/// Return indices of all blocks intersecting `marquee`, ordered in natural
/// reading order (top-to-bottom, then left-to-right for blocks on the same row).
pub fn intersecting_blocks(
    marquee: ViewRect,
    blocks: &[TextBlock],
    img_w: u32,
    img_h: u32,
    fitted: ViewRect,
) -> Vec<usize> {
    let mut hits: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block_to_viewport(block.bounds, img_w, img_h, fitted).intersects(marquee))
        .map(|(idx, _)| idx)
        .collect();
    sort_reading_order(&mut hits, blocks);
    hits
}

/// Sort block indices in natural reading order (top-to-bottom, left-to-right).
pub fn sort_reading_order(indices: &mut [usize], blocks: &[TextBlock]) {
    indices.sort_by(|&a, &b| {
        let ba = blocks[a].bounds;
        let bb = blocks[b].bounds;
        let line_tol = (ba.height.min(bb.height) * 0.5).max(4.0);
        let cy_a = ba.y + ba.height * 0.5;
        let cy_b = bb.y + bb.height * 0.5;
        if (cy_a - cy_b).abs() <= line_tol {
            ba.x.total_cmp(&bb.x)
        } else {
            cy_a.total_cmp(&cy_b)
        }
    });
}

/// Join selected blocks' text in reading order.
pub fn selected_blocks_text(blocks: &[TextBlock], selected: &BTreeSet<usize>) -> String {
    let mut indices: Vec<usize> = selected
        .iter()
        .copied()
        .filter(|&i| i < blocks.len())
        .collect();
    sort_reading_order(&mut indices, blocks);
    indices
        .into_iter()
        .map(|i| blocks[i].text.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Top-to-bottom scan-line normalized position in `[0.0, 1.0]` for an elapsed
/// animation duration. Repeats smoothly from top (`0.0`) to bottom (`1.0`).
pub fn scan_sweep_progress(elapsed_secs: f32) -> f32 {
    const PERIOD_SECS: f32 = 1.45;
    let phase = (elapsed_secs.max(0.0) % PERIOD_SECS) / PERIOD_SECS;
    // Gentle ease-in-out so the scan beam accelerates across the middle.
    phase * phase * (3.0 - 2.0 * phase)
}

fn char_weight(c: char) -> f32 {
    if is_wide_char(c) {
        2.0
    } else if matches!(
        c,
        ' ' | 'i'
            | 'l'
            | 'I'
            | '.'
            | ','
            | ':'
            | ';'
            | '!'
            | '|'
            | '\''
            | '`'
            | '('
            | ')'
            | '['
            | ']'
    ) {
        0.55
    } else {
        1.0
    }
}

fn is_wide_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
    )
}

fn char_offsets(text: &str) -> Vec<f32> {
    let mut offsets = Vec::with_capacity(text.chars().count() + 1);
    offsets.push(0.0);
    let mut total = 0.0_f32;
    for c in text.chars() {
        total += char_weight(c);
        offsets.push(total);
    }
    if total > 0.0 {
        for v in &mut offsets {
            *v /= total;
        }
    }
    offsets
}

pub(crate) fn x_to_char_ix(text: &str, rel_x: f32) -> usize {
    let offsets = char_offsets(text);
    let x = rel_x.clamp(0.0, 1.0);
    let mut best_ix = 0;
    let mut best_dist = f32::INFINITY;
    for (ix, &pos) in offsets.iter().enumerate() {
        let dist = (pos - x).abs();
        if dist < best_dist {
            best_dist = dist;
            best_ix = ix;
        }
    }
    best_ix
}

pub(crate) fn char_range_ratios(text: &str, start: usize, end: usize) -> (f32, f32) {
    let offsets = char_offsets(text);
    let max_ix = offsets.len().saturating_sub(1);
    (offsets[start.min(max_ix)], offsets[end.min(max_ix)])
}

pub(crate) fn slice_chars(text: &str, start: usize, end: usize) -> &str {
    if start >= end {
        return "";
    }
    let mut byte_start = text.len();
    let mut byte_end = text.len();
    for (ci, (bi, _)) in text.char_indices().enumerate() {
        if ci == start {
            byte_start = bi;
        }
        if ci == end {
            byte_end = bi;
            break;
        }
    }
    if byte_start >= text.len() || byte_start >= byte_end {
        ""
    } else {
        &text[byte_start..byte_end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_image_rect_preserves_aspect_ratio_and_centers() {
        let fitted = fit_image_rect(1000, 500, 624.0, 424.0);
        assert!((fitted.w / fitted.h - 2.0).abs() < 1e-3);
        assert!((fitted.x + fitted.w * 0.5 - 312.0).abs() < 1e-3);
        assert!((fitted.y + fitted.h * 0.5 - 212.0).abs() < 1e-3);
    }

    #[test]
    fn block_hit_test_and_marquee_order_respect_reading_order() {
        let blocks = vec![
            TextBlock::new("second", TextBounds::new(200.0, 20.0, 80.0, 24.0)),
            TextBlock::new("first", TextBounds::new(20.0, 22.0, 80.0, 24.0)),
            TextBlock::new("third", TextBounds::new(20.0, 100.0, 120.0, 24.0)),
        ];
        let fitted = ViewRect {
            x: 10.0,
            y: 10.0,
            w: 400.0,
            h: 200.0,
        };
        assert_eq!(hit_test_block(40.0, 40.0, &blocks, 400, 200, fitted), Some(1));
        assert_eq!(hit_test_block(5.0, 5.0, &blocks, 400, 200, fitted), None);

        let all = intersecting_blocks(fitted, &blocks, 400, 200, fitted);
        assert_eq!(all, vec![1, 0, 2]);

        let selected: BTreeSet<usize> = [0, 1, 2].into_iter().collect();
        assert_eq!(
            selected_blocks_text(&blocks, &selected),
            "first\nsecond\nthird"
        );
    }

    #[test]
    fn viewport_rect_to_crop_clamps_and_rejects_tiny_drags() {
        let fitted = ViewRect {
            x: 50.0,
            y: 50.0,
            w: 200.0,
            h: 100.0,
        };
        assert_eq!(
            viewport_rect_to_crop(
                ViewRect {
                    x: 50.0,
                    y: 50.0,
                    w: 2.0,
                    h: 2.0
                },
                400,
                200,
                fitted
            ),
            None
        );
        assert_eq!(
            viewport_rect_to_crop(
                ViewRect {
                    x: 100.0,
                    y: 75.0,
                    w: 100.0,
                    h: 50.0
                },
                400,
                200,
                fitted
            ),
            Some((100, 50, 200, 100))
        );
    }

    #[test]
    fn scan_sweep_progress_stays_within_unit_interval() {
        for ms in [0, 200, 725, 1449, 2100] {
            let p = scan_sweep_progress(ms as f32 / 1000.0);
            assert!((0.0..=1.0).contains(&p), "p={p}");
        }
    }
}
