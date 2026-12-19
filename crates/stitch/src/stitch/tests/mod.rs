mod core;
mod matcher;
mod preview_and_jumps;
mod sidebars;

use super::*;

/// Build a rich synthetic long document with horizontal bars, text-like
/// vertical glyphs, optional sticky header/footer, and an optional moving
/// scrollbar on the right edge.
pub(super) fn make_document(width: u32, content_height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, content_height);
    for y in 0..content_height {
        let band = y / 40;
        let bg = if band % 2 == 0 { 246u8 } else { 234u8 };
        for x in 0..width {
            let mut r = bg;
            let mut g = bg;
            let mut b = bg;
            // Distinct per-row color/pattern bars so shifts are unambiguous.
            let local_y = y % 40;
            if (10..26).contains(&local_y) && x >= 24 && x < width - 40 {
                // Pseudo-text blocks seeded by `band` and `x`.
                let cell = x / 10;
                let hash = band
                    .wrapping_mul(2654435761)
                    .wrapping_add(cell.wrapping_mul(1597334677));
                if hash % 3 != 0 && x % 10 < 7 {
                    r = ((band * 37) % 160 + 20) as u8;
                    g = ((band * 73) % 160 + 20) as u8;
                    b = ((band * 113) % 160 + 20) as u8;
                }
            }
            if local_y == 0 {
                r = 210;
                g = 215;
                b = 225;
            }
            img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    img
}

pub(super) fn viewport_frame(
    doc: &RgbaImage,
    scroll_y: u32,
    view_h: u32,
    sticky_top: u32,
    sticky_bottom: u32,
    shadow: bool,
    scrollbar: bool,
) -> RgbaImage {
    let w = doc.width();
    let mut out = RgbaImage::new(w, view_h);
    let active_h = view_h - sticky_top - sticky_bottom;
    for y in 0..view_h {
        for x in 0..w {
            let mut px = if y < sticky_top {
                // Textured sticky header
                let v = if y == sticky_top - 1 {
                    80
                } else {
                    42 + ((x / 12 + y) % 5) as u8 * 15
                };
                image::Rgba([v, v + 10, v + 25, 255])
            } else if y >= view_h - sticky_bottom {
                // Textured sticky footer
                let ly = y - (view_h - sticky_bottom);
                let v = if ly == 0 {
                    90
                } else {
                    52 + ((x / 12 + ly) % 4) as u8 * 14
                };
                image::Rgba([v + 15, v, v + 5, 255])
            } else {
                let doc_y = (scroll_y + (y - sticky_top)).min(doc.height() - 1);
                let mut p = *doc.get_pixel(x, doc_y);
                // Simulate sticky header drop shadow on the top 6 px of content.
                if shadow && sticky_top > 0 && y - sticky_top < 6 {
                    let fade = (6 - (y - sticky_top)) as u8 * 8;
                    p.0[0] = p.0[0].saturating_sub(fade);
                    p.0[1] = p.0[1].saturating_sub(fade);
                    p.0[2] = p.0[2].saturating_sub(fade);
                }
                p
            };
            if scrollbar && x >= w - 12 && x < w - 2 {
                let thumb_y = (scroll_y * (view_h - 60) / doc.height().max(1)).min(view_h - 60);
                if y >= thumb_y && y < thumb_y + 50 {
                    px = image::Rgba([110, 110, 120, 255]);
                } else {
                    px = image::Rgba([225, 225, 228, 255]);
                }
            }
            out.put_pixel(x, y, px);
        }
    }
    let _ = active_h;
    out
}

