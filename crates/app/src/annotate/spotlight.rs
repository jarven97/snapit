//! Spotlight (focus highlight) live GPUI overlay, toolbar previews, and SDR/HDR raster baking.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Arc;

use gpui_kit::{
    Bounds, Corners, PathBuilder, Pixels, Point, RenderImage, Window, fill, hsla, point, px, size,
};
use snapit_capture::{RgbaImage, f16_bits_to_f32, f32_to_f16_bits};
use snapit_store::SpotlightStyle;
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder as SkiaPath, Pixmap, Stroke, Transform};

use super::geom::aabb;
use super::mosaic::MosaicCache;
use super::paint::{gpui_pt, stroke_gpui_box};

#[derive(Clone, Copy, Debug)]
pub(super) struct SpotlightItem {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub style: SpotlightStyle,
    pub opacity_pct: f32,
}

fn spotlight_corner_radius(w: f32, h: f32) -> f32 {
    (w.min(h) * 0.22).clamp(4.0, 24.0).min(w * 0.5).min(h * 0.5)
}

/// Signed distance in pixels from `(px, py)` to the spotlight cutout boundary.
/// Negative inside the bright cutout, positive in the dimmed exterior.
fn spotlight_sdf(
    px_f: f32,
    py_f: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    style: SpotlightStyle,
) -> f32 {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let hw = (w * 0.5).max(0.5);
    let hh = (h * 0.5).max(0.5);
    match style {
        SpotlightStyle::Rect => {
            let dx = (px_f - cx).abs() - hw;
            let dy = (py_f - cy).abs() - hh;
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0)
        }
        SpotlightStyle::Rounded => {
            let r = spotlight_corner_radius(w, h);
            let qx = (px_f - cx).abs() - (hw - r);
            let qy = (py_f - cy).abs() - (hh - r);
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
        }
        SpotlightStyle::Ellipse => {
            let nx = (px_f - cx) / hw;
            let ny = (py_f - cy) / hh;
            let k0 = nx.hypot(ny);
            if k0 < 1e-6 {
                -hw.min(hh)
            } else {
                let k1 = (nx / hw).hypot(ny / hh);
                k0 * (k0 - 1.0) / k1
            }
        }
        SpotlightStyle::Circle => {
            let r = hw.min(hh);
            (px_f - cx).hypot(py_f - cy) - r
        }
    }
}

fn rounded_rect_pts(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Vec<[f32; 2]> {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    if r < 0.5 {
        return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    let steps = 6usize;
    let mut pts = Vec::with_capacity((steps + 1) * 4);
    let corners = [
        (x + w - r, y + r, -FRAC_PI_2, 0.0),
        (x + w - r, y + h - r, 0.0, FRAC_PI_2),
        (x + r, y + h - r, FRAC_PI_2, PI),
        (x + r, y + r, PI, PI + FRAC_PI_2),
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

fn ellipse_pts(cx: f32, cy: f32, rx: f32, ry: f32, segments: usize) -> Vec<[f32; 2]> {
    (0..segments)
        .map(|i| {
            let a = TAU * (i as f32 / segments as f32);
            [cx + rx * a.cos(), cy + ry * a.sin()]
        })
        .collect()
}

fn spotlight_mask_hash(
    ux0: f32,
    uy0: f32,
    ux1: f32,
    uy1: f32,
    mask_w: u32,
    mask_h: u32,
    alpha_u8: u8,
    items: &[(f32, f32, f32, f32, SpotlightStyle)],
) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0100_0000_01B3);
    };
    let q = |f: f32| (f64::from(f) * 100.0).round() as i64 as u64;
    mix(q(ux0));
    mix(q(uy0));
    mix(q(ux1));
    mix(q(uy1));
    mix(u64::from(mask_w));
    mix(u64::from(mask_h));
    mix(u64::from(alpha_u8));
    for &(x, y, w, hh, style) in items {
        mix(q(x));
        mix(q(y));
        mix(q(w));
        mix(q(hh));
        mix(style as u64);
    }
    h
}

/// Paints the dimmed exterior around the union of all spotlight regions, plus
/// subtle white highlight borders around each spotlight.
pub(super) fn paint_gpui_spotlights(
    window: &mut Window,
    origin: Point<Pixels>,
    zoom: f32,
    clip: [f32; 4],
    spotlights: &[SpotlightItem],
    cache: &mut MosaicCache,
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
        vp.width.as_f32() / zoom
    };
    let bound_y1 = if clip[3].is_finite() {
        clip[3]
    } else {
        vp.height.as_f32() / zoom
    };
    if bound_x1 <= bound_x0 || bound_y1 <= bound_y0 {
        return;
    }

    let mut opacity_pct = 0.0_f32;
    let mut items: Vec<(f32, f32, f32, f32, SpotlightStyle)> = Vec::with_capacity(spotlights.len());
    for s in spotlights {
        opacity_pct = opacity_pct.max(s.opacity_pct);
        let (x, y, w, h) = aabb(s.from, s.to);
        if w < 1.0 || h < 1.0 {
            continue;
        }
        items.push((x, y, w, h, s.style));
    }
    if items.is_empty() {
        return;
    }

    let alpha = (opacity_pct / 100.0).clamp(0.2, 0.85);
    let veil = hsla(0., 0., 0., alpha);
    let all_rects = items.iter().all(|item| item.4 == SpotlightStyle::Rect);

    if all_rects {
        let mut rects = Vec::with_capacity(items.len());
        let mut xs = vec![bound_x0, bound_x1];
        let mut ys = vec![bound_y0, bound_y1];
        for &(x, y, w, h, _) in &items {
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
        if !rects.is_empty() {
            xs.sort_by(f32::total_cmp);
            xs.dedup_by(|a, b| (*a - *b).abs() < 0.01);
            ys.sort_by(f32::total_cmp);
            ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);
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
        }
    } else {
        // Compute tight union bounding box of all spotlights clamped to canvas bounds.
        let mut ux0 = f32::INFINITY;
        let mut uy0 = f32::INFINITY;
        let mut ux1 = f32::NEG_INFINITY;
        let mut uy1 = f32::NEG_INFINITY;
        for &(x, y, w, h, _) in &items {
            ux0 = ux0.min(x);
            uy0 = uy0.min(y);
            ux1 = ux1.max(x + w);
            uy1 = uy1.max(y + h);
        }
        // Pad by 2 logical px so antialiased edges never clip against the outer quads.
        ux0 = (ux0 - 2.0).clamp(bound_x0, bound_x1);
        uy0 = (uy0 - 2.0).clamp(bound_y0, bound_y1);
        ux1 = (ux1 + 2.0).clamp(bound_x0, bound_x1);
        uy1 = (uy1 + 2.0).clamp(bound_y0, bound_y1);

        let paint_veil_quad = |window: &mut Window, x0: f32, y0: f32, x1: f32, y1: f32| {
            if x1 > x0 && y1 > y0 {
                let quad = Bounds::new(
                    point(origin.x + px(x0 * zoom), origin.y + px(y0 * zoom)),
                    size(px((x1 - x0) * zoom), px((y1 - y0) * zoom)),
                );
                window.paint_quad(fill(quad, veil));
            }
        };

        if ux1 <= ux0 || uy1 <= uy0 {
            paint_veil_quad(window, bound_x0, bound_y0, bound_x1, bound_y1);
        } else {
            // 4 fast outer quads covering everything outside the spotlight union.
            paint_veil_quad(window, bound_x0, bound_y0, bound_x1, uy0);
            paint_veil_quad(window, bound_x0, uy1, bound_x1, bound_y1);
            paint_veil_quad(window, bound_x0, uy0, ux0, uy1);
            paint_veil_quad(window, ux1, uy0, bound_x1, uy1);

            // Rasterize a single cached BGRA veil mask for the union AABB.
            let uw = ux1 - ux0;
            let uh = uy1 - uy0;
            let max_dim = 1024.0_f32;
            let mut mask_scale = zoom;
            let longest = (uw * mask_scale).max(uh * mask_scale);
            if longest > max_dim {
                mask_scale *= max_dim / longest;
            }
            let mask_w = (uw * mask_scale).ceil().max(1.0) as u32;
            let mask_h = (uh * mask_scale).ceil().max(1.0) as u32;
            let alpha_u8 = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let key = spotlight_mask_hash(ux0, uy0, ux1, uy1, mask_w, mask_h, alpha_u8, &items);

            let mask_img: Arc<RenderImage> = cache.spotlight_mask(key, window, || {
                let mut buf = vec![0u8; (mask_w as usize) * (mask_h as usize) * 4];
                let sx = mask_w as f32 / uw;
                let sy = mask_h as f32 / uh;
                let inv_sx = 1.0 / sx;
                let inv_sy = 1.0 / sy;
                let px_scale = sx.min(sy);
                for my in 0..mask_h {
                    let ly = uy0 + (my as f32 + 0.5) * inv_sy;
                    let row_off = (my as usize * mask_w as usize) * 4;
                    for mx in 0..mask_w {
                        let lx = ux0 + (mx as f32 + 0.5) * inv_sx;
                        let mut min_d = f32::INFINITY;
                        for &(x, y, w, h, style) in &items {
                            let d = spotlight_sdf(lx, ly, x, y, w, h, style);
                            if d < min_d {
                                min_d = d;
                            }
                        }
                        let cover = (min_d * px_scale + 0.5).clamp(0.0, 1.0);
                        if cover > 0.0 {
                            // BGRA with pure black RGB = 0, only alpha varies.
                            buf[row_off + mx as usize * 4 + 3] =
                                (f32::from(alpha_u8) * cover).round() as u8;
                        }
                    }
                }
                let bgra = RgbaImage::from_raw(mask_w, mask_h, buf)
                    .expect("spotlight mask dimensions match buffer");
                crate::session::render_bgra(bgra)
            });

            let mask_bounds = Bounds::new(
                point(origin.x + px(ux0 * zoom), origin.y + px(uy0 * zoom)),
                size(px(uw * zoom), px(uh * zoom)),
            );
            let _ = window.paint_image(
                mask_bounds,
                mask_bounds,
                Corners::all(px(0.)),
                mask_img,
                0,
                false,
            );
        }
    }

    // Subtle crisp white highlight borders around each spotlight.
    let mut border = gpui_kit::rgb(0xFFFFFF);
    border.a = 0.72;
    let stroke_w = px(1.5);
    for &(x, y, w, h, style) in &items {
        let sx = x * zoom;
        let sy = y * zoom;
        let sw = w * zoom;
        let sh = h * zoom;
        match style {
            SpotlightStyle::Rect => {
                let box_bounds = Bounds::new(
                    point(origin.x + px(sx), origin.y + px(sy)),
                    size(px(sw), px(sh)),
                );
                stroke_gpui_box(window, box_bounds, border, stroke_w);
            }
            SpotlightStyle::Rounded => {
                let r = spotlight_corner_radius(w, h) * zoom;
                let pts = rounded_rect_pts(sx, sy, sw, sh, r);
                stroke_gpui_closed(window, origin, &pts, stroke_w, border);
            }
            SpotlightStyle::Ellipse => {
                let pts = ellipse_pts(sx + sw * 0.5, sy + sh * 0.5, sw * 0.5, sh * 0.5, 64);
                stroke_gpui_closed(window, origin, &pts, stroke_w, border);
            }
            SpotlightStyle::Circle => {
                let r = sw.min(sh) * 0.5;
                let pts = ellipse_pts(sx + sw * 0.5, sy + sh * 0.5, r, r, 64);
                stroke_gpui_closed(window, origin, &pts, stroke_w, border);
            }
        }
    }
}

fn stroke_gpui_closed(
    window: &mut Window,
    origin: Point<Pixels>,
    pts: &[[f32; 2]],
    width: Pixels,
    color: gpui_kit::Rgba,
) {
    if pts.len() < 2 {
        return;
    }
    let mut pb = PathBuilder::stroke(width);
    pb.move_to(gpui_pt(origin, pts[0]));
    for pt in &pts[1..] {
        pb.line_to(gpui_pt(origin, *pt));
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Paints a compact vector icon of `spotlight_style` inside `bounds` for toolbars.
pub(crate) fn paint_spotlight_style_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    spotlight_style: SpotlightStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let pad_x = (w * 0.14).max(2.0);
    let pad_y = (h * 0.16).max(2.0);
    let rw = (w - pad_x * 2.0).max(4.0);
    let rh = (h - pad_y * 2.0).max(4.0);
    let stroke_w = px(1.5);
    match spotlight_style {
        SpotlightStyle::Rect => {
            let box_bounds = Bounds::new(
                point(bounds.origin.x + px(pad_x), bounds.origin.y + px(pad_y)),
                size(px(rw), px(rh)),
            );
            stroke_gpui_box(window, box_bounds, color, stroke_w);
        }
        SpotlightStyle::Rounded => {
            let pts = rounded_rect_pts(pad_x, pad_y, rw, rh, 3.2);
            stroke_gpui_closed(window, bounds.origin, &pts, stroke_w, color);
        }
        SpotlightStyle::Ellipse => {
            let pts = ellipse_pts(pad_x + rw * 0.5, pad_y + rh * 0.5, rw * 0.5, rh * 0.5, 32);
            stroke_gpui_closed(window, bounds.origin, &pts, stroke_w, color);
        }
        SpotlightStyle::Circle => {
            let r = rw.min(rh) * 0.5;
            let pts = ellipse_pts(w * 0.5, h * 0.5, r, r, 32);
            stroke_gpui_closed(window, bounds.origin, &pts, stroke_w, color);
        }
    }
}

/// Dims every pixel outside the union of spotlight shapes in an SDR RGBA image.
pub(super) fn apply_spotlights_rgba(
    image: &mut RgbaImage,
    spotlights: &[SpotlightItem],
    scale: f32,
) {
    if spotlights.is_empty() {
        return;
    }
    let (w, h) = image.dimensions();
    let mut opacity_pct = 0.0_f32;
    let mut scaled: Vec<(f32, f32, f32, f32, SpotlightStyle)> =
        Vec::with_capacity(spotlights.len());
    let mut ux0 = f32::INFINITY;
    let mut uy0 = f32::INFINITY;
    let mut ux1 = f32::NEG_INFINITY;
    let mut uy1 = f32::NEG_INFINITY;
    for s in spotlights {
        opacity_pct = opacity_pct.max(s.opacity_pct);
        let (x, y, rw, rh) = aabb(s.from, s.to);
        let sx = x * scale;
        let sy = y * scale;
        let sw = rw * scale;
        let sh = rh * scale;
        ux0 = ux0.min(sx - 1.0);
        uy0 = uy0.min(sy - 1.0);
        ux1 = ux1.max(sx + sw + 1.0);
        uy1 = uy1.max(sy + sh + 1.0);
        scaled.push((sx, sy, sw, sh, s.style));
    }
    let alpha = (opacity_pct / 100.0).clamp(0.2, 0.85);
    let keep_full = 1.0 - alpha;
    let ux0_i = (ux0.floor() as i32).clamp(0, w as i32);
    let uy0_i = (uy0.floor() as i32).clamp(0, h as i32);
    let ux1_i = (ux1.ceil() as i32).clamp(0, w as i32);
    let uy1_i = (uy1.ceil() as i32).clamp(0, h as i32);
    let raw: &mut [u8] = image.as_mut();

    for py in 0..h as i32 {
        let in_y = py >= uy0_i && py < uy1_i;
        let py_f = py as f32 + 0.5;
        for px_i in 0..w as i32 {
            let idx = ((py as u32 * w + px_i as u32) * 4) as usize;
            if !in_y || px_i < ux0_i || px_i >= ux1_i {
                raw[idx] = (f32::from(raw[idx]) * keep_full).round() as u8;
                raw[idx + 1] = (f32::from(raw[idx + 1]) * keep_full).round() as u8;
                raw[idx + 2] = (f32::from(raw[idx + 2]) * keep_full).round() as u8;
                continue;
            }
            let px_f = px_i as f32 + 0.5;
            let mut min_d = f32::INFINITY;
            for &(sx, sy, sw, sh, style) in &scaled {
                let d = spotlight_sdf(px_f, py_f, sx, sy, sw, sh, style);
                if d < min_d {
                    min_d = d;
                }
            }
            let dim_cover = (min_d + 0.5).clamp(0.0, 1.0);
            if dim_cover > 0.0 {
                let keep = 1.0 - alpha * dim_cover;
                raw[idx] = (f32::from(raw[idx]) * keep).round() as u8;
                raw[idx + 1] = (f32::from(raw[idx + 1]) * keep).round() as u8;
                raw[idx + 2] = (f32::from(raw[idx + 2]) * keep).round() as u8;
            }
        }
    }
}

/// Dims linear f16 HDR samples outside the union of spotlight shapes.
pub(super) fn apply_spotlights_hdr(
    raw: &mut [u8],
    width: u32,
    height: u32,
    spotlights: &[SpotlightItem],
    scale: f32,
) {
    if spotlights.is_empty() {
        return;
    }
    let mut opacity_pct = 0.0_f32;
    let mut scaled: Vec<(f32, f32, f32, f32, SpotlightStyle)> =
        Vec::with_capacity(spotlights.len());
    let mut ux0 = f32::INFINITY;
    let mut uy0 = f32::INFINITY;
    let mut ux1 = f32::NEG_INFINITY;
    let mut uy1 = f32::NEG_INFINITY;
    for s in spotlights {
        opacity_pct = opacity_pct.max(s.opacity_pct);
        let (x, y, rw, rh) = aabb(s.from, s.to);
        let sx = x * scale;
        let sy = y * scale;
        let sw = rw * scale;
        let sh = rh * scale;
        ux0 = ux0.min(sx - 1.0);
        uy0 = uy0.min(sy - 1.0);
        ux1 = ux1.max(sx + sw + 1.0);
        uy1 = uy1.max(sy + sh + 1.0);
        scaled.push((sx, sy, sw, sh, s.style));
    }
    let alpha = (opacity_pct / 100.0).clamp(0.2, 0.85);
    let keep_full = (1.0 - alpha).powf(2.2);
    let ux0_i = (ux0.floor() as i32).clamp(0, width as i32);
    let uy0_i = (uy0.floor() as i32).clamp(0, height as i32);
    let ux1_i = (ux1.ceil() as i32).clamp(0, width as i32);
    let uy1_i = (uy1.ceil() as i32).clamp(0, height as i32);

    for py in 0..height as i32 {
        let in_y = py >= uy0_i && py < uy1_i;
        let py_f = py as f32 + 0.5;
        for px_i in 0..width as i32 {
            let keep = if !in_y || px_i < ux0_i || px_i >= ux1_i {
                keep_full
            } else {
                let px_f = px_i as f32 + 0.5;
                let mut min_d = f32::INFINITY;
                for &(sx, sy, sw, sh, style) in &scaled {
                    let d = spotlight_sdf(px_f, py_f, sx, sy, sw, sh, style);
                    if d < min_d {
                        min_d = d;
                    }
                }
                let dim_cover = (min_d + 0.5).clamp(0.0, 1.0);
                if dim_cover <= 0.0 {
                    continue;
                }
                (1.0 - alpha * dim_cover).powf(2.2)
            };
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

/// Strokes a subtle crisp white highlight border around a spotlight region on the vector layer.
pub(super) fn stroke_spotlight_border(
    pixmap: &mut Pixmap,
    from: [f32; 2],
    to: [f32; 2],
    spotlight_style: SpotlightStyle,
    scale: f32,
) {
    let (x, y, w, h) = aabb(from, to);
    if w < 0.5 || h < 0.5 {
        return;
    }
    let sx = x * scale;
    let sy = y * scale;
    let sw = w * scale;
    let sh = h * scale;
    let build_closed = |pts: &[[f32; 2]]| -> Option<tiny_skia::Path> {
        let mut pb = SkiaPath::new();
        pb.move_to(pts[0][0], pts[0][1]);
        for pt in &pts[1..] {
            pb.line_to(pt[0], pt[1]);
        }
        pb.close();
        pb.finish()
    };
    let path = match spotlight_style {
        SpotlightStyle::Rect => {
            build_closed(&[[sx, sy], [sx + sw, sy], [sx + sw, sy + sh], [sx, sy + sh]])
        }
        SpotlightStyle::Rounded => {
            let r = spotlight_corner_radius(w, h) * scale;
            let pts = rounded_rect_pts(sx, sy, sw, sh, r);
            build_closed(&pts)
        }
        SpotlightStyle::Ellipse => {
            let pts = ellipse_pts(sx + sw * 0.5, sy + sh * 0.5, sw * 0.5, sh * 0.5, 64);
            build_closed(&pts)
        }
        SpotlightStyle::Circle => {
            let r = sw.min(sh) * 0.5;
            SkiaPath::from_circle(sx + sw * 0.5, sy + sh * 0.5, r)
        }
    };
    if let Some(path) = path {
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 184);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (1.5 * scale).max(1.0),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}
