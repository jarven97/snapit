//! Pure-Rust QR code detection and decoding across all platforms.

use anyhow::Result;
use rqrr::PreparedImage;

use crate::{RgbaImage, TextBounds, overlap_ratio};

const MAX_WORKING_SIDE: u32 = 2048;
const SMALL_UPSCALE_MIN_SIDE: usize = 320;
const SMALL_UPSCALE_MAX_SIDE: usize = 640;
const FULL_RES_PIXEL_LIMIT: u64 = 32_000_000;
const QR_TALL_THRESHOLD: u32 = 4096;
const QR_STRIP_HEIGHT: u32 = 3600;
const QR_STRIP_OVERLAP: u32 = 640;
const QR_STRIP_BYTES: usize = 64 * 1024 * 1024;
const DUPLICATE_OVERLAP_MIN: f32 = 0.3;

/// One decoded QR code located in image pixels, origin at the top-left.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct QrCode {
    pub payload: String,
    pub bounds: TextBounds,
}

impl QrCode {
    pub fn new(payload: impl Into<String>, bounds: TextBounds) -> Self {
        Self {
            payload: payload.into(),
            bounds,
        }
    }

    /// Returns the trimmed payload when it is a safe `http://` or `https://` URL.
    pub fn http_url(&self) -> Option<&str> {
        let trimmed = self.payload.trim();
        if trimmed.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return None;
        }
        let rest = trimmed
            .get(..7)
            .filter(|p| p.eq_ignore_ascii_case("http://"))
            .map(|_| &trimmed[7..])
            .or_else(|| {
                trimmed
                    .get(..8)
                    .filter(|p| p.eq_ignore_ascii_case("https://"))
                    .map(|_| &trimmed[8..])
            })?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or("");
        if host.is_empty() || host.starts_with('.') || host.starts_with(':') {
            return None;
        }
        Some(trimmed)
    }

    /// Collapses whitespace into a single line and truncates to `max_chars` with `…`.
    pub fn preview(&self, max_chars: usize) -> String {
        let collapsed = self.payload.split_whitespace().collect::<Vec<_>>().join(" ");
        if max_chars == 0 {
            return String::new();
        }
        let count = collapsed.chars().count();
        if count <= max_chars {
            return collapsed;
        }
        if max_chars == 1 {
            return "…".to_string();
        }
        let mut out: String = collapsed.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

/// Detect and decode all QR codes in `image`.
pub fn detect_qr(image: &RgbaImage) -> Vec<QrCode> {
    let orig_w = image.width();
    let orig_h = image.height();
    if orig_w < 16 || orig_h < 16 {
        return Vec::new();
    }

    let (luma, work_w, work_h) = rgba_to_luma_scaled(image, MAX_WORKING_SIDE);
    let inv_sx = orig_w as f32 / work_w as f32;
    let inv_sy = orig_h as f32 / work_h as f32;

    let mut found = scan_luma_passes(&luma, work_w, work_h);
    if !found.is_empty() {
        for code in &mut found {
            scale_and_clamp_bounds(&mut code.bounds, inv_sx, inv_sy, orig_w as f32, orig_h as f32);
        }
        return dedupe_and_sort(found);
    }

    if work_w.max(work_h) > 0
        && work_w.min(work_h) < SMALL_UPSCALE_MIN_SIDE
        && work_w.max(work_h) <= SMALL_UPSCALE_MAX_SIDE
    {
        let (up, up_w, up_h) = upscale_2x(&luma, work_w, work_h);
        let mut small_found = scan_luma_passes(&up, up_w, up_h);
        if !small_found.is_empty() {
            for code in &mut small_found {
                scale_and_clamp_bounds(
                    &mut code.bounds,
                    inv_sx * 0.5,
                    inv_sy * 0.5,
                    orig_w as f32,
                    orig_h as f32,
                );
            }
            return dedupe_and_sort(small_found);
        }
    }

    if orig_w.max(orig_h) > MAX_WORKING_SIDE
        && u64::from(orig_w) * u64::from(orig_h) <= FULL_RES_PIXEL_LIMIT
    {
        let full_luma = rgba_to_luma_full(image);
        let mut full_found = scan_luma_padded(&full_luma, orig_w as usize, orig_h as usize, false);
        if !full_found.is_empty() {
            for code in &mut full_found {
                scale_and_clamp_bounds(&mut code.bounds, 1.0, 1.0, orig_w as f32, orig_h as f32);
            }
            return dedupe_and_sort(full_found);
        }
    }

    Vec::new()
}

/// Detect and decode QR codes across an arbitrarily tall image supplied in strips.
pub fn detect_qr_rows(
    width: u32,
    height: u32,
    mut read_rows: impl FnMut(u32, u32) -> Result<RgbaImage>,
) -> Result<Vec<QrCode>> {
    if width < 16 || height < 16 {
        return Ok(Vec::new());
    }
    let row_bytes = width as usize * 4;
    let strip_height = QR_STRIP_HEIGHT
        .min((QR_STRIP_BYTES / row_bytes.max(1)) as u32)
        .max(1);
    if height <= QR_TALL_THRESHOLD && height <= strip_height {
        return Ok(detect_qr(&read_rows(0, height)?));
    }

    let overlap = QR_STRIP_OVERLAP.min(strip_height / 2);
    let step = (strip_height - overlap).max(1);
    let mut all = Vec::new();
    let mut y = 0u32;

    while y < height {
        let h = strip_height.min(height - y);
        let strip = read_rows(y, h)?;
        let mut codes = detect_qr(&strip);
        for code in &mut codes {
            code.bounds.y += y as f32;
        }
        all.extend(codes);

        if y + h >= height {
            break;
        }
        y += step;
    }

    Ok(dedupe_and_sort(all))
}

fn scan_luma_passes(luma: &[u8], w: usize, h: usize) -> Vec<QrCode> {
    let normal = scan_luma_padded(luma, w, h, false);
    if !normal.is_empty() {
        return normal;
    }
    scan_luma_padded(luma, w, h, true)
}

fn scan_luma_padded(luma: &[u8], w: usize, h: usize, invert: bool) -> Vec<QrCode> {
    let pad = (w.min(h) / 16).clamp(16, 32);
    let mut prepared = PreparedImage::prepare_from_greyscale(w + pad * 2, h + pad * 2, |x, y| {
        if x < pad || x >= pad + w || y < pad || y >= pad + h {
            255
        } else {
            let v = luma[(y - pad) * w + (x - pad)];
            if invert { 255 - v } else { v }
        }
    });

    let mut out = Vec::new();
    for grid in prepared.detect_grids() {
        let Ok((_meta, payload)) = grid.decode() else {
            continue;
        };
        if payload.is_empty() {
            continue;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for pt in grid.bounds {
            let px = pt.x as f32 - pad as f32;
            let py = pt.y as f32 - pad as f32;
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
        let mut bounds = TextBounds::new(min_x, min_y, (max_x - min_x).max(0.0), (max_y - min_y).max(0.0));
        scale_and_clamp_bounds(&mut bounds, 1.0, 1.0, w as f32, h as f32);
        out.push(QrCode::new(payload, bounds));
    }
    out
}

#[inline]
fn rgba_pixel_luma(rgba: &[u8]) -> u8 {
    let a = u16::from(rgba[3]);
    let inv_a = 255 - a;
    let r = (u16::from(rgba[0]) * a + 255 * inv_a + 127) / 255;
    let g = (u16::from(rgba[1]) * a + 255 * inv_a + 127) / 255;
    let b = (u16::from(rgba[2]) * a + 255 * inv_a + 127) / 255;
    ((r * 54 + g * 183 + b * 19) >> 8) as u8
}

fn rgba_to_luma_full(image: &RgbaImage) -> Vec<u8> {
    let raw = image.as_raw();
    let mut luma = Vec::with_capacity(raw.len() / 4);
    for px in raw.as_chunks::<4>().0 {
        luma.push(rgba_pixel_luma(px));
    }
    luma
}

fn rgba_to_luma_scaled(image: &RgbaImage, max_side: u32) -> (Vec<u8>, usize, usize) {
    let orig_w = image.width();
    let orig_h = image.height();
    if orig_w.max(orig_h) <= max_side {
        return (rgba_to_luma_full(image), orig_w as usize, orig_h as usize);
    }

    let scale = max_side as f64 / f64::from(orig_w.max(orig_h));
    let dst_w = ((f64::from(orig_w) * scale).round() as usize).max(1);
    let dst_h = ((f64::from(orig_h) * scale).round() as usize).max(1);
    let src_w = orig_w as usize;
    let src_h = orig_h as usize;
    let raw = image.as_raw();

    let mut out = vec![0u8; dst_w * dst_h];
    for dy in 0..dst_h {
        let sy0 = dy * src_h / dst_h;
        let sy1 = ((dy + 1) * src_h / dst_h).max(sy0 + 1).min(src_h);
        for dx in 0..dst_w {
            let sx0 = dx * src_w / dst_w;
            let sx1 = ((dx + 1) * src_w / dst_w).max(sx0 + 1).min(src_w);
            let mut sum = 0u32;
            let mut count = 0u32;
            for sy in sy0..sy1 {
                let row = sy * src_w * 4;
                for sx in sx0..sx1 {
                    let i = row + sx * 4;
                    sum += u32::from(rgba_pixel_luma(&raw[i..i + 4]));
                    count += 1;
                }
            }
            out[dy * dst_w + dx] = (sum / count.max(1)) as u8;
        }
    }
    (out, dst_w, dst_h)
}

fn upscale_2x(luma: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let up_w = w * 2;
    let up_h = h * 2;
    let mut out = vec![0u8; up_w * up_h];
    for y in 0..h {
        let src_row = &luma[y * w..(y + 1) * w];
        let dst_row0 = &mut out[(y * 2) * up_w..(y * 2 + 1) * up_w];
        for (x, &v) in src_row.iter().enumerate() {
            dst_row0[x * 2] = v;
            dst_row0[x * 2 + 1] = v;
        }
        let (first_half, second_half) = out.split_at_mut((y * 2 + 1) * up_w);
        let row0 = &first_half[y * 2 * up_w..];
        second_half[..up_w].copy_from_slice(row0);
    }
    (out, up_w, up_h)
}

fn scale_and_clamp_bounds(
    bounds: &mut TextBounds,
    sx: f32,
    sy: f32,
    max_w: f32,
    max_h: f32,
) {
    let x0 = (bounds.x * sx).clamp(0.0, max_w);
    let y0 = (bounds.y * sy).clamp(0.0, max_h);
    let x1 = ((bounds.x + bounds.width) * sx).clamp(0.0, max_w);
    let y1 = ((bounds.y + bounds.height) * sy).clamp(0.0, max_h);
    bounds.x = x0;
    bounds.y = y0;
    bounds.width = (x1 - x0).max(0.0);
    bounds.height = (y1 - y0).max(0.0);
}

fn qr_bounds_overlap(a: TextBounds, b: TextBounds) -> bool {
    overlap_ratio(a.x, a.width, b.x, b.width) >= DUPLICATE_OVERLAP_MIN
        && overlap_ratio(a.y, a.height, b.y, b.height) >= DUPLICATE_OVERLAP_MIN
}

fn dedupe_and_sort(codes: Vec<QrCode>) -> Vec<QrCode> {
    let mut unique: Vec<QrCode> = Vec::with_capacity(codes.len());
    for code in codes {
        let duplicate = unique.iter().any(|existing| {
            existing.payload == code.payload && qr_bounds_overlap(existing.bounds, code.bounds)
        });
        if !duplicate {
            unique.push(code);
        }
    }
    unique.sort_by(|a, b| {
        let row_a = (a.bounds.y / 32.0).round() as i32;
        let row_b = (b.bounds.y / 32.0).round() as i32;
        row_a
            .cmp(&row_b)
            .then_with(|| (a.bounds.x as i32).cmp(&(b.bounds.x as i32)))
            .then_with(|| a.payload.cmp(&b.payload))
    });
    unique
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use qrcode::{Color, QrCode as QrGenerator};

    fn render_qr_rgba(
        data: &str,
        scale: u32,
        quiet: u32,
        dark: Rgba<u8>,
        light: Rgba<u8>,
    ) -> RgbaImage {
        let code = QrGenerator::new(data.as_bytes()).unwrap();
        let mods = code.width() as u32;
        let total = (mods + quiet * 2) * scale;
        let mut img = RgbaImage::from_pixel(total, total, light);
        let colors = code.to_colors();
        for my in 0..mods {
            for mx in 0..mods {
                if colors[(my * mods + mx) as usize] == Color::Dark {
                    let px0 = (mx + quiet) * scale;
                    let py0 = (my + quiet) * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            img.put_pixel(px0 + dx, py0 + dy, dark);
                        }
                    }
                }
            }
        }
        img
    }

    #[test]
    fn detects_standard_https_qr_with_accurate_bounds() {
        let mut canvas = RgbaImage::from_pixel(400, 300, Rgba([245, 245, 245, 255]));
        let qr = render_qr_rgba(
            "https://example.com/snapit?q=1",
            4,
            4,
            Rgba([0, 0, 0, 255]),
            Rgba([255, 255, 255, 255]),
        );
        image::imageops::replace(&mut canvas, &qr, 80, 50);

        let found = detect_qr(&canvas);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload, "https://example.com/snapit?q=1");
        assert_eq!(found[0].http_url(), Some("https://example.com/snapit?q=1"));
        assert!(found[0].bounds.x >= 80.0 && found[0].bounds.x <= 120.0);
        assert!(found[0].bounds.y >= 50.0 && found[0].bounds.y <= 90.0);
        assert!(found[0].bounds.width > 50.0 && found[0].bounds.height > 50.0);
    }

    #[test]
    fn detects_chinese_utf8_qr_and_returns_no_http_url() {
        let qr = render_qr_rgba(
            "你好，SnapIt 二维码",
            4,
            2,
            Rgba([0, 0, 0, 255]),
            Rgba([255, 255, 255, 255]),
        );
        let found = detect_qr(&qr);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload, "你好，SnapIt 二维码");
        assert_eq!(found[0].http_url(), None);
    }

    #[test]
    fn detects_zero_quiet_zone_tight_crop() {
        let qr = render_qr_rgba(
            "https://snapit.dev/tight",
            4,
            0,
            Rgba([0, 0, 0, 255]),
            Rgba([255, 255, 255, 255]),
        );
        let (w, h) = qr.dimensions();
        let found = detect_qr(&qr);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload, "https://snapit.dev/tight");
        assert!(found[0].bounds.x >= 0.0);
        assert!(found[0].bounds.y >= 0.0);
        assert!(found[0].bounds.x + found[0].bounds.width <= w as f32 + 0.01);
        assert!(found[0].bounds.y + found[0].bounds.height <= h as f32 + 0.01);
    }

    #[test]
    fn detects_inverted_dark_mode_qr() {
        let qr = render_qr_rgba(
            "https://snapit.dev/dark",
            4,
            3,
            Rgba([250, 250, 250, 255]),
            Rgba([0x18, 0x18, 0x1B, 255]),
        );
        let found = detect_qr(&qr);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload, "https://snapit.dev/dark");
    }

    #[test]
    fn detects_transparent_background_rgba_qr() {
        let qr = render_qr_rgba(
            "https://snapit.dev/alpha",
            4,
            2,
            Rgba([0, 0, 0, 255]),
            Rgba([0, 0, 0, 0]),
        );
        let found = detect_qr(&qr);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload, "https://snapit.dev/alpha");
    }

    #[test]
    fn detects_tiny_one_pixel_module_qr_via_upscale() {
        let qr = render_qr_rgba(
            "tiny",
            1,
            2,
            Rgba([0, 0, 0, 255]),
            Rgba([255, 255, 255, 255]),
        );
        let found = detect_qr(&qr);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload, "tiny");
    }

    #[test]
    fn detects_multiple_qr_codes_sorted_in_reading_order() {
        let mut canvas = RgbaImage::from_pixel(500, 400, Rgba([255, 255, 255, 255]));
        let qr1 = render_qr_rgba("first", 4, 2, Rgba([0, 0, 0, 255]), Rgba([255, 255, 255, 255]));
        let qr2 = render_qr_rgba("second", 4, 2, Rgba([0, 0, 0, 255]), Rgba([255, 255, 255, 255]));
        image::imageops::replace(&mut canvas, &qr2, 260, 200);
        image::imageops::replace(&mut canvas, &qr1, 40, 30);

        let found = detect_qr(&canvas);
        let payloads: Vec<&str> = found.iter().map(|c| c.payload.as_str()).collect();
        assert_eq!(payloads, vec!["first", "second"]);
    }

    #[test]
    fn detect_qr_rows_handles_tall_image_and_deduplicates_across_seam() {
        let qr = render_qr_rgba(
            "https://snapit.dev/seam",
            6,
            2,
            Rgba([0, 0, 0, 255]),
            Rgba([255, 255, 255, 255]),
        );
        let qr_w = qr.width();
        let qr_h = qr.height();
        let img_w = 400u32;
        let img_h = 4500u32;
        let qr_y = 3350u32;

        let found = detect_qr_rows(img_w, img_h, |start, rows| {
            let mut strip = RgbaImage::from_pixel(img_w, rows, Rgba([255, 255, 255, 255]));
            let end = start + rows;
            let overlap_y0 = start.max(qr_y);
            let overlap_y1 = end.min(qr_y + qr_h);
            if overlap_y0 < overlap_y1 {
                for y in overlap_y0..overlap_y1 {
                    for x in 0..qr_w {
                        strip.put_pixel(100 + x, y - start, *qr.get_pixel(x, y - qr_y));
                    }
                }
            }
            Ok(strip)
        })
        .unwrap();

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload, "https://snapit.dev/seam");
        assert!(found[0].bounds.y >= qr_y as f32 - 4.0);
        assert!(found[0].bounds.y <= (qr_y + qr_h) as f32);
    }

    #[test]
    fn http_url_validates_schemes_and_rejects_unsafe_payloads() {
        let b = TextBounds::default();
        assert_eq!(
            QrCode::new("  HTTPS://Example.COM/a?x=1  ", b).http_url(),
            Some("HTTPS://Example.COM/a?x=1")
        );
        assert_eq!(
            QrCode::new("http://127.0.0.1:8080/test", b).http_url(),
            Some("http://127.0.0.1:8080/test")
        );
        assert_eq!(QrCode::new("javascript:alert(1)", b).http_url(), None);
        assert_eq!(QrCode::new("file:///etc/passwd", b).http_url(), None);
        assert_eq!(QrCode::new("data:text/html,hi", b).http_url(), None);
        assert_eq!(QrCode::new("ftp://example.com", b).http_url(), None);
        assert_eq!(QrCode::new("WIFI:T:WPA;S:Net;P:Pass;;", b).http_url(), None);
        assert_eq!(QrCode::new("https://example.com/\nline2", b).http_url(), None);
        assert_eq!(QrCode::new("https:///nohost", b).http_url(), None);
        assert_eq!(QrCode::new("https://.bad", b).http_url(), None);
    }

    #[test]
    fn blank_image_returns_empty() {
        let blank = RgbaImage::from_pixel(300, 300, Rgba([240, 240, 240, 255]));
        assert!(detect_qr(&blank).is_empty());
    }
}
