//! Fontdue text and step-badge digit rasterization onto tiny-skia pixmaps.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use snapit_store::{TextFont, TextStyle};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use super::DIGITS;
use super::raster::rgba;
use super::text::{TEXT_LINE_HEIGHT_FACTOR, contrast_rgb};

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_text_styled(
    pixmap: &mut Pixmap,
    at: [f32; 2],
    text: &str,
    text_style: TextStyle,
    text_font: TextFont,
    scale: f32,
    font_size: f32,
    color_rgb: u32,
) {
    if text.is_empty() {
        return;
    }
    let size = (font_size * scale).max(8.0);
    let line_height = size * TEXT_LINE_HEIGHT_FACTOR;
    let lines: Vec<&str> = text.split('\n').collect();
    let fonts = fonts_for_preset(text_font);
    let (pad_x, pad_y) = if text_style == TextStyle::Pill {
        ((size * 0.45).max(6.0 * scale), (size * 0.22).max(3.0 * scale))
    } else {
        (0.0, 0.0)
    };
    let base_x = at[0] * scale;
    let base_y = at[1] * scale;

    if text_style == TextStyle::Pill {
        let max_w = lines
            .iter()
            .map(|l| measure_line_width_with_fonts(l, size, &fonts))
            .fold(0.0_f32, f32::max)
            .max(size * 0.6);
        let pill_w = max_w + pad_x * 2.0;
        let pill_h = lines.len().max(1) as f32 * line_height + pad_y * 2.0;
        let radius = (size * 0.3).clamp(4.0 * scale, 12.0 * scale);
        fill_rounded_rect(pixmap, base_x, base_y, pill_w, pill_h, radius, rgba(color_rgb));
    }

    let fg = if text_style == TextStyle::Pill {
        rgba(contrast_rgb(color_rgb))
    } else {
        rgba(color_rgb)
    };
    let bold = matches!(text_style, TextStyle::Bold | TextStyle::Outlined) || text_font == TextFont::Display;
    let bold_dx = (size * 0.045).clamp(1.0, 2.5);
    let outline_d = (size * 0.065).clamp(1.0, 3.0);
    let halo = rgba(contrast_rgb(color_rgb));

    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let lx = base_x + pad_x;
        let ly = base_y + pad_y + i as f32 * line_height + size * 0.82;
        if text_style == TextStyle::Outlined {
            for (ox, oy) in [
                (-outline_d, 0.0),
                (outline_d, 0.0),
                (0.0, -outline_d),
                (0.0, outline_d),
                (-outline_d, -outline_d),
                (outline_d, -outline_d),
                (-outline_d, outline_d),
                (outline_d, outline_d),
            ] {
                stamp_font_chain(pixmap, &fonts, [lx + ox, ly + oy], line, size, halo, false);
            }
        }
        stamp_font_chain(pixmap, &fonts, [lx, ly], line, size, fg, false);
        if bold {
            stamp_font_chain(pixmap, &fonts, [lx + bold_dx, ly], line, size, fg, false);
        }
    }
}

pub(super) fn measure_line_width(text: &str, size: f32) -> f32 {
    measure_line_width_with_fonts(text, size, &fonts_for_preset(TextFont::System))
}

fn measure_line_width_with_fonts(text: &str, size: f32, fonts: &[Arc<fontdue::Font>]) -> f32 {
    if !fonts.is_empty() {
        return text
            .chars()
            .map(|ch| {
                font_for_char(fonts, ch)
                    .map(|f| f.metrics(ch, size).advance_width)
                    .unwrap_or(size * 0.6)
            })
            .sum();
    }
    text.chars()
        .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
        .sum::<f32>()
        * size
}

pub(super) fn fill_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: [u8; 4],
) {
    let r = r.min(w * 0.5).min(h * 0.5);
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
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
    let fonts = fonts_for_preset(TextFont::System);
    if !fonts.is_empty() {
        stamp_font_chain(pixmap, &fonts, [x, y], text, size, color, center);
        return;
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        stamp_digits(pixmap, x, y, text, size, color, center);
    }
}

fn font_for_char(fonts: &[Arc<fontdue::Font>], ch: char) -> Option<&fontdue::Font> {
    fonts
        .iter()
        .find(|font| font.has_glyph(ch))
        .or_else(|| fonts.first())
        .map(|f| f.as_ref())
}

fn stamp_font_chain(
    pixmap: &mut Pixmap,
    fonts: &[Arc<fontdue::Font>],
    at: [f32; 2],
    text: &str,
    size: f32,
    color: [u8; 4],
    center: bool,
) {
    if fonts.is_empty() {
        return;
    }
    if !center {
        let mut x = at[0];
        let baseline = at[1];
        for ch in text.chars() {
            let Some(font) = font_for_char(fonts, ch) else {
                continue;
            };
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
        let Some(font) = font_for_char(fonts, ch) else {
            continue;
        };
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


type FontCache = HashMap<&'static str, Option<Arc<fontdue::Font>>>;

fn load_font_cached(path: &'static str) -> Option<Arc<fontdue::Font>> {
    static CACHE: OnceLock<Mutex<FontCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(entry) = guard.get(path)
    {
        return entry.clone();
    }
    let loaded = std::fs::read(path)
        .ok()
        .and_then(|bytes| fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).ok())
        .map(Arc::new);
    if let Ok(mut guard) = cache.lock() {
        guard.entry(path).or_insert_with(|| loaded.clone());
    }
    loaded
}

fn font_paths_for(preset: TextFont) -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    match preset {
        TextFont::System => &[
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/Helvetica.ttc",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
        ],
        TextFont::Serif => &[
            "/System/Library/Fonts/Supplemental/Songti.ttc",
            "/System/Library/Fonts/Supplemental/Georgia.ttf",
            "/System/Library/Fonts/NewYork.ttf",
            "/System/Library/Fonts/PingFang.ttc",
        ],
        TextFont::Mono => &[
            "/System/Library/Fonts/Menlo.ttc",
            "/System/Library/Fonts/SFNSMono.ttf",
            "/System/Library/Fonts/PingFang.ttc",
        ],
        TextFont::Rounded => &[
            "/System/Library/Fonts/ヒラギノ丸ゴ ProN W4.ttc",
            "/System/Library/Fonts/Supplemental/Arial Rounded Bold.ttf",
            "/System/Library/Fonts/PingFang.ttc",
        ],
        TextFont::Handwriting => &[
            "/System/Library/Fonts/Supplemental/Kaiti.ttc",
            "/System/Library/Fonts/Supplemental/Bradley Hand Bold.ttf",
            "/System/Library/Fonts/PingFang.ttc",
        ],
        TextFont::Display => &[
            "/System/Library/Fonts/Supplemental/Impact.ttf",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/PingFang.ttc",
        ],
    }
    #[cfg(target_os = "windows")]
    match preset {
        TextFont::System => &[
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\arial.ttf",
        ],
        TextFont::Serif => &[
            r"C:\Windows\Fonts\simsun.ttc",
            r"C:\Windows\Fonts\georgia.ttf",
            r"C:\Windows\Fonts\msyh.ttc",
        ],
        TextFont::Mono => &[
            r"C:\Windows\Fonts\consola.ttf",
            r"C:\Windows\Fonts\cour.ttf",
            r"C:\Windows\Fonts\msyh.ttc",
        ],
        TextFont::Rounded => &[
            r"C:\Windows\Fonts\simyou.ttf",
            r"C:\Windows\Fonts\msyh.ttc",
        ],
        TextFont::Handwriting => &[
            r"C:\Windows\Fonts\simkai.ttf",
            r"C:\Windows\Fonts\comic.ttf",
            r"C:\Windows\Fonts\msyh.ttc",
        ],
        TextFont::Display => &[
            r"C:\Windows\Fonts\impact.ttf",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\msyh.ttc",
        ],
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    match preset {
        TextFont::Mono => &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        ],
        TextFont::Serif | TextFont::Handwriting => &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        ],
        _ => &[
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
    }
}

fn fonts_for_preset(preset: TextFont) -> Vec<Arc<fontdue::Font>> {
    let mut chain = Vec::new();
    for &path in font_paths_for(preset) {
        if let Some(font) = load_font_cached(path)
            && !chain.iter().any(|existing| Arc::ptr_eq(existing, &font))
        {
            chain.push(font);
        }
    }
    chain
}

