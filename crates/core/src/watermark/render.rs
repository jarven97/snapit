//! Watermark image loading, text glyph rasterization, effects, fonts, and rotation.

#[cfg(feature = "system-fonts")]
use std::collections::HashMap;
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

use anyhow::{Context as _, Result, ensure};
use fontdue::{
    Font,
    layout::{CoordinateSystem, Layout, LayoutSettings, TextStyle},
};
use image::{ImageReader, RgbaImage, imageops};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

use super::blend::blend_straight_rgba_pixel;
use super::{ImageWatermark, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE, TextWatermark};

pub fn load_watermark_image(path: &Path) -> Result<Arc<RgbaImage>> {
    use std::io::Read as _;

    let file = fs::File::open(path)
        .with_context(|| format!("failed to open watermark image {}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("failed to read watermark image {}", path.display()))?;
    ensure!(
        bytes.len() as u64 <= MAX_IMAGE_BYTES,
        "watermark image exceeds 16 MiB"
    );
    let reader = ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
        .with_guessed_format()
        .with_context(|| format!("failed to open watermark image {}", path.display()))?;
    let format = reader.format().context("watermark image has no format")?;
    ensure!(
        matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg),
        "watermark image must be PNG or JPEG"
    );
    let (width, height) = reader.into_dimensions()?;
    validate_image_dimensions(width, height)?;
    let image = ImageReader::with_format(std::io::Cursor::new(bytes.as_slice()), format)
        .decode()
        .with_context(|| format!("failed to decode watermark image {}", path.display()))?
        .to_rgba8();
    log::info!(
        "watermark image loaded: {}x{} {}, {} bytes",
        image.width(),
        image.height(),
        format_args!("{format:?}"),
        bytes.len()
    );
    Ok(Arc::new(image))
}

fn validate_image_dimensions(width: u32, height: u32) -> Result<()> {
    ensure!(width > 0 && height > 0, "watermark image is empty");
    ensure!(
        width <= MAX_IMAGE_SIDE && height <= MAX_IMAGE_SIDE,
        "watermark image side exceeds {MAX_IMAGE_SIDE} pixels"
    );
    ensure!(
        u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS,
        "watermark image exceeds {MAX_IMAGE_PIXELS} pixels"
    );
    Ok(())
}


pub(super) fn fit_image_dimensions(
    source_width: u32,
    source_height: u32,
    requested_width: f32,
    scale: f32,
) -> Result<(u32, u32)> {
    validate_image_dimensions(source_width, source_height)?;
    ensure!(
        scale.is_finite() && scale > 0.0,
        "watermark image scale must be finite and positive"
    );
    let natural_width = requested_width as f64 * f64::from(scale);
    ensure!(
        requested_width.is_finite() && requested_width > 0.0 && natural_width.is_finite(),
        "watermark image width must be finite and positive"
    );
    let aspect = f64::from(source_height) / f64::from(source_width);
    let natural_height = natural_width * aspect;
    ensure!(
        natural_height.is_finite() && natural_height > 0.0,
        "watermark image height must be finite and positive"
    );
    let fit = 1.0_f64
        .min(MAX_IMAGE_SIDE as f64 / natural_width)
        .min(MAX_IMAGE_SIDE as f64 / natural_height)
        .min((MAX_IMAGE_PIXELS as f64 / natural_width / natural_height).sqrt());
    let fitted_width = natural_width * fit;
    let fitted_height = natural_height * fit;
    let (width, height) = if fitted_width * fitted_height > MAX_IMAGE_PIXELS as f64 {
        // Rounding both axes up can cross the pixel budget by a few pixels.
        // Flooring the already-fitted dimensions keeps the same uniform scale
        // approximation without silently exceeding the allocation limit.
        (
            fitted_width.floor().max(1.0) as u32,
            fitted_height.floor().max(1.0) as u32,
        )
    } else {
        (
            fitted_width.round().max(1.0) as u32,
            fitted_height.round().max(1.0) as u32,
        )
    };
    validate_image_dimensions(width, height)?;
    Ok((width, height))
}

pub(super) fn render_image(image: &ImageWatermark, scale: f32, opacity: f32) -> Result<RgbaImage> {
    let (source_width, source_height) = image.image.dimensions();
    let (target_width, target_height) =
        fit_image_dimensions(source_width, source_height, image.width, scale)?;
    let mut rendered = if source_width > target_width.saturating_mul(2)
        && source_height > target_height.saturating_mul(2)
    {
        // Pre-downscale oversized logo assets with a fast Triangle pass to 2x target
        // before final Lanczos3 sharpening, avoiding huge convolution kernels on 4K images.
        let pre = imageops::resize(
            &*image.image,
            target_width.saturating_mul(2),
            target_height.saturating_mul(2),
            imageops::FilterType::Triangle,
        );
        imageops::resize(&pre, target_width, target_height, imageops::FilterType::Lanczos3)
    } else {
        imageops::resize(
            &*image.image,
            target_width,
            target_height,
            imageops::FilterType::Lanczos3,
        )
    };
    let opacity = opacity.clamp(0.0, 1.0);
    let corner_percent = if image.corner_radius.is_finite() {
        image.corner_radius.clamp(0.0, 50.0)
    } else {
        0.0
    };
    let radius = (target_width.min(target_height) as f32) * (corner_percent / 100.0);
    for (y, row) in rendered.rows_mut().enumerate() {
        for (x, pixel) in row.enumerate() {
            let coverage = if radius > 0.25 {
                rounded_rect_coverage(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    target_width as f32,
                    target_height as f32,
                    radius,
                )
            } else {
                1.0
            };
            pixel[3] = (f32::from(pixel[3]) * opacity * coverage)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    log::debug!(
        "watermark image raster: {source_width}x{source_height} -> {target_width}x{target_height}, scale={scale:.3}, corner_radius={corner_percent:.1}%"
    );
    Ok(rendered)
}

fn rounded_rect_coverage(px: f32, py: f32, width: f32, height: f32, radius: f32) -> f32 {
    let cx = px.clamp(radius, (width - radius).max(radius));
    let cy = py.clamp(radius, (height - radius).max(radius));
    let dx = px - cx;
    let dy = py - cy;
    let dist = (dx * dx + dy * dy).sqrt() - radius;
    (0.5 - dist).clamp(0.0, 1.0)
}

pub(super) fn render_text(text: &TextWatermark, scale: f32, opacity: f32) -> Result<RgbaImage> {
    ensure!(
        scale.is_finite() && scale > 0.0,
        "watermark text scale must be finite and positive"
    );
    let normalized = text.content.replace("\r\n", "\n").replace('\r', "\n");
    let fonts = resolve_fonts_for_text(text.bold, &normalized);
    ensure!(
        !fonts.is_empty(),
        "no system font is available for the watermark"
    );
    let font_size = (text.font_size.max(1.0) * scale).clamp(1.0, 512.0);
    let mut runs = Vec::new();
    let mut current_font = 0usize;
    let mut current = String::new();
    for character in normalized.chars() {
        let Some(font_index) = fonts
            .iter()
            .position(|font| font.has_glyph(character) || character.is_whitespace())
        else {
            let replacement = ['\u{fffd}', '?']
                .into_iter()
                .find(|candidate| fonts[0].has_glyph(*candidate));
            let replacement = replacement.context("no font can render a missing-glyph marker")?;
            log::warn!(
                "watermark font chain lacks U+{:04X}; using a visible replacement",
                character as u32
            );
            let replacement_idx = font_index_for(&fonts, replacement);
            if replacement_idx != current_font && !current.is_empty() {
                runs.push((current_font, std::mem::take(&mut current)));
                current_font = replacement_idx;
            }
            current.push(replacement);
            continue;
        };
        if font_index != current_font && !current.is_empty() {
            runs.push((current_font, std::mem::take(&mut current)));
            current_font = font_index;
        }
        current.push(character);
    }
    if !current.is_empty() {
        runs.push((current_font, current));
    }
    ensure!(!runs.is_empty(), "watermark text is empty");

    let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.reset(&LayoutSettings::default());
    for (font_index, run) in &runs {
        layout.append(&fonts, &TextStyle::new(run, font_size, *font_index));
    }
    let glyphs = layout.glyphs();
    ensure!(!glyphs.is_empty(), "watermark text produced no glyphs");

    let stroke_px = if text.stroke_width.is_finite() && text.stroke_width > 0.01 {
        (text.stroke_width * scale).clamp(0.0, 32.0)
    } else {
        0.0
    };
    let shadow_blur = if text.shadow {
        (2.0 * scale).round().clamp(1.0, 12.0) as usize
    } else {
        0
    };
    let shadow_dy = if text.shadow {
        (1.5 * scale).round().max(1.0) as usize
    } else {
        0
    };
    let bold_extra = if text.bold && font_size >= 12.0 {
        1.0
    } else {
        0.0
    };
    let base_pad = 2.0 + stroke_px.ceil() + bold_extra;
    let pad_left = base_pad
        + if text.background {
            (font_size * 0.55).round()
        } else {
            shadow_blur as f32
        };
    let pad_right = pad_left;
    let pad_top = base_pad
        + if text.background {
            (font_size * 0.28).round()
        } else {
            shadow_blur as f32
        };
    let pad_bottom = if text.background {
        pad_top + shadow_dy as f32 * 0.5
    } else {
        base_pad + (shadow_blur + shadow_dy) as f32
    };

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for glyph in glyphs {
        if glyph.width == 0 || glyph.height == 0 {
            continue;
        }
        min_x = min_x.min(glyph.x);
        min_y = min_y.min(glyph.y);
        max_x = max_x.max(glyph.x + glyph.width as f32);
        max_y = max_y.max(glyph.y + glyph.height as f32);
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        min_y = 0.0;
        max_x = font_size * 0.5;
        max_y = layout.height().max(font_size);
    }
    min_x = min_x.floor() - pad_left;
    min_y = min_y.floor() - pad_top;
    max_x = max_x.ceil() + pad_right;
    max_y = max_y.ceil() + pad_bottom;
    let measured_width = max_x - min_x;
    let measured_height = max_y - min_y;
    ensure!(
        measured_width.is_finite()
            && measured_height.is_finite()
            && measured_width > 0.0
            && measured_height > 0.0,
        "watermark text canvas must be finite and positive"
    );
    ensure!(
        measured_width <= MAX_IMAGE_SIDE as f32 && measured_height <= MAX_IMAGE_SIDE as f32,
        "watermark text canvas exceeds {MAX_IMAGE_SIDE} pixels per side"
    );
    let width = measured_width.ceil() as u32;
    let height = measured_height.ceil() as u32;
    ensure!(
        u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS,
        "watermark text canvas exceeds {MAX_IMAGE_PIXELS} pixels"
    );

    let total = width as usize * height as usize;
    let mut glyph_mask = vec![0u8; total];
    let w_usize = width as usize;
    let h_usize = height as usize;
    for glyph in glyphs {
        if glyph.width == 0 || glyph.height == 0 {
            continue;
        }
        let (_, coverage) = fonts[glyph.font_index].rasterize_config(glyph.key);
        let left = (glyph.x - min_x).round().max(0.0) as i32;
        let top = (glyph.y - min_y).round().max(0.0) as i32;
        for (row, values) in coverage.chunks(glyph.width.max(1)).enumerate() {
            for (column, coverage) in values.iter().copied().enumerate() {
                if coverage == 0 {
                    continue;
                }
                let x = left + column as i32;
                let y = top + row as i32;
                if x >= 0 && y >= 0 && (x as usize) < w_usize && (y as usize) < h_usize {
                    let idx = y as usize * w_usize + x as usize;
                    glyph_mask[idx] = glyph_mask[idx].max(coverage);
                }
                if text.bold && font_size >= 12.0 {
                    let x2 = x + 1;
                    if x2 >= 0 && y >= 0 && (x2 as usize) < w_usize && (y as usize) < h_usize {
                        let idx2 = y as usize * w_usize + x2 as usize;
                        let thickened = (f32::from(coverage) * 0.65).round() as u8;
                        glyph_mask[idx2] = glyph_mask[idx2].max(thickened);
                    }
                }
            }
        }
    }

    let stroke_mask = if stroke_px > 0.01 {
        dilate_mask(&glyph_mask, w_usize, h_usize, stroke_px)
    } else {
        Vec::new()
    };

    let shadow_mask = if text.shadow {
        let mut silhouette = glyph_mask.clone();
        if !stroke_mask.is_empty() {
            for (dst, src) in silhouette.iter_mut().zip(&stroke_mask) {
                *dst = (*dst).max(*src);
            }
        }
        let blurred = box_blur_mask(&silhouette, w_usize, h_usize, shadow_blur);
        if shadow_dy > 0 {
            let mut shifted = vec![0u8; total];
            for y in shadow_dy..h_usize {
                let src_row = (y - shadow_dy) * w_usize;
                let dst_row = y * w_usize;
                shifted[dst_row..dst_row + w_usize]
                    .copy_from_slice(&blurred[src_row..src_row + w_usize]);
            }
            shifted
        } else {
            blurred
        }
    } else {
        Vec::new()
    };

    let mut image = RgbaImage::new(width, height);
    let opacity = opacity.clamp(0.0, 1.0);
    let bg_opacity = if text.background_opacity.is_finite() {
        text.background_opacity.clamp(0.0, 1.0)
    } else {
        0.55
    };
    let pill_r = (font_size * 0.35).min(width.min(height) as f32 * 0.5);
    let raw = image.as_mut();

    for y in 0..h_usize {
        for x in 0..w_usize {
            let idx = y * w_usize + x;
            let dst = &mut raw[idx * 4..idx * 4 + 4];
            let dst_arr: &mut [u8; 4] = dst.try_into().expect("4-byte pixel slice");

            if text.background {
                let cov = rounded_rect_coverage(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    width as f32,
                    height as f32,
                    pill_r,
                );
                let bg_alpha = (255.0 * bg_opacity * opacity * cov)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                if bg_alpha > 0 {
                    blend_straight_rgba_pixel(
                        dst_arr,
                        [
                            text.background_color[0],
                            text.background_color[1],
                            text.background_color[2],
                            bg_alpha,
                        ],
                    );
                }
            }

            if !shadow_mask.is_empty() {
                let s_alpha = (f32::from(shadow_mask[idx]) * 0.55 * opacity)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                if s_alpha > 0 {
                    blend_straight_rgba_pixel(dst_arr, [0, 0, 0, s_alpha]);
                }
            }

            if !stroke_mask.is_empty() {
                let st_alpha = (f32::from(stroke_mask[idx]) * opacity)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                if st_alpha > 0 {
                    blend_straight_rgba_pixel(
                        dst_arr,
                        [
                            text.stroke_color[0],
                            text.stroke_color[1],
                            text.stroke_color[2],
                            st_alpha,
                        ],
                    );
                }
            }

            let fg_alpha = (f32::from(glyph_mask[idx]) * opacity)
                .round()
                .clamp(0.0, 255.0) as u8;
            if fg_alpha > 0 {
                blend_straight_rgba_pixel(
                    dst_arr,
                    [text.color[0], text.color[1], text.color[2], fg_alpha],
                );
            }
        }
    }
    Ok(image)
}

fn dilate_mask(mask: &[u8], width: usize, height: usize, radius: f32) -> Vec<u8> {
    let r = radius.ceil() as i32;
    let mut offsets: Vec<(i32, i32, u16)> = Vec::new();
    for dy in -r..=r {
        for dx in -r..=r {
            let dist = ((dx * dx + dy * dy) as f32).sqrt();
            let weight = (radius + 0.5 - dist).clamp(0.0, 1.0);
            if weight > 0.01 {
                let fixed = if weight >= 0.999 {
                    256u16
                } else {
                    (weight * 256.0).round() as u16
                };
                offsets.push((dx, dy, fixed));
            }
        }
    }
    let mut out = vec![0u8; mask.len()];
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let val = mask[row + x];
            if val == 0 {
                continue;
            }
            if val == 255
                && x > 0
                && x + 1 < width
                && y > 0
                && y + 1 < height
                && mask[row + x - 1] == 255
                && mask[row + x + 1] == 255
                && mask[row - width + x] == 255
                && mask[row + width + x] == 255
            {
                out[row + x] = 255;
                continue;
            }
            for &(dx, dy, weight) in &offsets {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height {
                    let dst_idx = ny as usize * width + nx as usize;
                    let candidate = if weight == 256 {
                        val
                    } else {
                        ((u32::from(val) * u32::from(weight) + 128) >> 8) as u8
                    };
                    if candidate > out[dst_idx] {
                        out[dst_idx] = candidate;
                    }
                }
            }
        }
    }
    out
}

/// O(W * H) sliding-window separable box blur with edge clamping.
fn box_blur_mask(mask: &[u8], width: usize, height: usize, radius: usize) -> Vec<u8> {
    if radius == 0 || width == 0 || height == 0 {
        return mask.to_vec();
    }
    let mut horiz = vec![0u16; mask.len()];
    let r = radius as i32;
    let window = (2 * radius + 1) as u32;
    let max_x = width as i32 - 1;
    for y in 0..height {
        let row = &mask[y * width..(y + 1) * width];
        let dst_row = &mut horiz[y * width..(y + 1) * width];
        let mut sum = 0u32;
        for dx in -r..=r {
            sum += u32::from(row[dx.clamp(0, max_x) as usize]);
        }
        dst_row[0] = (sum / window) as u16;
        for (x, slot) in dst_row.iter_mut().enumerate().skip(1) {
            let remove = (x as i32 - 1 - r).clamp(0, max_x) as usize;
            let add = (x as i32 + r).clamp(0, max_x) as usize;
            sum = sum + u32::from(row[add]) - u32::from(row[remove]);
            *slot = (sum / window) as u16;
        }
    }
    let mut out = vec![0u8; mask.len()];
    let max_y = height as i32 - 1;
    for x in 0..width {
        let mut sum = 0u32;
        for dy in -r..=r {
            sum += u32::from(horiz[dy.clamp(0, max_y) as usize * width + x]);
        }
        out[x] = (sum / window).min(255) as u8;
        for y in 1..height {
            let remove = (y as i32 - 1 - r).clamp(0, max_y) as usize;
            let add = (y as i32 + r).clamp(0, max_y) as usize;
            sum = sum + u32::from(horiz[add * width + x]) - u32::from(horiz[remove * width + x]);
            out[y * width + x] = (sum / window).min(255) as u8;
        }
    }
    out
}

#[cfg(feature = "system-fonts")]
fn regular_font_paths() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &[
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/Helvetica.ttc",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
        ]
    }
    #[cfg(target_os = "windows")]
    {
        &[
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\arial.ttf",
            r"C:\Windows\Fonts\segoeui.ttf",
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
        ]
    }
}

#[cfg(feature = "system-fonts")]
fn bold_font_paths() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &[
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/Helvetica.ttc",
        ]
    }
    #[cfg(target_os = "windows")]
    {
        &[
            r"C:\Windows\Fonts\msyhbd.ttc",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\arialbd.ttf",
            r"C:\Windows\Fonts\segoeuib.ttf",
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Bold.ttf",
        ]
    }
}

/// Load a system font once and share it across regular and bold chains so huge
/// CJK `.ttc` collections are never duplicated in resident memory.
#[cfg(feature = "system-fonts")]
type FontCacheMap = HashMap<&'static str, Option<Arc<Font>>>;

#[cfg(feature = "system-fonts")]
fn load_font_cached(path: &'static str) -> Option<Arc<Font>> {
    static CACHE: OnceLock<Mutex<FontCacheMap>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(entry) = guard.get(path)
    {
        return entry.clone();
    }
    let loaded = match fs::read(path) {
        Ok(bytes) => match Font::from_bytes(bytes, fontdue::FontSettings::default()) {
            Ok(font) => {
                log::debug!("watermark font loaded: {path}");
                Some(Arc::new(font))
            }
            Err(err) => {
                log::warn!("watermark font {path} is invalid: {err}");
                None
            }
        },
        Err(err) => {
            log::debug!("watermark font {path} unavailable: {err}");
            None
        }
    };
    if let Ok(mut guard) = cache.lock() {
        guard.entry(path).or_insert_with(|| loaded.clone());
    }
    loaded
}

fn embedded_fonts_store() -> &'static Mutex<Vec<Arc<Font>>> {
    static EMBEDDED: OnceLock<Mutex<Vec<Arc<Font>>>> = OnceLock::new();
    EMBEDDED.get_or_init(|| Mutex::new(Vec::new()))
}

/// Register an in-memory TTF/OTF font for watermark text rendering.
/// Used on WebAssembly (where OS font paths do not exist) and as a fallback
/// when system fonts are unavailable.
pub fn register_watermark_font(bytes: &[u8]) -> bool {
    match Font::from_bytes(bytes, fontdue::FontSettings::default()) {
        Ok(font) => {
            if let Ok(mut guard) = embedded_fonts_store().lock() {
                guard.push(Arc::new(font));
            }
            true
        }
        Err(err) => {
            log::warn!("failed to register embedded watermark font: {err}");
            false
        }
    }
}

/// Lazily assemble only the fonts needed to cover `text`. In the common case
/// only the primary system font is read from disk; fallback fonts and
/// registered embedded fonts are loaded only when needed (and on WebAssembly
/// where no filesystem fonts exist).
fn resolve_fonts_for_text(bold: bool, text: &str) -> Vec<Arc<Font>> {
    let mut fonts: Vec<Arc<Font>> = Vec::new();
    let all_covered = |loaded: &[Arc<Font>]| -> bool {
        !loaded.is_empty()
            && text.chars().all(|ch| {
                ch.is_whitespace() || loaded.iter().any(|font| font.has_glyph(ch))
            })
    };
    #[cfg(feature = "system-fonts")]
    {
        let primary_paths = if bold { bold_font_paths() } else { regular_font_paths() };
        let fallback_paths = if bold { regular_font_paths() } else { &[] };
        for &path in primary_paths.iter().chain(fallback_paths.iter()) {
            if all_covered(&fonts) {
                break;
            }
            if let Some(font) = load_font_cached(path)
                && !fonts.iter().any(|existing| Arc::ptr_eq(existing, &font))
            {
                fonts.push(font);
            }
        }
    }
    #[cfg(not(feature = "system-fonts"))]
    let _ = bold;

    if !all_covered(&fonts)
        && let Ok(guard) = embedded_fonts_store().lock()
    {
        for font in guard.iter() {
            if !fonts.iter().any(|existing| Arc::ptr_eq(existing, font)) {
                fonts.push(Arc::clone(font));
            }
            if all_covered(&fonts) {
                break;
            }
        }
    }
    fonts
}

fn font_index_for(fonts: &[Arc<Font>], character: char) -> usize {
    fonts
        .iter()
        .position(|font| font.has_glyph(character) || character.is_whitespace())
        .unwrap_or(0)
}

pub(super) fn rotate_rgba(image: &RgbaImage, degrees: f32) -> Result<RgbaImage> {
    rotate_rgba_with_offset(image, degrees).map(|(rotated, _, _)| rotated)
}

pub(super) fn rotate_rgba_with_offset(image: &RgbaImage, degrees: f32) -> Result<(RgbaImage, f32, f32)> {
    let mut premultiplied = image.as_raw().clone();
    for pixel in premultiplied.as_chunks_mut::<4>().0 {
        let alpha = pixel[3];
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * u32::from(alpha) + 127) / 255) as u8;
        }
    }
    let source = Pixmap::from_vec(
        premultiplied,
        tiny_skia::IntSize::from_wh(image.width(), image.height())
            .context("watermark tile is too large to rotate")?,
    )
    .context("failed to prepare watermark rotation")?;
    let transform = Transform::from_rotate(degrees);
    let map = |x: f32, y: f32| {
        let mut point = tiny_skia::Point::from_xy(x, y);
        transform.map_point(&mut point);
        point
    };
    let corners = [
        map(0.0, 0.0),
        map(image.width() as f32, 0.0),
        map(0.0, image.height() as f32),
        map(image.width() as f32, image.height() as f32),
    ];
    let min_x = corners
        .iter()
        .map(|point| point.x)
        .fold(f32::INFINITY, f32::min);
    let min_y = corners
        .iter()
        .map(|point| point.y)
        .fold(f32::INFINITY, f32::min);
    let max_x = corners
        .iter()
        .map(|point| point.x)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_y = corners
        .iter()
        .map(|point| point.y)
        .fold(f32::NEG_INFINITY, f32::max);
    let width = (max_x - min_x).ceil().max(1.0) as u32;
    let height = (max_y - min_y).ceil().max(1.0) as u32;
    ensure!(
        width <= MAX_IMAGE_SIDE && height <= MAX_IMAGE_SIDE,
        "rotated watermark tile is too large"
    );
    let mut rotated = Pixmap::new(width, height).context("failed to allocate rotated watermark")?;
    let draw = Transform::from_translate(-min_x, -min_y).pre_concat(transform);
    rotated
        .as_mut()
        .draw_pixmap(0, 0, source.as_ref(), &PixmapPaint::default(), draw, None);
    let raw = rotated.take_demultiplied();
    let image =
        RgbaImage::from_raw(width, height, raw).context("invalid rotated watermark buffer")?;
    Ok((image, min_x, min_y))
}

