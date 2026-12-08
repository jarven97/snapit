//! Line style geometry, GPUI live painting, toolbar previews, and tiny-skia rasterization.

use std::f32::consts::PI;

use gpui_kit::{
    App, Bounds, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun, Window, fill, font,
    point, px, rgb, size,
};
use snapit_store::{ArrowPath, LineStyle};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint as SkiaPaint, PathBuilder as SkiaPath, Pixmap, Stroke,
    Transform,
};

use super::arrow::{arrow_spine_points, dashed_segments, dot_anchor_radius, polyline_length};
use super::paint::gpui_pt;
use super::raster::rgba;
use super::raster_text::{draw_label, fill_rounded_rect, measure_line_width};
use super::shape::{length, point_to_segment};
use super::text::contrast_rgb;
use super::{HIT_SLACK, MIN_SPAN, Style};

type LineSegment = ([f32; 2], [f32; 2]);

/// Style-specific geometry shared by the GPUI live renderer and tiny-skia bake.
#[derive(Debug)]
pub(super) enum LineRenderPlan {
    Solid {
        spine: Vec<[f32; 2]>,
    },
    Segments {
        segments: Vec<LineSegment>,
    },
    Dots {
        centers: Vec<[f32; 2]>,
        radius: f32,
    },
    DashDot {
        segments: Vec<([f32; 2], [f32; 2])>,
        dots: Vec<[f32; 2]>,
        dot_radius: f32,
    },
    Double {
        left: Vec<[f32; 2]>,
        right: Vec<[f32; 2]>,
        stroke_width: f32,
    },
    DotEnds {
        spine: Vec<[f32; 2]>,
        start: [f32; 2],
        end: [f32; 2],
        radius: f32,
    },
    BarEnds {
        spine: Vec<[f32; 2]>,
        start_bar: ([f32; 2], [f32; 2]),
        end_bar: ([f32; 2], [f32; 2]),
    },
}

pub(super) fn line_bar_half_len(stroke_size: f32) -> f32 {
    (stroke_size * 2.2).max(6.5)
}

pub(super) fn line_wave_amplitude(stroke_size: f32) -> f32 {
    (stroke_size * 1.15).max(3.0)
}

pub(super) fn line_double_offset(stroke_size: f32) -> f32 {
    (stroke_size * 0.72).max(2.0)
}

pub(super) fn line_bounds_extra(line_style: LineStyle, stroke_size: f32) -> f32 {
    match line_style {
        LineStyle::DotEnds => dot_anchor_radius(stroke_size),
        LineStyle::BarEnds => line_bar_half_len(stroke_size) + 28.0,
        LineStyle::Double => line_double_offset(stroke_size),
        LineStyle::Wavy => line_wave_amplitude(stroke_size),
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn line_hits(
    from: [f32; 2],
    to: [f32; 2],
    bends: &[[f32; 2]],
    line_style: LineStyle,
    arrow_path: ArrowPath,
    stroke_size: f32,
    x: f32,
    y: f32,
) -> bool {
    let extra = match line_style {
        LineStyle::Double => line_double_offset(stroke_size),
        LineStyle::Wavy => line_wave_amplitude(stroke_size),
        _ => 0.0,
    };
    let slack = stroke_size / 2.0 + extra + HIT_SLACK;
    let body_hit = if bends.is_empty() {
        point_to_segment(x, y, from, to) <= slack
    } else {
        let spine = arrow_spine_points(from, bends, to, arrow_path);
        spine
            .windows(2)
            .any(|pair| point_to_segment(x, y, pair[0], pair[1]) <= slack)
    };
    if body_hit {
        return true;
    }
    match line_style {
        LineStyle::DotEnds => {
            let r = dot_anchor_radius(stroke_size) + HIT_SLACK;
            length(from, [x, y]) <= r || length(to, [x, y]) <= r
        }
        LineStyle::BarEnds => {
            let r = line_bar_half_len(stroke_size) + HIT_SLACK;
            length(from, [x, y]) <= r || length(to, [x, y]) <= r
        }
        _ => false,
    }
}

pub(super) fn build_line_render_plan(
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    line_style: LineStyle,
    arrow_path: ArrowPath,
    stroke_size: f32,
) -> Option<LineRenderPlan> {
    let spine = if bends.is_empty() {
        vec![from, to]
    } else {
        arrow_spine_points(from, bends, to, arrow_path)
    };
    let total_len = polyline_length(&spine);
    if total_len < MIN_SPAN {
        return None;
    }

    match line_style {
        LineStyle::Solid => Some(LineRenderPlan::Solid { spine }),
        LineStyle::Dashed => {
            let dash_len = (stroke_size * 2.8).max(8.0);
            let gap_len = (stroke_size * 2.0).max(5.5);
            Some(LineRenderPlan::Segments {
                segments: dashed_segments(&spine, dash_len, gap_len),
            })
        }
        LineStyle::Dotted => {
            let step = (stroke_size * 2.4).max(6.0);
            let radius = (stroke_size * 0.55).max(1.2);
            Some(LineRenderPlan::Dots {
                centers: sample_dots(&spine, total_len, step),
                radius,
            })
        }
        LineStyle::DashDot => {
            let dash_len = (stroke_size * 3.0).max(9.0);
            let gap_len = (stroke_size * 1.8).max(5.0);
            let dot_radius = (stroke_size * 0.55).max(1.2);
            let (segments, dots) = dash_dot_pattern(&spine, total_len, dash_len, gap_len);
            Some(LineRenderPlan::DashDot {
                segments,
                dots,
                dot_radius,
            })
        }
        LineStyle::Double => {
            let offset = line_double_offset(stroke_size);
            let stroke_width = (stroke_size * 0.52).max(1.1);
            let (left, right) = offset_polylines(&spine, offset);
            Some(LineRenderPlan::Double {
                left,
                right,
                stroke_width,
            })
        }
        LineStyle::DotEnds => {
            let start = spine[0];
            let end = *spine.last()?;
            Some(LineRenderPlan::DotEnds {
                spine,
                start,
                end,
                radius: dot_anchor_radius(stroke_size),
            })
        }
        LineStyle::BarEnds => {
            let half = line_bar_half_len(stroke_size);
            let start_bar = end_bar(&spine, true, half)?;
            let end_bar = end_bar(&spine, false, half)?;
            Some(LineRenderPlan::BarEnds {
                spine,
                start_bar,
                end_bar,
            })
        }
        LineStyle::Wavy => {
            let amplitude = line_wave_amplitude(stroke_size);
            let wavelength = (stroke_size * 3.8).max(12.0);
            Some(LineRenderPlan::Solid {
                spine: wavy_polyline(&spine, total_len, amplitude, wavelength),
            })
        }
    }
}

/// Samples a point and unit tangent at arc-length `dist` along `spine`.
fn sample_at_distance(spine: &[[f32; 2]], dist: f32) -> ([f32; 2], [f32; 2]) {
    let mut covered = 0.0f32;
    let mut last_dir = [1.0, 0.0];
    for pair in spine.windows(2) {
        let seg_len = length(pair[0], pair[1]);
        if seg_len < f32::EPSILON {
            continue;
        }
        let dir = [
            (pair[1][0] - pair[0][0]) / seg_len,
            (pair[1][1] - pair[0][1]) / seg_len,
        ];
        last_dir = dir;
        if covered + seg_len >= dist {
            let t = ((dist - covered) / seg_len).clamp(0.0, 1.0);
            return (
                [
                    pair[0][0] + (pair[1][0] - pair[0][0]) * t,
                    pair[0][1] + (pair[1][1] - pair[0][1]) * t,
                ],
                dir,
            );
        }
        covered += seg_len;
    }
    (*spine.last().unwrap_or(&[0.0, 0.0]), last_dir)
}

fn sample_dots(spine: &[[f32; 2]], total_len: f32, step: f32) -> Vec<[f32; 2]> {
    let count = (total_len / step).round().max(1.0) as usize;
    let mut centers = Vec::with_capacity(count + 1);
    for i in 0..=count {
        let dist = total_len * (i as f32 / count as f32);
        centers.push(sample_at_distance(spine, dist).0);
    }
    centers
}

fn dash_dot_pattern(
    spine: &[[f32; 2]],
    total_len: f32,
    dash_len: f32,
    gap_len: f32,
) -> (Vec<LineSegment>, Vec<[f32; 2]>) {
    let mut segments = Vec::new();
    let mut dots = Vec::new();
    let mut cursor = 0.0f32;
    while cursor < total_len {
        let dash_end = (cursor + dash_len).min(total_len);
        if dash_end - cursor >= 0.5 {
            push_subsegments(spine, cursor, dash_end, &mut segments);
        }
        cursor = dash_end + gap_len;
        if cursor >= total_len {
            break;
        }
        dots.push(sample_at_distance(spine, cursor).0);
        cursor += gap_len;
    }
    (segments, dots)
}

/// Extracts exact polyline segments between arc-lengths `start_dist` and `end_dist`.
fn push_subsegments(
    spine: &[[f32; 2]],
    start_dist: f32,
    end_dist: f32,
    out: &mut Vec<LineSegment>,
) {
    let mut covered = 0.0f32;
    for pair in spine.windows(2) {
        let seg_len = length(pair[0], pair[1]);
        if seg_len < f32::EPSILON {
            continue;
        }
        let seg_start = covered;
        let seg_end = covered + seg_len;
        if seg_end > start_dist && seg_start < end_dist {
            let a_t = ((start_dist - seg_start) / seg_len).clamp(0.0, 1.0);
            let b_t = ((end_dist - seg_start) / seg_len).clamp(0.0, 1.0);
            let a = [
                pair[0][0] + (pair[1][0] - pair[0][0]) * a_t,
                pair[0][1] + (pair[1][1] - pair[0][1]) * a_t,
            ];
            let b = [
                pair[0][0] + (pair[1][0] - pair[0][0]) * b_t,
                pair[0][1] + (pair[1][1] - pair[0][1]) * b_t,
            ];
            if length(a, b) >= 0.25 {
                out.push((a, b));
            }
        }
        covered = seg_end;
        if covered >= end_dist {
            break;
        }
    }
}

fn offset_polylines(spine: &[[f32; 2]], offset: f32) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    let n = spine.len();
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    let seg_normal = |a: [f32; 2], b: [f32; 2]| -> Option<[f32; 2]> {
        let len = length(a, b);
        (len >= f32::EPSILON).then_some([-(b[1] - a[1]) / len, (b[0] - a[0]) / len])
    };
    for i in 0..n {
        let prev = i.checked_sub(1).and_then(|p| seg_normal(spine[p], spine[i]));
        let next = (i + 1 < n)
            .then(|| seg_normal(spine[i], spine[i + 1]))
            .flatten();
        let (nx, ny, scale) = match (prev, next) {
            (Some(a), Some(b)) => {
                let bx = a[0] + b[0];
                let by = a[1] + b[1];
                let blen = bx.hypot(by);
                if blen < 1e-4 {
                    (a[0], a[1], 1.0)
                } else {
                    let ux = bx / blen;
                    let uy = by / blen;
                    let dot = (ux * a[0] + uy * a[1]).max(0.5);
                    (ux, uy, (1.0 / dot).min(1.6))
                }
            }
            (Some(a), None) | (None, Some(a)) => (a[0], a[1], 1.0),
            (None, None) => (0.0, -1.0, 1.0),
        };
        let d = offset * scale;
        left.push([spine[i][0] + nx * d, spine[i][1] + ny * d]);
        right.push([spine[i][0] - nx * d, spine[i][1] - ny * d]);
    }
    (left, right)
}

fn end_bar(spine: &[[f32; 2]], at_start: bool, half: f32) -> Option<([f32; 2], [f32; 2])> {
    let (anchor, other) = if at_start {
        let start = spine[0];
        let next = spine
            .iter()
            .skip(1)
            .copied()
            .find(|p| length(start, *p) >= f32::EPSILON)?;
        (start, next)
    } else {
        let end = *spine.last()?;
        let prev = spine
            .iter()
            .rev()
            .skip(1)
            .copied()
            .find(|p| length(*p, end) >= f32::EPSILON)?;
        (end, prev)
    };
    let len = length(anchor, other);
    let nx = -(other[1] - anchor[1]) / len;
    let ny = (other[0] - anchor[0]) / len;
    Some((
        [anchor[0] + nx * half, anchor[1] + ny * half],
        [anchor[0] - nx * half, anchor[1] - ny * half],
    ))
}

fn wavy_polyline(
    spine: &[[f32; 2]],
    total_len: f32,
    amplitude: f32,
    wavelength: f32,
) -> Vec<[f32; 2]> {
    let half_cycles = (total_len / (wavelength * 0.5)).round().max(2.0);
    let samples = ((total_len / 1.5).ceil() as usize).clamp(16, 480);
    let mut out = Vec::with_capacity(samples + 1);
    for i in 0..=samples {
        let t = i as f32 / samples as f32;
        let dist = total_len * t;
        let (pt, dir) = sample_at_distance(spine, dist);
        let nx = -dir[1];
        let ny = dir[0];
        let wave = (PI * half_cycles * t).sin() * amplitude;
        out.push([pt[0] + nx * wave, pt[1] + ny * wave]);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_gpui_line(
    window: &mut Window,
    cx: &mut App,
    origin: Point<Pixels>,
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    line_style: LineStyle,
    arrow_path: ArrowPath,
    scale: f32,
    zoom: f32,
    style: Style,
) {
    let Some(plan) = build_line_render_plan(from, bends, to, line_style, arrow_path, style.size)
    else {
        return;
    };
    let dimension = match &plan {
        LineRenderPlan::BarEnds { spine, .. } => {
            let screen_len = polyline_length(spine);
            let px_len = (screen_len / zoom.max(0.01) * scale).round() as u32;
            (px_len > 0).then(|| (dimension_anchor(spine, style.size, zoom), format!("{px_len} px")))
        }
        _ => None,
    };
    paint_gpui_line_plan(window, origin, plan, style.size, rgb(style.color));
    if let Some((center, label)) = dimension {
        paint_gpui_dimension_pill(window, cx, origin, center, &label, zoom, style.color);
    }
}

fn dimension_anchor(spine: &[[f32; 2]], stroke_size: f32, unit_scale: f32) -> [f32; 2] {
    let total = polyline_length(spine);
    let (mid, dir) = sample_at_distance(spine, total * 0.5);
    let mut nx = -dir[1];
    let mut ny = dir[0];
    if ny > 0.0 {
        nx = -nx;
        ny = -ny;
    }
    let offset = (stroke_size * 0.5 + 14.0 * unit_scale).max(12.0 * unit_scale);
    [mid[0] + nx * offset, mid[1] + ny * offset]
}

fn paint_gpui_dimension_pill(
    window: &mut Window,
    cx: &mut App,
    origin: Point<Pixels>,
    center: [f32; 2],
    label: &str,
    zoom: f32,
    color_rgb: u32,
) {
    let font_size = px((11.0 * zoom).clamp(9.0, 16.0));
    let fg = rgb(contrast_rgb(color_rgb));
    let run = TextRun {
        len: label.len(),
        font: font(".SystemUIFont").bold(),
        color: fg.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(SharedString::from(label.to_string()), font_size, &[run], None);
    let lh = line.ascent + line.descent;
    let pad_x = px((5.0 * zoom).clamp(4.0, 8.0));
    let pad_y = px((2.0 * zoom).clamp(1.5, 4.0));
    let pw = line.width() + pad_x * 2.;
    let ph = lh + pad_y * 2.;
    let c = gpui_pt(origin, center);
    let bounds = Bounds::new(point(c.x - pw / 2., c.y - ph / 2.), size(pw, ph));
    window.paint_quad(fill(bounds, rgb(color_rgb)).corner_radii(ph / 2.));
    let _ = line.paint(
        point(bounds.origin.x + pad_x, bounds.origin.y + pad_y),
        lh,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

fn paint_gpui_line_plan(
    window: &mut Window,
    origin: Point<Pixels>,
    plan: LineRenderPlan,
    stroke_size: f32,
    color: gpui_kit::Rgba,
) {
    let stroke_polyline = |window: &mut Window, pts: &[[f32; 2]], width: f32| {
        if pts.len() < 2 {
            return;
        }
        let mut line = PathBuilder::stroke(px(width));
        line.move_to(gpui_pt(origin, pts[0]));
        for pt in &pts[1..] {
            line.line_to(gpui_pt(origin, *pt));
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, color);
        }
    };
    let paint_dot = |window: &mut Window, pt: [f32; 2], radius: f32| {
        let center = gpui_pt(origin, pt);
        let r = px(radius);
        window.paint_quad(
            fill(
                Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.)),
                color,
            )
            .corner_radii(r),
        );
    };
    match plan {
        LineRenderPlan::Solid { spine } => stroke_polyline(window, &spine, stroke_size),
        LineRenderPlan::Segments { segments } => {
            for (a, b) in segments {
                stroke_polyline(window, &[a, b], stroke_size);
            }
        }
        LineRenderPlan::Dots { centers, radius } => {
            for pt in centers {
                paint_dot(window, pt, radius);
            }
        }
        LineRenderPlan::DashDot {
            segments,
            dots,
            dot_radius,
        } => {
            for (a, b) in segments {
                stroke_polyline(window, &[a, b], stroke_size);
            }
            for pt in dots {
                paint_dot(window, pt, dot_radius);
            }
        }
        LineRenderPlan::Double {
            left,
            right,
            stroke_width,
        } => {
            stroke_polyline(window, &left, stroke_width);
            stroke_polyline(window, &right, stroke_width);
        }
        LineRenderPlan::DotEnds {
            spine,
            start,
            end,
            radius,
        } => {
            stroke_polyline(window, &spine, stroke_size);
            paint_dot(window, start, radius);
            paint_dot(window, end, radius);
        }
        LineRenderPlan::BarEnds {
            spine,
            start_bar,
            end_bar,
        } => {
            stroke_polyline(window, &spine, stroke_size);
            stroke_polyline(window, &[start_bar.0, start_bar.1], stroke_size);
            stroke_polyline(window, &[end_bar.0, end_bar.1], stroke_size);
        }
    }
}

/// Paints a compact vector icon of `line_style` inside `bounds` for toolbars.
pub(crate) fn paint_line_style_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    line_style: LineStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let pad_x = (w * 0.12).max(1.5);
    let y = h * 0.5;
    let from = [pad_x, y];
    let to = [w - pad_x, y];
    let spine = [from, to];
    let total_len = length(from, to);
    if total_len < 2.0 {
        return;
    }
    let stroke = 1.6;
    let plan = match line_style {
        LineStyle::Solid => LineRenderPlan::Solid {
            spine: spine.to_vec(),
        },
        LineStyle::Dashed => LineRenderPlan::Segments {
            segments: dashed_segments(&spine, 3.6, 2.4),
        },
        LineStyle::Dotted => LineRenderPlan::Dots {
            centers: sample_dots(&spine, total_len, 3.6),
            radius: 1.15,
        },
        LineStyle::DashDot => {
            let (segments, dots) = dash_dot_pattern(&spine, total_len, 4.4, 2.4);
            LineRenderPlan::DashDot {
                segments,
                dots,
                dot_radius: 1.1,
            }
        }
        LineStyle::Double => {
            let (left, right) = offset_polylines(&spine, 1.8);
            LineRenderPlan::Double {
                left,
                right,
                stroke_width: 1.15,
            }
        }
        LineStyle::DotEnds => LineRenderPlan::DotEnds {
            spine: spine.to_vec(),
            start: from,
            end: to,
            radius: 2.3,
        },
        LineStyle::BarEnds => LineRenderPlan::BarEnds {
            spine: spine.to_vec(),
            start_bar: ([from[0], y - 3.6], [from[0], y + 3.6]),
            end_bar: ([to[0], y - 3.6], [to[0], y + 3.6]),
        },
        LineStyle::Wavy => LineRenderPlan::Solid {
            spine: wavy_polyline(&spine, total_len, 2.4, 7.0),
        },
    };
    paint_gpui_line_plan(window, bounds.origin, plan, stroke, color);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stroke_line(
    pixmap: &mut Pixmap,
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    line_style: LineStyle,
    arrow_path: ArrowPath,
    scale: f32,
    style: Style,
) {
    let Some(plan) = build_line_render_plan(from, bends, to, line_style, arrow_path, style.size)
    else {
        return;
    };
    let mut paint = SkiaPaint::default();
    paint.set_color_rgba8(
        (style.color >> 16) as u8,
        (style.color >> 8) as u8,
        style.color as u8,
        255,
    );
    paint.anti_alias = true;
    let make_stroke = |width: f32| Stroke {
        width: (width * scale).max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let stroke_polyline = |pixmap: &mut Pixmap, pts: &[[f32; 2]], width: f32| {
        if pts.len() < 2 {
            return;
        }
        let mut line = SkiaPath::new();
        line.move_to(pts[0][0] * scale, pts[0][1] * scale);
        for pt in &pts[1..] {
            line.line_to(pt[0] * scale, pt[1] * scale);
        }
        if let Some(path) = line.finish() {
            pixmap.stroke_path(
                &path,
                &paint,
                &make_stroke(width),
                Transform::identity(),
                None,
            );
        }
    };
    let fill_dot = |pixmap: &mut Pixmap, pt: [f32; 2], radius: f32| {
        if let Some(circle) =
            SkiaPath::from_circle(pt[0] * scale, pt[1] * scale, (radius * scale).max(0.8))
        {
            pixmap.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
        }
    };
    match plan {
        LineRenderPlan::Solid { spine } => stroke_polyline(pixmap, &spine, style.size),
        LineRenderPlan::Segments { segments } => {
            for (a, b) in segments {
                stroke_polyline(pixmap, &[a, b], style.size);
            }
        }
        LineRenderPlan::Dots { centers, radius } => {
            for pt in centers {
                fill_dot(pixmap, pt, radius);
            }
        }
        LineRenderPlan::DashDot {
            segments,
            dots,
            dot_radius,
        } => {
            for (a, b) in segments {
                stroke_polyline(pixmap, &[a, b], style.size);
            }
            for pt in dots {
                fill_dot(pixmap, pt, dot_radius);
            }
        }
        LineRenderPlan::Double {
            left,
            right,
            stroke_width,
        } => {
            stroke_polyline(pixmap, &left, stroke_width);
            stroke_polyline(pixmap, &right, stroke_width);
        }
        LineRenderPlan::DotEnds {
            spine,
            start,
            end,
            radius,
        } => {
            stroke_polyline(pixmap, &spine, style.size);
            fill_dot(pixmap, start, radius);
            fill_dot(pixmap, end, radius);
        }
        LineRenderPlan::BarEnds {
            spine,
            start_bar,
            end_bar,
        } => {
            let px_len = (polyline_length(&spine) * scale).round() as u32;
            let anchor = dimension_anchor(&spine, style.size, 1.0);
            stroke_polyline(pixmap, &spine, style.size);
            stroke_polyline(pixmap, &[start_bar.0, start_bar.1], style.size);
            stroke_polyline(pixmap, &[end_bar.0, end_bar.1], style.size);
            if px_len > 0 {
                let label = format!("{px_len} px");
                let font_px = (11.0 * scale).max(9.0);
                let text_w = measure_line_width(&label, font_px);
                let pad_x = (5.0 * scale).max(4.0);
                let pad_y = (2.5 * scale).max(2.0);
                let pw = text_w + pad_x * 2.0;
                let ph = font_px * 1.25 + pad_y * 2.0;
                let cx_px = anchor[0] * scale;
                let cy_px = anchor[1] * scale;
                fill_rounded_rect(
                    pixmap,
                    cx_px - pw * 0.5,
                    cy_px - ph * 0.5,
                    pw,
                    ph,
                    ph * 0.5,
                    rgba(style.color),
                );
                draw_label(
                    pixmap,
                    cx_px,
                    cy_px,
                    &label,
                    font_px,
                    rgba(contrast_rgb(style.color)),
                    true,
                );
            }
        }
    }
}
