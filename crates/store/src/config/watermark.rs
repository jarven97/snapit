use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::hex_color;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WatermarkKind {
    #[default]
    Text,
    Image,
}

impl WatermarkKind {
    pub const ALL: [Self; 2] = [Self::Text, Self::Image];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value.trim().to_ascii_lowercase())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WatermarkPlacement {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl WatermarkPlacement {
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::Center,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopCenter => "top-center",
            Self::TopRight => "top-right",
            Self::MiddleLeft => "middle-left",
            Self::Center => "center",
            Self::MiddleRight => "middle-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomCenter => "bottom-center",
            Self::BottomRight => "bottom-right",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|placement| placement.as_str() == value.trim().to_ascii_lowercase())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct TextWatermarkConfig {
    pub content: String,
    pub font_size: f32,
    #[serde(with = "hex_color")]
    pub color: u32,
    pub bold: bool,
    pub shadow: bool,
    pub stroke_width: f32,
    #[serde(with = "hex_color")]
    pub stroke_color: u32,
    pub background: bool,
    #[serde(with = "hex_color")]
    pub background_color: u32,
    pub background_opacity: f32,
}

impl Default for TextWatermarkConfig {
    fn default() -> Self {
        Self {
            content: "SnapIt".into(),
            font_size: 24.0,
            color: 0xFF_FF_FF,
            bold: false,
            shadow: false,
            stroke_width: 0.0,
            stroke_color: 0x00_00_00,
            background: false,
            background_color: 0x0F_17_2A,
            background_opacity: 0.55,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ImageWatermarkConfig {
    /// Controlled file name inside [`AppDirs::watermark_dir`](crate::AppDirs::watermark_dir).
    pub source: String,
    /// Logical width in points/pixels before element and whole-stamp scaling.
    pub width: f32,
    /// Corner radius as a percentage of `min(width, height)` (`0` = square, `50` = circle).
    pub corner_radius: f32,
}

impl Default for ImageWatermarkConfig {
    fn default() -> Self {
        Self {
            source: String::new(),
            width: 120.0,
            corner_radius: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct WatermarkElement {
    pub id: String,
    #[serde(deserialize_with = "deserialize_watermark_kind")]
    pub kind: WatermarkKind,
    pub x: f32,
    pub y: f32,
    pub rotation_degrees: f32,
    pub scale: f32,
    pub opacity: f32,
    pub text: TextWatermarkConfig,
    pub image: ImageWatermarkConfig,
}

impl Default for WatermarkElement {
    fn default() -> Self {
        Self {
            id: "el-1".into(),
            kind: WatermarkKind::Text,
            x: 0.0,
            y: 0.0,
            rotation_degrees: 0.0,
            scale: 1.0,
            opacity: 0.65,
            text: TextWatermarkConfig::default(),
            image: ImageWatermarkConfig::default(),
        }
    }
}

impl WatermarkElement {
    pub fn new_text(id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: WatermarkKind::Text,
            text: TextWatermarkConfig {
                content: content.into(),
                ..TextWatermarkConfig::default()
            },
            ..Self::default()
        }
    }

    pub fn new_image(id: impl Into<String>, source: impl Into<String>, width: f32) -> Self {
        Self {
            id: id.into(),
            kind: WatermarkKind::Image,
            image: ImageWatermarkConfig {
                source: source.into(),
                width,
                ..ImageWatermarkConfig::default()
            },
            ..Self::default()
        }
    }

    pub fn sanitize(&mut self, fallback_id: &str) {
        let trimmed = self.id.trim();
        self.id = if trimmed.is_empty() {
            fallback_id.into()
        } else {
            trimmed.chars().take(64).collect()
        };
        self.x = finite_or(self.x, 0.0).clamp(-4096.0, 4096.0);
        self.y = finite_or(self.y, 0.0).clamp(-4096.0, 4096.0);
        self.rotation_degrees = finite_or(self.rotation_degrees, 0.0).clamp(-180.0, 180.0);
        self.scale = finite_or(self.scale, 1.0).clamp(0.1, 8.0);
        self.opacity = finite_or(self.opacity, 0.65).clamp(0.0, 1.0);
        self.text.font_size = finite_or(self.text.font_size, 24.0).clamp(8.0, 256.0);
        if self.text.color == hex_color::INVALID {
            self.text.color = TextWatermarkConfig::default().color;
        }
        self.text.color &= 0x00FF_FFFF;
        self.text.stroke_width = finite_or(self.text.stroke_width, 0.0).clamp(0.0, 12.0);
        if self.text.stroke_color == hex_color::INVALID {
            self.text.stroke_color = TextWatermarkConfig::default().stroke_color;
        }
        self.text.stroke_color &= 0x00FF_FFFF;
        if self.text.background_color == hex_color::INVALID {
            self.text.background_color = TextWatermarkConfig::default().background_color;
        }
        self.text.background_color &= 0x00FF_FFFF;
        self.text.background_opacity =
            finite_or(self.text.background_opacity, 0.55).clamp(0.0, 1.0);
        if self.text.content.chars().count() > 512 {
            self.text.content = self.text.content.chars().take(512).collect();
        }
        if self.kind == WatermarkKind::Text && self.text.content.trim().is_empty() {
            self.text.content = TextWatermarkConfig::default().content;
        }
        self.image.width = finite_or(self.image.width, 120.0).clamp(8.0, 2048.0);
        self.image.corner_radius = finite_or(self.image.corner_radius, 0.0).clamp(0.0, 50.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatermarkTarget {
    Screenshot,
    Animation,
    Video,
}

impl WatermarkTarget {
    pub const ALL: [Self; 3] = [Self::Screenshot, Self::Animation, Self::Video];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Animation => "animation",
            Self::Video => "video",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|target| target.as_str() == value.trim().to_ascii_lowercase())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct WatermarkPreset {
    pub elements: Vec<WatermarkElement>,
    #[serde(deserialize_with = "deserialize_watermark_placement")]
    pub placement: WatermarkPlacement,
    pub margin_x: f32,
    pub margin_y: f32,
    pub rotation_degrees: f32,
    pub scale: f32,
    pub tiled: bool,
    pub tile_spacing_x: f32,
    pub tile_spacing_y: f32,
}

impl Default for WatermarkPreset {
    fn default() -> Self {
        Self {
            elements: vec![WatermarkElement::default()],
            placement: WatermarkPlacement::BottomRight,
            margin_x: 24.0,
            margin_y: 24.0,
            rotation_degrees: 0.0,
            scale: 1.0,
            tiled: false,
            tile_spacing_x: 160.0,
            tile_spacing_y: 96.0,
        }
    }
}

impl WatermarkPreset {
    pub const MAX_ELEMENTS: usize = 32;

    pub fn next_element_id(&self) -> String {
        let mut suffix = 1usize;
        loop {
            let candidate = format!("el-{suffix}");
            if self.elements.iter().all(|el| el.id != candidate) {
                return candidate;
            }
            suffix += 1;
        }
    }

    pub fn normalize_element_origins(&mut self) {
        if self.elements.is_empty() {
            return;
        }
        let min_x = self
            .elements
            .iter()
            .map(|el| el.x)
            .filter(|value| value.is_finite())
            .fold(f32::INFINITY, f32::min);
        let min_y = self
            .elements
            .iter()
            .map(|el| el.y)
            .filter(|value| value.is_finite())
            .fold(f32::INFINITY, f32::min);
        if min_x.is_finite() {
            for el in &mut self.elements {
                el.x -= min_x;
            }
        }
        if min_y.is_finite() {
            for el in &mut self.elements {
                el.y -= min_y;
            }
        }
    }

    pub fn sanitize(&mut self) {
        self.margin_x = finite_or(self.margin_x, 24.0).clamp(0.0, 2048.0);
        self.margin_y = finite_or(self.margin_y, 24.0).clamp(0.0, 2048.0);
        self.rotation_degrees = finite_or(self.rotation_degrees, 0.0).clamp(-180.0, 180.0);
        self.scale = finite_or(self.scale, 1.0).clamp(0.1, 8.0);
        self.tile_spacing_x = finite_or(self.tile_spacing_x, 160.0).clamp(8.0, 4096.0);
        self.tile_spacing_y = finite_or(self.tile_spacing_y, 96.0).clamp(8.0, 4096.0);
        self.elements.truncate(Self::MAX_ELEMENTS);
        if self.elements.is_empty() {
            self.elements.push(WatermarkElement::default());
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut next_suffix = 1usize;
        for (index, element) in self.elements.iter_mut().enumerate() {
            element.sanitize(&format!("el-{}", index + 1));
            if !seen.insert(element.id.clone()) {
                loop {
                    let candidate = format!("el-{next_suffix}");
                    next_suffix += 1;
                    if seen.insert(candidate.clone()) {
                        element.id = candidate;
                        break;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct WatermarkTemplate {
    pub name: String,
    pub preset: WatermarkPreset,
}

impl Default for WatermarkTemplate {
    fn default() -> Self {
        Self {
            name: "SnapIt".into(),
            preset: WatermarkPreset::default(),
        }
    }
}

impl WatermarkTemplate {
    pub const MAX_NAME_CHARS: usize = 64;

    pub fn sanitize(&mut self) {
        let name = normalize_template_name(&self.name);
        self.name = if name.is_empty() {
            "Watermark".into()
        } else {
            name
        };
        self.preset.sanitize();
    }
}

fn normalize_template_name(name: &str) -> String {
    name.trim()
        .chars()
        .take(WatermarkTemplate::MAX_NAME_CHARS)
        .collect()
}

fn format_numbered_template_name(base: &str, suffix: usize) -> String {
    let suffix_str = format!(" {suffix}");
    let max_prefix = WatermarkTemplate::MAX_NAME_CHARS.saturating_sub(suffix_str.chars().count());
    let prefix: String = base.trim().chars().take(max_prefix).collect();
    let prefix = prefix.trim_end();
    if prefix.is_empty() {
        format!("Watermark{suffix_str}")
    } else {
        format!("{prefix}{suffix_str}")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct WatermarkConfig {
    pub templates: BTreeMap<String, WatermarkTemplate>,
    pub screenshots_template: Option<String>,
    pub animations_template: Option<String>,
    pub videos_template: Option<String>,
}

impl Default for WatermarkConfig {
    fn default() -> Self {
        Self {
            templates: BTreeMap::from([("default".into(), WatermarkTemplate::default())]),
            screenshots_template: None,
            animations_template: None,
            videos_template: None,
        }
    }
}

impl WatermarkConfig {
    pub const DEFAULT_TEMPLATE_ID: &'static str = "default";

    /// A target is watermarked exactly when it has a template selected.
    pub fn target_enabled(&self, target: WatermarkTarget) -> bool {
        self.selected_template_id(target).is_some()
    }

    fn selection(&self, target: WatermarkTarget) -> &Option<String> {
        match target {
            WatermarkTarget::Screenshot => &self.screenshots_template,
            WatermarkTarget::Animation => &self.animations_template,
            WatermarkTarget::Video => &self.videos_template,
        }
    }

    fn selection_mut(&mut self, target: WatermarkTarget) -> &mut Option<String> {
        match target {
            WatermarkTarget::Screenshot => &mut self.screenshots_template,
            WatermarkTarget::Animation => &mut self.animations_template,
            WatermarkTarget::Video => &mut self.videos_template,
        }
    }

    pub fn selected_template_id(&self, target: WatermarkTarget) -> Option<&str> {
        self.selection(target).as_deref()
    }

    pub fn template(&self, target: WatermarkTarget) -> Option<&WatermarkTemplate> {
        self.selected_template_id(target)
            .and_then(|id| self.templates.get(id))
    }

    pub fn preset(&self, target: WatermarkTarget) -> Option<&WatermarkPreset> {
        self.template(target).map(|template| &template.preset)
    }

    pub fn template_mut(&mut self, id: &str) -> Option<&mut WatermarkTemplate> {
        self.templates.get_mut(id)
    }

    pub fn select_template(&mut self, target: WatermarkTarget, id: Option<String>) {
        if id
            .as_ref()
            .is_some_and(|id| !self.templates.contains_key(id))
        {
            return;
        }
        *self.selection_mut(target) = id;
    }

    pub fn template_name_exists(&self, name: &str, except: Option<&str>) -> bool {
        let name = normalize_template_name(name).to_lowercase();
        self.templates.iter().any(|(id, template)| {
            Some(id.as_str()) != except
                && normalize_template_name(&template.name).to_lowercase() == name
        })
    }

    /// `base`, or the first free `"base N"` when that name is taken.
    pub fn unique_template_name(&self, base: &str) -> String {
        let base = normalize_template_name(base);
        let base = if base.is_empty() {
            "Watermark"
        } else {
            base.as_str()
        };
        if !self.template_name_exists(base, None) {
            return base.to_string();
        }
        let mut suffix = 2usize;
        loop {
            let candidate = format_numbered_template_name(base, suffix);
            if !self.template_name_exists(&candidate, None) {
                return candidate;
            }
            suffix += 1;
        }
    }

    /// Choose a non-colliding copy name for `current` without producing `"X 2 2"`.
    pub fn next_duplicate_name(&self, current: &str) -> String {
        let current = normalize_template_name(current);
        let current_ref = if current.is_empty() {
            "Watermark"
        } else {
            current.as_str()
        };
        let (base, min_suffix) = match current_ref.rsplit_once(' ') {
            Some((stem, suffix))
                if !stem.trim_end().is_empty()
                    && suffix.parse::<usize>().is_ok_and(|n| n >= 2)
                    && self.template_name_exists(stem.trim_end(), None) =>
            {
                let stem = stem.trim_end();
                if let Ok(n) = suffix.parse::<usize>() {
                    (stem, n.saturating_add(1))
                } else {
                    (current_ref, 2)
                }
            }
            _ => (current_ref, 2),
        };
        let current_lower = current_ref.to_lowercase();
        let mut suffix = min_suffix;
        loop {
            let candidate = format_numbered_template_name(base, suffix);
            if candidate.to_lowercase() != current_lower
                && !self.template_name_exists(&candidate, None)
            {
                return candidate;
            }
            suffix += 1;
        }
    }

    pub fn duplicate_template(&mut self, source_id: &str) -> Option<String> {
        let source = self.templates.get(source_id)?.clone();
        let name = self.next_duplicate_name(&source.name);
        Some(self.save_template(None, name, source.preset))
    }

    pub fn rename_template(&mut self, id: &str, name: String) -> bool {
        let normalized = normalize_template_name(&name);
        if normalized.is_empty() || self.template_name_exists(&normalized, Some(id)) {
            return false;
        }
        let Some(template) = self.templates.get_mut(id) else {
            return false;
        };
        template.name = normalized;
        template.sanitize();
        true
    }

    /// Insert a template under `id` (or a generated one) without selecting it
    /// for any output; the Settings dropdown owns that choice.
    pub fn save_template(
        &mut self,
        id: Option<String>,
        name: String,
        preset: WatermarkPreset,
    ) -> String {
        let id = id
            .filter(|id| self.templates.contains_key(id))
            .unwrap_or_else(|| {
                let mut suffix = self.templates.len() + 1;
                loop {
                    let candidate = format!("watermark-{suffix}");
                    if !self.templates.contains_key(&candidate) {
                        break candidate;
                    }
                    suffix += 1;
                }
            });
        let mut template = WatermarkTemplate { name, preset };
        template.sanitize();
        self.templates.insert(id.clone(), template);
        id
    }

    /// Save the stamp composition from the designer. An existing template keeps
    /// its name (renaming is a separate action).
    pub fn save_template_design(
        &mut self,
        id: Option<String>,
        fallback_name: String,
        mut design: WatermarkPreset,
    ) -> String {
        design.normalize_element_origins();
        design.sanitize();
        if let Some(existing_id) = id.filter(|id| self.templates.contains_key(id)) {
            if let Some(template) = self.templates.get_mut(&existing_id) {
                template.preset = design;
                template.sanitize();
            }
            return existing_id;
        }
        let name = self.unique_template_name(&fallback_name);
        self.save_template(None, name, design)
    }

    pub fn delete_template(&mut self, id: &str) -> bool {
        if id == Self::DEFAULT_TEMPLATE_ID || self.templates.remove(id).is_none() {
            return false;
        }
        for target in WatermarkTarget::ALL {
            if self.selection(target).as_deref() == Some(id) {
                *self.selection_mut(target) = None;
            }
        }
        true
    }

    pub fn sanitize(&mut self) {
        if !self.templates.contains_key(Self::DEFAULT_TEMPLATE_ID) {
            self.templates.insert(
                Self::DEFAULT_TEMPLATE_ID.into(),
                WatermarkTemplate::default(),
            );
        }
        for template in self.templates.values_mut() {
            template.sanitize();
        }
        for target in WatermarkTarget::ALL {
            let stale = self
                .selection(target)
                .as_ref()
                .is_some_and(|id| !self.templates.contains_key(id));
            if stale {
                *self.selection_mut(target) = None;
            }
        }
    }
}

fn finite_or(value: f32, default: f32) -> f32 {
    if value.is_finite() { value } else { default }
}

fn deserialize_watermark_kind<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<WatermarkKind, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(WatermarkKind::parse(&value).unwrap_or_default())
}

fn deserialize_watermark_placement<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<WatermarkPlacement, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(WatermarkPlacement::parse(&value).unwrap_or(WatermarkPlacement::BottomRight))
}

