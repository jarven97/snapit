//! Multiline styled text layout, GPUI live painting, and toolbar preview icons for `TextStyle`.

use std::ops::Range;

use gpui_kit::{
    App, Bounds, Hsla, Pixels, Point, SharedString, TextAlign, TextRun, UnderlineStyle, Window,
    fill, font, point, px, rgb, size,
};
use snapit_store::{TextFont, TextStyle};

use super::paint::{gpui_pt, stroke_gpui_box, text_edit_box};
use super::Style;

pub(super) const TEXT_LINE_HEIGHT_FACTOR: f32 = 1.3;

/// Returns dark ink on bright colors (white/yellow) and white ink on dark/saturated colors.
pub(super) fn contrast_rgb(color: u32) -> u32 {
    let r = ((color >> 16) & 0xFF) as f32;
    let g = ((color >> 8) & 0xFF) as f32;
    let b = (color & 0xFF) as f32;
    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
    if luma > 186.0 { 0x111827 } else { 0xFFFFFF }
}

/// Estimates logical `(width, height)` for multiline text (plus pill padding when enabled).
pub(super) fn text_extents(text: &str, text_style: TextStyle, font_size: f32) -> (f32, f32) {
    let mut max_w = 0.0_f32;
    let mut lines = 0usize;
    for line in text.split('\n') {
        lines += 1;
        let ems: f32 = line
            .chars()
            .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
            .sum();
        max_w = max_w.max(ems * font_size);
    }
    let lines = lines.max(1) as f32;
    let mut w = max_w.max(font_size);
    let mut h = lines * font_size * TEXT_LINE_HEIGHT_FACTOR;
    if text_style == TextStyle::Pill {
        let pad_x = (font_size * 0.45).max(6.0);
        let pad_y = (font_size * 0.22).max(3.0);
        w += pad_x * 2.0;
        h += pad_y * 2.0;
    }
    (w, h)
}

pub(super) fn gpui_font_family(text_font: TextFont) -> &'static str {
    #[cfg(target_os = "macos")]
    match text_font {
        TextFont::System => ".SystemUIFont",
        TextFont::Serif => "Songti SC",
        TextFont::Mono => "Menlo",
        TextFont::Rounded => "Hiragino Maru Gothic ProN",
        TextFont::Handwriting => "Kaiti SC",
        TextFont::Display => "Impact",
    }
    #[cfg(target_os = "windows")]
    match text_font {
        TextFont::System => ".SystemUIFont",
        TextFont::Serif => "SimSun",
        TextFont::Mono => "Consolas",
        TextFont::Rounded => "YouYuan",
        TextFont::Handwriting => "KaiTi",
        TextFont::Display => "Impact",
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    match text_font {
        TextFont::System | TextFont::Rounded => ".SystemUIFont",
        TextFont::Serif | TextFont::Handwriting => "DejaVu Serif",
        TextFont::Mono => "DejaVu Sans Mono",
        TextFont::Display => "DejaVu Sans",
    }
}

pub(super) fn styled_text_runs(
    shown: &str,
    marked: Option<Range<usize>>,
    color: Hsla,
    bold: bool,
    text_font: TextFont,
) -> Vec<TextRun> {
    let family = gpui_font_family(text_font);
    let make_font = || {
        let f = font(family);
        if bold || text_font == TextFont::Display {
            f.bold()
        } else {
            f
        }
    };
    let plain = |len: usize| TextRun {
        len,
        font: make_font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    if let Some(range) = marked
        && range.start < range.end
        && range.end <= shown.len()
        && shown.is_char_boundary(range.start)
        && shown.is_char_boundary(range.end)
    {
        let mut runs = Vec::with_capacity(3);
        if range.start > 0 {
            runs.push(plain(range.start));
        }
        runs.push(TextRun {
            len: range.len(),
            font: make_font(),
            color,
            background_color: None,
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: None,
        });
        if range.end < shown.len() {
            runs.push(plain(shown.len() - range.end));
        }
        return runs;
    }
    vec![plain(shown.len())]
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_gpui_text_styled(
    window: &mut Window,
    cx: &mut App,
    origin: Point<Pixels>,
    at: [f32; 2],
    text: &str,
    text_style: TextStyle,
    text_font: TextFont,
    marked: Option<Range<usize>>,
    caret: bool,
    style: Style,
) {
    if text.is_empty() && !caret {
        return;
    }
    let pos = gpui_pt(origin, at);
    let font_size = px(style.size);
    let line_height = font_size * TEXT_LINE_HEIGHT_FACTOR;
    let bold = matches!(text_style, TextStyle::Bold | TextStyle::Outlined);
    let base_color = rgb(style.color);
    let fg_color = if text_style == TextStyle::Pill {
        rgb(contrast_rgb(style.color))
    } else {
        base_color
    };

    // Split text into lines while tracking byte offsets for IME marked underlines.
    let raw_lines: Vec<&str> = if text.is_empty() {
        vec![" "]
    } else {
        text.split('\n').collect()
    };
    let mut byte_offset = 0usize;
    let mut shaped = Vec::with_capacity(raw_lines.len());
    let mut max_width = px(0.);
    for raw in &raw_lines {
        let shown = if raw.is_empty() { " " } else { *raw };
        let line_marked = if text.is_empty() {
            None
        } else {
            marked.as_ref().and_then(|m| {
                let start = m.start.max(byte_offset);
                let end = m.end.min(byte_offset + raw.len());
                (start < end).then(|| (start - byte_offset)..(end - byte_offset))
            })
        };
        let runs = styled_text_runs(shown, line_marked, fg_color.into(), bold, text_font);
        let line = window.text_system().shape_line(
            SharedString::from(shown.to_string()),
            font_size,
            &runs,
            None,
        );
        let visible_w = if raw.is_empty() { px(0.) } else { line.width() };
        if visible_w > max_width {
            max_width = visible_w;
        }
        shaped.push((line, visible_w, *raw));
        byte_offset += raw.len() + 1;
    }

    let total_height = line_height * shaped.len() as f32;
    let (pad_x, pad_y) = if text_style == TextStyle::Pill {
        (px((style.size * 0.45).max(6.0)), px((style.size * 0.22).max(3.0)))
    } else {
        (px(0.), px(0.))
    };

    if text_style == TextStyle::Pill {
        let bg_bounds = Bounds::new(
            pos,
            size(
                px(max_width.as_f32().max(style.size * 0.6)) + pad_x * 2.,
                total_height + pad_y * 2.,
            ),
        );
        window.paint_quad(
            fill(bg_bounds, base_color).corner_radii(px((style.size * 0.3).clamp(4.0, 12.0))),
        );
    }

    let text_origin = point(pos.x + pad_x, pos.y + pad_y);
    if caret {
        let mut frame = text_edit_box(text_origin, max_width, font_size);
        frame.size.height = total_height + px(8.);
        stroke_gpui_box(window, frame, rgb(0x3B82F6), px(1.));
    }

    if text_style == TextStyle::Outlined {
        let halo = rgb(contrast_rgb(style.color));
        let d = (style.size * 0.06).clamp(1.0, 2.5);
        let offsets = [(-d, 0.0), (d, 0.0), (0.0, -d), (0.0, d), (-d, -d), (d, -d), (-d, d), (d, d)];
        for (i, (_, _, raw)) in shaped.iter().enumerate() {
            if raw.is_empty() {
                continue;
            }
            let halo_runs = styled_text_runs(raw, None, halo.into(), true, text_font);
            let halo_line = window.text_system().shape_line(
                SharedString::from((*raw).to_string()),
                font_size,
                &halo_runs,
                None,
            );
            let ly = text_origin.y + line_height * i as f32;
            for (ox, oy) in offsets {
                let _ = halo_line.paint(
                    point(text_origin.x + px(ox), ly + px(oy)),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    }

    for (i, (line, _, raw)) in shaped.iter().enumerate() {
        if raw.is_empty() && !(caret && i + 1 == shaped.len()) {
            continue;
        }
        let ly = text_origin.y + line_height * i as f32;
        let _ = line.paint(
            point(text_origin.x, ly),
            line_height,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }

    if caret {
        let last_idx = shaped.len().saturating_sub(1);
        let last_w = if text.is_empty() {
            px(0.)
        } else {
            shaped[last_idx].1
        };
        let caret_y = text_origin.y + line_height * last_idx as f32;
        window.paint_quad(fill(
            Bounds::new(point(text_origin.x + last_w, caret_y), size(px(1.5), font_size * 1.2)),
            fg_color,
        ));
    }
}

/// Paints a compact vector icon of `text_style` inside `bounds` for toolbars.
pub(crate) fn paint_text_style_preview(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    text_style: TextStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let bold = matches!(text_style, TextStyle::Bold | TextStyle::Outlined);
    let font_size = px((h * 0.72).clamp(9.0, 12.0));
    let fg = if text_style == TextStyle::Pill {
        let bg_bounds = Bounds::new(
            point(bounds.origin.x + px(2.), bounds.origin.y + px(1.5)),
            size(px((w - 4.).max(8.)), px((h - 3.).max(8.))),
        );
        window.paint_quad(fill(bg_bounds, color).corner_radii(px(3.5)));
        let luma = 0.299 * color.r + 0.587 * color.g + 0.114 * color.b;
        if luma > 0.65 {
            rgb(0x111827)
        } else {
            rgb(0xFFFFFF)
        }
    } else {
        color
    };

    if text_style == TextStyle::Outlined {
        let box_bounds = Bounds::new(
            point(bounds.origin.x + px(2.5), bounds.origin.y + px(1.5)),
            size(px((w - 5.).max(8.)), px((h - 3.).max(8.))),
        );
        stroke_gpui_box(window, box_bounds, color, px(1.1));
    }

    let label = "A";
    let run = TextRun {
        len: label.len(),
        font: if bold {
            font(".SystemUIFont").bold()
        } else {
            font(".SystemUIFont")
        },
        color: fg.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(SharedString::from(label), font_size, &[run], None);
    let lh = line.ascent + line.descent;
    let cx_pos = bounds.origin.x + (bounds.size.width - line.width()) / 2.;
    let cy_pos = bounds.origin.y + (bounds.size.height - lh) / 2.;
    let _ = line.paint(point(cx_pos, cy_pos), lh, TextAlign::Left, None, window, cx);
}

/// Paints a compact "Aa" preview rendered in `text_font` for toolbar pickers.
pub(crate) fn paint_text_font_preview(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    text_font: TextFont,
    color: gpui_kit::Rgba,
) {
    let h = bounds.size.height.as_f32();
    let font_size = px((h * 0.72).clamp(10.0, 13.0));
    let label = "Aa";
    let f = font(gpui_font_family(text_font));
    let run = TextRun {
        len: label.len(),
        font: if text_font == TextFont::Display { f.bold() } else { f },
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(SharedString::from(label), font_size, &[run], None);
    let lh = line.ascent + line.descent;
    let cx_pos = bounds.origin.x + (bounds.size.width - line.width()) / 2.;
    let cy_pos = bounds.origin.y + (bounds.size.height - lh) / 2.;
    let _ = line.paint(point(cx_pos, cy_pos), lh, TextAlign::Left, None, window, cx);
}
