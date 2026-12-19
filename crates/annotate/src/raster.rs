
use snapit_core::{HdrImage, blend_hdr_srgb};
use snapit_core::{ImageSource, PixelRect, RgbaImage, WatermarkSpec};
use snapit_store::{ArrowPath, ArrowStyle, PenStyle};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint as SkiaPaint, PathBuilder as SkiaPath, Pixmap, Stroke,
    Transform,
};

use super::arrow::*;
use super::line::stroke_line;
use super::loupe::apply_loupe_hdr;
use super::loupe::{apply_loupe_rgba, stroke_loupe_chrome};
use super::mosaic_blur::apply_mosaic_hdr;
use super::mosaic_blur::apply_mosaic_rgba;
use super::rect::stroke_rect_styled;
use super::shape::pen_stroke_width;
use super::raster_text::draw_text_styled;
use super::spotlight::apply_spotlights_hdr;
use super::spotlight::{SpotlightItem, apply_spotlights_rgba, stroke_spotlight_border};
use super::step::draw_step_styled;
use super::{Shape, Style};

/// Rasterize committed shapes onto a cropped RGBA bitmap using a tight
/// dirty-rect overlay so large canvases do not clone or scan untouched pixels.
pub fn bake(image: &mut RgbaImage, shapes: &[Shape], scale: f32) {
    if shapes.is_empty() {
        return;
    }
    let scale = scale.max(0.01);
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return;
    }
    let spotlights: Vec<SpotlightItem> = shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Spotlight {
                from,
                to,
                spotlight_style,
                style,
            } => Some(SpotlightItem {
                from: *from,
                to: *to,
                style: *spotlight_style,
                opacity_pct: style.size,
            }),
            _ => None,
        })
        .collect();
    if !spotlights.is_empty() {
        apply_spotlights_rgba(image, &spotlights, scale);
    }
    let bounds = vector_pixel_bounds(shapes, scale, width, height);
    let mut layer = bounds.and_then(|rect| Pixmap::new(rect.width, rect.height));
    let mut has_vector = false;
    for shape in shapes {
        if let Shape::Mosaic {
            from,
            to,
            points,
            mosaic_style,
            style,
        } = shape
        {
            if has_vector
                && let (Some(layer), Some(bounds)) = (layer.as_mut(), bounds)
            {
                composite_pixmap_over_rgba(image, layer, bounds);
                layer.fill(tiny_skia::Color::TRANSPARENT);
                has_vector = false;
            }
            apply_mosaic_rgba(
                image.as_mut(),
                width,
                height,
                *from,
                *to,
                points,
                *mosaic_style,
                style.size,
                scale,
            );
            continue;
        }
        if let Shape::Loupe {
            source,
            lens,
            style,
        } = shape
        {
            if has_vector
                && let (Some(layer), Some(bounds)) = (layer.as_mut(), bounds)
            {
                composite_pixmap_over_rgba(image, layer, bounds);
                layer.fill(tiny_skia::Color::TRANSPARENT);
                has_vector = false;
            }
            apply_loupe_rgba(image, *source, *lens, style.size, scale);
        }
        let (Some(layer), Some(bounds)) = (layer.as_mut(), bounds) else {
            continue;
        };
        draw_vector_shape(layer, shape, bounds, scale);
        has_vector = true;
    }
    if has_vector
        && let (Some(layer), Some(bounds)) = (layer.as_ref(), bounds)
    {
        composite_pixmap_over_rgba(image, layer, bounds);
    }
}

/// Bake a bounded row range without materializing the full canvas.
pub fn bake_strip(
    source: &ImageSource,
    start: u32,
    rows: u32,
    shapes: &[Shape],
    watermark: &WatermarkSpec,
    scale: f32,
) -> anyhow::Result<RgbaImage> {
    use anyhow::ensure;
    ensure!(
        rows > 0 && start < source.height(),
        "annotation strip is out of bounds"
    );
    let rows = rows.min(source.height() - start);
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let padding = shapes
        .iter()
        .map(|shape| {
            let size = match shape {
                Shape::Text { style, .. } | Shape::Step { style, .. } => style.size * scale * 3.0,
                Shape::Rect { style, .. }
                | Shape::Arrow { style, .. }
                | Shape::Line { style, .. }
                | Shape::Pen { style, .. } => style.size * scale * 4.0 + 32.0,
                Shape::Loupe { style, .. } => style.size * scale * 2.0 + 16.0,
                Shape::Mosaic { .. } | Shape::Spotlight { .. } => 0.0,
            };
            size.ceil().max(64.0) as u32
        })
        .max()
        .unwrap_or(0);
    let output_end = start + rows;
    let mut read_start = start.saturating_sub(padding);
    let mut read_end = output_end.saturating_add(padding).min(source.height());
    for shape in shapes {
        let Shape::Mosaic { style, .. } = shape else {
            continue;
        };
        let (_, by, _, bh) = shape.bounds();
        let y = (by * scale).floor() as i32;
        let height = (bh * scale).ceil().max(1.0) as u32;
        let block = ((style.size * scale).round().max(2.0) as u32) as i64;
        let region_start = i64::from(y).max(0);
        let region_end = (i64::from(y) + i64::from(height)).clamp(0, i64::from(source.height()));
        if region_start < i64::from(output_end) && region_end > i64::from(start) {
            let first = if i64::from(start) <= region_start {
                region_start
            } else {
                region_start + (i64::from(start) - region_start) / block * block
            };
            let last = region_start + (i64::from(output_end - 1) - region_start) / block * block;
            read_start = read_start.min(first as u32);
            read_end = read_end.max((last + block).min(region_end) as u32);
        }
    }
    let mut strip = source.read_rows(read_start, read_end - read_start)?;
    let mut local_shapes = shapes.to_vec();
    for shape in &mut local_shapes {
        shape.shift(0.0, -(read_start as f32 / scale));
    }
    bake(&mut strip, &local_shapes, scale);
    if watermark.is_enabled() {
        let layer = watermark.rasterize_rows(
            source.width(),
            source.height(),
            read_start,
            read_end - read_start,
            scale,
        )?;
        layer.apply_sdr_mut(&mut strip);
    }
    let offset = start - read_start;
    Ok(image::imageops::crop_imm(&strip, 0, offset, source.width(), rows).to_image())
}

/// Bake annotations into linear HDR samples without an 8-bit intermediate,
/// allocating only the dirty rect covered by vector shapes.
pub fn bake_hdr(
    image: HdrImage,
    shapes: &[Shape],
    scale: f32,
) -> std::result::Result<HdrImage, String> {
    if shapes.is_empty() {
        return Ok(image);
    }
    let scale = scale.max(0.01);
    let width = image.width();
    let height = image.height();
    let reference_white = image.reference_white_nits();
    let sdr_white = image.sdr_white_nits();
    let bounds = vector_pixel_bounds(shapes, scale, width, height);
    let mut layer = match bounds {
        Some(rect) => Some(
            Pixmap::new(rect.width, rect.height)
                .ok_or_else(|| "cannot allocate HDR annotation layer".to_string())?,
        ),
        None => None,
    };
    let mut raw = image.into_bytes();
    let spotlights: Vec<SpotlightItem> = shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Spotlight {
                from,
                to,
                spotlight_style,
                style,
            } => Some(SpotlightItem {
                from: *from,
                to: *to,
                style: *spotlight_style,
                opacity_pct: style.size,
            }),
            _ => None,
        })
        .collect();
    if !spotlights.is_empty() {
        apply_spotlights_hdr(&mut raw, width, height, &spotlights, scale);
    }
    let mut has_vector = false;
    let flush_vector = |layer: &mut Pixmap, bounds: PixelRect, raw: &mut [u8]| {
        blend_hdr_srgb(
            raw,
            width,
            reference_white,
            sdr_white,
            bounds,
            layer.data().as_chunks::<4>().0.iter().map(|pixel| {
                let alpha = pixel[3];
                if alpha == 0 {
                    [0, 0, 0, 0]
                } else if alpha == 255 {
                    [pixel[0], pixel[1], pixel[2], 255]
                } else {
                    [
                        ((u16::from(pixel[0]) * 255 + u16::from(alpha) / 2) / u16::from(alpha))
                            .min(255) as u8,
                        ((u16::from(pixel[1]) * 255 + u16::from(alpha) / 2) / u16::from(alpha))
                            .min(255) as u8,
                        ((u16::from(pixel[2]) * 255 + u16::from(alpha) / 2) / u16::from(alpha))
                            .min(255) as u8,
                        alpha,
                    ]
                }
            }),
        );
        layer.fill(tiny_skia::Color::TRANSPARENT);
    };
    for shape in shapes {
        if let Shape::Mosaic {
            from,
            to,
            points,
            mosaic_style,
            style,
        } = shape
        {
            if has_vector
                && let (Some(layer), Some(bounds)) = (layer.as_mut(), bounds)
            {
                flush_vector(layer, bounds, &mut raw);
                has_vector = false;
            }
            apply_mosaic_hdr(
                &mut raw,
                width,
                height,
                *from,
                *to,
                points,
                *mosaic_style,
                style.size,
                scale,
            );
            continue;
        }
        if let Shape::Loupe {
            source,
            lens,
            style,
        } = shape
        {
            if has_vector
                && let (Some(layer), Some(bounds)) = (layer.as_mut(), bounds)
            {
                flush_vector(layer, bounds, &mut raw);
                has_vector = false;
            }
            apply_loupe_hdr(&mut raw, width, height, *source, *lens, style.size, scale);
        }
        let (Some(layer), Some(bounds)) = (layer.as_mut(), bounds) else {
            continue;
        };
        draw_vector_shape(layer, shape, bounds, scale);
        has_vector = true;
    }
    if has_vector
        && let (Some(layer), Some(bounds)) = (layer.as_mut(), bounds)
    {
        flush_vector(layer, bounds, &mut raw);
    }
    Ok(HdrImage::new(width, height, raw, reference_white).with_sdr_white(sdr_white))
}

fn vector_pixel_bounds(shapes: &[Shape], scale: f32, width: u32, height: u32) -> Option<PixelRect> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for shape in shapes {
        if matches!(shape, Shape::Mosaic { .. }) {
            continue;
        }
        let (x, y, w, h) = shape.bounds();
        let (x0, y0, x1, y1) = match shape {
            Shape::Text {
                at,
                text,
                style,
                ..
            } => {
                let font_px = (style.size * scale).max(8.0);
                let lines = text.split('\n').count().max(1) as f32;
                let longest = text
                    .split('\n')
                    .map(|l| l.chars().count())
                    .max()
                    .unwrap_or(1);
                let est_w = (longest as f32 * font_px * 1.5).max(font_px * 2.0);
                let pad = font_px * 1.5;
                (
                    at[0] * scale - pad,
                    at[1] * scale - pad,
                    at[0] * scale + est_w + pad,
                    at[1] * scale + lines * font_px * 1.5 + pad,
                )
            }
            _ => {
                let pad = (shape.style().size * scale).max(4.0) + 16.0;
                (
                    x * scale - pad,
                    y * scale - pad,
                    (x + w) * scale + pad,
                    (y + h) * scale + pad,
                )
            }
        };
        min_x = min_x.min(x0);
        min_y = min_y.min(y0);
        max_x = max_x.max(x1);
        max_y = max_y.max(y1);
    }
    if !min_x.is_finite() {
        return None;
    }
    let x0 = (min_x.floor() as i64).clamp(0, i64::from(width)) as u32;
    let y0 = (min_y.floor() as i64).clamp(0, i64::from(height)) as u32;
    let x1 = (max_x.ceil() as i64).clamp(0, i64::from(width)) as u32;
    let y1 = (max_y.ceil() as i64).clamp(0, i64::from(height)) as u32;
    (x1 > x0 && y1 > y0).then_some(PixelRect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

fn draw_vector_shape(layer: &mut Pixmap, shape: &Shape, bounds: PixelRect, scale: f32) {
    let mut local = shape.clone();
    local.shift(-(bounds.x as f32) / scale, -(bounds.y as f32) / scale);
    match &local {
        Shape::Rect {
            from,
            to,
            rect_style,
            style,
        } => stroke_rect_styled(layer, *from, *to, *rect_style, scale, *style),
        Shape::Arrow {
            from,
            to,
            bends,
            arrow_style,
            arrow_path,
            style,
        } => stroke_arrow(
            layer,
            *from,
            bends,
            *to,
            *arrow_style,
            *arrow_path,
            scale,
            *style,
        ),
        Shape::Line {
            from,
            to,
            bends,
            line_style,
            arrow_path,
            style,
        } => stroke_line(
            layer,
            *from,
            bends,
            *to,
            *line_style,
            *arrow_path,
            scale,
            *style,
        ),
        Shape::Pen {
            points,
            pen_style,
            style,
        } => stroke_pen(layer, points, *pen_style, scale, *style),
        Shape::Text {
            at,
            text,
            text_style,
            text_font,
            style,
        } => draw_text_styled(
            layer,
            *at,
            text,
            *text_style,
            *text_font,
            scale,
            style.size,
            style.color,
        ),
        Shape::Step {
            at,
            number,
            step_style,
            tail,
            style,
        } => draw_step_styled(
            layer,
            *at,
            *number,
            *step_style,
            *tail,
            scale,
            style.size,
            style.color,
        ),
        Shape::Spotlight {
            from,
            to,
            spotlight_style,
            ..
        } => stroke_spotlight_border(layer, *from, *to, *spotlight_style, scale),
        Shape::Loupe {
            source,
            lens,
            style,
        } => stroke_loupe_chrome(layer, *source, *lens, style.size, scale, *style),
        Shape::Mosaic { .. } => unreachable!(),
    }
}

fn composite_pixmap_over_rgba(image: &mut RgbaImage, layer: &Pixmap, bounds: PixelRect) {
    let img_w = image.width() as usize;
    let dst_raw: &mut [u8] = image.as_mut();
    let src_raw = layer.data();
    let bw = bounds.width as usize;
    let bh = bounds.height as usize;
    let bx = bounds.x as usize;
    let by = bounds.y as usize;
    for row in 0..bh {
        let src_row = &src_raw[row * bw * 4..(row + 1) * bw * 4];
        let dst_start = ((by + row) * img_w + bx) * 4;
        let dst_row = &mut dst_raw[dst_start..dst_start + bw * 4];
        for (dst, src) in dst_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_row.as_chunks::<4>().0)
        {
            let sa = u16::from(src[3]);
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                *dst = [src[0], src[1], src[2], 255];
                continue;
            }
            let da = u16::from(dst[3]);
            let inv = 255 - sa;
            if da == 255 {
                dst[0] = (u16::from(src[0]) + (u16::from(dst[0]) * inv + 127) / 255).min(255) as u8;
                dst[1] = (u16::from(src[1]) + (u16::from(dst[1]) * inv + 127) / 255).min(255) as u8;
                dst[2] = (u16::from(src[2]) + (u16::from(dst[2]) * inv + 127) / 255).min(255) as u8;
                dst[3] = 255;
            } else {
                let out_a = (sa + (da * inv + 127) / 255).min(255);
                if out_a == 0 {
                    *dst = [0, 0, 0, 0];
                    continue;
                }
                for c in 0..3 {
                    let d_pm = (u16::from(dst[c]) * da + 127) / 255;
                    let out_pm = u16::from(src[c]) + (d_pm * inv + 127) / 255;
                    dst[c] = ((out_pm * 255 + out_a / 2) / out_a).min(255) as u8;
                }
                dst[3] = out_a as u8;
            }
        }
    }
}

pub fn shift_shapes(shapes: &[Shape], dx: f32, dy: f32) -> Vec<Shape> {
    shapes
        .iter()
        .cloned()
        .map(|mut shape| {
            shape.shift(dx, dy);
            shape
        })
        .collect()
}


fn stroke_style(scale: f32, width: f32) -> Stroke {
    Stroke {
        width: (width * scale).max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

fn paint_color(color: u32) -> SkiaPaint<'static> {
    let [r, g, b, a] = rgba(color);
    let mut paint = SkiaPaint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint.anti_alias = true;
    paint
}

pub(super) fn rgba(color: u32) -> [u8; 4] {
    [(color >> 16) as u8, (color >> 8) as u8, color as u8, 255]
}



#[allow(clippy::too_many_arguments)]
fn stroke_arrow(
    pixmap: &mut Pixmap,
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    arrow_style: ArrowStyle,
    arrow_path: ArrowPath,
    scale: f32,
    style: Style,
) {
    let Some(plan) = build_arrow_render_plan(from, bends, to, arrow_style, arrow_path, style.size)
    else {
        return;
    };
    let paint = paint_color(style.color);
    let stroke = stroke_style(scale, style.size);
    let stroke_polyline = |pixmap: &mut Pixmap, pts: &[[f32; 2]]| {
        if pts.len() < 2 {
            return;
        }
        let mut line = SkiaPath::new();
        line.move_to(pts[0][0] * scale, pts[0][1] * scale);
        for pt in &pts[1..] {
            line.line_to(pt[0] * scale, pt[1] * scale);
        }
        if let Some(path) = line.finish() {
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    };
    let fill_tri = |pixmap: &mut Pixmap, tip: [f32; 2], head: [[f32; 2]; 2]| {
        let mut tri = SkiaPath::new();
        tri.move_to(tip[0] * scale, tip[1] * scale);
        tri.line_to(head[0][0] * scale, head[0][1] * scale);
        tri.line_to(head[1][0] * scale, head[1][1] * scale);
        tri.close();
        if let Some(path) = tri.finish() {
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    };
    let stroke_tri = |pixmap: &mut Pixmap, tip: [f32; 2], head: [[f32; 2]; 2]| {
        let mut tri = SkiaPath::new();
        tri.move_to(tip[0] * scale, tip[1] * scale);
        tri.line_to(head[0][0] * scale, head[0][1] * scale);
        tri.line_to(head[1][0] * scale, head[1][1] * scale);
        tri.close();
        if let Some(path) = tri.finish() {
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    };
    match plan {
        ArrowRenderPlan::Classic { shaft, tip, head } => {
            stroke_polyline(pixmap, &shaft);
            fill_tri(pixmap, tip, head);
        }
        ArrowRenderPlan::Hollow { shaft, tip, head } => {
            stroke_polyline(pixmap, &shaft);
            stroke_tri(pixmap, tip, head);
        }
        ArrowRenderPlan::Tapered { polygon } => {
            let mut path = SkiaPath::new();
            path.move_to(polygon[0][0] * scale, polygon[0][1] * scale);
            for pt in &polygon[1..] {
                path.line_to(pt[0] * scale, pt[1] * scale);
            }
            path.close();
            if let Some(path) = path.finish() {
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        ArrowRenderPlan::Barbed {
            shaft,
            tip,
            head,
            notch,
        } => {
            stroke_polyline(pixmap, &shaft);
            let mut barbed = SkiaPath::new();
            barbed.move_to(tip[0] * scale, tip[1] * scale);
            barbed.line_to(head[0][0] * scale, head[0][1] * scale);
            barbed.line_to(notch[0] * scale, notch[1] * scale);
            barbed.line_to(head[1][0] * scale, head[1][1] * scale);
            barbed.close();
            if let Some(path) = barbed.finish() {
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        ArrowRenderPlan::Open { spine, tip, head } => {
            stroke_polyline(pixmap, &spine);
            let mut chevron = SkiaPath::new();
            chevron.move_to(head[0][0] * scale, head[0][1] * scale);
            chevron.line_to(tip[0] * scale, tip[1] * scale);
            chevron.line_to(head[1][0] * scale, head[1][1] * scale);
            if let Some(path) = chevron.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        ArrowRenderPlan::Dashed {
            segments,
            tip,
            head,
        } => {
            for (a, b) in segments {
                let mut seg = SkiaPath::new();
                seg.move_to(a[0] * scale, a[1] * scale);
                seg.line_to(b[0] * scale, b[1] * scale);
                if let Some(path) = seg.finish() {
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
            fill_tri(pixmap, tip, head);
        }
        ArrowRenderPlan::Dot {
            shaft,
            dot,
            dot_radius,
            tip,
            head,
        } => {
            stroke_polyline(pixmap, &shaft);
            if let Some(circle) =
                SkiaPath::from_circle(dot[0] * scale, dot[1] * scale, dot_radius * scale)
            {
                pixmap.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
            }
            fill_tri(pixmap, tip, head);
        }
        ArrowRenderPlan::Double {
            shaft,
            end_tip,
            end_head,
            start_tip,
            start_head,
        } => {
            stroke_polyline(pixmap, &shaft);
            fill_tri(pixmap, end_tip, end_head);
            fill_tri(pixmap, start_tip, start_head);
        }
        ArrowRenderPlan::HollowDouble {
            shaft,
            end_tip,
            end_head,
            start_tip,
            start_head,
        } => {
            stroke_polyline(pixmap, &shaft);
            stroke_tri(pixmap, end_tip, end_head);
            stroke_tri(pixmap, start_tip, start_head);
        }
    }
}

fn stroke_pen(
    pixmap: &mut Pixmap,
    points: &[[f32; 2]],
    pen_style: PenStyle,
    scale: f32,
    style: Style,
) {
    let width = pen_stroke_width(pen_style, style.size);
    let mut paint = paint_color(style.color);
    if pen_style != PenStyle::Normal {
        let [r, g, b, _] = rgba(style.color);
        paint.set_color_rgba8(r, g, b, 97);
    }
    match points {
        [] => {}
        [only] => {
            let r = (width * scale / 2.0).max(1.0);
            if let Some(path) = SkiaPath::from_circle(only[0] * scale, only[1] * scale, r) {
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        points => {
            let mut path = SkiaPath::new();
            path.move_to(points[0][0] * scale, points[0][1] * scale);
            for p in &points[1..] {
                path.line_to(p[0] * scale, p[1] * scale);
            }
            if let Some(path) = path.finish() {
                pixmap.stroke_path(
                    &path,
                    &paint,
                    &stroke_style(scale, width),
                    Transform::identity(),
                    None,
                );
            }
        }
    }
}



