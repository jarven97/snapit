//! Fontdue text and step-badge digit rasterization onto tiny-skia pixmaps.

use std::sync::OnceLock;

use tiny_skia::Pixmap;

use super::DIGITS;

pub(super) fn draw_text(
    pixmap: &mut Pixmap,
    at: [f32; 2],
    text: &str,
    scale: f32,
    font_size: f32,
    color: [u8; 4],
) {
    if text.is_empty() {
        return;
    }
    let size = (font_size * scale).max(8.0);
    draw_label(
        pixmap,
        at[0] * scale,
        at[1] * scale + size * 0.8,
        text,
        size,
        color,
        false,
    );
}

pub(super) fn draw_label(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    text: &str,
    size: f32,
    color: [u8; 4],
    center: bool,
) {
    if let Some(font) = annotation_font() {
        stamp_fontdue(pixmap, font, [x, y], text, size, color, center);
        return;
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        stamp_digits(pixmap, x, y, text, size, color, center);
    }
}

fn stamp_fontdue(
    pixmap: &mut Pixmap,
    font: &fontdue::Font,
    at: [f32; 2],
    text: &str,
    size: f32,
    color: [u8; 4],
    center: bool,
) {
    if !center {
        let mut x = at[0];
        let baseline = at[1];
        for ch in text.chars() {
            let (metrics, bitmap) = font.rasterize(ch, size);
            let gx = x + metrics.xmin as f32;
            let gy = baseline - metrics.height as f32 - metrics.ymin as f32;
            stamp_coverage(
                pixmap,
                gx.round() as i32,
                gy.round() as i32,
                metrics.width as u32,
                metrics.height as u32,
                &bitmap,
                color,
            );
            x += metrics.advance_width;
        }
        return;
    }

    let mut glyphs = Vec::new();
    let mut pen_x = 0.0_f32;
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for ch in text.chars() {
        let (metrics, bitmap) = font.rasterize(ch, size);
        if metrics.width > 0 && metrics.height > 0 {
            let gx_min = pen_x + metrics.xmin as f32;
            let gx_max = gx_min + metrics.width as f32;
            let gy_min = -(metrics.height as f32 + metrics.ymin as f32);
            let gy_max = -(metrics.ymin as f32);
            min_x = min_x.min(gx_min);
            max_x = max_x.max(gx_max);
            min_y = min_y.min(gy_min);
            max_y = max_y.max(gy_max);
        }
        glyphs.push((metrics, bitmap, pen_x));
        pen_x += metrics.advance_width;
    }
    if glyphs.is_empty() || !min_x.is_finite() {
        return;
    }
    let x_offset = at[0] - (min_x + max_x) / 2.0;
    let baseline = at[1] - (min_y + max_y) / 2.0;
    for (metrics, bitmap, glyph_x) in glyphs {
        let gx = x_offset + glyph_x + metrics.xmin as f32;
        let gy = baseline - metrics.height as f32 - metrics.ymin as f32;
        stamp_coverage(
            pixmap,
            gx.round() as i32,
            gy.round() as i32,
            metrics.width as u32,
            metrics.height as u32,
            &bitmap,
            color,
        );
    }
}

fn stamp_digits(
    pixmap: &mut Pixmap,
    mut x: f32,
    y: f32,
    text: &str,
    size: f32,
    color: [u8; 4],
    center: bool,
) {
    let cell = (size / 7.0).round().max(1.0) as i32;
    let digits: Vec<u8> = text
        .bytes()
        .filter_map(|b| b.is_ascii_digit().then_some(b - b'0'))
        .collect();
    if digits.is_empty() {
        return;
    }
    if center {
        x -= ((digits.len() as i32 * 6 - 1) * cell) as f32 / 2.0;
        let top = y - (7 * cell) as f32 / 2.0;
        stamp_digit_row(
            pixmap,
            x.round() as i32,
            top.round() as i32,
            &digits,
            cell,
            color,
        );
        return;
    }
    stamp_digit_row(
        pixmap,
        x.round() as i32,
        y.round() as i32,
        &digits,
        cell,
        color,
    );
}

fn stamp_digit_row(pixmap: &mut Pixmap, x: i32, y: i32, digits: &[u8], cell: i32, color: [u8; 4]) {
    for (i, digit) in digits.iter().enumerate() {
        let ox = x + i as i32 * 6 * cell;
        let glyph = DIGITS[*digit as usize];
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..5 {
                if bits & (1 << (4 - col)) == 0 {
                    continue;
                }
                for dy in 0..cell {
                    for dx in 0..cell {
                        put_opaque(
                            pixmap,
                            ox + col * cell + dx,
                            y + row as i32 * cell + dy,
                            color,
                        );
                    }
                }
            }
        }
    }
}

fn stamp_coverage(
    pixmap: &mut Pixmap,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    coverage: &[u8],
    color: [u8; 4],
) {
    let pw = pixmap.width();
    let ph = pixmap.height() as i32;
    let stride = pw;
    let data = pixmap.data_mut();
    for row in 0..height as i32 {
        for col in 0..width as i32 {
            let cover = coverage[(row as u32 * width + col as u32) as usize];
            if cover == 0 {
                continue;
            }
            let dest_x = x + col;
            let dest_y = y + row;
            if dest_x < 0 || dest_y < 0 || dest_x >= pw as i32 || dest_y >= ph {
                continue;
            }
            let i = ((dest_y as u32 * stride + dest_x as u32) * 4) as usize;
            blend_over(&mut data[i..i + 4], color, cover);
        }
    }
}

fn put_opaque(pixmap: &mut Pixmap, x: i32, y: i32, color: [u8; 4]) {
    let w = pixmap.width() as i32;
    let h = pixmap.height() as i32;
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let i = ((y as u32 * pixmap.width() + x as u32) * 4) as usize;
    pixmap.data_mut()[i..i + 4].copy_from_slice(&color);
}

fn blend_over(dest: &mut [u8], src: [u8; 4], cover: u8) {
    let a = src[3] as u16 * cover as u16 / 255;
    if a == 0 {
        return;
    }
    let ia = 255 - a;
    dest[0] = ((src[0] as u16 * a + dest[0] as u16 * ia) / 255) as u8;
    dest[1] = ((src[1] as u16 * a + dest[1] as u16 * ia) / 255) as u8;
    dest[2] = ((src[2] as u16 * a + dest[2] as u16 * ia) / 255) as u8;
    dest[3] = (a + dest[3] as u16 * ia / 255) as u8;
}


fn annotation_font() -> Option<&'static fontdue::Font> {
    static FONT: OnceLock<Option<fontdue::Font>> = OnceLock::new();
    FONT.get_or_init(load_font).as_ref()
}

fn load_font() -> Option<fontdue::Font> {
    const CANDIDATES: &[&str] = &[
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        r"C:\Windows\Fonts\arialuni.ttf",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\arial.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ];
    for path in CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if let Ok(font) = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()) {
            return Some(font);
        }
    }
    None
}

