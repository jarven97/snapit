use std::ops::Range;

use gpui_kit::{
    App, Bounds, Hsla, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun,
    UnderlineStyle, Window, fill, font, point, px, rgb, size,
};
use snapit_store::{ArrowPath, ArrowStyle};

use super::arrow::*;
use super::mosaic::*;
use super::{HANDLE_SIZE, Layer, Shape, Style, aabb, utf16_range_to_byte};

pub(crate) fn paint_layer(
    layer: &Layer,
    origin: Point<Pixels>,
    scale: f32,
    source: Option<MosaicSource<'_>>,
    mosaics: &mut MosaicCache,
    window: &mut Window,
    cx: &mut App,
) {
    paint_layer_zoomed(layer, origin, scale, 1.0, source, mosaics, window, cx);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_layer_zoomed(
    layer: &Layer,
    origin: Point<Pixels>,
    scale: f32,
    zoom: f32,
    source: Option<MosaicSource<'_>>,
    mosaics: &mut MosaicCache,
    window: &mut Window,
    cx: &mut App,
) {
    paint_layer_zoomed_clipped(
        layer,
        origin,
        scale,
        zoom,
        [
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::INFINITY,
        ],
        source,
        mosaics,
        window,
        cx,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_layer_zoomed_clipped(
    layer: &Layer,
    origin: Point<Pixels>,
    scale: f32,
    zoom: f32,
    clip: [f32; 4],
    source: Option<MosaicSource<'_>>,
    mosaics: &mut MosaicCache,
    window: &mut Window,
    cx: &mut App,
) {
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    let z = |p: [f32; 2]| [p[0] * zoom, p[1] * zoom];
    // Full-resolution sources predate the explicit preview ratio and inherit
    // the capture's layout scale. Downscaled tile sources already carry the
    // correct `tile.width * layout_scale / snapshot.width` ratio.
    let source = source.map(|source| source.for_paint(scale));
    let typing = layer.is_typing();
    // Only the draft can be last, and only a draft ever gets a caret; skip
    // counting the shapes when nothing is being typed.
    let last = if typing {
        layer.visible().count().saturating_sub(1)
    } else {
        usize::MAX
    };
    for (ix, shape) in layer.visible().enumerate() {
        if !shape.intersects(clip) {
            continue;
        }
        match shape {
            Shape::Rect { from, to, style } => {
                if let Some(bounds) = gpui_aabb(origin, z(*from), z(*to)) {
                    stroke_gpui_rect(window, bounds, px(style.size * zoom), rgb(style.color));
                }
            }
            Shape::Arrow {
                from,
                to,
                bends,
                arrow_style,
                arrow_path,
                style,
            } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                if bends.is_empty() {
                    paint_gpui_arrow(
                        window,
                        origin,
                        z(*from),
                        &[],
                        z(*to),
                        *arrow_style,
                        *arrow_path,
                        scaled,
                    );
                } else {
                    let scaled_bends: Vec<[f32; 2]> = bends.iter().map(|pt| z(*pt)).collect();
                    paint_gpui_arrow(
                        window,
                        origin,
                        z(*from),
                        &scaled_bends,
                        z(*to),
                        *arrow_style,
                        *arrow_path,
                        scaled,
                    );
                }
            }
            Shape::Line { from, to, style } => paint_gpui_pen(
                window,
                origin,
                &[*from, *to],
                zoom,
                px(style.size * zoom),
                rgb(style.color),
            ),
            Shape::Pen { points, style } => paint_gpui_pen(
                window,
                origin,
                points,
                zoom,
                px(style.size * zoom),
                rgb(style.color),
            ),
            Shape::Mosaic { from, to, style } => {
                if let Some(source) = source {
                    let (x, y, w, h) = aabb(*from, *to);
                    let left = x.max(clip[0]);
                    let top = y.max(clip[1]);
                    let right = (x + w).min(clip[2]);
                    let bottom = (y + h).min(clip[3]);
                    if right <= left || bottom <= top {
                        continue;
                    }
                    let clip_band = quantize_mosaic_clip(clip);
                    let key = MosaicKey::new(ix, *from, *to, style.size, scale, clip_band, source);
                    let blocks = mosaics.blocks(key, || {
                        mosaic_blocks(*from, *to, style.size, source, clip_band)
                    });
                    paint_gpui_mosaic_zoomed(window, origin, &blocks, zoom);
                }
            }
            Shape::Text { at, text, style } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                let active_draft = typing && ix == last;
                let marked = if active_draft {
                    layer.marked_byte_range()
                } else {
                    None
                };
                paint_gpui_text(
                    window,
                    cx,
                    origin,
                    z(*at),
                    text,
                    marked,
                    active_draft,
                    scaled,
                );
            }
            Shape::Step { at, number, style } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                paint_gpui_step(window, cx, origin, z(*at), *number, scaled);
            }
        }
    }
    // The picked annotation gets a live-only outline; `bake` never sees it.
    // Shapes that already show their own bounds skip it to avoid a second
    // rectangle on top of the drawing.
    let picked = layer.shows_pick();
    if picked
        && let Some(shape) = layer
            .selected
            .and_then(|ix| layer.shapes.get(ix))
            .filter(|shape| shape.shows_bounds_outline() && shape.intersects(clip))
    {
        let (x, y, w, h) = shape.bounds();
        let outline = Bounds::new(
            point(origin.x + px(x * zoom), origin.y + px(y * zoom)),
            size(px(w * zoom), px(h * zoom)),
        );
        stroke_gpui_box(window, outline, rgb(0x3B82F6), px(1.));
    }
    // Grab points for the second-pass edit; live only, like the outline. Only
    // a picked shape has any, so this doubles as the pick check.
    let handles = layer.selected_handles();
    if !handles.is_empty() {
        for (kind, at) in handles {
            if at[0] < clip[0] || at[0] > clip[2] || at[1] < clip[1] || at[1] > clip[3] {
                continue;
            }
            let center = point(origin.x + px(at[0] * zoom), origin.y + px(at[1] * zoom));
            if kind.is_bend() {
                let r = px(HANDLE_SIZE * 0.55);
                let outer = Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
                let inner_r = px((HANDLE_SIZE * 0.55 - 1.5).max(1.5));
                let inner = Bounds::new(
                    point(center.x - inner_r, center.y - inner_r),
                    size(inner_r * 2., inner_r * 2.),
                );
                window.paint_quad(fill(outer, rgb(0x3B82F6)).corner_radii(r));
                window.paint_quad(fill(inner, rgb(0xFFFFFF)).corner_radii(inner_r));
            } else {
                let box_ = Bounds::new(
                    point(
                        center.x - px(HANDLE_SIZE / 2.0),
                        center.y - px(HANDLE_SIZE / 2.0),
                    ),
                    size(px(HANDLE_SIZE), px(HANDLE_SIZE)),
                );
                window.paint_quad(fill(box_, rgb(0xFFFFFF)));
                stroke_gpui_box(window, box_, rgb(0x3B82F6), px(1.));
            }
        }
    }
    // While placing a multi-bend arrow, show placed anchor waypoints clearly.
    if layer.is_drawing_multi_arrow()
        && let Some(Shape::Arrow { from, bends, .. }) = layer.draft.as_ref()
    {
        for at in std::iter::once(from).chain(bends.iter()) {
            if at[0] < clip[0] || at[0] > clip[2] || at[1] < clip[1] || at[1] > clip[3] {
                continue;
            }
            let center = point(origin.x + px(at[0] * zoom), origin.y + px(at[1] * zoom));
            let r = px(HANDLE_SIZE * 0.5);
            let outer = Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
            let inner_r = px((HANDLE_SIZE * 0.5 - 1.5).max(1.5));
            let inner = Bounds::new(
                point(center.x - inner_r, center.y - inner_r),
                size(inner_r * 2., inner_r * 2.),
            );
            window.paint_quad(fill(outer, rgb(0x3B82F6)).corner_radii(r));
            window.paint_quad(fill(inner, rgb(0xFFFFFF)).corner_radii(inner_r));
        }
    }
}

/// Live-only rectangle outline, shared by the picked-shape highlight and the
/// text editing frame. Neither is part of the baked screenshot.
fn stroke_gpui_box(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    color: gpui_kit::Rgba,
    width: Pixels,
) {
    let mut path = PathBuilder::stroke(width);
    path.move_to(bounds.origin);
    path.line_to(point(bounds.origin.x + bounds.size.width, bounds.origin.y));
    path.line_to(point(
        bounds.origin.x + bounds.size.width,
        bounds.origin.y + bounds.size.height,
    ));
    path.line_to(point(bounds.origin.x, bounds.origin.y + bounds.size.height));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Editing frame around the in-progress text. Its width comes from the shaped
/// line, so CJK glyphs, emoji and an empty draft all fit; the extra room on
/// the right leaves space for the caret.
pub(super) fn text_edit_box(pos: Point<Pixels>, text_width: Pixels, font_size: Pixels) -> Bounds<Pixels> {
    let pad = px(4.);
    let width = px(text_width.as_f32().max(6.0)) + pad * 2. + px(2.);
    let height = font_size * 1.25 + pad * 2.;
    Bounds::new(point(pos.x - pad, pos.y - pad), size(width, height))
}

#[allow(clippy::too_many_arguments)]
fn paint_gpui_arrow(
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

fn paint_gpui_pen(
    window: &mut Window,
    origin: Point<Pixels>,
    points: &[[f32; 2]],
    zoom: f32,
    stroke: Pixels,
    color: gpui_kit::Rgba,
) {
    let scaled = |pt: [f32; 2]| [pt[0] * zoom, pt[1] * zoom];
    match points {
        [] => {}
        [only] => {
            let r = stroke / 2.;
            let center = gpui_pt(origin, scaled(*only));
            window.paint_quad(
                fill(
                    Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.)),
                    color,
                )
                .corner_radii(r),
            );
        }
        points => {
            let mut builder = PathBuilder::stroke(stroke);
            builder.move_to(gpui_pt(origin, scaled(points[0])));
            for point in &points[1..] {
                builder.line_to(gpui_pt(origin, scaled(*point)));
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        }
    }
}

pub fn draft_text_bounds_for_range(
    layer: &Layer,
    range_utf16: Range<usize>,
    origin: Point<Pixels>,
    zoom: f32,
    window: &Window,
) -> Option<Bounds<Pixels>> {
    let at = layer.draft_origin()?;
    let text = layer.draft_text()?;
    let style = layer.draft_style()?;
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    let font_size = px(style.size * zoom);
    let line_height = font_size * 1.25;
    let base = point(origin.x + px(at[0] * zoom), origin.y + px(at[1] * zoom));
    if text.is_empty() {
        return Some(Bounds::new(base, size(px(1.), line_height)));
    }
    let byte_range = utf16_range_to_byte(text, range_utf16);
    let run = TextRun {
        len: text.len(),
        font: font(".SystemUIFont"),
        color: Hsla::from(rgb(style.color)),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        font_size,
        &[run],
        None,
    );
    let start_x = line.x_for_index(byte_range.start);
    let end_x = line.x_for_index(byte_range.end);
    let width = (end_x - start_x).max(px(1.));
    Some(Bounds::new(
        point(base.x + start_x, base.y),
        size(width, line_height),
    ))
}

pub(super) fn text_runs(shown: &str, marked: Option<Range<usize>>, color: Hsla) -> Vec<TextRun> {
    let plain = |len: usize| TextRun {
        len,
        font: font(".SystemUIFont"),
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
            font: font(".SystemUIFont"),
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
fn paint_gpui_text(
    window: &mut Window,
    cx: &mut App,
    origin: Point<Pixels>,
    at: [f32; 2],
    text: &str,
    marked: Option<Range<usize>>,
    caret: bool,
    style: Style,
) {
    let pos = gpui_pt(origin, at);
    let font_size = px(style.size);
    let color = rgb(style.color);
    let shown = if text.is_empty() {
        if caret { " " } else { return }
    } else {
        text
    };
    let runs = text_runs(
        shown,
        if text.is_empty() { None } else { marked },
        color.into(),
    );
    let line = window.text_system().shape_line(
        SharedString::from(shown.to_string()),
        font_size,
        &runs,
        None,
    );
    // The frame is drawn under the glyphs and only while this draft is being
    // edited; it is never part of the exported image.
    if caret {
        stroke_gpui_box(
            window,
            text_edit_box(pos, line.width(), font_size),
            rgb(0x3B82F6),
            px(1.),
        );
    }
    let _ = line.paint(pos, font_size * 1.25, TextAlign::Left, None, window, cx);
    if caret {
        let caret_x = pos.x
            + if text.is_empty() {
                px(0.)
            } else {
                line.width()
            };
        window.paint_quad(fill(
            Bounds::new(point(caret_x, pos.y), size(px(1.5), font_size * 1.2)),
            color,
        ));
    }
}

fn paint_gpui_step(
    window: &mut Window,
    cx: &mut App,
    origin: Point<Pixels>,
    at: [f32; 2],
    number: u32,
    style: Style,
) {
    let r = px(style.size);
    let color = rgb(style.color);
    let center = gpui_pt(origin, at);
    let bounds = Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
    window.paint_quad(fill(bounds, color).corner_radii(r));
    let label = number.to_string();
    let run = TextRun {
        len: label.len(),
        font: font(".SystemUIFont").bold(),
        color: rgb(0xFFFFFF).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let font_size = px((style.size * 0.9).max(8.0));
    let line = window
        .text_system()
        .shape_line(label.into(), font_size, &[run], None);
    let line_height = line.ascent + line.descent;
    let cap_height = line
        .runs
        .first()
        .map(|run| window.text_system().cap_height(run.font_id, font_size))
        .filter(|height| *height > px(0.))
        .unwrap_or(font_size * 0.72);
    let text_origin = point(
        center.x - line.width() / 2.,
        center.y + cap_height / 2. - line.ascent,
    );
    let _ = line.paint(text_origin, line_height, TextAlign::Left, None, window, cx);
}

fn stroke_gpui_rect(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    stroke: Pixels,
    color: gpui_kit::Rgba,
) {
    let mut builder = PathBuilder::stroke(stroke);
    builder.move_to(bounds.origin);
    builder.line_to(point(bounds.origin.x + bounds.size.width, bounds.origin.y));
    builder.line_to(point(
        bounds.origin.x + bounds.size.width,
        bounds.origin.y + bounds.size.height,
    ));
    builder.line_to(point(bounds.origin.x, bounds.origin.y + bounds.size.height));
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn gpui_pt(origin: Point<Pixels>, p: [f32; 2]) -> Point<Pixels> {
    point(origin.x + px(p[0]), origin.y + px(p[1]))
}

fn gpui_aabb(origin: Point<Pixels>, from: [f32; 2], to: [f32; 2]) -> Option<Bounds<Pixels>> {
    let (x, y, w, h) = aabb(from, to);
    if w < 0.5 || h < 0.5 {
        return None;
    }
    Some(Bounds::new(
        point(origin.x + px(x), origin.y + px(y)),
        size(px(w), px(h)),
    ))
}
