//! Watermark settings page, template selector, preview rasterizer, and managed image import.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use anyhow::Context as _;
use gpui_kit::AppContext as _;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    Icon, IndexPath, Sizable as _,
    button::Button,
    searchable_list::SearchableVec,
    select::{Select, SelectEvent, SelectState},
    setting::{SettingField, SettingGroup, SettingItem, SettingPage},
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, IntoElement, RenderImage, SharedString,
    Styled as _, Subscription, Window, px,
};
use snapit_capture::RgbaImage;
use snapit_store::{WatermarkConfig, WatermarkPlacement, WatermarkPreset, WatermarkTarget};

use crate::settings::AppSettings;

use super::SettingsView;

#[cfg(test)]
pub(super) const WATERMARK_PREVIEW_FRAME_WIDTH: f32 = 512.0;
#[cfg(test)]
pub(super) const WATERMARK_PREVIEW_FRAME_HEIGHT: f32 = 288.0;

#[derive(Clone)]
struct TargetTemplateChoice {
    value: Option<String>,
    title: SharedString,
}

impl gpui_kit::component::searchable_list::SearchableListItem for TargetTemplateChoice {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

struct WatermarkTemplateSelect {
    state: Entity<SelectState<SearchableVec<TargetTemplateChoice>>>,
    _subscription: Subscription,
}

impl SettingsView {
    pub(super) fn watermark_page(&mut self, cx: &mut Context<Self>) -> SettingPage {
        let config = AppSettings::get(cx).watermark.clone();
        let mut keywords = watermark_editor_keywords();
        keywords.extend(
            config
                .templates
                .values()
                .map(|template| SharedString::from(template.name.clone())),
        );
        keywords.extend(WatermarkTarget::ALL.map(watermark_target_label));
        SettingPage::new(t!("settings.page.watermark").to_string())
            .icon(Icon::new(LucideIcon::Stamp))
            .title_suffix(watermark_manage_button)
            .group(
                SettingGroup::new()
                    .title(t!("settings.watermark.group.scope").to_string())
                    .description(t!("settings.watermark.group.scope.desc").to_string())
                    .items(
                        WatermarkTarget::ALL
                            .map(|target| watermark_target_item(target, keywords.clone())),
                    ),
            )
    }
}

/// Page-header action that opens the designer. It edits the first output with a
/// selected template (or Screenshot with the default template as a fallback).
fn watermark_manage_button(_window: &mut Window, cx: &mut App) -> AnyElement {
    let config = AppSettings::get(cx).watermark.clone();
    let target = WatermarkTarget::ALL
        .into_iter()
        .find(|target| config.selected_template_id(*target).is_some())
        .unwrap_or(WatermarkTarget::Screenshot);
    let template_id = config
        .selected_template_id(target)
        .map(str::to_string)
        .unwrap_or_else(|| WatermarkConfig::DEFAULT_TEMPLATE_ID.to_string());
    let preset = config
        .templates
        .get(&template_id)
        .map(|template| template.preset.clone())
        .unwrap_or_default();
    Button::new("watermark-manage")
        .small()
        .outline()
        .label(t!("settings.watermark.manage").to_string())
        .tooltip(t!("settings.watermark.manage.desc").to_string())
        .on_click(move |_, window, cx| {
            crate::watermark_editor::open(
                window,
                cx,
                target,
                Some(template_id.clone()),
                preset.clone(),
            );
        })
        .into_any_element()
}

fn watermark_target_item(target: WatermarkTarget, keywords: Vec<SharedString>) -> SettingItem {
    let description = match target {
        WatermarkTarget::Screenshot => t!("settings.watermark.screenshots.desc").to_string(),
        WatermarkTarget::Animation => t!("settings.watermark.animations.desc").to_string(),
        WatermarkTarget::Video => t!("settings.watermark.videos.desc").to_string(),
    };
    SettingItem::new(
        watermark_target_label(target),
        SettingField::render(move |_, window, cx| watermark_template_select(target, window, cx)),
    )
    .description(description)
    .keywords(keywords)
}

/// One searchable dropdown per output: "不使用" (None) plus every saved template.
fn watermark_template_select(
    target: WatermarkTarget,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let config = AppSettings::get(cx).watermark.clone();
    let mut choices = vec![TargetTemplateChoice {
        value: None,
        title: t!("settings.watermark.template.none").to_string().into(),
    }];
    choices.extend(
        crate::watermark_editor::template_choices(&config)
            .into_iter()
            .map(|choice| TargetTemplateChoice {
                value: Some(choice.value),
                title: choice.title,
            }),
    );
    let selected = config.selected_template_id(target).map(str::to_string);
    let selected_index = choices
        .iter()
        .position(|choice| choice.value == selected)
        .map(|index| IndexPath::default().row(index));
    let select = window.use_keyed_state(
        ElementId::from(SharedString::from(format!(
            "watermark-template-{}",
            target.as_str()
        ))),
        cx,
        {
            let choices = choices.clone();
            move |window, cx| {
                let state = cx.new(|cx| {
                    SelectState::new(SearchableVec::from(choices), selected_index, window, cx)
                        .searchable(true)
                });
                let subscription = cx.subscribe_in(
                    &state,
                    window,
                    move |_: &mut WatermarkTemplateSelect,
                          _,
                          event: &SelectEvent<SearchableVec<TargetTemplateChoice>>,
                          _,
                          cx| {
                        let SelectEvent::Confirm(Some(value)) = event else {
                            return;
                        };
                        let id = value.clone();
                        AppSettings::update(cx, |config| {
                            config.watermark.select_template(target, id);
                        });
                    },
                );
                WatermarkTemplateSelect {
                    state,
                    _subscription: subscription,
                }
            }
        },
    );
    select.update(cx, |select, cx| {
        select.state.update(cx, |state, cx| {
            state.set_items(choices.into(), window, cx);
            if state.selected_value() != Some(&selected) {
                state.set_selected_value(&selected, window, cx);
            }
        });
    });
    Select::new(&select.read(cx).state)
        .w(px(240.))
        .menu_width(px(240.))
        .into_any_element()
}

pub(super) fn watermark_editor_keywords() -> Vec<SharedString> {
    let mut keywords = vec![
        SharedString::from("watermark"),
        SharedString::from("水印"),
        t!("settings.watermark.group.editor").to_string().into(),
        t!("settings.watermark.kind").to_string().into(),
        t!("settings.watermark.kind.text").to_string().into(),
        t!("settings.watermark.kind.image").to_string().into(),
        t!("settings.watermark.placement").to_string().into(),
        t!("settings.watermark.placement.top_left")
            .to_string()
            .into(),
        t!("settings.watermark.placement.top_center")
            .to_string()
            .into(),
        t!("settings.watermark.placement.top_right")
            .to_string()
            .into(),
        t!("settings.watermark.placement.middle_left")
            .to_string()
            .into(),
        t!("settings.watermark.placement.center").to_string().into(),
        t!("settings.watermark.placement.middle_right")
            .to_string()
            .into(),
        t!("settings.watermark.placement.bottom_left")
            .to_string()
            .into(),
        t!("settings.watermark.placement.bottom_center")
            .to_string()
            .into(),
        t!("settings.watermark.placement.bottom_right")
            .to_string()
            .into(),
        t!("settings.watermark.margin_x").to_string().into(),
        t!("settings.watermark.margin_y").to_string().into(),
        t!("settings.watermark.rotation").to_string().into(),
        t!("settings.watermark.tiled").to_string().into(),
        t!("settings.watermark.spacing_x").to_string().into(),
        t!("settings.watermark.spacing_y").to_string().into(),
        t!("settings.watermark.text.content").to_string().into(),
        t!("settings.watermark.text.font_size").to_string().into(),
        t!("settings.watermark.text.color").to_string().into(),
        t!("settings.watermark.text.bold").to_string().into(),
        t!("settings.watermark.text.shadow").to_string().into(),
        t!("settings.watermark.text.stroke").to_string().into(),
        t!("settings.watermark.text.background").to_string().into(),
        t!("settings.watermark.text.opacity").to_string().into(),
        t!("settings.watermark.image.source").to_string().into(),
        t!("settings.watermark.image.choose").to_string().into(),
        t!("settings.watermark.image.width").to_string().into(),
        t!("settings.watermark.image.corner_radius")
            .to_string()
            .into(),
        t!("settings.watermark.image.opacity").to_string().into(),
        t!("settings.watermark.preview").to_string().into(),
    ];
    keywords.extend(WatermarkTarget::ALL.into_iter().map(watermark_target_label));
    keywords
}

pub(crate) fn watermark_target_label(target: WatermarkTarget) -> SharedString {
    match target {
        WatermarkTarget::Screenshot => t!("settings.watermark.screenshots"),
        WatermarkTarget::Animation => t!("settings.watermark.animations"),
        WatermarkTarget::Video => t!("settings.watermark.videos"),
    }
    .to_string()
    .into()
}

#[cfg(test)]
pub(super) fn watermark_image_versions(
    preset: &WatermarkPreset,
    image_dir: &std::path::Path,
) -> Vec<Option<(u64, Option<std::time::SystemTime>)>> {
    preset
        .elements
        .iter()
        .filter(|element| element.kind == snapit_store::WatermarkKind::Image)
        .map(|element| {
            std::fs::metadata(image_dir.join(&element.image.source))
                .ok()
                .map(|metadata| (metadata.len(), metadata.modified().ok()))
        })
        .collect()
}

#[cfg(test)]
pub(crate) fn build_watermark_preview(
    target: WatermarkTarget,
    preset: &WatermarkPreset,
    image_dir: &std::path::Path,
) -> std::result::Result<Arc<RenderImage>, String> {
    build_watermark_preview_scaled(target, preset, image_dir, 1.0)
}

pub(crate) fn build_watermark_preview_scaled(
    target: WatermarkTarget,
    preset: &WatermarkPreset,
    image_dir: &std::path::Path,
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
    let spec = crate::export::watermark_spec(preset, image_dir).map_err(|err| err.to_string())?;
    let layer = spec
        .rasterize(width, height, scale)
        .map_err(|err| err.to_string())?;
    let composed = Arc::new(layer).apply_sdr(Arc::new(sample));
    Ok(crate::session::render_image(&composed))
}

pub(crate) fn watermark_preview_size(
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

pub(crate) fn preview_margin_axes(placement: WatermarkPlacement) -> (f32, f32) {
    let x = match placement {
        WatermarkPlacement::TopLeft
        | WatermarkPlacement::MiddleLeft
        | WatermarkPlacement::BottomLeft => 1.0,
        WatermarkPlacement::TopRight
        | WatermarkPlacement::MiddleRight
        | WatermarkPlacement::BottomRight => -1.0,
        WatermarkPlacement::TopCenter
        | WatermarkPlacement::Center
        | WatermarkPlacement::BottomCenter => 0.0,
    };
    let y = match placement {
        WatermarkPlacement::TopLeft
        | WatermarkPlacement::TopCenter
        | WatermarkPlacement::TopRight => 1.0,
        WatermarkPlacement::BottomLeft
        | WatermarkPlacement::BottomCenter
        | WatermarkPlacement::BottomRight => -1.0,
        WatermarkPlacement::MiddleLeft
        | WatermarkPlacement::Center
        | WatermarkPlacement::MiddleRight => 0.0,
    };
    (x, y)
}

static WATERMARK_PASTE_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) fn watermark_image_dimensions(bytes: &[u8]) -> anyhow::Result<(u32, u32)> {
    let dimensions = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("invalid watermark image")?
        .into_dimensions()
        .context("invalid watermark image")?;
    let (width, height) = dimensions;
    anyhow::ensure!(
        (1..=8192).contains(&width)
            && (1..=8192).contains(&height)
            && u64::from(width) * u64::from(height) <= 64 * 1024 * 1024,
        "watermark image dimensions are invalid or too large"
    );
    Ok(dimensions)
}

pub(crate) fn import_watermark_image_bytes(
    bytes: &[u8],
    directory: &std::path::Path,
) -> anyhow::Result<(String, u32, u32)> {
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    anyhow::ensure!(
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

pub(crate) fn import_watermark_image(
    source: &std::path::Path,
    directory: &std::path::Path,
) -> anyhow::Result<(String, u32, u32)> {
    use std::io::{Read as _, Write as _};

    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let file = std::fs::File::open(source).context("failed to open the watermark image")?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("failed to read the watermark image")?;
    anyhow::ensure!(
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
    let write_result = (|| -> anyhow::Result<()> {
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

