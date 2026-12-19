//! Circular magnifying loupe annotation: crisp live GPUI preview and SDR/HDR raster baking.

use std::sync::Arc;

use gpui_kit::{
    Bounds, Corners, PathBuilder, Pixels, Point, RenderImage, Window, fill, point, px, rgb, size,
};
use snapit_core::RgbaImage;
use snapit_core::{f16_bits_to_f32, f32_to_f16_bits};
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder as SkiaPath, Pixmap, Stroke, Transform};

use super::geom::length;
use super::mosaic::{MosaicCache, MosaicImage, MosaicSource};
use super::paint::gpui_pt;
use super::raster::rgba;
use super::Style;

pub(super) const LOUPE_ZOOM: f32 = 2.5;

fn loupe_cache_hash(
    source_pt: [f32; 2],
    radius: f32,
    diam_px: u32,
    source: MosaicSource<'_>,
) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0100_0000_01B3);
    };
    let q = |f: f32| (f64::from(f) * 100.0).round() as i64 as u64;
    mix(q(source_pt[0]));
    mix(q(source_pt[1]));
    mix(q(radius));
    mix(u64::from(diam_px));
    mix(source.stamp);
    mix(q(source.pixels_per_logical_unit));
    mix(q(source.origin[0]));
    mix(q(source.origin[1]));
    h
}

/// Paints a crisp circular magnified loupe on the live GPUI canvas using a
/// physical-resolution cached `RenderImage`.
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
    cache: &mut MosaicCache,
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

    let center = gpui_pt(origin, lens_screen);
    let rp = px(r);
    let lens_bounds = Bounds::new(point(center.x - rp, center.y - rp), size(rp * 2., rp * 2.));

    if let Some(src) = source {
        let diam_px = ((2.0 * r * window.scale_factor()).ceil() as u32).clamp(16, 1024);
        let key = loupe_cache_hash(source_pt, radius, diam_px, src);
        let loupe_img: Arc<RenderImage> = cache.loupe_image(key, window, || {
            build_loupe_render_image(src, source_pt, radius, diam_px)
        });
        let _ = window.paint_image(
            lens_bounds,
            lens_bounds,
            Corners::all(px(0.)),
            loupe_img,
            0,
            false,
        );
    } else {
        window.paint_quad(fill(lens_bounds, rgb(0x111827)).corner_radii(rp));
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

fn build_loupe_render_image(
    src: MosaicSource<'_>,
    source_pt: [f32; 2],
    radius: f32,
    diam_px: u32,
) -> Arc<RenderImage> {
    let ratio = src.pixels_per_logical_unit;
    let src_r_logical = radius / LOUPE_ZOOM;
    let band_storage: Option<(i32, RgbaImage)>;
    let (img_ref, y_offset): (Option<&RgbaImage>, i32) = match src.image {
        MosaicImage::Memory(img) => (Some(img), 0),
        MosaicImage::Source(img_src) => {
            if let Some(mem) = img_src.memory() {
                (Some(mem.as_ref()), 0)
            } else {
                let margin = 3.0;
                let y0 = (((source_pt[1] - src_r_logical - src.origin[1]) * ratio - margin).floor()
                    as i32)
                    .clamp(0, img_src.height() as i32);
                let y1 = (((source_pt[1] + src_r_logical - src.origin[1]) * ratio + margin).ceil()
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

    let mut bgra = vec![0u8; (diam_px as usize) * (diam_px as usize) * 4];
    let half = diam_px as f32 * 0.5;
    let r_px = (half - 0.5).max(1.0);
    let src_cx = (source_pt[0] - src.origin[0]) * ratio;
    let src_cy = (source_pt[1] - src.origin[1]) * ratio - y_offset as f32;
    let src_radius_px = src_r_logical * ratio;
    let step_src = src_radius_px / r_px;

    if let Some(img) = img_ref {
        let img_w = img.width();
        let img_h = img.height();
        let raw = img.as_raw();
        if img_w > 0 && img_h > 0 {
            let max_x = (img_w - 1) as f32;
            let max_y = (img_h - 1) as f32;
            for py in 0..diam_px {
                let dy = py as f32 + 0.5 - half;
                let row_off = (py as usize * diam_px as usize) * 4;
                for px_i in 0..diam_px {
                    let dx = px_i as f32 + 0.5 - half;
                    let dist = dx.hypot(dy);
                    if dist > r_px + 0.5 {
                        continue;
                    }
                    let cover = (r_px + 0.5 - dist).clamp(0.0, 1.0);
                    let sx = src_cx + dx * step_src - 0.5;
                    let sy = src_cy + dy * step_src - 0.5;
                    let [r_c, g_c, b_c, _] = if sx < -0.5
                        || sy < -0.5
                        || sx > max_x + 0.5
                        || sy > max_y + 0.5
                    {
                        [0x11, 0x18, 0x27, 255]
                    } else {
                        sample_bicubic_rgba(
                            raw,
                            img_w,
                            img_h,
                            sx.clamp(0.0, max_x),
                            sy.clamp(0.0, max_y),
                        )
                    };
                    let idx = row_off + px_i as usize * 4;
                    bgra[idx] = b_c;
                    bgra[idx + 1] = g_c;
                    bgra[idx + 2] = r_c;
                    bgra[idx + 3] = (cover * 255.0).round() as u8;
                }
            }
        }
    }

    let img = RgbaImage::from_raw(diam_px, diam_px, bgra)
        .expect("loupe buffer dimensions match diameter");
    crate::render_bgra(img)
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
        let pt = gpui_pt(
            origin,
            [center[0] + radius * a.cos(), center[1] + radius * a.sin()],
        );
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

/// Catmull-Rom cubic interpolation weight (`a = -0.5`).
#[inline]
fn catmull_rom_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

fn sample_bicubic_rgba(raw: &[u8], w: u32, h: u32, x: f32, y: f32) -> [u8; 4] {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let wx = catmull_rom_weights(x - ix as f32);
    let wy = catmull_rom_weights(y - iy as f32);
    let max_x = w as i32 - 1;
    let max_y = h as i32 - 1;
    let mut acc = [0.0_f32; 4];
    for (ky, &wy_k) in wy.iter().enumerate() {
        let sy = (iy + ky as i32 - 1).clamp(0, max_y) as u32;
        let row = sy * w;
        let mut row_acc = [0.0_f32; 4];
        for (kx, &wx_k) in wx.iter().enumerate() {
            let sx = (ix + kx as i32 - 1).clamp(0, max_x) as u32;
            let i = ((row + sx) * 4) as usize;
            row_acc[0] += f32::from(raw[i]) * wx_k;
            row_acc[1] += f32::from(raw[i + 1]) * wx_k;
            row_acc[2] += f32::from(raw[i + 2]) * wx_k;
            row_acc[3] += f32::from(raw[i + 3]) * wx_k;
        }
        for c in 0..4 {
            acc[c] += row_acc[c] * wy_k;
        }
    }
    [
        acc[0].round().clamp(0.0, 255.0) as u8,
        acc[1].round().clamp(0.0, 255.0) as u8,
        acc[2].round().clamp(0.0, 255.0) as u8,
        acc[3].round().clamp(0.0, 255.0) as u8,
    ]
}

fn sample_bilinear_hdr(raw: &[u8], w: u32, h: u32, x: f32, y: f32) -> [f32; 3] {
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let read = |xx: u32, yy: u32| {
        let i = ((yy * w + xx) * 6) as usize;
        [
            f16_bits_to_f32(u16::from_le_bytes([raw[i], raw[i + 1]])),
            f16_bits_to_f32(u16::from_le_bytes([raw[i + 2], raw[i + 3]])),
            f16_bits_to_f32(u16::from_le_bytes([raw[i + 4], raw[i + 5]])),
        ]
    };
    let p00 = read(x0, y0);
    let p10 = read(x1, y0);
    let p01 = read(x0, y1);
    let p11 = read(x1, y1);
    let mut out = [0.0_f32; 3];
    for c in 0..3 {
        let top = p00[c] * (1.0 - fx) + p10[c] * fx;
        let bot = p01[c] * (1.0 - fx) + p11[c] * fx;
        out[c] = top * (1.0 - fy) + bot * fy;
    }
    out
}

/// Bakes magnified circular pixels into an SDR RGBA image using Catmull-Rom bicubic sampling.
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
            let sampled = sample_bicubic_rgba(src_raw, w, h, sample_x, sample_y);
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

/// Bakes magnified circular pixels into a linear f16 HDR buffer using bilinear sampling.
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
    let x0 = ((cx - r - 1.0).floor() as i32).clamp(0, width as i32);
    let y0 = ((cy - r - 1.0).floor() as i32).clamp(0, height as i32);
    let x1 = ((cx + r + 1.0).ceil() as i32).clamp(0, width as i32);
    let y1 = ((cy + r + 1.0).ceil() as i32).clamp(0, height as i32);

    for py in y0..y1 {
        let dy = py as f32 + 0.5 - cy;
        for px_i in x0..x1 {
            let dx = px_i as f32 + 0.5 - cx;
            let dist = dx.hypot(dy);
            if dist > r + 0.5 {
                continue;
            }
            let cover = (r + 0.5 - dist).clamp(0.0, 1.0);
            let sample_x = (sx_c + dx / LOUPE_ZOOM - 0.5).clamp(0.0, (width - 1) as f32);
            let sample_y = (sy_c + dy / LOUPE_ZOOM - 0.5).clamp(0.0, (height - 1) as f32);
            let sampled = sample_bilinear_hdr(&snapshot, width, height, sample_x, sample_y);
            let dst_i = ((py as u32 * width + px_i as u32) * 6) as usize;
            if cover >= 0.999 {
                for (c, &v) in sampled.iter().enumerate() {
                    let bits = f32_to_f16_bits(v);
                    raw[dst_i + c * 2..dst_i + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
                }
            } else {
                let inv = 1.0 - cover;
                for (c, &v) in sampled.iter().enumerate() {
                    let cur = f16_bits_to_f32(u16::from_le_bytes([
                        raw[dst_i + c * 2],
                        raw[dst_i + c * 2 + 1],
                    ]));
                    let bits = f32_to_f16_bits(v * cover + cur * inv);
                    raw[dst_i + c * 2..dst_i + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
                }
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
