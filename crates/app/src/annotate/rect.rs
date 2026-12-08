//! Rectangle / shape style geometry, hit-testing, GPUI live painting, toolbar previews, and tiny-skia bake.

use std::f32::consts::TAU;

use gpui_kit::{Bounds, PathBuilder, Pixels, Point, Window, px, rgb};
use snapit_store::RectStyle;
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint as SkiaPaint, PathBuilder as SkiaPath, Pixmap, Stroke,
    Transform,
};

use super::arrow::dashed_segments;
use super::geom::{aabb, point_to_segment};
use super::paint::gpui_pt;
use super::{HIT_SLACK, Style};

const FILL_ALPHA_F32: f32 = 0.28;
const FILL_ALPHA_U8: u8 = 72;

fn rounded_rect_points(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Vec<[f32; 2]> {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    if r < 0.5 {
        return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    let steps = 6usize;
    let mut pts = Vec::with_capacity((steps + 1) * 4);
    let corners = [
        (x + w - r, y + r, -std::f32::consts::FRAC_PI_2, 0.0),
        (x + w - r, y + h - r, 0.0, std::f32::consts::FRAC_PI_2),
        (
            x + r,
            y + h - r,
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            x + r,
            y + r,
            std::f32::consts::PI,
            std::f32::consts::PI + std::f32::consts::FRAC_PI_2,
        ),
    ];
    for (cx, cy, a0, a1) in corners {
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let a = a0 + (a1 - a0) * t;
            pts.push([cx + r * a.cos(), cy + r * a.sin()]);
        }
    }
    pts
}

fn ellipse_points(x: f32, y: f32, w: f32, h: f32, segments: usize) -> Vec<[f32; 2]> {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let rx = w * 0.5;
    let ry = h * 0.5;
    (0..segments)
        .map(|i| {
            let a = TAU * (i as f32 / segments as f32);
            [cx + rx * a.cos(), cy + ry * a.sin()]
        })
        .collect()
}

pub(super) fn rect_hits(
    from: [f32; 2],
    to: [f32; 2],
    rect_style: RectStyle,
    stroke_size: f32,
    x: f32,
    y: f32,
) -> bool {
    let (bx, by, w, h) = aabb(from, to);
    let slack = (stroke_size / 2.0 + HIT_SLACK).max(8.0);
    match rect_style {
        RectStyle::FilledRect => {
            (bx - slack..=bx + w + slack).contains(&x)
                && (by - slack..=by + h + slack).contains(&y)
        }
        RectStyle::FilledEllipse => {
            let cx = bx + w * 0.5;
            let cy = by + h * 0.5;
            let rx = (w * 0.5 + slack).max(1.0);
            let ry = (h * 0.5 + slack).max(1.0);
            let nx = (x - cx) / rx;
            let ny = (y - cy) / ry;
            nx * nx + ny * ny <= 1.0
        }
        RectStyle::Ellipse => {
            let pts = ellipse_points(bx, by, w.max(1.0), h.max(1.0), 48);
            pts.iter().enumerate().any(|(ix, start)| {
                point_to_segment(x, y, *start, pts[(ix + 1) % pts.len()]) <= slack
            })
        }
        RectStyle::Outline | RectStyle::Rounded | RectStyle::Dashed => {
            let corners = [[bx, by], [bx + w, by], [bx + w, by + h], [bx, by + h]];
            corners.iter().enumerate().any(|(ix, start)| {
                point_to_segment(x, y, *start, corners[(ix + 1) % 4]) <= slack
            })
        }
    }
}

pub(super) fn paint_gpui_rect_styled(
    window: &mut Window,
    origin: Point<Pixels>,
    from: [f32; 2],
    to: [f32; 2],
    rect_style: RectStyle,
    style: Style,
) {
    let (x, y, w, h) = aabb(from, to);
    if w < 0.5 || h < 0.5 {
        return;
    }
    paint_gpui_rect_rgba(window, origin, x, y, w, h, rect_style, style.size, rgb(style.color));
}

#[allow(clippy::too_many_arguments)]
fn paint_gpui_rect_rgba(
    window: &mut Window,
    origin: Point<Pixels>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rect_style: RectStyle,
    stroke_size: f32,
    color: gpui_kit::Rgba,
) {
    let fill_polygon = |window: &mut Window, pts: &[[f32; 2]], alpha: f32| {
        if pts.len() < 3 {
            return;
        }
        let mut fill_color = color;
        fill_color.a *= alpha;
        let mut builder = PathBuilder::fill();
        builder.move_to(gpui_pt(origin, pts[0]));
        for pt in &pts[1..] {
            builder.line_to(gpui_pt(origin, *pt));
        }
        builder.close();
        if let Ok(path) = builder.build() {
            window.paint_path(path, fill_color);
        }
    };
    let stroke_closed = |window: &mut Window, pts: &[[f32; 2]], width: f32| {
        if pts.len() < 2 {
            return;
        }
        let mut builder = PathBuilder::stroke(px(width));
        builder.move_to(gpui_pt(origin, pts[0]));
        for pt in &pts[1..] {
            builder.line_to(gpui_pt(origin, *pt));
        }
        builder.close();
        if let Ok(path) = builder.build() {
            window.paint_path(path, color);
        }
    };
    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    match rect_style {
        RectStyle::Outline => stroke_closed(window, &corners, stroke_size),
        RectStyle::Rounded => {
            let radius = (w.min(h) * 0.18).clamp(4.0, 18.0);
            let pts = rounded_rect_points(x, y, w, h, radius);
            stroke_closed(window, &pts, stroke_size);
        }
        RectStyle::Ellipse => {
            let pts = ellipse_points(x, y, w, h, 48);
            stroke_closed(window, &pts, stroke_size);
        }
        RectStyle::Dashed => {
            let dash = (stroke_size * 2.8).max(8.0);
            let gap = (stroke_size * 2.0).max(5.5);
            let loop_pts = [corners[0], corners[1], corners[2], corners[3], corners[0]];
            for (a, b) in dashed_segments(&loop_pts, dash, gap) {
                let mut seg = PathBuilder::stroke(px(stroke_size));
                seg.move_to(gpui_pt(origin, a));
                seg.line_to(gpui_pt(origin, b));
                if let Ok(path) = seg.build() {
                    window.paint_path(path, color);
                }
            }
        }
        RectStyle::FilledRect => {
            fill_polygon(window, &corners, FILL_ALPHA_F32);
            stroke_closed(window, &corners, stroke_size);
        }
        RectStyle::FilledEllipse => {
            let pts = ellipse_points(x, y, w, h, 48);
            fill_polygon(window, &pts, FILL_ALPHA_F32);
            stroke_closed(window, &pts, stroke_size);
        }
    }
}

/// Paints a compact vector icon of `rect_style` inside `bounds` for toolbars.
pub(crate) fn paint_rect_style_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    rect_style: RectStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let pad_x = (w * 0.14).max(2.0);
    let pad_y = (h * 0.16).max(2.0);
    let rw = (w - pad_x * 2.0).max(4.0);
    let rh = (h - pad_y * 2.0).max(4.0);
    match rect_style {
        RectStyle::Dashed => {
            let corners = [
                [pad_x, pad_y],
                [pad_x + rw, pad_y],
                [pad_x + rw, pad_y + rh],
                [pad_x, pad_y + rh],
                [pad_x, pad_y],
            ];
            for (a, b) in dashed_segments(&corners, 3.0, 2.0) {
                let mut seg = PathBuilder::stroke(px(1.5));
                seg.move_to(gpui_pt(bounds.origin, a));
                seg.line_to(gpui_pt(bounds.origin, b));
                if let Ok(path) = seg.build() {
                    window.paint_path(path, color);
                }
            }
        }
        RectStyle::Rounded => {
            let pts = rounded_rect_points(pad_x, pad_y, rw, rh, 3.2);
            let mut builder = PathBuilder::stroke(px(1.5));
            builder.move_to(gpui_pt(bounds.origin, pts[0]));
            for pt in &pts[1..] {
                builder.line_to(gpui_pt(bounds.origin, *pt));
            }
            builder.close();
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        }
        _ => paint_gpui_rect_rgba(
            window,
            bounds.origin,
            pad_x,
            pad_y,
            rw,
            rh,
            rect_style,
            1.5,
            color,
        ),
    }
}

pub(super) fn stroke_rect_styled(
    pixmap: &mut Pixmap,
    from: [f32; 2],
    to: [f32; 2],
    rect_style: RectStyle,
    scale: f32,
    style: Style,
) {
    let (x, y, w, h) = aabb(from, to);
    if w < 0.5 || h < 0.5 {
        return;
    }
    let r = (style.color >> 16) as u8;
    let g = (style.color >> 8) as u8;
    let b = style.color as u8;
    let mut stroke_paint = SkiaPaint::default();
    stroke_paint.set_color_rgba8(r, g, b, 255);
    stroke_paint.anti_alias = true;
    let mut fill_paint = SkiaPaint::default();
    fill_paint.set_color_rgba8(r, g, b, FILL_ALPHA_U8);
    fill_paint.anti_alias = true;
    let stroke = Stroke {
        width: (style.size * scale).max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let build_closed = |pts: &[[f32; 2]]| -> Option<tiny_skia::Path> {
        let mut path = SkiaPath::new();
        path.move_to(pts[0][0] * scale, pts[0][1] * scale);
        for pt in &pts[1..] {
            path.line_to(pt[0] * scale, pt[1] * scale);
        }
        path.close();
        path.finish()
    };
    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    match rect_style {
        RectStyle::Outline => {
            if let Some(path) = build_closed(&corners) {
                pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
            }
        }
        RectStyle::Rounded => {
            let radius = (w.min(h) * 0.18).clamp(4.0, 18.0);
            let pts = rounded_rect_points(x, y, w, h, radius);
            if let Some(path) = build_closed(&pts) {
                pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
            }
        }
        RectStyle::Ellipse => {
            let pts = ellipse_points(x, y, w, h, 64);
            if let Some(path) = build_closed(&pts) {
                pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
            }
        }
        RectStyle::Dashed => {
            let dash = (style.size * 2.8).max(8.0);
            let gap = (style.size * 2.0).max(5.5);
            let loop_pts = [corners[0], corners[1], corners[2], corners[3], corners[0]];
            for (a, b) in dashed_segments(&loop_pts, dash, gap) {
                let mut seg = SkiaPath::new();
                seg.move_to(a[0] * scale, a[1] * scale);
                seg.line_to(b[0] * scale, b[1] * scale);
                if let Some(path) = seg.finish() {
                    pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
                }
            }
        }
        RectStyle::FilledRect => {
            if let Some(path) = build_closed(&corners) {
                pixmap.fill_path(&path, &fill_paint, FillRule::Winding, Transform::identity(), None);
                pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
            }
        }
        RectStyle::FilledEllipse => {
            let pts = ellipse_points(x, y, w, h, 64);
            if let Some(path) = build_closed(&pts) {
                pixmap.fill_path(&path, &fill_paint, FillRule::Winding, Transform::identity(), None);
                pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
            }
        }
    }
}
