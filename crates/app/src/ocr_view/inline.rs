//! Reusable in-place OCR overlay state, native text-selection interaction, and
//! soft visual rendering shared by the capture selection overlay (`OverlayView`)
//! and the crop/edit window (`ImageEditorView`).

use std::time::{Duration, Instant};

use gpui_kit::component::Theme;
use gpui_kit::{
    Div, ParentElement as _, SharedString, Styled as _, Task, div, hsla, linear_color_stop,
    linear_gradient, prelude::FluentBuilder as _, px,
};
use snapit_ocr::{TextBlock, TextBounds, blocks_to_text, join_text_slices};

use super::geometry::{
    ViewRect, block_to_viewport, char_range_ratios, hit_test_block, scan_sweep_progress,
    slice_chars, x_to_char_ix,
};

/// Scan-sweep refresh cadence (~60 fps) while OCR runs or fades out.
pub const SCAN_TICK: Duration = Duration::from_millis(16);

const SCAN_FADE_DURATION: Duration = Duration::from_millis(220);
const MULTI_CLICK_WINDOW: Duration = Duration::from_millis(420);

/// A character boundary inside a recognized `TextBlock`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    pub block: usize,
    pub char_ix: usize,
}

/// Phase of an in-place OCR session over a target image rectangle.
#[derive(Default)]
pub enum InlineOcrPhase {
    #[default]
    Idle,
    Running {
        started: Instant,
    },
    Done {
        blocks: Vec<TextBlock>,
        text: SharedString,
        img_w: u32,
        img_h: u32,
        finished: Instant,
        scan_elapsed_at_finish: f32,
    },
    Failed,
}

/// Interactive state for an in-place OCR overlay (scan sweep + native-style
/// character/line text selection).
#[derive(Default)]
pub struct InlineOcrSession {
    phase: InlineOcrPhase,
    generation: u64,
    selection: Option<(TextPos, TextPos)>,
    hovered: Option<usize>,
    dragging: bool,
    last_click: Option<(Instant, usize, u8)>,
    scan_task: Option<Task<()>>,
}


impl InlineOcrSession {
    pub fn is_active(&self) -> bool {
        !matches!(self.phase, InlineOcrPhase::Idle)
    }


    /// True while either the scan sweep is actively running or its post-OCR
    /// fade-out is still animating.
    pub fn needs_animation_tick(&self) -> bool {
        match &self.phase {
            InlineOcrPhase::Running { .. } => true,
            InlineOcrPhase::Done { finished, .. } => finished.elapsed() < SCAN_FADE_DURATION,
            _ => false,
        }
    }

    pub fn is_done(&self) -> bool {
        matches!(self.phase, InlineOcrPhase::Done { .. })
    }

    pub fn is_failed(&self) -> bool {
        matches!(self.phase, InlineOcrPhase::Failed)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn block_count(&self) -> usize {
        match &self.phase {
            InlineOcrPhase::Done { blocks, .. } => blocks.len(),
            _ => 0,
        }
    }

    /// Number of text lines touched by the active non-empty text selection.
    pub fn selected_count(&self) -> usize {
        let Some((lo, hi)) = self.ordered_selection() else {
            return 0;
        };
        let InlineOcrPhase::Done { blocks, .. } = &self.phase else {
            return 0;
        };
        (lo.block..=hi.block)
            .filter(|&idx| {
                blocks
                    .get(idx)
                    .is_some_and(|b| block_selection_range(idx, b, lo, hi).is_some())
            })
            .count()
    }

    pub fn has_text(&self) -> bool {
        matches!(&self.phase, InlineOcrPhase::Done { text, .. } if !text.is_empty())
    }

    pub fn is_dragging_marquee(&self) -> bool {
        self.dragging
    }

    pub fn hovered_block(&self) -> Option<usize> {
        self.hovered
    }

    /// Ordered non-empty selection `(lo, hi)` when `anchor != focus`.
    pub fn ordered_selection(&self) -> Option<(TextPos, TextPos)> {
        let (a, b) = self.selection?;
        if a == b {
            None
        } else if a < b {
            Some((a, b))
        } else {
            Some((b, a))
        }
    }

    /// Begin a new in-place OCR run and return its generation token.
    pub fn start(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.selection = None;
        self.hovered = None;
        self.dragging = false;
        self.last_click = None;
        self.scan_task = None;
        self.phase = InlineOcrPhase::Running {
            started: Instant::now(),
        };
        self.generation
    }

    pub fn set_scan_task(&mut self, task: Task<()>) {
        self.scan_task = Some(task);
    }

    /// Apply a completed OCR result if `generation` is still current.
    /// Returns `true` when accepted.
    pub fn finish(
        &mut self,
        generation: u64,
        img_w: u32,
        img_h: u32,
        result: Result<(Vec<TextBlock>, String, &'static str), String>,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        let scan_elapsed_at_finish = match &self.phase {
            InlineOcrPhase::Running { started } => started.elapsed().as_secs_f32(),
            _ => 0.0,
        };
        self.selection = None;
        self.hovered = None;
        self.dragging = false;
        self.last_click = None;
        self.phase = match result {
            Ok((blocks, text, _engine)) => InlineOcrPhase::Done {
                blocks,
                text: text.into(),
                img_w,
                img_h,
                finished: Instant::now(),
                scan_elapsed_at_finish,
            },
            Err(_) => {
                self.scan_task = None;
                InlineOcrPhase::Failed
            }
        };
        true
    }

    /// Exit OCR mode and cancel any in-flight scan animation or result.
    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.phase = InlineOcrPhase::Idle;
        self.selection = None;
        self.hovered = None;
        self.dragging = false;
        self.last_click = None;
        self.scan_task = None;
    }

    /// Return the text to copy: selected character slices smart-joined in
    /// reading order when a selection is active, otherwise the smart-joined
    /// full recognized text.
    pub fn copy_text(&self) -> Option<String> {
        let InlineOcrPhase::Done { blocks, text, .. } = &self.phase else {
            return None;
        };
        if let Some((lo, hi)) = self.ordered_selection() {
            let mut slices: Vec<(TextBounds, &str)> = Vec::new();
            for idx in lo.block..=hi.block {
                let Some(block) = blocks.get(idx) else {
                    continue;
                };
                let Some((c_start, c_end)) = block_selection_range(idx, block, lo, hi) else {
                    continue;
                };
                let slice = slice_chars(&block.text, c_start, c_end);
                if slice.trim().is_empty() {
                    continue;
                }
                let (x0, x1) = char_range_ratios(&block.text, c_start, c_end);
                let sub_bounds = TextBounds::new(
                    block.bounds.x + block.bounds.width * x0,
                    block.bounds.y,
                    block.bounds.width * (x1 - x0).max(0.0),
                    block.bounds.height,
                );
                slices.push((sub_bounds, slice));
            }
            let joined = join_text_slices(&slices);
            (!joined.is_empty()).then_some(joined)
        } else if !blocks.is_empty() {
            let joined = blocks_to_text(blocks);
            (!joined.is_empty()).then_some(joined)
        } else if !text.is_empty() {
            Some(text.to_string())
        } else {
            None
        }
    }

    pub fn select_all(&mut self) -> bool {
        let InlineOcrPhase::Done { blocks, .. } = &self.phase else {
            return false;
        };
        let Some((last_idx, last_block)) = blocks.iter().enumerate().next_back() else {
            return false;
        };
        let end = TextPos {
            block: last_idx,
            char_ix: last_block.text.chars().count(),
        };
        self.selection = Some((TextPos { block: 0, char_ix: 0 }, end));
        self.dragging = false;
        true
    }

    /// Handle pointer press inside the target rect (`0..rect_w`, `0..rect_h`).
    /// Returns `true` if state changed and a repaint is needed.
    pub fn pointer_down(
        &mut self,
        local_x: f32,
        local_y: f32,
        rect_w: f32,
        rect_h: f32,
        _additive: bool,
        shift: bool,
    ) -> bool {
        let InlineOcrPhase::Done {
            blocks,
            img_w,
            img_h,
            ..
        } = &self.phase
        else {
            return false;
        };
        if blocks.is_empty() {
            return false;
        }
        let target = ViewRect {
            x: 0.0,
            y: 0.0,
            w: rect_w,
            h: rect_h,
        };

        if shift
            && let Some((anchor, _)) = self.selection
            && let Some(pos) = locate_text_pos(local_x, local_y, blocks, *img_w, *img_h, target, true)
        {
            self.selection = Some((anchor, pos));
            self.dragging = true;
            return true;
        }

        if let Some(pos) = locate_text_pos(local_x, local_y, blocks, *img_w, *img_h, target, false) {
            let now = Instant::now();
            let clicks = match self.last_click {
                Some((prev_time, prev_block, prev_count))
                    if prev_block == pos.block && now.duration_since(prev_time) <= MULTI_CLICK_WINDOW =>
                {
                    prev_count.saturating_add(1)
                }
                _ => 1,
            };
            self.last_click = Some((now, pos.block, clicks));

            if clicks >= 3 {
                return self.select_all();
            }
            if clicks == 2 {
                let len = blocks[pos.block].text.chars().count();
                self.selection = Some((
                    TextPos {
                        block: pos.block,
                        char_ix: 0,
                    },
                    TextPos {
                        block: pos.block,
                        char_ix: len,
                    },
                ));
                self.dragging = false;
                return true;
            }

            self.selection = Some((pos, pos));
            self.dragging = true;
            return true;
        }

        // Pressed on empty space: clear current selection, but allow dragging
        // into nearby text to begin selecting seamlessly.
        let had_selection = self.selection.take().is_some();
        self.last_click = None;
        self.dragging = true;
        had_selection
    }

    /// Handle pointer move in target-rect local coordinates.
    /// Returns `true` if state changed and a repaint is needed.
    pub fn pointer_move(
        &mut self,
        local_x: f32,
        local_y: f32,
        rect_w: f32,
        rect_h: f32,
        pressed: bool,
    ) -> bool {
        let InlineOcrPhase::Done {
            blocks,
            img_w,
            img_h,
            ..
        } = &self.phase
        else {
            return false;
        };
        let target = ViewRect {
            x: 0.0,
            y: 0.0,
            w: rect_w,
            h: rect_h,
        };
        if pressed && self.dragging {
            let cx = local_x.clamp(0.0, rect_w);
            let cy = local_y.clamp(0.0, rect_h);
            if let Some((anchor, prev_focus)) = self.selection {
                if let Some(focus) = locate_text_pos(cx, cy, blocks, *img_w, *img_h, target, true)
                    && focus != prev_focus
                {
                    if focus != anchor {
                        self.last_click = None;
                    }
                    self.selection = Some((anchor, focus));
                    return true;
                }
            } else if let Some(pos) = locate_text_pos(cx, cy, blocks, *img_w, *img_h, target, false)
            {
                self.selection = Some((pos, pos));
                return true;
            }
            return false;
        }

        let next_hover = if target.contains(local_x, local_y) {
            hit_test_block(local_x, local_y, blocks, *img_w, *img_h, target)
        } else {
            None
        };
        if next_hover != self.hovered {
            self.hovered = next_hover;
            return true;
        }
        false
    }

    /// Finish an active text-selection drag.
    pub fn pointer_up(&mut self) -> bool {
        if !self.dragging {
            return false;
        }
        self.dragging = false;
        if let Some((a, b)) = self.selection
            && a == b
        {
            self.selection = None;
        }
        true
    }
}

/// Render a smooth top-to-bottom luminous cyan scan beam spanning `0..rect_w`,
/// `0..rect_h`. Used during `InlineOcrPhase::Running` (and standalone OCR view).
pub fn render_scan_sweep(rect_w: f32, rect_h: f32, elapsed_secs: f32) -> Div {
    render_scan_sweep_with_alpha(rect_w, rect_h, elapsed_secs, 1.0)
}

fn render_scan_sweep_with_alpha(rect_w: f32, rect_h: f32, elapsed_secs: f32, alpha: f32) -> Div {
    let alpha = alpha.clamp(0.0, 1.0);
    let progress = scan_sweep_progress(elapsed_secs);
    let beam_y = progress * rect_h;
    let trail_h = (rect_h * 0.24).clamp(28.0, 120.0);
    let trail_top = (beam_y - trail_h).max(0.0);
    let actual_trail_h = (beam_y - trail_top).max(0.0);
    let line_top = (beam_y - 1.5).clamp(0.0, (rect_h - 3.0).max(0.0));

    let beam_color = hsla(0.54, 0.85, 0.56, 0.85 * alpha);
    let trail_top_color = hsla(0.54, 0.85, 0.56, 0.0);
    let trail_bottom_color = hsla(0.54, 0.85, 0.56, 0.20 * alpha);
    let tint = hsla(0.54, 0.45, 0.12, 0.06 * alpha);

    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(tint)
        .when(actual_trail_h > 0.5, |this| {
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(trail_top))
                    .w(px(rect_w))
                    .h(px(actual_trail_h))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(trail_top_color, 0.0),
                        linear_color_stop(trail_bottom_color, 1.0),
                    )),
            )
        })
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(line_top))
                .w(px(rect_w))
                .h(px(2.5))
                .bg(beam_color),
        )
}

/// Render the in-place OCR layer (scan sweep while running, or soft native-style
/// text-selection highlights when done) filling a `rect_w × rect_h` container.
pub fn render_inline_ocr_layer(
    session: &InlineOcrSession,
    rect_w: f32,
    rect_h: f32,
    theme: &Theme,
) -> Option<Div> {
    match &session.phase {
        InlineOcrPhase::Idle | InlineOcrPhase::Failed => None,
        InlineOcrPhase::Running { started } => {
            Some(render_scan_sweep(rect_w, rect_h, started.elapsed().as_secs_f32()))
        }
        InlineOcrPhase::Done {
            blocks,
            img_w,
            img_h,
            finished,
            scan_elapsed_at_finish,
            ..
        } => {
            let target = ViewRect {
                x: 0.0,
                y: 0.0,
                w: rect_w,
                h: rect_h,
            };
            let sel_fill = theme.selection;
            let selection = session.ordered_selection();

            let mut layers: Vec<Div> = Vec::new();
            let since_finish = finished.elapsed().as_secs_f32();
            let fade_t = (since_finish / SCAN_FADE_DURATION.as_secs_f32()).clamp(0.0, 1.0);
            let fade_alpha = (1.0 - fade_t) * (1.0 - fade_t);
            if fade_alpha > 0.01 {
                layers.push(render_scan_sweep_with_alpha(
                    rect_w,
                    rect_h,
                    *scan_elapsed_at_finish + since_finish,
                    fade_alpha,
                ));
            }
            if let Some((lo, hi)) = selection {
                for (idx, block) in blocks.iter().enumerate() {
                    let Some((c_start, c_end)) = block_selection_range(idx, block, lo, hi) else {
                        continue;
                    };
                    let r = block_to_viewport(block.bounds, *img_w, *img_h, target);
                    let (x0, x1) = char_range_ratios(&block.text, c_start, c_end);
                    let sel_x = r.x + r.w * x0;
                    let sel_w = (r.w * (x1 - x0)).max(2.0);
                    layers.push(
                        div()
                            .absolute()
                            .left(px(sel_x))
                            .top(px(r.y))
                            .w(px(sel_w))
                            .h(px(r.h))
                            .rounded(px(2.0))
                            .bg(sel_fill),
                    );
                }
            }

            let over_text = session.hovered.is_some() || session.dragging;
            Some(
                div()
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .when(over_text, |this| this.cursor_text())
                    .children(layers),
            )
        }
    }
}

fn block_selection_range(
    idx: usize,
    block: &TextBlock,
    lo: TextPos,
    hi: TextPos,
) -> Option<(usize, usize)> {
    if idx < lo.block || idx > hi.block {
        return None;
    }
    let len = block.text.chars().count();
    let start = if idx == lo.block { lo.char_ix.min(len) } else { 0 };
    let end = if idx == hi.block { hi.char_ix.min(len) } else { len };
    (start < end).then_some((start, end))
}

fn locate_text_pos(
    local_x: f32,
    local_y: f32,
    blocks: &[TextBlock],
    img_w: u32,
    img_h: u32,
    target: ViewRect,
    snap_nearest: bool,
) -> Option<TextPos> {
    if let Some(hit) = hit_test_block(local_x, local_y, blocks, img_w, img_h, target) {
        let r = block_to_viewport(blocks[hit].bounds, img_w, img_h, target);
        let rel_x = if r.w > 0.0 {
            ((local_x - r.x) / r.w).clamp(0.0, 1.0)
        } else {
            0.0
        };
        return Some(TextPos {
            block: hit,
            char_ix: x_to_char_ix(&blocks[hit].text, rel_x),
        });
    }
    if !snap_nearest || blocks.is_empty() {
        return None;
    }

    // Find the closest block: prefer vertical band overlap first, then nearest
    // vertical distance so dragging across line gaps stays smooth.
    let mut best: Option<(usize, ViewRect, f32)> = None;
    for (idx, block) in blocks.iter().enumerate() {
        let r = block_to_viewport(block.bounds, img_w, img_h, target);
        let dy = if local_y < r.y {
            r.y - local_y
        } else if local_y > r.y + r.h {
            local_y - (r.y + r.h)
        } else {
            0.0
        };
        let dx = if local_x < r.x {
            r.x - local_x
        } else if local_x > r.x + r.w {
            local_x - (r.x + r.w)
        } else {
            0.0
        };
        // Weight vertical distance higher so lines in reading order dominate.
        let score = dy * 4.0 + dx;
        if best.is_none_or(|(_, _, b_score)| score < b_score) {
            best = Some((idx, r, score));
        }
    }
    let (idx, r, _) = best?;
    let rel_x = if local_y < r.y {
        0.0
    } else if local_y > r.y + r.h {
        1.0
    } else if r.w > 0.0 {
        ((local_x - r.x) / r.w).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(TextPos {
        block: idx,
        char_ix: x_to_char_ix(&blocks[idx].text, rel_x),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_blocks() -> Vec<TextBlock> {
        vec![
            TextBlock::new("hello world", TextBounds::new(10.0, 10.0, 110.0, 20.0)),
            TextBlock::new("second line", TextBounds::new(10.0, 50.0, 110.0, 20.0)),
            TextBlock::new("third line", TextBounds::new(10.0, 90.0, 100.0, 20.0)),
        ]
    }

    #[test]
    fn drag_selects_character_range_within_and_across_lines() {
        let mut s = InlineOcrSession::default();
        let gen1 = s.start();
        assert!(s.finish(
            gen1,
            200,
            200,
            Ok((sample_blocks(), "hello world\nsecond line\nthird line".into(), "RapidOCRLite")),
        ));
        // No selection -> copies full text.
        assert_eq!(
            s.copy_text().as_deref(),
            Some("hello world\nsecond line\nthird line")
        );

        // Drag across the second half of line 0 ("world").
        assert!(s.pointer_down(66.0, 20.0, 200.0, 200.0, false, false));
        assert!(s.pointer_move(120.0, 20.0, 200.0, 200.0, true));
        assert!(s.pointer_up());
        assert_eq!(s.selected_count(), 1);
        let copied = s.copy_text().unwrap();
        assert!(copied.contains("world"), "expected 'world' in {copied:?}");
        assert!(!copied.contains("hello"), "unexpected 'hello' in {copied:?}");

        // Drag from middle of line 0 down into line 1.
        assert!(s.pointer_down(66.0, 20.0, 200.0, 200.0, false, false));
        assert!(s.pointer_move(70.0, 60.0, 200.0, 200.0, true));
        assert!(s.pointer_up());
        assert_eq!(s.selected_count(), 2);
        let multi = s.copy_text().unwrap();
        assert!(multi.contains("world") && multi.contains("sec"), "got {multi:?}");
    }

    #[test]
    fn double_click_selects_line_and_select_all_covers_everything() {
        let mut s = InlineOcrSession::default();
        let gen1 = s.start();
        assert!(s.finish(gen1, 200, 200, Ok((sample_blocks(), String::new(), "test"))));

        // Double click on line 1.
        assert!(s.pointer_down(30.0, 60.0, 200.0, 200.0, false, false));
        assert!(s.pointer_up());
        assert!(s.pointer_down(30.0, 60.0, 200.0, 200.0, false, false));
        assert_eq!(s.copy_text().as_deref(), Some("second line"));

        assert!(s.select_all());
        assert_eq!(s.selected_count(), 3);
        assert_eq!(
            s.copy_text().as_deref(),
            Some("hello world\nsecond line\nthird line")
        );
    }

    #[test]
    fn wrapped_paragraph_selection_merges_without_hard_newline() {
        let mut s = InlineOcrSession::default();
        let g = s.start();
        let blocks = vec![
            TextBlock::new(
                "这是一段自动换行的中文段落内容",
                TextBounds::new(10.0, 10.0, 180.0, 20.0),
            ),
            TextBlock::new(
                "继续在下一行展示。",
                TextBounds::new(10.0, 35.0, 120.0, 20.0),
            ),
        ];
        assert!(s.finish(g, 200, 100, Ok((blocks, String::new(), "test"))));
        assert!(s.select_all());
        assert_eq!(
            s.copy_text().as_deref(),
            Some("这是一段自动换行的中文段落内容继续在下一行展示。")
        );
    }

    #[test]
    fn stale_generation_is_ignored_and_clear_resets() {
        let mut s = InlineOcrSession::default();
        let g1 = s.start();
        let g2 = s.start();
        assert!(!s.finish(g1, 100, 100, Ok((sample_blocks(), "old".into(), "test"))));
        assert!(s.needs_animation_tick());
        assert!(s.finish(g2, 100, 100, Ok((sample_blocks(), "new".into(), "test"))));
        assert!(s.needs_animation_tick());
        s.clear();
        assert!(!s.is_active());
        assert!(!s.needs_animation_tick());
        assert_eq!(s.copy_text(), None);
    }
}
