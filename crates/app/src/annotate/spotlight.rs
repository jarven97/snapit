//! Spotlight (focus highlight) live GPUI overlay and SDR/HDR raster baking.

use gpui_kit::{Bounds, Pixels, Point, Window, fill, hsla, point, px, size};
use snapit_capture::{RgbaImage, f16_bits_to_f32, f32_to_f16_bits};
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use super::geom::aabb;
use super::paint::stroke_gpui_box;

/// Paints the dimmed exterior around the union of all spotlight rectangles
/// using exact coordinate-compressed non-overlapping quads, plus subtle white
/// highlight borders around each spotlight.
pub(super) fn paint_gpui_spotlights(
    window: &mut Window,
    origin: Point<Pixels>,
    zoom: f32,
    clip: [f32; 4],
    spotlights: &[([f32; 2], [f32; 2], f32)],
) {
    if spotlights.is_empty() {
        return;
    }
    let vp = window.viewport_size();
    let bound_x0 = if clip[0].is_finite() { clip[0] } else { 0.0 };
    let bound_y0 = if clip[1].is_finite() { clip[1] } else { 0.0 };
    let bound_x1 = if clip[2].is_finite() {
        clip[2]
    } else {
        (vp.width.as_f32() / zoom).max(4096.0)
    };
    let bound_y1 = if clip[3].is_finite() {
        clip[3]
    } else {
        (vp.height.as_f32() / zoom).max(4096.0)
    };

    let mut opacity_pct = 0.0_f32;
    let mut rects = Vec::with_capacity(spotlights.len());
    let mut xs = vec![bound_x0, bound_x1];
    let mut ys = vec![bound_y0, bound_y1];
    for &(from, to, size_pct) in spotlights {
        opacity_pct = opacity_pct.max(size_pct);
        let (x, y, w, h) = aabb(from, to);
        if w < 1.0 || h < 1.0 {
            continue;
        }
        let r = [
            x.clamp(bound_x0, bound_x1),
            y.clamp(bound_y0, bound_y1),
            (x + w).clamp(bound_x0, bound_x1),
            (y + h).clamp(bound_y0, bound_y1),
        ];
        if r[2] > r[0] && r[3] > r[1] {
            xs.push(r[0]);
            xs.push(r[2]);
            ys.push(r[1]);
            ys.push(r[3]);
            rects.push(r);
        }
    }
    if rects.is_empty() {
        return;
    }
    xs.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    ys.sort_by(f32::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);

    let alpha = (opacity_pct / 100.0).clamp(0.2, 0.85);
    let veil = hsla(0., 0., 0., alpha);
    for wy in ys.windows(2) {
        let mid_y = (wy[0] + wy[1]) * 0.5;
        for wx in xs.windows(2) {
            let mid_x = (wx[0] + wx[1]) * 0.5;
            let inside = rects
                .iter()
                .any(|r| mid_x >= r[0] && mid_x <= r[2] && mid_y >= r[1] && mid_y <= r[3]);
            if !inside {
                let quad = Bounds::new(
                    point(origin.x + px(wx[0] * zoom), origin.y + px(wy[0] * zoom)),
                    size(px((wx[1] - wx[0]) * zoom), px((wy[1] - wy[0]) * zoom)),
                );
                window.paint_quad(fill(quad, veil));
            }
        }
    }

    let mut border = gpui_kit::rgb(0xFFFFFF);
    border.a = 0.72;
    for r in &rects {
        let box_bounds = Bounds::new(
            point(origin.x + px(r[0] * zoom), origin.y + px(r[1] * zoom)),
            size(px((r[2] - r[0]) * zoom), px((r[3] - r[1]) * zoom)),
        );
        stroke_gpui_box(window, box_bounds, border, px(1.5));
    }
}

/// Dims every pixel outside the union of spotlight rectangles in an SDR RGBA image.
pub(super) fn apply_spotlights_rgba(
    image: &mut RgbaImage,
    spotlights: &[([f32; 2], [f32; 2], f32)],
    scale: f32,
) {
    if spotlights.is_empty() {
        return;
    }
    let (w, h) = image.dimensions();
    let mut opacity_pct = 0.0_f32;
    let rects: Vec<[i32; 4]> = spotlights
        .iter()
        .map(|&(from, to, pct)| {
            opacity_pct = opacity_pct.max(pct);
            let (x, y, rw, rh) = aabb(from, to);
            [
                (x * scale).round() as i32,
                (y * scale).round() as i32,
                ((x + rw) * scale).round() as i32,
                ((y + rh) * scale).round() as i32,
            ]
        })
        .collect();
    let alpha = (opacity_pct / 100.0).clamp(0.2, 0.85);
    let keep = 1.0 - alpha;
    let raw: &mut [u8] = image.as_mut();
    for py in 0..h as i32 {
        for px_i in 0..w as i32 {
            let inside = rects
                .iter()
                .any(|r| px_i >= r[0] && px_i < r[2] && py >= r[1] && py < r[3]);
            if !inside {
                let idx = ((py as u32 * w + px_i as u32) * 4) as usize;
                raw[idx] = (f32::from(raw[idx]) * keep).round() as u8;
                raw[idx + 1] = (f32::from(raw[idx + 1]) * keep).round() as u8;
                raw[idx + 2] = (f32::from(raw[idx + 2]) * keep).round() as u8;
            }
        }
    }
}

/// Dims linear f16 HDR samples outside the union of spotlight rectangles.
pub(super) fn apply_spotlights_hdr(
    raw: &mut [u8],
    width: u32,
    height: u32,
    spotlights: &[([f32; 2], [f32; 2], f32)],
    scale: f32,
) {
    if spotlights.is_empty() {
        return;
    }
    let mut opacity_pct = 0.0_f32;
    let rects: Vec<[i32; 4]> = spotlights
        .iter()
        .map(|&(from, to, pct)| {
            opacity_pct = opacity_pct.max(pct);
            let (x, y, rw, rh) = aabb(from, to);
            [
                (x * scale).round() as i32,
                (y * scale).round() as i32,
                ((x + rw) * scale).round() as i32,
                ((y + rh) * scale).round() as i32,
            ]
        })
        .collect();
    let alpha = (opacity_pct / 100.0).clamp(0.2, 0.85);
    let keep = (1.0 - alpha).powf(2.2);
    for py in 0..height as i32 {
        for px_i in 0..width as i32 {
            let inside = rects
                .iter()
                .any(|r| px_i >= r[0] && px_i < r[2] && py >= r[1] && py < r[3]);
            if !inside {
                let idx = ((py as u32 * width + px_i as u32) * 6) as usize;
                for c in 0..3 {
                    let v = f16_bits_to_f32(u16::from_le_bytes([
                        raw[idx + c * 2],
                        raw[idx + c * 2 + 1],
                    ]));
                    let bits = f32_to_f16_bits(v * keep);
                    raw[idx + c * 2..idx + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
                }
            }
        }
    }
}

/// Strokes a subtle crisp white highlight border around a spotlight region on the vector layer.
pub(super) fn stroke_spotlight_border(pixmap: &mut Pixmap, from: [f32; 2], to: [f32; 2], scale: f32) {
    let (x, y, w, h) = aabb(from, to);
    let mut pb = PathBuilder::new();
    pb.move_to(x * scale, y * scale);
    pb.line_to((x + w) * scale, y * scale);
    pb.line_to((x + w) * scale, (y + h) * scale);
    pb.line_to(x * scale, (y + h) * scale);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 184);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (1.5 * scale).max(1.0),
            line_cap: LineCap::Square,
            line_join: LineJoin::Miter,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}
