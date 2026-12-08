//! Circular magnifying loupe annotation: live GPUI preview and SDR/HDR raster baking.

use gpui_kit::{Bounds, PathBuilder, Pixels, Point, Window, fill, point, px, rgb, size};
use snapit_capture::{RgbaImage, f16_bits_to_f32, f32_to_f16_bits};
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder as SkiaPath, Pixmap, Stroke, Transform};

use super::geom::length;
use super::mosaic::MosaicSource;
use super::paint::gpui_pt;
use super::raster::rgba;
use super::Style;

pub(super) const LOUPE_ZOOM: f32 = 2.5;

/// Paints a circular magnified loupe on the live GPUI canvas using `source`.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_gpui_loupe(
    window: &mut Window,
    origin: Point<Pixels>,
    source_pt: [f32; 2],
    lens_pt: [f32; 2],
    radius: f32,
    zoom: f32,
    source: Option<MosaicSource<'_>>,
    style: Style,
) {
    let r = radius * zoom;
    let src_r = (radius / LOUPE_ZOOM) * zoom;
    let src_screen = [source_pt[0] * zoom, source_pt[1] * zoom];
    let lens_screen = [lens_pt[0] * zoom, lens_pt[1] * zoom];
    let border_color = rgb(style.color);

    // Draw source indicator ring and leader line when lens is dragged away from source.
    let dist = length(src_screen, lens_screen);
    if dist > r + src_r + 2.0 {
        let dx = (lens_screen[0] - src_screen[0]) / dist;
        let dy = (lens_screen[1] - src_screen[1]) / dist;
        let p0 = [src_screen[0] + dx * src_r, src_screen[1] + dy * src_r];
        let p1 = [lens_screen[0] - dx * r, lens_screen[1] - dy * r];
        let mut leader = PathBuilder::stroke(px((2.0 * zoom).clamp(1.2, 3.0)));
        leader.move_to(gpui_pt(origin, p0));
        leader.line_to(gpui_pt(origin, p1));
        if let Ok(path) = leader.build() {
            window.paint_path(path, border_color);
        }
        stroke_gpui_circle(
            window,
            origin,
            src_screen,
            src_r,
            px((1.5 * zoom).clamp(1.0, 2.5)),
            border_color,
        );
    }

    // Fill circular backdrop and sampled magnified pixels.
    let center = gpui_pt(origin, lens_screen);
    let rp = px(r);
    window.paint_quad(
        fill(
            Bounds::new(point(center.x - rp, center.y - rp), size(rp * 2., rp * 2.)),
            rgb(0x111827),
        )
        .corner_radii(rp),
    );
    if let Some(src) = source {
        let ratio = src.pixels_per_logical_unit;
        let src_r_logical = radius / LOUPE_ZOOM;
        let band_storage: Option<(i32, RgbaImage)>;
        let (img_ref, y_offset): (Option<&RgbaImage>, i32) = match src.image {
            super::mosaic::MosaicImage::Memory(img) => (Some(img), 0),
            super::mosaic::MosaicImage::Source(img_src) => {
                if let Some(mem) = img_src.memory() {
                    (Some(mem.as_ref()), 0)
                } else {
                    let y0 = (((source_pt[1] - src_r_logical - src.origin[1]) * ratio).floor()
                        as i32)
                        .clamp(0, img_src.height() as i32);
                    let y1 = (((source_pt[1] + src_r_logical - src.origin[1]) * ratio).ceil()
                        as i32)
                        .clamp(y0, img_src.height() as i32);
                    let rows = (y1 - y0).max(1) as u32;
                    band_storage = img_src.read_rows(y0 as u32, rows).ok().map(|b| (y0, b));
                    match band_storage.as_ref() {
                        Some((off, b)) => (Some(b), *off),
                        None => (None, 0),
                    }
                }
            }
        };
        if let Some(img) = img_ref {
            let cell = (r / 22.0).clamp(2.5, 5.0);
            let steps = (r / cell).ceil() as i32;
            let r2 = r * r;
            let img_w = img.width() as i32;
            let img_h = img.height() as i32;
            for gy in -steps..=steps {
                let dy_s = (gy as f32 + 0.5) * cell;
                for gx in -steps..=steps {
                    let dx_s = (gx as f32 + 0.5) * cell;
                    if dx_s * dx_s + dy_s * dy_s > r2 {
                        continue;
                    }
                    let logical_x = source_pt[0] + (dx_s / zoom) / LOUPE_ZOOM;
                    let logical_y = source_pt[1] + (dy_s / zoom) / LOUPE_ZOOM;
                    let sx = ((logical_x - src.origin[0]) * ratio).floor() as i32;
                    let sy = ((logical_y - src.origin[1]) * ratio).floor() as i32 - y_offset;
                    if sx < 0 || sy < 0 || sx >= img_w || sy >= img_h {
                        continue;
                    }
                    let p = img.get_pixel(sx as u32, sy as u32).0;
                    let color = gpui_kit::rgba(
                        (u32::from(p[0]) << 24)
                            | (u32::from(p[1]) << 16)
                            | (u32::from(p[2]) << 8)
                            | 0xFF,
                    );
                    let qx = origin.x + px(lens_screen[0] + gx as f32 * cell);
                    let qy = origin.y + px(lens_screen[1] + gy as f32 * cell);
                    window.paint_quad(fill(
                        Bounds::new(point(qx, qy), size(px(cell + 0.3), px(cell + 0.3))),
                        color,
                    ));
                }
            }
        }
    }

    // Crisp double ring: white outer halo + colored rim.
    stroke_gpui_circle(
        window,
        origin,
        lens_screen,
        r + 1.2 * zoom,
        px((3.2 * zoom).clamp(2.0, 5.0)),
        rgb(0xFFFFFF),
    );
    stroke_gpui_circle(
        window,
        origin,
        lens_screen,
        r,
        px((2.4 * zoom).clamp(1.5, 4.0)),
        border_color,
    );
}

fn stroke_gpui_circle(
    window: &mut Window,
    origin: Point<Pixels>,
    center: [f32; 2],
    radius: f32,
    width: Pixels,
    color: gpui_kit::Rgba,
) {
    let segs = 48usize;
    let mut pb = PathBuilder::stroke(width);
    for i in 0..=segs {
        let a = std::f32::consts::TAU * (i as f32) / (segs as f32);
        let pt = gpui_pt(origin, [center[0] + radius * a.cos(), center[1] + radius * a.sin()]);
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Bakes magnified circular pixels into an SDR RGBA image using bilinear sampling.
pub(super) fn apply_loupe_rgba(
    image: &mut RgbaImage,
    source_pt: [f32; 2],
    lens_pt: [f32; 2],
    radius: f32,
    scale: f32,
) {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let snapshot = image.clone();
    let src_raw = snapshot.as_raw();
    let dst_raw: &mut [u8] = image.as_mut();
    let cx = lens_pt[0] * scale;
    let cy = lens_pt[1] * scale;
    let sx_c = source_pt[0] * scale;
    let sy_c = source_pt[1] * scale;
    let r = (radius * scale).max(4.0);
    let x0 = ((cx - r - 1.0).floor() as i32).clamp(0, w as i32);
    let y0 = ((cy - r - 1.0).floor() as i32).clamp(0, h as i32);
    let x1 = ((cx + r + 1.0).ceil() as i32).clamp(0, w as i32);
    let y1 = ((cy + r + 1.0).ceil() as i32).clamp(0, h as i32);

    for py in y0..y1 {
        let dy = py as f32 + 0.5 - cy;
        for px_i in x0..x1 {
            let dx = px_i as f32 + 0.5 - cx;
            let dist = dx.hypot(dy);
            if dist > r + 0.5 {
                continue;
            }
            let cover = (r + 0.5 - dist).clamp(0.0, 1.0);
            let sample_x = (sx_c + dx / LOUPE_ZOOM - 0.5).clamp(0.0, (w - 1) as f32);
            let sample_y = (sy_c + dy / LOUPE_ZOOM - 0.5).clamp(0.0, (h - 1) as f32);
            let sampled = sample_bilinear_rgba(src_raw, w, h, sample_x, sample_y);
            let idx = ((py as u32 * w + px_i as u32) * 4) as usize;
            if cover >= 0.999 {
                dst_raw[idx..idx + 4].copy_from_slice(&sampled);
            } else {
                let inv = 1.0 - cover;
                for c in 0..3 {
                    dst_raw[idx + c] =
                        (f32::from(sampled[c]) * cover + f32::from(dst_raw[idx + c]) * inv).round()
                            as u8;
                }
                dst_raw[idx + 3] = 255;
            }
        }
    }
}

fn sample_bilinear_rgba(raw: &[u8], w: u32, h: u32, x: f32, y: f32) -> [u8; 4] {
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let px = |xx: u32, yy: u32| {
        let i = ((yy * w + xx) * 4) as usize;
        [raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]
    };
    let p00 = px(x0, y0);
    let p10 = px(x1, y0);
    let p01 = px(x0, y1);
    let p11 = px(x1, y1);
    let mut out = [255u8; 4];
    for c in 0..4 {
        let top = f32::from(p00[c]) * (1.0 - fx) + f32::from(p10[c]) * fx;
        let bot = f32::from(p01[c]) * (1.0 - fx) + f32::from(p11[c]) * fx;
        out[c] = (top * (1.0 - fy) + bot * fy).round() as u8;
    }
    out
}

/// Bakes magnified circular pixels into a linear f16 HDR buffer.
pub(super) fn apply_loupe_hdr(
    raw: &mut [u8],
    width: u32,
    height: u32,
    source_pt: [f32; 2],
    lens_pt: [f32; 2],
    radius: f32,
    scale: f32,
) {
    if width == 0 || height == 0 {
        return;
    }
    let snapshot = raw.to_vec();
    let cx = lens_pt[0] * scale;
    let cy = lens_pt[1] * scale;
    let sx_c = source_pt[0] * scale;
    let sy_c = source_pt[1] * scale;
    let r = (radius * scale).max(4.0);
    let x0 = ((cx - r).floor() as i32).clamp(0, width as i32);
    let y0 = ((cy - r).floor() as i32).clamp(0, height as i32);
    let x1 = ((cx + r).ceil() as i32).clamp(0, width as i32);
    let y1 = ((cy + r).ceil() as i32).clamp(0, height as i32);

    for py in y0..y1 {
        let dy = py as f32 + 0.5 - cy;
        for px_i in x0..x1 {
            let dx = px_i as f32 + 0.5 - cx;
            if dx * dx + dy * dy > r * r {
                continue;
            }
            let sx = ((sx_c + dx / LOUPE_ZOOM).round() as i32).clamp(0, width as i32 - 1) as u32;
            let sy = ((sy_c + dy / LOUPE_ZOOM).round() as i32).clamp(0, height as i32 - 1) as u32;
            let src_i = ((sy * width + sx) * 6) as usize;
            let dst_i = ((py as u32 * width + px_i as u32) * 6) as usize;
            for c in 0..3 {
                let v = f16_bits_to_f32(u16::from_le_bytes([
                    snapshot[src_i + c * 2],
                    snapshot[src_i + c * 2 + 1],
                ]));
                let bits = f32_to_f16_bits(v);
                raw[dst_i + c * 2..dst_i + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
            }
        }
    }
}

/// Strokes the loupe's leader line, source indicator ring, and lens rim on the vector pixmap.
pub(super) fn stroke_loupe_chrome(
    pixmap: &mut Pixmap,
    source_pt: [f32; 2],
    lens_pt: [f32; 2],
    radius: f32,
    scale: f32,
    style: Style,
) {
    let [r_c, g_c, b_c, a_c] = rgba(style.color);
    let mut color_paint = Paint::default();
    color_paint.set_color_rgba8(r_c, g_c, b_c, a_c);
    color_paint.anti_alias = true;

    let mut white_paint = Paint::default();
    white_paint.set_color_rgba8(255, 255, 255, 255);
    white_paint.anti_alias = true;

    let r = (radius * scale).max(4.0);
    let src_r = (radius / LOUPE_ZOOM * scale).max(3.0);
    let s = [source_pt[0] * scale, source_pt[1] * scale];
    let l = [lens_pt[0] * scale, lens_pt[1] * scale];
    let dist = length(s, l);

    if dist > r + src_r + 2.0 * scale {
        let dx = (l[0] - s[0]) / dist;
        let dy = (l[1] - s[1]) / dist;
        let mut pb = SkiaPath::new();
        pb.move_to(s[0] + dx * src_r, s[1] + dy * src_r);
        pb.line_to(l[0] - dx * r, l[1] - dy * r);
        if let Some(path) = pb.finish() {
            let stroke = Stroke {
                width: (2.0 * scale).max(1.5),
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &color_paint, &stroke, Transform::identity(), None);
        }
        if let Some(circle) = SkiaPath::from_circle(s[0], s[1], src_r) {
            let stroke = Stroke {
                width: (1.5 * scale).max(1.0),
                ..Stroke::default()
            };
            pixmap.stroke_path(&circle, &color_paint, &stroke, Transform::identity(), None);
        }
    }

    if let Some(outer) = SkiaPath::from_circle(l[0], l[1], r + 1.2 * scale) {
        let stroke = Stroke {
            width: (3.2 * scale).max(2.0),
            ..Stroke::default()
        };
        pixmap.stroke_path(&outer, &white_paint, &stroke, Transform::identity(), None);
    }
    if let Some(inner) = SkiaPath::from_circle(l[0], l[1], r) {
        let stroke = Stroke {
            width: (2.4 * scale).max(1.5),
            ..Stroke::default()
        };
        pixmap.stroke_path(&inner, &color_paint, &stroke, Transform::identity(), None);
    }
}
