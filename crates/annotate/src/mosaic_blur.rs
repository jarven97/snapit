//! Gaussian-like box blur, brush-masked mosaic/blur rasterization, live preview
//! block generation, and toolbar preview icons for `MosaicStyle`.

use gpui_kit::{Bounds, PathBuilder, Pixels, Window, fill, point, px, size};
use snapit_core::{f16_bits_to_f32, f32_to_f16_bits};
use snapit_store::MosaicStyle;

use super::geom::{aabb, length, point_to_segment};
use super::mosaic::pixelate_hdr;
use super::mosaic::{MosaicBlock, MosaicSource, mosaic_blocks, pixelate};
use super::paint::gpui_pt;

pub(super) fn mosaic_brush_radius(size: f32) -> f32 {
    (size * 1.25).max(8.0)
}

/// Generates live preview blocks for any `MosaicStyle` (rect/brush × pixel/blur).
pub(super) fn mosaic_styled_blocks(
    from: [f32; 2],
    to: [f32; 2],
    points: &[[f32; 2]],
    mosaic_style: MosaicStyle,
    block_size: f32,
    source: MosaicSource<'_>,
    clip: [f32; 4],
) -> Vec<MosaicBlock> {
    if !mosaic_style.is_brush() {
        if !mosaic_style.is_blur() {
            return mosaic_blocks(from, to, block_size, source, clip);
        }
        let fine = (block_size * 0.45).clamp(3.0, 8.0);
        let mut blocks = mosaic_blocks(from, to, fine, source, clip);
        smooth_block_colors(&mut blocks, fine);
        return blocks;
    }
    if points.is_empty() {
        return Vec::new();
    }
    let radius = mosaic_brush_radius(block_size);
    let (bx, by, bw, bh) = brush_aabb(points, radius);
    let cell = if mosaic_style.is_blur() {
        (block_size * 0.5).clamp(4.0, 9.0)
    } else {
        block_size.max(4.0)
    };
    // Sample grid cells over the brush AABB and keep cells touched by the stroke.
    let mut sampled = mosaic_blocks([bx, by], [bx + bw, by + bh], cell, source, clip);
    if mosaic_style.is_blur() {
        smooth_block_colors(&mut sampled, cell);
    }
    // Split any horizontally merged blocks back to `cell` width when filtering by brush mask.
    let mut kept = Vec::new();
    for block in sampled {
        let mut cx = block.at[0];
        let end_x = block.at[0] + block.size[0];
        while cx < end_x - 0.01 {
            let step = cell.min(end_x - cx);
            let center = [cx + step * 0.5, block.at[1] + block.size[1] * 0.5];
            if point_near_stroke(center, points, radius) {
                kept.push(MosaicBlock {
                    at: [cx, block.at[1]],
                    size: [step, block.size[1]],
                    color: block.color,
                });
            }
            cx += step;
        }
    }
    kept
}

fn brush_aabb(points: &[[f32; 2]], radius: f32) -> (f32, f32, f32, f32) {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    (
        min_x - radius,
        min_y - radius,
        (max_x - min_x) + radius * 2.0,
        (max_y - min_y) + radius * 2.0,
    )
}

fn point_near_stroke(pt: [f32; 2], points: &[[f32; 2]], radius: f32) -> bool {
    match points {
        [] => false,
        [only] => length(*only, pt) <= radius,
        pts => pts
            .windows(2)
            .any(|pair| point_to_segment(pt[0], pt[1], pair[0], pair[1]) <= radius),
    }
}

/// Softens adjacent preview block colors so live `BlurRect`/`BlurBrush` reads
/// as a smooth blur rather than crisp pixel squares.
fn smooth_block_colors(blocks: &mut [MosaicBlock], step: f32) {
    if blocks.len() < 2 {
        return;
    }
    let snapshot: Vec<MosaicBlock> = blocks.to_vec();
    let max_dist = step * 1.65;
    for (i, dst) in blocks.iter_mut().enumerate() {
        let cx = dst.at[0] + dst.size[0] * 0.5;
        let cy = dst.at[1] + dst.size[1] * 0.5;
        let mut r = u32::from(dst.color[0]) * 2;
        let mut g = u32::from(dst.color[1]) * 2;
        let mut b = u32::from(dst.color[2]) * 2;
        let mut w = 2u32;
        let start = i.saturating_sub(24);
        let end = (i + 25).min(snapshot.len());
        for other in &snapshot[start..end] {
            let ox = other.at[0] + other.size[0] * 0.5;
            let oy = other.at[1] + other.size[1] * 0.5;
            if (ox - cx).abs() <= max_dist && (oy - cy).abs() <= max_dist {
                r += u32::from(other.color[0]);
                g += u32::from(other.color[1]);
                b += u32::from(other.color[2]);
                w += 1;
            }
        }
        dst.color = [(r / w) as u8, (g / w) as u8, (b / w) as u8, 255];
    }
}

/// Rasterizes any `MosaicStyle` directly onto an RGBA8 image buffer.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_mosaic_rgba(
    data: &mut [u8],
    width: u32,
    height: u32,
    from: [f32; 2],
    to: [f32; 2],
    points: &[[f32; 2]],
    mosaic_style: MosaicStyle,
    size: f32,
    scale: f32,
) {
    let block = (size * scale).round().max(2.0) as u32;
    match mosaic_style {
        MosaicStyle::PixelRect => {
            let (x, y, w, h) = aabb(from, to);
            pixelate(
                data,
                width,
                height,
                (
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    (w * scale).round().max(1.0) as u32,
                    (h * scale).round().max(1.0) as u32,
                ),
                block,
            );
        }
        MosaicStyle::BlurRect => {
            let (x, y, w, h) = aabb(from, to);
            let region = clamp_region(
                (x * scale).round() as i32,
                (y * scale).round() as i32,
                (w * scale).round().max(1.0) as u32,
                (h * scale).round().max(1.0) as u32,
                width,
                height,
            );
            let radius = ((size * scale * 0.55).round() as usize).clamp(2, 24);
            blur_rgba_region(data, width, region, radius, None);
        }
        MosaicStyle::PixelBrush | MosaicStyle::BlurBrush => {
            if points.is_empty() {
                return;
            }
            let radius = mosaic_brush_radius(size);
            let (bx, by, bw, bh) = brush_aabb(points, radius);
            let region = clamp_region(
                (bx * scale).round() as i32,
                (by * scale).round() as i32,
                (bw * scale).round().max(1.0) as u32,
                (bh * scale).round().max(1.0) as u32,
                width,
                height,
            );
            if region.2 == 0 || region.3 == 0 {
                return;
            }
            let (rx, ry, rw, rh) = region;
            let mut copy = data.to_vec();
            if mosaic_style == MosaicStyle::PixelBrush {
                pixelate(&mut copy, width, height, (rx as i32, ry as i32, rw, rh), block);
            } else {
                let blur_r = ((size * scale * 0.55).round() as usize).clamp(2, 24);
                blur_rgba_region(&mut copy, width, region, blur_r, None);
            }
            let mask_radius = radius * scale;
            let scaled_pts: Vec<[f32; 2]> =
                points.iter().map(|p| [p[0] * scale, p[1] * scale]).collect();
            for py in ry..ry + rh {
                for px in rx..rx + rw {
                    if point_near_stroke([px as f32 + 0.5, py as f32 + 0.5], &scaled_pts, mask_radius)
                    {
                        let idx = ((py * width + px) * 4) as usize;
                        data[idx..idx + 4].copy_from_slice(&copy[idx..idx + 4]);
                    }
                }
            }
        }
    }
}

/// Rasterizes any `MosaicStyle` onto a linear f16 HDR buffer.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_mosaic_hdr(
    raw: &mut [u8],
    width: u32,
    height: u32,
    from: [f32; 2],
    to: [f32; 2],
    points: &[[f32; 2]],
    mosaic_style: MosaicStyle,
    size: f32,
    scale: f32,
) {
    let block = (size * scale).round().max(2.0) as u32;
    match mosaic_style {
        MosaicStyle::PixelRect => {
            let (x, y, w, h) = aabb(from, to);
            pixelate_hdr(
                raw,
                width,
                height,
                (
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    (w * scale).round().max(1.0) as u32,
                    (h * scale).round().max(1.0) as u32,
                ),
                block,
            );
        }
        MosaicStyle::BlurRect => {
            let (x, y, w, h) = aabb(from, to);
            let region = clamp_region(
                (x * scale).round() as i32,
                (y * scale).round() as i32,
                (w * scale).round().max(1.0) as u32,
                (h * scale).round().max(1.0) as u32,
                width,
                height,
            );
            let radius = ((size * scale * 0.55).round() as usize).clamp(2, 24);
            blur_hdr_region(raw, width, region, radius);
        }
        MosaicStyle::PixelBrush | MosaicStyle::BlurBrush => {
            if points.is_empty() {
                return;
            }
            let radius = mosaic_brush_radius(size);
            let (bx, by, bw, bh) = brush_aabb(points, radius);
            let region = clamp_region(
                (bx * scale).round() as i32,
                (by * scale).round() as i32,
                (bw * scale).round().max(1.0) as u32,
                (bh * scale).round().max(1.0) as u32,
                width,
                height,
            );
            if region.2 == 0 || region.3 == 0 {
                return;
            }
            let (rx, ry, rw, rh) = region;
            let mut copy = raw.to_vec();
            if mosaic_style == MosaicStyle::PixelBrush {
                pixelate_hdr(&mut copy, width, height, (rx as i32, ry as i32, rw, rh), block);
            } else {
                let blur_r = ((size * scale * 0.55).round() as usize).clamp(2, 24);
                blur_hdr_region(&mut copy, width, region, blur_r);
            }
            let mask_radius = radius * scale;
            let scaled_pts: Vec<[f32; 2]> =
                points.iter().map(|p| [p[0] * scale, p[1] * scale]).collect();
            for py in ry..ry + rh {
                for px in rx..rx + rw {
                    if point_near_stroke([px as f32 + 0.5, py as f32 + 0.5], &scaled_pts, mask_radius)
                    {
                        let idx = ((py * width + px) * 6) as usize;
                        raw[idx..idx + 6].copy_from_slice(&copy[idx..idx + 6]);
                    }
                }
            }
        }
    }
}

fn clamp_region(x: i32, y: i32, w: u32, h: u32, img_w: u32, img_h: u32) -> (u32, u32, u32, u32) {
    let x0 = x.clamp(0, img_w as i32) as u32;
    let y0 = y.clamp(0, img_h as i32) as u32;
    let x1 = x.saturating_add_unsigned(w).clamp(x0 as i32, img_w as i32) as u32;
    let y1 = y.saturating_add_unsigned(h).clamp(y0 as i32, img_h as i32) as u32;
    (x0, y0, x1 - x0, y1 - y0)
}

/// Fast 3-pass separable box blur approximating a Gaussian blur on `region`.
fn blur_rgba_region(
    data: &mut [u8],
    img_w: u32,
    region: (u32, u32, u32, u32),
    radius: usize,
    _mask: Option<&[bool]>,
) {
    let (rx, ry, rw, rh) = region;
    if rw == 0 || rh == 0 || radius == 0 {
        return;
    }
    let rw = rw as usize;
    let rh = rh as usize;
    let mut buf = vec![0u8; rw * rh * 4];
    for y in 0..rh {
        let src = ((ry as usize + y) * img_w as usize + rx as usize) * 4;
        buf[y * rw * 4..(y + 1) * rw * 4].copy_from_slice(&data[src..src + rw * 4]);
    }
    let mut tmp = vec![0u8; rw * rh * 4];
    for _ in 0..3 {
        box_blur_h_rgba(&buf, &mut tmp, rw, rh, radius);
        box_blur_v_rgba(&tmp, &mut buf, rw, rh, radius);
    }
    for y in 0..rh {
        let dst = ((ry as usize + y) * img_w as usize + rx as usize) * 4;
        data[dst..dst + rw * 4].copy_from_slice(&buf[y * rw * 4..(y + 1) * rw * 4]);
    }
}

fn box_blur_h_rgba(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let win = (r * 2 + 1) as u32;
    for y in 0..h {
        let row = y * w * 4;
        let mut sum = [0u32; 4];
        for dx in -(r as isize)..=(r as isize) {
            let x = dx.clamp(0, (w - 1) as isize) as usize;
            let i = row + x * 4;
            for c in 0..4 {
                sum[c] += u32::from(src[i + c]);
            }
        }
        for x in 0..w {
            let o = row + x * 4;
            for c in 0..4 {
                dst[o + c] = (sum[c] / win) as u8;
            }
            let remove_x = (x as isize - r as isize).clamp(0, (w - 1) as isize) as usize;
            let add_x = (x as isize + r as isize + 1).clamp(0, (w - 1) as isize) as usize;
            let ri = row + remove_x * 4;
            let ai = row + add_x * 4;
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(src[ai + c]) - u32::from(src[ri + c]);
            }
        }
    }
}

fn box_blur_v_rgba(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let win = (r * 2 + 1) as u32;
    for x in 0..w {
        let mut sum = [0u32; 4];
        for dy in -(r as isize)..=(r as isize) {
            let y = dy.clamp(0, (h - 1) as isize) as usize;
            let i = (y * w + x) * 4;
            for c in 0..4 {
                sum[c] += u32::from(src[i + c]);
            }
        }
        for y in 0..h {
            let o = (y * w + x) * 4;
            for c in 0..4 {
                dst[o + c] = (sum[c] / win) as u8;
            }
            let remove_y = (y as isize - r as isize).clamp(0, (h - 1) as isize) as usize;
            let add_y = (y as isize + r as isize + 1).clamp(0, (h - 1) as isize) as usize;
            let ri = (remove_y * w + x) * 4;
            let ai = (add_y * w + x) * 4;
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(src[ai + c]) - u32::from(src[ri + c]);
            }
        }
    }
}

fn blur_hdr_region(raw: &mut [u8], img_w: u32, region: (u32, u32, u32, u32), radius: usize) {
    let (rx, ry, rw, rh) = region;
    if rw == 0 || rh == 0 || radius == 0 {
        return;
    }
    let rw = rw as usize;
    let rh = rh as usize;
    let mut buf = vec![[0.0f32; 3]; rw * rh];
    for y in 0..rh {
        for x in 0..rw {
            let idx = ((ry as usize + y) * img_w as usize + rx as usize + x) * 6;
            buf[y * rw + x] = [
                f16_bits_to_f32(u16::from_le_bytes([raw[idx], raw[idx + 1]])),
                f16_bits_to_f32(u16::from_le_bytes([raw[idx + 2], raw[idx + 3]])),
                f16_bits_to_f32(u16::from_le_bytes([raw[idx + 4], raw[idx + 5]])),
            ];
        }
    }
    let mut tmp = vec![[0.0f32; 3]; rw * rh];
    let win = (radius * 2 + 1) as f32;
    for _ in 0..2 {
        for y in 0..rh {
            for x in 0..rw {
                let mut sum = [0.0f32; 3];
                for dx in -(radius as isize)..=(radius as isize) {
                    let sx = (x as isize + dx).clamp(0, (rw - 1) as isize) as usize;
                    let p = buf[y * rw + sx];
                    for c in 0..3 {
                        sum[c] += p[c];
                    }
                }
                tmp[y * rw + x] = [sum[0] / win, sum[1] / win, sum[2] / win];
            }
        }
        for y in 0..rh {
            for x in 0..rw {
                let mut sum = [0.0f32; 3];
                for dy in -(radius as isize)..=(radius as isize) {
                    let sy = (y as isize + dy).clamp(0, (rh - 1) as isize) as usize;
                    let p = tmp[sy * rw + x];
                    for c in 0..3 {
                        sum[c] += p[c];
                    }
                }
                buf[y * rw + x] = [sum[0] / win, sum[1] / win, sum[2] / win];
            }
        }
    }
    for y in 0..rh {
        for x in 0..rw {
            let idx = ((ry as usize + y) * img_w as usize + rx as usize + x) * 6;
            for (c, v) in buf[y * rw + x].iter().enumerate() {
                let bits = f32_to_f16_bits(*v);
                raw[idx + c * 2..idx + c * 2 + 2].copy_from_slice(&bits.to_le_bytes());
            }
        }
    }
}

/// Paints a compact vector icon of `mosaic_style` inside `bounds` for toolbars.
pub fn paint_mosaic_style_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    mosaic_style: MosaicStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let pad_x = (w * 0.14).max(2.0);
    let pad_y = (h * 0.16).max(2.0);
    let rw = (w - pad_x * 2.0).max(6.0);
    let rh = (h - pad_y * 2.0).max(6.0);
    match mosaic_style {
        MosaicStyle::PixelRect => {
            let cols = 4;
            let rows = 3;
            let cw = rw / cols as f32;
            let ch = rh / rows as f32;
            for r in 0..rows {
                for c in 0..cols {
                    let mut cell_color = color;
                    cell_color.a *= if (r + c) % 2 == 0 { 0.9 } else { 0.3 };
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                bounds.origin.x + px(pad_x + c as f32 * cw),
                                bounds.origin.y + px(pad_y + r as f32 * ch),
                            ),
                            size(px(cw), px(ch)),
                        ),
                        cell_color,
                    ));
                }
            }
        }
        MosaicStyle::BlurRect => {
            for (inset, alpha) in [(0.0, 0.2), (1.8, 0.4), (3.4, 0.72)] {
                let mut c = color;
                c.a *= alpha;
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(
                                bounds.origin.x + px(pad_x + inset),
                                bounds.origin.y + px(pad_y + inset * 0.7),
                            ),
                            size(
                                px((rw - inset * 2.0).max(2.0)),
                                px((rh - inset * 1.4).max(2.0)),
                            ),
                        ),
                        c,
                    )
                    .corner_radii(px(3.0)),
                );
            }
        }
        MosaicStyle::PixelBrush => {
            let pts = [
                [pad_x + 1.5, h * 0.68],
                [w * 0.36, h * 0.34],
                [w * 0.62, h * 0.66],
                [w - pad_x - 1.5, h * 0.32],
            ];
            let s = 3.2;
            for (i, pt) in pts.iter().enumerate() {
                let mut c = color;
                c.a *= if i % 2 == 0 { 0.9 } else { 0.45 };
                window.paint_quad(fill(
                    Bounds::new(
                        point(
                            bounds.origin.x + px(pt[0] - s * 0.5),
                            bounds.origin.y + px(pt[1] - s * 0.5),
                        ),
                        size(px(s), px(s)),
                    ),
                    c,
                ));
            }
        }
        MosaicStyle::BlurBrush => {
            let pts = [
                [pad_x + 1.0, h * 0.68],
                [w * 0.38, h * 0.32],
                [w * 0.64, h * 0.68],
                [w - pad_x - 1.0, h * 0.32],
            ];
            for (width, alpha) in [(5.2, 0.25), (2.8, 0.65)] {
                let mut c = color;
                c.a *= alpha;
                let mut builder = PathBuilder::stroke(px(width));
                builder.move_to(gpui_pt(bounds.origin, pts[0]));
                for pt in &pts[1..] {
                    builder.line_to(gpui_pt(bounds.origin, *pt));
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, c);
                }
            }
        }
    }
}
