use std::{
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

mod watermark;
#[cfg(test)]
mod tests;

pub use watermark::*;

use crate::fs::write_atomic;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|theme| theme.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpg,
}

impl ImageFormat {
    pub const ALL: [Self; 2] = [Self::Png, Self::Jpg];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpg),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|ext| ext.to_str())
            .and_then(Self::parse)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct GeneralConfig {
    pub theme: ThemePreference,
    pub launch_at_login: bool,
    /// `auto` follows the system; otherwise `zh-CN` or `en`.
    pub language: String,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            launch_at_login: true,
            language: "auto".into(),
        }
    }
}

/// Global shortcuts in `global-hotkey` syntax, e.g. `Alt+Shift+A`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Hotkeys {
    pub screenshot: String,
    pub scroll: String,
    pub ocr: String,
    /// Record an animated GIF.
    pub gif: String,
    /// Record an MP4 video.
    pub video: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            screenshot: "Alt+Shift+A".into(),
            scroll: "Alt+Shift+S".into(),
            ocr: "Alt+Shift+O".into(),
            gif: "Alt+Shift+G".into(),
            video: "Alt+Shift+V".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct CaptureConfig {
    /// `None` uses the platform pictures folder.
    pub save_dir: Option<PathBuf>,
    pub image_format: ImageFormat,
    pub jpeg_quality: u8,
    /// Hover highlights the window under the cursor; a click selects it.
    pub window_snap: bool,
    /// Prefer the smallest accessibility element under the cursor.
    pub element_snap: bool,
    /// Opacity (0-100) of the dim mask outside the selection. Higher values
    /// make the selection stand out more against its surroundings.
    pub mask_opacity: u8,
    /// Draw a soft drop shadow around the selection to separate it further
    /// from the dimmed background.
    pub selection_shadow: bool,
    /// Customizable screenshot toolbar layout.
    #[serde(default)]
    pub toolbar: crate::ToolbarConfig,
}

impl CaptureConfig {
    /// Element snapping needs window snapping and a platform accessibility API.
    pub fn element_snap_enabled(&self) -> bool {
        self.window_snap
            && self.element_snap
            && cfg!(any(target_os = "macos", target_os = "windows"))
    }
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            save_dir: None,
            image_format: ImageFormat::Png,
            jpeg_quality: 90,
            window_snap: true,
            element_snap: true,
            mask_opacity: 45,
            selection_shadow: true,
            toolbar: crate::ToolbarConfig::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct RecordingConfig {
    /// Frame rate for GIF and lossless APNG recordings.
    pub gif_fps: u32,
    /// Frame rate for MP4 recordings: a real video codec handles 30 fps well,
    /// so MP4 is not held back by the animation-friendly default.
    pub mp4_fps: u32,
    pub max_duration_secs: u32,
    /// Animation container used by the animation shortcut, tray and overlay.
    pub animation_format: String,
    pub captures_cursor: bool,
    pub click_effects: bool,
    /// Grouped click style identifier.
    pub click_effect: String,
    /// Capture and encode MP4 in HDR10 when the display is an HDR panel. GIF
    /// and APNG have no extended range, so this only applies to the MP4 container.
    pub hdr: bool,
    /// MP4 target bitrate in Kbps. None or zero uses the automatic formula.
    pub mp4_bitrate_kbps: Option<u32>,
}

impl RecordingConfig {
    pub const CLICK_EFFECTS: &'static [&'static str] = &[
        "ring", "dot", "outline", "cross", "burst", "ripple", "pulse", "sparkle", "firework",
        "comet", "confetti", "bloom", "aurora", "prism", "diamond", "corners", "orbit", "radar",
        "stardust", "rocket", "nebula", "rainbow",
    ];
    pub const FPS_RANGE: (u32, u32) = (1, 30);
    /// Zero means "record until stopped"; the upper bound guards against a
    /// hand-edited config leaving a runaway recording.
    pub const DURATION_RANGE: (u32, u32) = (0, 600);
}

impl Default for RecordingConfig {
    fn default() -> Self {
        Self {
            gif_fps: 12,
            mp4_fps: 30,
            max_duration_secs: 0,
            animation_format: "gif".into(),
            captures_cursor: true,
            click_effects: true,
            click_effect: "ring".into(),
            hdr: true,
            mp4_bitrate_kbps: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct OcrConfig {
    /// `auto` or a BCP-47 tag such as `zh-Hans` / `en-US`.
    pub language: String,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            language: "auto".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct HistoryConfig {
    pub enabled: bool,
    /// Entries to keep on disk. `0` keeps every capture.
    pub max_items: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: 200,
        }
    }
}

/// One annotation tool's remembered defaults. `size` means line width for the
/// stroke tools, font size for text, circle radius for steps and block size for
/// mosaic; the valid range lives on [`AnnotationTool::size_range`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnnotationStyle {
    #[serde(with = "hex_color")]
    pub color: u32,
    pub size: u32,
}

impl Default for AnnotationStyle {
    fn default() -> Self {
        AnnotationTool::Rect.default_style()
    }
}

/// Visual style for arrow annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArrowStyle {
    /// Uniform shaft with a solid triangular head.
    #[default]
    Classic,
    /// Uniform shaft with a hollow stroked triangular head.
    Hollow,
    /// Single filled polygon tapering from a thin tail to a wide head.
    Tapered,
    /// Uniform shaft with a notched barbed solid head.
    Barbed,
    /// Uniform shaft with an open V-shaped chevron head.
    Open,
    /// Dashed shaft with a solid triangular head.
    Dashed,
    /// Solid circular anchor at the start and a solid triangular head at the end.
    Dot,
    /// Uniform shaft with solid triangular heads on both ends.
    Double,
    /// Uniform shaft with hollow stroked triangular heads on both ends.
    HollowDouble,
}

impl ArrowStyle {
    pub const ALL: [Self; 9] = [
        Self::Classic,
        Self::Hollow,
        Self::Tapered,
        Self::Barbed,
        Self::Open,
        Self::Dashed,
        Self::Dot,
        Self::Double,
        Self::HollowDouble,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Hollow => "hollow",
            Self::Tapered => "tapered",
            Self::Barbed => "barbed",
            Self::Open => "open",
            Self::Dashed => "dashed",
            Self::Dot => "dot",
            Self::Double => "double",
            Self::HollowDouble => "hollowdouble",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

fn deserialize_arrow_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ArrowStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(ArrowStyle::parse(&value).unwrap_or_default())
}

/// Path interpolation style for bent / multi-point arrows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArrowPath {
    /// Smooth curve passing through bend waypoints.
    #[default]
    Curve,
    /// Crisp multi-segment polyline with subtle rounded corners.
    Polyline,
}

impl ArrowPath {
    pub const ALL: [Self; 2] = [Self::Curve, Self::Polyline];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Curve => "curve",
            Self::Polyline => "polyline",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|path| path.as_str() == value.trim().to_ascii_lowercase())
    }
}

fn deserialize_arrow_path<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ArrowPath, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(ArrowPath::parse(&value).unwrap_or_default())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationTool {
    #[default]
    Rect,
    Arrow,
    Line,
    Pen,
    Mosaic,
    Text,
    Step,
}

impl AnnotationTool {
    pub const ALL: [Self; 7] = [
        Self::Rect,
        Self::Arrow,
        Self::Line,
        Self::Pen,
        Self::Mosaic,
        Self::Text,
        Self::Step,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rect => "rect",
            Self::Arrow => "arrow",
            Self::Line => "line",
            Self::Pen => "pen",
            Self::Mosaic => "mosaic",
            Self::Text => "text",
            Self::Step => "step",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "rect" => Some(Self::Rect),
            "arrow" => Some(Self::Arrow),
            "line" => Some(Self::Line),
            "pen" => Some(Self::Pen),
            "mosaic" => Some(Self::Mosaic),
            "text" => Some(Self::Text),
            "step" => Some(Self::Step),
            _ => None,
        }
    }

    pub fn default_style(self) -> AnnotationStyle {
        let size = match self {
            Self::Rect | Self::Arrow | Self::Line | Self::Pen => 4,
            Self::Mosaic => 12,
            Self::Text => 16,
            Self::Step => 12,
        };
        AnnotationStyle {
            color: 0xEF4444,
            size,
        }
    }

    /// Inclusive range accepted by the size slider and by `sanitize`.
    pub fn size_range(self) -> (u32, u32) {
        match self {
            Self::Rect | Self::Arrow | Self::Line | Self::Pen => (1, 24),
            Self::Mosaic => (4, 48),
            Self::Text => (10, 72),
            Self::Step => (8, 40),
        }
    }

    /// Mosaic pixelates the source bitmap; it has no paint color.
    pub fn uses_color(self) -> bool {
        !matches!(self, Self::Mosaic)
    }
}

fn default_rect() -> AnnotationStyle {
    AnnotationTool::Rect.default_style()
}
fn default_arrow() -> AnnotationStyle {
    AnnotationTool::Arrow.default_style()
}
fn default_line() -> AnnotationStyle {
    AnnotationTool::Line.default_style()
}
fn default_pen() -> AnnotationStyle {
    AnnotationTool::Pen.default_style()
}
fn default_mosaic() -> AnnotationStyle {
    AnnotationTool::Mosaic.default_style()
}
fn default_text() -> AnnotationStyle {
    AnnotationTool::Text.default_style()
}
fn default_step() -> AnnotationStyle {
    AnnotationTool::Step.default_style()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct AnnotationConfig {
    #[serde(default = "default_rect")]
    pub rect: AnnotationStyle,
    #[serde(default = "default_arrow")]
    pub arrow: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_arrow_style")]
    pub arrow_style: ArrowStyle,
    #[serde(default, deserialize_with = "deserialize_arrow_path")]
    pub arrow_path: ArrowPath,
    #[serde(default = "default_line")]
    pub line: AnnotationStyle,
    #[serde(default = "default_pen")]
    pub pen: AnnotationStyle,
    #[serde(default = "default_mosaic")]
    pub mosaic: AnnotationStyle,
    #[serde(default = "default_text")]
    pub text: AnnotationStyle,
    #[serde(default = "default_step")]
    pub step: AnnotationStyle,
    /// Display order of annotation tools across screenshot, scroll-capture, and editor toolbars.
    #[serde(
        default = "default_toolbar_order",
        deserialize_with = "deserialize_toolbar_order"
    )]
    pub toolbar_order: Vec<AnnotationTool>,
    /// Tools tucked into the "More tools" overflow dropdown instead of pinned on the main bar.
    #[serde(default, deserialize_with = "deserialize_toolbar_hidden")]
    pub toolbar_hidden: Vec<AnnotationTool>,
}

impl AnnotationConfig {
    pub fn get(&self, tool: AnnotationTool) -> AnnotationStyle {
        match tool {
            AnnotationTool::Rect => self.rect,
            AnnotationTool::Arrow => self.arrow,
            AnnotationTool::Line => self.line,
            AnnotationTool::Pen => self.pen,
            AnnotationTool::Mosaic => self.mosaic,
            AnnotationTool::Text => self.text,
            AnnotationTool::Step => self.step,
        }
    }

    pub fn set(&mut self, tool: AnnotationTool, style: AnnotationStyle) {
        let slot = match tool {
            AnnotationTool::Rect => &mut self.rect,
            AnnotationTool::Arrow => &mut self.arrow,
            AnnotationTool::Line => &mut self.line,
            AnnotationTool::Pen => &mut self.pen,
            AnnotationTool::Mosaic => &mut self.mosaic,
            AnnotationTool::Text => &mut self.text,
            AnnotationTool::Step => &mut self.step,
        };
        *slot = style;
    }

    pub fn sanitize(&mut self) {
        for tool in AnnotationTool::ALL {
            let mut style = self.get(tool);
            let (min, max) = tool.size_range();
            style.size = style.size.clamp(min, max);
            // An unreadable colour keeps this tool's default and leaves the
            // rest of the file alone.
            if style.color == hex_color::INVALID {
                style.color = tool.default_style().color;
            }
            style.color &= 0x00FF_FFFF;
            self.set(tool, style);
        }
        self.toolbar_order = normalize_toolbar_order(std::mem::take(&mut self.toolbar_order));
        self.toolbar_hidden = normalize_toolbar_hidden(std::mem::take(&mut self.toolbar_hidden));
    }

    pub fn toolbar_visible_tools(&self) -> Vec<AnnotationTool> {
        self.toolbar_order
            .iter()
            .copied()
            .filter(|tool| !self.toolbar_hidden.contains(tool))
            .collect()
    }

    pub fn toolbar_overflow_tools(&self) -> Vec<AnnotationTool> {
        self.toolbar_order
            .iter()
            .copied()
            .filter(|tool| self.toolbar_hidden.contains(tool))
            .collect()
    }

    pub fn is_tool_visible(&self, tool: AnnotationTool) -> bool {
        !self.toolbar_hidden.contains(&tool)
    }

    pub fn set_tool_visible(&mut self, tool: AnnotationTool, visible: bool) {
        if visible {
            self.toolbar_hidden.retain(|item| *item != tool);
        } else if !self.toolbar_hidden.contains(&tool) {
            self.toolbar_hidden.push(tool);
        }
    }

    pub fn move_tool(&mut self, tool: AnnotationTool, delta: isize) -> bool {
        self.toolbar_order = normalize_toolbar_order(std::mem::take(&mut self.toolbar_order));
        let Some(ix) = self.toolbar_order.iter().position(|item| *item == tool) else {
            return false;
        };
        let target = ix as isize + delta;
        if target < 0 || target >= self.toolbar_order.len() as isize {
            return false;
        }
        self.toolbar_order.swap(ix, target as usize);
        true
    }

    pub fn is_toolbar_default(&self) -> bool {
        self.toolbar_order == AnnotationTool::ALL && self.toolbar_hidden.is_empty()
    }

    pub fn reset_toolbar(&mut self) {
        self.toolbar_order = default_toolbar_order();
        self.toolbar_hidden.clear();
    }

    /// Updates remembered per-tool styles and arrow defaults while preserving
    /// the user's toolbar order and visibility preferences.
    pub fn apply_style_defaults(&mut self, defaults: &Self) {
        self.rect = defaults.rect;
        self.arrow = defaults.arrow;
        self.arrow_style = defaults.arrow_style;
        self.arrow_path = defaults.arrow_path;
        self.line = defaults.line;
        self.pen = defaults.pen;
        self.mosaic = defaults.mosaic;
        self.text = defaults.text;
        self.step = defaults.step;
    }
}

impl Default for AnnotationConfig {
    fn default() -> Self {
        let style = |tool| AnnotationTool::default_style(tool);
        Self {
            rect: style(AnnotationTool::Rect),
            arrow: style(AnnotationTool::Arrow),
            arrow_style: ArrowStyle::default(),
            arrow_path: ArrowPath::default(),
            line: style(AnnotationTool::Line),
            pen: style(AnnotationTool::Pen),
            mosaic: style(AnnotationTool::Mosaic),
            text: style(AnnotationTool::Text),
            step: style(AnnotationTool::Step),
            toolbar_order: default_toolbar_order(),
            toolbar_hidden: Vec::new(),
        }
    }
}

fn default_toolbar_order() -> Vec<AnnotationTool> {
    AnnotationTool::ALL.to_vec()
}

fn normalize_toolbar_order(order: Vec<AnnotationTool>) -> Vec<AnnotationTool> {
    let mut normalized = Vec::with_capacity(AnnotationTool::ALL.len());
    for tool in order {
        if !normalized.contains(&tool) {
            normalized.push(tool);
        }
    }
    for tool in AnnotationTool::ALL {
        if !normalized.contains(&tool) {
            normalized.push(tool);
        }
    }
    normalized
}

fn normalize_toolbar_hidden(hidden: Vec<AnnotationTool>) -> Vec<AnnotationTool> {
    let mut normalized = Vec::new();
    for tool in hidden {
        if !normalized.contains(&tool) {
            normalized.push(tool);
        }
    }
    normalized
}

fn deserialize_toolbar_order<'de, D>(deserializer: D) -> Result<Vec<AnnotationTool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer).unwrap_or_default();
    let parsed: Vec<AnnotationTool> = raw
        .iter()
        .filter_map(|item| AnnotationTool::parse(item))
        .collect();
    Ok(normalize_toolbar_order(parsed))
}

fn deserialize_toolbar_hidden<'de, D>(deserializer: D) -> Result<Vec<AnnotationTool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer).unwrap_or_default();
    let parsed: Vec<AnnotationTool> = raw
        .iter()
        .filter_map(|item| AnnotationTool::parse(item))
        .collect();
    Ok(normalize_toolbar_hidden(parsed))
}

/// Colors are stored as readable `#RRGGBB` strings rather than decimal RGB.
mod hex_color {
    use std::fmt;

    use serde::{Deserializer, Serializer, de::Visitor};

    /// A colour the file spelled wrong. [`super::AnnotationConfig::sanitize`]
    /// swaps it for the tool's default: a single bad line must not discard
    /// every other setting in the file.
    pub const INVALID: u32 = u32::MAX;

    pub fn serialize<S: Serializer>(color: &u32, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("#{:06X}", color & 0x00FF_FFFF))
    }

    /// Never fails: anything unreadable becomes [`INVALID`]. Only a broken
    /// file structure fails the parse now.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
        deserializer.deserialize_any(Color)
    }

    struct Color;

    impl<'de> Visitor<'de> for Color {
        type Value = u32;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a #RRGGBB colour")
        }

        fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<u32, E> {
            let digits = text.strip_prefix('#').unwrap_or(text);
            if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Ok(INVALID);
            }
            Ok(u32::from_str_radix(digits, 16).unwrap_or(INVALID))
        }

        /// A bare number is still a colour: hand-edited files often carry the
        /// decimal form of the same value.
        fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<u32, E> {
            Ok(if value <= 0x00FF_FFFF {
                value as u32
            } else {
                INVALID
            })
        }

        /// TOML hands over integers as `i64`; keep the same rule.
        fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<u32, E> {
            match u32::try_from(value) {
                Ok(value) => self.visit_u64(value as u64),
                Err(_) => Ok(INVALID),
            }
        }
    }
}

/// App updates from GitHub Releases.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct UpdateConfig {
    /// Check for a newer release in the background after launch.
    pub check: bool,
    /// Unix time of the last automatic check, so launches share one 24-hour window.
    pub last_check: Option<i64>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            check: true,
            last_check: None,
        }
    }
}


#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct Config {
    pub general: GeneralConfig,
    pub hotkeys: Hotkeys,
    pub capture: CaptureConfig,
    pub recording: RecordingConfig,
    pub ocr: OcrConfig,
    pub history: HistoryConfig,
    pub annotations: AnnotationConfig,
    pub watermark: WatermarkConfig,
    pub update: UpdateConfig,
}

impl Config {
    /// Clamp values a hand-edited file may have pushed out of range.
    pub fn sanitize(&mut self) {
        let (min_fps, max_fps) = RecordingConfig::FPS_RANGE;
        let (min_secs, max_secs) = RecordingConfig::DURATION_RANGE;
        self.recording.gif_fps = self.recording.gif_fps.clamp(min_fps, max_fps);
        self.recording.mp4_fps = self.recording.mp4_fps.clamp(min_fps, max_fps);
        self.recording.max_duration_secs =
            self.recording.max_duration_secs.clamp(min_secs, max_secs);
        let animation_format = self.recording.animation_format.trim().to_ascii_lowercase();
        self.recording.animation_format = if matches!(animation_format.as_str(), "gif" | "apng") {
            animation_format
        } else {
            RecordingConfig::default().animation_format
        };
        let click_effect = self.recording.click_effect.trim().to_ascii_lowercase();
        self.recording.click_effect = if RecordingConfig::CLICK_EFFECTS
            .iter()
            .any(|valid| *valid == click_effect)
        {
            click_effect
        } else {
            RecordingConfig::default().click_effect
        };
        self.capture.jpeg_quality = self.capture.jpeg_quality.clamp(1, 100);
        self.capture.mask_opacity = self.capture.mask_opacity.min(100);
        if !matches!(self.general.language.as_str(), "auto" | "zh-CN" | "en") {
            self.general.language = GeneralConfig::default().language;
        }
        if self.ocr.language.trim().is_empty() {
            self.ocr.language = OcrConfig::default().language;
        }
        if self
            .capture
            .save_dir
            .as_ref()
            .is_some_and(|dir| dir.as_os_str().is_empty())
        {
            self.capture.save_dir = None;
        }
        self.capture.toolbar.sanitize();
        self.annotations.sanitize();
        self.watermark.sanitize();
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("failed to serialize settings")
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        let mut config: Self = toml::from_str(text).context("invalid settings file")?;
        config.sanitize();
        Ok(config)
    }
}

/// Settings bound to their file. Every successful update is written back.
#[derive(Debug)]
pub struct ConfigStore {
    path: PathBuf,
    config: Config,
}

impl ConfigStore {
    /// Load `path`, creating it with defaults on first run. An unreadable file is
    /// moved aside to `*.bak` and replaced with defaults.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let (config, drop_legacy_keys) = match std::fs::read_to_string(&path) {
            Ok(text) => {
                // Drop removed keys (e.g. open_window_on_launch) so old configs
                // cannot revive behavior we stopped wiring.
                let drop_legacy_keys =
                    text.contains("open_window_on_launch") || text.contains("show_dock_icon");
                match Config::from_toml(&text) {
                    Ok(config) => (config, drop_legacy_keys),
                    Err(err) => {
                        let backup = path.with_extension("toml.bak");
                        log::warn!("{err:#}; moving {} to {}", path.display(), backup.display());
                        std::fs::rename(&path, &backup).ok();
                        (Config::default(), false)
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (Config::default(), false),
            Err(err) => {
                return Err(err).with_context(|| format!("failed to read {}", path.display()));
            }
        };
        let store = Self { path, config };
        if drop_legacy_keys {
            log::info!("rewriting {} without legacy settings", store.path.display());
            store.save()?;
        } else if !store.path.exists() {
            store.save()?;
        }
        Ok(store)
    }

    /// In-memory settings when the config file cannot be used.
    pub fn detached(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            config: Config::default(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Apply `f`, sanitize, and persist if anything changed. Returns whether it did.
    pub fn update(&mut self, f: impl FnOnce(&mut Config)) -> Result<bool> {
        let mut next = self.config.clone();
        f(&mut next);
        next.sanitize();
        if next == self.config {
            return Ok(false);
        }
        Self::save_config(&self.path, &next)?;
        self.config = next;
        Ok(true)
    }

    pub fn save(&self) -> Result<()> {
        Self::save_config(&self.path, &self.config)
    }

    fn save_config(path: &Path, config: &Config) -> Result<()> {
        write_atomic(path, config.to_toml()?.as_bytes())
    }
}

