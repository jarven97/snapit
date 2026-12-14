//! Smart geometric paragraph merging for OCR lines.
//!
//! Decides whether consecutive OCR text slices belong to the same wrapped
//! paragraph (joining seamlessly with `""` for CJK or `" "` for Latin) versus a
//! real line/paragraph break (`"\n"`), using line bounding boxes and lightweight
//! typographic signals.

use crate::{TextBlock, TextBounds};

/// Join full [`TextBlock`]s in reading order with smart multi-line paragraph
/// merging.
pub fn blocks_to_text(blocks: &[TextBlock]) -> String {
    let slices: Vec<(TextBounds, &str)> = blocks
        .iter()
        .map(|block| (block.bounds, block.text.as_str()))
        .collect();
    join_text_slices(&slices)
}

/// Join arbitrary `(bounds, text)` slices (either whole blocks or partial
/// character selections) in reading order, merging soft-wrapped paragraph lines
/// while preserving hard breaks (paragraphs, headings, lists, code, columns).
pub fn join_text_slices(slices: &[(TextBounds, &str)]) -> String {
    let items: Vec<(TextBounds, &str)> = slices
        .iter()
        .filter_map(|(bounds, text)| {
            let trimmed = text.trim_end();
            (!trimmed.is_empty()).then_some((*bounds, trimmed))
        })
        .collect();
    if items.is_empty() {
        return String::new();
    }
    if items.len() == 1 {
        return items[0].1.to_string();
    }

    // Reference right edge / width across the selected block group, used to
    // tell whether a line filled the column width (soft wrap) vs stopped early.
    let ref_right = items
        .iter()
        .map(|(b, _)| b.x + b.width)
        .fold(0.0_f32, f32::max);
    let ref_width = items
        .iter()
        .map(|(b, _)| b.width)
        .fold(0.0_f32, f32::max);

    let mut out = String::new();
    out.push_str(items[0].1);

    for pair in items.windows(2) {
        let (prev_bounds, prev_text) = pair[0];
        let (next_bounds, next_text) = pair[1];
        if should_merge_inline(prev_bounds, prev_text, next_bounds, next_text, ref_right, ref_width)
        {
            if needs_space_between(prev_text, next_text) {
                out.push(' ');
            }
            out.push_str(next_text.trim_start());
        } else {
            out.push('\n');
            out.push_str(next_text);
        }
    }
    out
}

fn should_merge_inline(
    prev: TextBounds,
    prev_text: &str,
    next: TextBounds,
    next_text: &str,
    ref_right: f32,
    ref_width: f32,
) -> bool {
    if prev.height <= 0.0 || next.height <= 0.0 || prev.width <= 0.0 || next.width <= 0.0 {
        return false;
    }

    let avg_h = (prev.height + next.height) * 0.5;
    let min_h = prev.height.min(next.height);
    let max_h = prev.height.max(next.height);

    // 1. Same visual horizontal line (e.g. OCR split one line into two boxes).
    let overlap_y = (prev.y + prev.height).min(next.y + next.height) - prev.y.max(next.y);
    if overlap_y >= min_h * 0.5 && next.x >= prev.x + prev.width - avg_h * 0.35 {
        let gap_x = next.x - (prev.x + prev.width);
        return gap_x <= avg_h * 2.5;
    }

    // 2. Vertical continuation of the same wrapped paragraph.
    // Must be similar font size (rules out heading -> body transitions).
    if min_h / max_h < 0.72 {
        return false;
    }

    // Must be tightly spaced vertically (rules out double-spaced paragraphs).
    let gap_y = next.y - (prev.y + prev.height);
    if gap_y < -avg_h * 0.35 || gap_y > avg_h * 0.75 {
        return false;
    }

    // Left edge must align, or allow a classic 2-char first-line indent on `prev`.
    let dx_left = prev.x - next.x;
    let left_aligned = dx_left.abs() <= avg_h * 1.2;
    let first_line_indent = dx_left > 0.0 && dx_left <= avg_h * 3.0;
    if !left_aligned && !first_line_indent {
        return false;
    }

    // A list bullet or numbered item on `next` always starts a new line.
    if starts_with_list_marker(next_text.trim_start()) {
        return false;
    }

    // A short line is a hard break unless `prev` reaches near the column right
    // edge (soft wrap).
    let prev_right = prev.x + prev.width;
    let fills_column =
        prev_right >= ref_right - avg_h * 1.8 && prev.width >= ref_width * 0.65;
    if !fills_column {
        // When only two lines exist and `next` is shorter (the tail of a
        // wrapped paragraph), `prev` itself defines `ref_right`/`ref_width`
        // above; if `prev` is shorter than `next`, it didn't wrap.
        return false;
    }

    // Strong sentence/paragraph-ending punctuation at the end of `prev` stays
    // a break if `prev` looks noticeably shorter than the column edge.
    if ends_with_hard_break_punct(prev_text) && prev_right < ref_right - avg_h * 0.9 {
        return false;
    }

    true
}

fn starts_with_list_marker(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if matches!(first, '•' | '·' | '▪' | '▸' | '◦' | '①'..='⑩') {
        return true;
    }
    if matches!(first, '-' | '*' | '+') && chars.next().is_some_and(char::is_whitespace) {
        return true;
    }
    if matches!(first, '(' | '（') {
        let rest: String = chars.take(4).collect();
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit())
            && (rest.contains(')') || rest.contains('）'))
        {
            return true;
        }
    }
    if first.is_ascii_digit() {
        let mut rest = s.trim_start_matches(|c: char| c.is_ascii_digit());
        if let Some(after) = rest
            .strip_prefix('.')
            .or_else(|| rest.strip_prefix('、'))
            .or_else(|| rest.strip_prefix(')'))
            .or_else(|| rest.strip_prefix('）'))
        {
            rest = after;
            return rest.is_empty() || rest.starts_with(char::is_whitespace) || is_cjk(rest.chars().next().unwrap_or(' '));
        }
    }
    false
}

fn ends_with_hard_break_punct(s: &str) -> bool {
    matches!(
        s.trim_end().chars().last(),
        Some('。' | '！' | '？' | '：' | ':' | '!' | '?')
    )
}

fn needs_space_between(prev: &str, next: &str) -> bool {
    let Some(last) = prev.trim_end().chars().last() else {
        return false;
    };
    let Some(first) = next.trim_start().chars().next() else {
        return false;
    };
    if last.is_whitespace() || first.is_whitespace() {
        return false;
    }
    if is_cjk(last) || is_cjk(first) {
        return false;
    }
    true
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F // CJK symbols & punctuation
            | 0x3040..=0x30FF // Hiragana & Katakana
            | 0x3400..=0x4DBF // CJK Ext A
            | 0x4E00..=0x9FFF // CJK Unified
            | 0xAC00..=0xD7AF // Hangul
            | 0xF900..=0xFAFF // CJK Compat
            | 0xFF00..=0xFFEF // Fullwidth forms
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_wrapped_cjk_paragraph_without_space() {
        let blocks = vec![
            TextBlock::new("这是一段很长的中文段落，用来测试自动换行的", TextBounds::new(20.0, 10.0, 320.0, 20.0)),
            TextBlock::new("多行合并效果是否自然流畅。", TextBounds::new(20.0, 36.0, 190.0, 20.0)),
        ];
        assert_eq!(
            blocks_to_text(&blocks),
            "这是一段很长的中文段落，用来测试自动换行的多行合并效果是否自然流畅。"
        );
    }

    #[test]
    fn merges_wrapped_english_paragraph_with_space() {
        let blocks = vec![
            TextBlock::new("This is a wrapped English paragraph that", TextBounds::new(10.0, 10.0, 300.0, 18.0)),
            TextBlock::new("continues smoothly on the next line.", TextBounds::new(10.0, 34.0, 260.0, 18.0)),
        ];
        assert_eq!(
            blocks_to_text(&blocks),
            "This is a wrapped English paragraph that continues smoothly on the next line."
        );
    }

    #[test]
    fn merges_indented_first_line_in_cjk_paragraph() {
        let blocks = vec![
            TextBlock::new("第一行首行缩进两个汉字，后面紧接着换行到", TextBounds::new(56.0, 10.0, 284.0, 18.0)),
            TextBlock::new("第二行左对齐继续正文内容。", TextBounds::new(20.0, 34.0, 200.0, 18.0)),
        ];
        assert_eq!(
            blocks_to_text(&blocks),
            "第一行首行缩进两个汉字，后面紧接着换行到第二行左对齐继续正文内容。"
        );
    }

    #[test]
    fn preserves_newlines_for_paragraph_gap_headings_and_lists() {
        let blocks = vec![
            // Heading (larger font)
            TextBlock::new("标题文字", TextBounds::new(20.0, 10.0, 120.0, 32.0)),
            // Body line 1
            TextBlock::new("正文第一段内容，宽度较长以便识别段落。", TextBounds::new(20.0, 52.0, 300.0, 18.0)),
            // Paragraph break (large vertical gap = 26 > 0.75 * 18)
            TextBlock::new("正文第二段开始。", TextBounds::new(20.0, 96.0, 140.0, 18.0)),
            // List items
            TextBlock::new("- 第一条列表项", TextBounds::new(20.0, 120.0, 140.0, 18.0)),
            TextBlock::new("- 第二条列表项", TextBounds::new(20.0, 144.0, 140.0, 18.0)),
        ];
        assert_eq!(
            blocks_to_text(&blocks),
            "标题文字\n正文第一段内容，宽度较长以便识别段落。\n正文第二段开始。\n- 第一条列表项\n- 第二条列表项"
        );
    }

    #[test]
    fn joins_same_visual_line_split_boxes() {
        let blocks = vec![
            TextBlock::new("Hello", TextBounds::new(10.0, 20.0, 50.0, 18.0)),
            TextBlock::new("World", TextBounds::new(68.0, 20.0, 52.0, 18.0)),
        ];
        assert_eq!(blocks_to_text(&blocks), "Hello World");
    }
}
