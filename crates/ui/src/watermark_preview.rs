//! Cross-platform watermark spec builder, preview rasterizer, and managed image import.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::RenderImage;
use snapit_core::{
    ImageWatermark, RgbaImage, TextWatermark, WatermarkElement, WatermarkElementKind,
    WatermarkPlacement, WatermarkSpec, load_watermark_image,
};
use snapit_store::{
    WatermarkKind as ConfigKind, WatermarkPlacement as ConfigPlacement, WatermarkPreset,
    WatermarkTarget,
};

pub fn expand_watermark_variables_at(
    template: &str,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    if !template.contains('{') {
        return template.to_string();
    }
    template
        .replace("{datetime}", &now.format("%Y-%m-%d %H:%M").to_string())
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H:%M").to_string())
        .replace("{year}", &now.format("%Y").to_string())
}

fn rgb_channels(color: u32) -> [u8; 3] {
    [(color >> 16) as u8, (color >> 8) as u8, color as u8]
}

pub fn watermark_spec(config: &WatermarkPreset, image_dir: &Path) -> Result<WatermarkSpec> {
    let now = chrono::Local::now();
    let mut loaded_images: HashMap<&str, Arc<RgbaImage>> = HashMap::new();
    let mut elements = Vec::with_capacity(config.elements.len());
    for element in &config.elements {
        let kind = match element.kind {
            ConfigKind::Text => WatermarkElementKind::Text(TextWatermark {
                content: expand_watermark_variables_at(&element.text.content, now),
                font_size: element.text.font_size,
                color: rgb_channels(element.text.color),
                bold: element.text.bold,
                shadow: element.text.shadow,
                stroke_width: element.text.stroke_width,
                stroke_color: rgb_channels(element.text.stroke_color),
                background: element.text.background,
                background_color: rgb_channels(element.text.background_color),
                background_opacity: element.text.background_opacity,
            }),
            ConfigKind::Image => {
                let source_name = element.image.source.as_str();
                let source = Path::new(source_name);
                ensure!(
                    !source_name.is_empty()
                        && source.file_name().and_then(|name| name.to_str()) == Some(source_name),
                    "watermark image source must be a managed file name"
                );
                let image = if let Some(cached) = loaded_images.get(source_name) {
                    cached.clone()
                } else {
                    let loaded = load_watermark_image(&image_dir.join(source))?;
                    loaded_images.insert(source_name, loaded.clone());
                    loaded
                };
                WatermarkElementKind::Image(ImageWatermark {
                    image,
                    width: element.image.width,
                    corner_radius: element.image.corner_radius,
                })
            }
        };
        elements.push(WatermarkElement {
            kind,
            x: element.x,
            y: element.y,
            rotation_degrees: element.rotation_degrees,
            scale: element.scale,
            opacity: element.opacity,
        });
    }
    Ok(WatermarkSpec {
        elements,
        placement: match config.placement {
            ConfigPlacement::TopLeft => WatermarkPlacement::TopLeft,
            ConfigPlacement::TopCenter => WatermarkPlacement::TopCenter,
            ConfigPlacement::TopRight => WatermarkPlacement::TopRight,
            ConfigPlacement::MiddleLeft => WatermarkPlacement::MiddleLeft,
            ConfigPlacement::Center => WatermarkPlacement::Center,
            ConfigPlacement::MiddleRight => WatermarkPlacement::MiddleRight,
            ConfigPlacement::BottomLeft => WatermarkPlacement::BottomLeft,
            ConfigPlacement::BottomCenter => WatermarkPlacement::BottomCenter,
            ConfigPlacement::BottomRight => WatermarkPlacement::BottomRight,
        },
        margin_x: config.margin_x,
        margin_y: config.margin_y,
        rotation_degrees: config.rotation_degrees,
        scale: config.scale,
        tiled: config.tiled,
        tile_spacing_x: config.tile_spacing_x,
        tile_spacing_y: config.tile_spacing_y,
    })
}

pub fn build_watermark_preview(
    target: WatermarkTarget,
    preset: &WatermarkPreset,
    image_dir: &Path,
) -> std::result::Result<Arc<RenderImage>, String> {
    build_watermark_preview_scaled(target, preset, image_dir, 1.0)
}

pub fn build_watermark_preview_scaled(
    target: WatermarkTarget,
    preset: &WatermarkPreset,
    image_dir: &Path,
    scale: f32,
) -> std::result::Result<Arc<RenderImage>, String> {
    let scale = scale.max(1.0);
    let (logical_width, logical_height) = match target {
        WatermarkTarget::Screenshot => (480, 240),
        WatermarkTarget::Animation => (240, 240),
        WatermarkTarget::Video => (480, 270),
    };
    let width = ((logical_width as f32) * scale).round() as u32;
    let height = ((logical_height as f32) * scale).round() as u32;
    let sample = RgbaImage::from_fn(width, height, |px, py| {
        let x = ((px as f32) / scale) as u32;
        let y = ((py as f32) / scale) as u32;
        let shade = ((y * 255) / logical_height) as u8;
        match target {
            WatermarkTarget::Screenshot if x < 104 => image::Rgba([20, 23, 32, 255]),
            WatermarkTarget::Screenshot if (120..420).contains(&x) && (28..72).contains(&y) => {
                image::Rgba([53, 61, 79, 255])
            }
            WatermarkTarget::Screenshot
                if (120..270).contains(&x) && (86..136).contains(&y)
                    || (284..420).contains(&x) && (86..136).contains(&y) =>
            {
                image::Rgba([39, 46, 62, 255])
            }
            WatermarkTarget::Animation => {
                let distance = ((x as f32 - 120.).powi(2) + (y as f32 - 120.).powi(2)).sqrt();
                if distance < 70. {
                    image::Rgba([57, 67, 88, 255])
                } else if distance < 94. {
                    image::Rgba([40, 48, 65, 255])
                } else {
                    image::Rgba([22, 26, 36, 255])
                }
            }
            WatermarkTarget::Video => {
                if (64..416).contains(&x) && (42..230).contains(&y) {
                    let band = (y / 24) % 2;
                    image::Rgba(if band == 0 {
                        [52, 60, 78, 255]
                    } else {
                        [42, 49, 66, 255]
                    })
                } else {
                    image::Rgba([20, 23, 32, 255])
                }
            }
            WatermarkTarget::Screenshot => {
                image::Rgba([28 + shade / 5, 32 + shade / 4, 43 + shade / 3, 255])
            }
        }
    });
    let spec = watermark_spec(preset, image_dir).map_err(|err| err.to_string())?;
    let layer = spec
        .rasterize(width, height, scale)
        .map_err(|err| err.to_string())?;
    let composed = Arc::new(layer).apply_sdr(Arc::new(sample));
    Ok(snapit_annotate::rgba_to_render_image(&composed))
}

pub fn watermark_preview_size(
    target: WatermarkTarget,
    frame_width: f32,
    frame_height: f32,
) -> (f32, f32) {
    let (width, height) = match target {
        WatermarkTarget::Screenshot => (480., 240.),
        WatermarkTarget::Animation => (240., 240.),
        WatermarkTarget::Video => (480., 270.),
    };
    let scale = (frame_width / width).min(frame_height / height);
    (width * scale, height * scale)
}

pub fn preview_margin_axes(placement: ConfigPlacement) -> (f32, f32) {
    let x = match placement {
        ConfigPlacement::TopLeft
        | ConfigPlacement::MiddleLeft
        | ConfigPlacement::BottomLeft => 1.0,
        ConfigPlacement::TopRight
        | ConfigPlacement::MiddleRight
        | ConfigPlacement::BottomRight => -1.0,
        ConfigPlacement::TopCenter
        | ConfigPlacement::Center
        | ConfigPlacement::BottomCenter => 0.0,
    };
    let y = match placement {
        ConfigPlacement::TopLeft
        | ConfigPlacement::TopCenter
        | ConfigPlacement::TopRight => 1.0,
        ConfigPlacement::BottomLeft
        | ConfigPlacement::BottomCenter
        | ConfigPlacement::BottomRight => -1.0,
        ConfigPlacement::MiddleLeft
        | ConfigPlacement::Center
        | ConfigPlacement::MiddleRight => 0.0,
    };
    (x, y)
}

static WATERMARK_PASTE_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn watermark_image_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    let dimensions = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("invalid watermark image")?
        .into_dimensions()
        .context("invalid watermark image")?;
    let (width, height) = dimensions;
    ensure!(
        (1..=8192).contains(&width)
            && (1..=8192).contains(&height)
            && u64::from(width) * u64::from(height) <= 64 * 1024 * 1024,
        "watermark image dimensions are invalid or too large"
    );
    Ok(dimensions)
}

pub fn import_watermark_image_bytes(
    bytes: &[u8],
    directory: &Path,
) -> Result<(String, u32, u32)> {
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "watermark image exceeds the 16 MiB limit"
    );
    let (width, height) = watermark_image_dimensions(bytes)?;
    let rgba = image::load_from_memory(bytes)
        .context("invalid watermark image")?
        .to_rgba8();
    debug_assert_eq!(rgba.dimensions(), (width, height));
    std::fs::create_dir_all(directory).context("failed to create the watermark folder")?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = WATERMARK_PASTE_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = format!("watermark-{}-{nonce}-{seq}.png", std::process::id());
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join(&name))
        .context("failed to create the managed watermark image")?;
    let write_result = image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut output, image::ImageFormat::Png)
        .context("failed to write pasted watermark image");
    if let Err(error) = write_result {
        drop(output);
        let _ = std::fs::remove_file(directory.join(&name));
        return Err(error);
    }
    Ok((name, width, height))
}

pub fn import_watermark_image(
    source: &Path,
    directory: &Path,
) -> Result<(String, u32, u32)> {
    use std::io::{Read as _, Write as _};

    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let file = std::fs::File::open(source).context("failed to open the watermark image")?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("failed to read the watermark image")?;
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "watermark image exceeds the 16 MiB limit"
    );
    let format = match image::guess_format(&bytes).context("invalid watermark image")? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        _ => anyhow::bail!("watermark images must be PNG or JPEG"),
    };
    let (width, height) = watermark_image_dimensions(&bytes)?;
    let rgba = image::load_from_memory(&bytes)
        .context("invalid watermark image")?
        .to_rgba8();
    debug_assert_eq!(rgba.dimensions(), (width, height));
    std::fs::create_dir_all(directory).context("failed to create the watermark folder")?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = format!("watermark-{}-{nonce}.{format}", std::process::id());
    let destination = directory.join(&name);
    let write_result = (|| -> Result<()> {
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
            .context("failed to create the managed watermark image")?;
        std::io::Write::write_all(&mut output, &bytes)
            .context("failed to copy the watermark image")?;
        output
            .flush()
            .context("failed to flush the managed watermark image")?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&destination);
        return Err(error);
    }
    Ok((name, width, height))
}
