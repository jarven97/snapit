//! GPUI canvas painting for annotation arrows and toolbar style/path previews.

use gpui_kit::{
    Bounds, PathBuilder, Pixels, Point, Window, fill, point, px, rgb, size,
};
use snapit_store::{ArrowPath, ArrowStyle};

use super::arrow::{
    ArrowRenderPlan, arrow_geometry, arrow_spine_points, build_arrow_render_plan, dashed_segments,
    spine_end_head,
};
use super::paint::gpui_pt;
use super::Style;

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_gpui_arrow(
    window: &mut Window,
    origin: Point<Pixels>,
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    arrow_style: ArrowStyle,
    arrow_path: ArrowPath,
    style: Style,
) {
    paint_gpui_arrow_rgba(
        window,
        origin,
        from,
        bends,
        to,
        arrow_style,
        arrow_path,
        style.size,
        rgb(style.color),
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_gpui_arrow_rgba(
    window: &mut Window,
    origin: Point<Pixels>,
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    arrow_style: ArrowStyle,
    arrow_path: ArrowPath,
    stroke_size: f32,
    color: gpui_kit::Rgba,
) {
    let Some(plan) =
        build_arrow_render_plan(from, bends, to, arrow_style, arrow_path, stroke_size)
    else {
        return;
    };
    let stroke_polyline = |window: &mut Window, pts: &[[f32; 2]]| {
        if pts.len() < 2 {
            return;
        }
        let mut line = PathBuilder::stroke(px(stroke_size));
        line.move_to(gpui_pt(origin, pts[0]));
        for pt in &pts[1..] {
            line.line_to(gpui_pt(origin, *pt));
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, color);
        }
    };
    let fill_tri = |window: &mut Window, tip: [f32; 2], head: [[f32; 2]; 2]| {
        let mut fill_head = PathBuilder::fill();
        fill_head.move_to(gpui_pt(origin, tip));
        fill_head.line_to(gpui_pt(origin, head[0]));
        fill_head.line_to(gpui_pt(origin, head[1]));
        fill_head.close();
        if let Ok(path) = fill_head.build() {
            window.paint_path(path, color);
        }
    };
    let stroke_tri = |window: &mut Window, tip: [f32; 2], head: [[f32; 2]; 2]| {
        let mut tri = PathBuilder::stroke(px(stroke_size));
        tri.move_to(gpui_pt(origin, tip));
        tri.line_to(gpui_pt(origin, head[0]));
        tri.line_to(gpui_pt(origin, head[1]));
        tri.close();
        if let Ok(path) = tri.build() {
            window.paint_path(path, color);
        }
    };
    match plan {
        ArrowRenderPlan::Classic { shaft, tip, head } => {
            stroke_polyline(window, &shaft);
            fill_tri(window, tip, head);
        }
        ArrowRenderPlan::Hollow { shaft, tip, head } => {
            stroke_polyline(window, &shaft);
            stroke_tri(window, tip, head);
        }
        ArrowRenderPlan::Tapered { polygon } => {
            let mut fill_body = PathBuilder::fill();
            fill_body.move_to(gpui_pt(origin, polygon[0]));
            for pt in &polygon[1..] {
                fill_body.line_to(gpui_pt(origin, *pt));
            }
            fill_body.close();
            if let Ok(path) = fill_body.build() {
                window.paint_path(path, color);
            }
        }
        ArrowRenderPlan::Barbed {
            shaft,
            tip,
            head,
            notch,
        } => {
            stroke_polyline(window, &shaft);
            let mut barbed = PathBuilder::fill();
            barbed.move_to(gpui_pt(origin, tip));
            barbed.line_to(gpui_pt(origin, head[0]));
            barbed.line_to(gpui_pt(origin, notch));
            barbed.line_to(gpui_pt(origin, head[1]));
            barbed.close();
            if let Ok(path) = barbed.build() {
                window.paint_path(path, color);
            }
        }
        ArrowRenderPlan::Open { spine, tip, head } => {
            stroke_polyline(window, &spine);
            let mut chevron = PathBuilder::stroke(px(stroke_size));
            chevron.move_to(gpui_pt(origin, head[0]));
            chevron.line_to(gpui_pt(origin, tip));
            chevron.line_to(gpui_pt(origin, head[1]));
            if let Ok(path) = chevron.build() {
                window.paint_path(path, color);
            }
        }
        ArrowRenderPlan::Dashed {
            segments,
            tip,
            head,
        } => {
            for (a, b) in segments {
                let mut seg = PathBuilder::stroke(px(stroke_size));
                seg.move_to(gpui_pt(origin, a));
                seg.line_to(gpui_pt(origin, b));
                if let Ok(path) = seg.build() {
                    window.paint_path(path, color);
                }
            }
            fill_tri(window, tip, head);
        }
        ArrowRenderPlan::Dot {
            shaft,
            dot,
            dot_radius,
            tip,
            head,
        } => {
            stroke_polyline(window, &shaft);
            let center = gpui_pt(origin, dot);
            let r = px(dot_radius);
            window.paint_quad(
                fill(
                    Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.)),
                    color,
                )
                .corner_radii(r),
            );
            fill_tri(window, tip, head);
        }
        ArrowRenderPlan::Double {
            shaft,
            end_tip,
            end_head,
            start_tip,
            start_head,
        } => {
            stroke_polyline(window, &shaft);
            fill_tri(window, end_tip, end_head);
            fill_tri(window, start_tip, start_head);
        }
        ArrowRenderPlan::HollowDouble {
            shaft,
            end_tip,
            end_head,
            start_tip,
            start_head,
        } => {
            stroke_polyline(window, &shaft);
            stroke_tri(window, end_tip, end_head);
            stroke_tri(window, start_tip, start_head);
        }
    }
}

/// Paints a compact vector icon of `arrow_style` inside `bounds` for toolbars.
pub(crate) fn paint_arrow_style_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    arrow_style: ArrowStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let pad_x = (w * 0.14).max(1.5);
    let pad_y = (h * 0.22).max(2.0);
    let from = [pad_x, h - pad_y];
    let to = [w - pad_x, pad_y];
    match arrow_style {
        ArrowStyle::Dashed => {
            let Some((shaft, head)) = arrow_geometry(from, to, 6.2) else {
                return;
            };
            for (a, b) in dashed_segments(&[from, shaft], 2.6, 2.0) {
                let mut seg = PathBuilder::stroke(px(1.5));
                seg.move_to(gpui_pt(bounds.origin, a));
                seg.line_to(gpui_pt(bounds.origin, b));
                if let Ok(path) = seg.build() {
                    window.paint_path(path, color);
                }
            }
            let mut tri = PathBuilder::fill();
            tri.move_to(gpui_pt(bounds.origin, to));
            tri.line_to(gpui_pt(bounds.origin, head[0]));
            tri.line_to(gpui_pt(bounds.origin, head[1]));
            tri.close();
            if let Ok(path) = tri.build() {
                window.paint_path(path, color);
            }
        }
        _ => paint_gpui_arrow_rgba(
            window,
            bounds.origin,
            from,
            &[],
            to,
            arrow_style,
            ArrowPath::Curve,
            1.6,
            color,
        ),
    }
}

/// Paints a compact vector icon of `arrow_path` (curve vs polyline) for toolbars.
pub(crate) fn paint_arrow_path_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    arrow_path: ArrowPath,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let from = [w * 0.15, h * 0.78];
    let bend = [w * 0.32, h * 0.22];
    let to = [w * 0.85, h * 0.32];
    let spine = arrow_spine_points(from, &[bend], to, arrow_path);
    let mut line = PathBuilder::stroke(px(1.6));
    line.move_to(gpui_pt(bounds.origin, spine[0]));
    for pt in &spine[1..] {
        line.line_to(gpui_pt(bounds.origin, *pt));
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }
    if let Some((tip, head)) = spine_end_head(&spine, 5.2) {
        let mut tri = PathBuilder::fill();
        tri.move_to(gpui_pt(bounds.origin, tip));
        tri.line_to(gpui_pt(bounds.origin, head[0]));
        tri.line_to(gpui_pt(bounds.origin, head[1]));
        tri.close();
        if let Ok(path) = tri.build() {
            window.paint_path(path, color);
        }
    }
}

