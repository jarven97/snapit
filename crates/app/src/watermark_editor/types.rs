use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WatermarkStarter {
    Blank,
    CleanSignature,
    BrandTimestamp,
    BadgePill,
    DiagonalTiled,
}

impl WatermarkStarter {
    pub(crate) const ALL: [Self; 5] = [
        Self::Blank,
        Self::CleanSignature,
        Self::BrandTimestamp,
        Self::BadgePill,
        Self::DiagonalTiled,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Blank => "blank",
            Self::CleanSignature => "signature",
            Self::BrandTimestamp => "brand-time",
            Self::BadgePill => "badge",
            Self::DiagonalTiled => "diagonal",
        }
    }

    pub(crate) fn label(self) -> String {
        match self {
            Self::Blank => t!("settings.watermark.starter.blank").to_string(),
            Self::CleanSignature => t!("settings.watermark.starter.signature").to_string(),
            Self::BrandTimestamp => t!("settings.watermark.starter.brand_time").to_string(),
            Self::BadgePill => t!("settings.watermark.starter.badge").to_string(),
            Self::DiagonalTiled => t!("settings.watermark.starter.diagonal").to_string(),
        }
    }

    pub(crate) fn preset(self) -> WatermarkPreset {
        match self {
            Self::Blank => WatermarkPreset::default(),
            Self::CleanSignature => {
                let mut el = WatermarkElement::new_text("el-1", "SnapIt");
                el.opacity = 0.88;
                el.text.font_size = 22.0;
                el.text.bold = true;
                el.text.shadow = true;
                let mut preset = WatermarkPreset::default();
                preset.elements = vec![el];
                preset
            }
            Self::BrandTimestamp => {
                let mut brand = WatermarkElement::new_text("el-1", "SnapIt");
                brand.opacity = 0.9;
                brand.text.font_size = 22.0;
                brand.text.bold = true;
                brand.text.shadow = true;

                let mut time = WatermarkElement::new_text("el-2", "{date} {time}");
                time.y = 30.0;
                time.opacity = 0.72;
                time.text.font_size = 13.0;
                time.text.shadow = true;

                let mut preset = WatermarkPreset::default();
                preset.elements = vec![brand, time];
                preset
            }
            Self::BadgePill => {
                let mut el = WatermarkElement::new_text("el-1", "SnapIt · {date}");
                el.opacity = 0.95;
                el.text.font_size = 16.0;
                el.text.bold = true;
                el.text.background = true;
                el.text.background_color = 0x0F_17_2A;
                el.text.background_opacity = 0.72;
                let mut preset = WatermarkPreset::default();
                preset.elements = vec![el];
                preset
            }
            Self::DiagonalTiled => {
                let mut el = WatermarkElement::new_text("el-1", "SnapIt");
                el.opacity = 0.24;
                el.text.font_size = 28.0;
                el.text.bold = true;
                let mut preset = WatermarkPreset::default();
                preset.elements = vec![el];
                preset.rotation_degrees = -28.0;
                preset.tiled = true;
                preset.tile_spacing_x = 180.0;
                preset.tile_spacing_y = 110.0;
                preset
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WatermarkChoice {
    pub value: String,
    pub title: SharedString,
}

impl gpui_kit::component::searchable_list::SearchableListItem for WatermarkChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

#[derive(Clone)]
pub(super) enum TemplateAction {
    Load(String),
    New,
    Duplicate,
    Delete(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorMode {
    Design,
    Layout,
}

pub(super) const NUMBER_FIELDS: [NumberField; 9] = [
    NumberField::FontSize,
    NumberField::ImageWidth,
    NumberField::OffsetX,
    NumberField::OffsetY,
    NumberField::StrokeWidth,
    NumberField::MarginX,
    NumberField::MarginY,
    NumberField::TileSpacingX,
    NumberField::TileSpacingY,
];

pub(super) const SLIDER_FIELDS: [SliderField; 5] = [
    SliderField::Rotation,
    SliderField::Scale,
    SliderField::Opacity,
    SliderField::BackgroundOpacity,
    SliderField::CornerRadius,
];

#[derive(Clone, Copy)]
pub(super) enum NumberField {
    FontSize,
    ImageWidth,
    OffsetX,
    OffsetY,
    StrokeWidth,
    MarginX,
    MarginY,
    TileSpacingX,
    TileSpacingY,
}

#[derive(Clone)]
pub(super) struct LayoutPreviewDrag {
    pub(super) press: Point<Pixels>,
    pub(super) start_margin_x: f32,
    pub(super) start_margin_y: f32,
    pub(super) ratio: f32,
    pub(super) placement: WatermarkPlacement,
    pub(super) start_preset: WatermarkPreset,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SliderField {
    Rotation,
    Scale,
    Opacity,
    BackgroundOpacity,
    CornerRadius,
}

#[derive(Clone, Copy)]
pub(super) enum AlignOp {
    Left,
    CenterH,
    CenterV,
    Row,
    Column,
}

#[derive(Clone)]
pub(super) struct StampPreview {
    pub(super) image: Arc<RenderImage>,
    pub(super) logical_size: (f32, f32),
    pub(super) origin: (f32, f32),
    pub(super) element_bounds: Vec<(String, ElementBounds)>,
}

#[derive(Clone, Copy)]
pub(super) struct WorldBox {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) height: f32,
}

#[derive(Clone, Copy)]
pub(super) struct PreviewLayout {
    pub(super) stamp_origin: Point<Pixels>,
    pub(super) zoom: f32,
    pub(super) camera_center: (f32, f32),
    pub(super) stamp_world_origin: (f32, f32),
}

#[derive(Clone, Copy)]
pub(super) struct SnapGuide {
    pub(super) vertical: bool,
    pub(super) world_pos: f32,
}

#[derive(Clone)]
pub(super) enum CanvasGesture {
    Move {
        element_id: String,
        press: Point<Pixels>,
        start_x: f32,
        start_y: f32,
        start_world_box: WorldBox,
        siblings: Vec<WorldBox>,
        zoom: f32,
        camera_center: (f32, f32),
        start_preset: WatermarkPreset,
    },
    Resize {
        element_id: String,
        center: Point<Pixels>,
        start_dist: f32,
        start_size: f32,
        zoom: f32,
        camera_center: (f32, f32),
        start_preset: WatermarkPreset,
    },
    Rotate {
        element_id: String,
        center: Point<Pixels>,
        start_angle: f32,
        start_rotation: f32,
        zoom: f32,
        camera_center: (f32, f32),
        start_preset: WatermarkPreset,
    },
}

impl CanvasGesture {
    pub(super) fn locked_camera(&self) -> (f32, (f32, f32)) {
        match self {
            Self::Move {
                zoom,
                camera_center,
                ..
            }
            | Self::Resize {
                zoom,
                camera_center,
                ..
            }
            | Self::Rotate {
                zoom,
                camera_center,
                ..
            } => (*zoom, *camera_center),
        }
    }

    pub(super) fn start_preset(&self) -> &WatermarkPreset {
        match self {
            Self::Move { start_preset, .. }
            | Self::Resize { start_preset, .. }
            | Self::Rotate { start_preset, .. } => start_preset,
        }
    }
}

pub(super) struct PendingWatermarkAssets {
    pub(super) directory: PathBuf,
    pub(super) names: Vec<String>,
    pub(super) saved_references: BTreeSet<String>,
}

impl PendingWatermarkAssets {
    pub(super) fn new(watermark: &snapit_store::WatermarkConfig) -> Self {
        Self {
            directory: PathBuf::new(),
            names: Vec::new(),
            saved_references: watermark
                .templates
                .values()
                .flat_map(|template| watermark_image_references(&template.preset))
                .collect(),
        }
    }

    pub(super) fn track(&mut self, directory: &Path, source: String) {
        if self.directory.as_os_str().is_empty() {
            self.directory = directory.to_path_buf();
        }
        if !self.names.contains(&source) {
            self.names.push(source);
        }
    }

    pub(super) fn cleanup(&mut self, retained: &BTreeSet<String>) {
        for name in self.names.drain(..) {
            if retained.contains(&name) || self.saved_references.contains(&name) {
                continue;
            }
            let path = self.directory.join(&name);
            if let Err(error) = std::fs::remove_file(&path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!(
                    "failed to remove unused watermark image {}: {error}",
                    path.display()
                );
            }
        }
    }
}

impl Drop for PendingWatermarkAssets {
    fn drop(&mut self) {
        self.cleanup(&BTreeSet::new());
    }
}

pub(super) fn watermark_image_references(preset: &WatermarkPreset) -> BTreeSet<String> {
    preset
        .elements
        .iter()
        .filter(|element| element.kind == WatermarkKind::Image)
        .map(|element| element.image.source.clone())
        .collect()
}

pub(super) fn watermark_retained_references(
    preset: &WatermarkPreset,
    undo: &[WatermarkPreset],
    redo: &[WatermarkPreset],
    slider: Option<&WatermarkPreset>,
) -> BTreeSet<String> {
    let mut retained = watermark_image_references(preset);
    for snapshot in undo.iter().chain(redo) {
        retained.extend(watermark_image_references(snapshot));
    }
    if let Some(snapshot) = slider {
        retained.extend(watermark_image_references(snapshot));
    }
    retained
}


pub(super) fn preset_is_valid(preset: &WatermarkPreset) -> bool {
    !preset.elements.is_empty()
        && preset.elements.iter().all(|element| match element.kind {
            WatermarkKind::Text => !element.text.content.trim().is_empty(),
            WatermarkKind::Image => !element.image.source.trim().is_empty(),
        })
}

pub(super) fn format_number(value: f64) -> String {
    if (value - value.round()).abs() < 0.001 {
        format!("{:.0}", value.round())
    } else {
        format!("{value:.1}")
    }
}

pub(crate) fn template_choices(watermark: &WatermarkConfig) -> Vec<WatermarkChoice> {
    let mut templates: Vec<_> = watermark.templates.iter().collect();
    templates.sort_by(|(_, left), (_, right)| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    templates
        .into_iter()
        .map(|(id, template)| WatermarkChoice {
            value: id.clone(),
            title: template.name.clone().into(),
        })
        .collect()
}

pub(crate) fn placement_label(placement: WatermarkPlacement) -> String {
    match placement {
        WatermarkPlacement::TopLeft => t!("settings.watermark.placement.top_left"),
        WatermarkPlacement::TopCenter => t!("settings.watermark.placement.top_center"),
        WatermarkPlacement::TopRight => t!("settings.watermark.placement.top_right"),
        WatermarkPlacement::MiddleLeft => t!("settings.watermark.placement.middle_left"),
        WatermarkPlacement::Center => t!("settings.watermark.placement.center"),
        WatermarkPlacement::MiddleRight => t!("settings.watermark.placement.middle_right"),
        WatermarkPlacement::BottomLeft => t!("settings.watermark.placement.bottom_left"),
        WatermarkPlacement::BottomCenter => t!("settings.watermark.placement.bottom_center"),
        WatermarkPlacement::BottomRight => t!("settings.watermark.placement.bottom_right"),
    }
    .to_string()
}

impl NumberField {
    pub(super) fn is_layout(self) -> bool {
        matches!(
            self,
            Self::MarginX | Self::MarginY | Self::TileSpacingX | Self::TileSpacingY
        )
    }
}

pub(super) fn number_range(field: NumberField) -> (f64, f64, f64) {
    match field {
        NumberField::FontSize => (8.0, 256.0, 1.0),
        NumberField::ImageWidth => (8.0, 2048.0, 4.0),
        NumberField::OffsetX | NumberField::OffsetY => (-4096.0, 4096.0, 1.0),
        NumberField::StrokeWidth => (0.0, 12.0, 0.5),
        NumberField::MarginX | NumberField::MarginY => (0.0, 2048.0, 4.0),
        NumberField::TileSpacingX | NumberField::TileSpacingY => (8.0, 4096.0, 8.0),
    }
}

pub(super) fn slider_range(field: SliderField) -> (f32, f32, f32) {
    match field {
        SliderField::Rotation => (-180.0, 180.0, 1.0),
        SliderField::Scale => (0.1, 8.0, 0.1),
        SliderField::Opacity | SliderField::BackgroundOpacity => (0.0, 1.0, 0.01),
        SliderField::CornerRadius => (0.0, 50.0, 1.0),
    }
}

pub(super) fn color_to_rgb(color: Hsla) -> u32 {
    let rgba = color.to_rgb();
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
}

