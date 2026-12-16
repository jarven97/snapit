use std::{
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

mod annotation;
mod annotation_styles;
mod watermark;
#[cfg(test)]
mod tests;

pub use annotation::*;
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
    Webp,
}

impl ImageFormat {
    pub const ALL: [Self; 3] = [Self::Png, Self::Jpg, Self::Webp];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpg),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|ext| ext.to_str())
            .and_then(Self::parse)
    }
}

/// Output format used by the pre-selection loupe and `C` color copy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorFormat {
    #[default]
    Hex,
    Rgb,
    Hsl,
    Oklch,
}

impl ColorFormat {
    pub const ALL: [Self; 4] = [Self::Hex, Self::Rgb, Self::Hsl, Self::Oklch];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hex => "hex",
            Self::Rgb => "rgb",
            Self::Hsl => "hsl",
            Self::Oklch => "oklch",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hex => "HEX",
            Self::Rgb => "RGB",
            Self::Hsl => "HSL",
            Self::Oklch => "OKLCH",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "hex" => Some(Self::Hex),
            "rgb" => Some(Self::Rgb),
            "hsl" => Some(Self::Hsl),
            "oklch" => Some(Self::Oklch),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Hex => Self::Rgb,
            Self::Rgb => Self::Hsl,
            Self::Hsl => Self::Oklch,
            Self::Oklch => Self::Hex,
        }
    }

    pub fn format_rgb(self, rgb: u32) -> String {
        let r = (rgb >> 16) & 0xff;
        let g = (rgb >> 8) & 0xff;
        let b = rgb & 0xff;
        match self {
            Self::Hex => format!("#{rgb:06X}"),
            Self::Rgb => format!("rgb({r}, {g}, {b})"),
            Self::Hsl => {
                let (h, s, l) = hsl_components(r, g, b);
                format!("hsl({h}, {s}%, {l}%)")
            }
            Self::Oklch => format!("oklch({})", format_oklch_values(r, g, b)),
        }
    }

    /// Compact value without the CSS function wrapper, for fixed-width loupe
    /// display where the format label is shown separately.
    pub fn format_compact_rgb(self, rgb: u32) -> String {
        let r = (rgb >> 16) & 0xff;
        let g = (rgb >> 8) & 0xff;
        let b = rgb & 0xff;
        match self {
            Self::Hex => format!("#{rgb:06X}"),
            Self::Rgb => format!("{r}, {g}, {b}"),
            Self::Hsl => {
                let (h, s, l) = hsl_components(r, g, b);
                format!("{h}, {s}%, {l}%")
            }
            Self::Oklch => format_oklch_values(r, g, b),
        }
    }
}

fn hsl_components(r: u32, g: u32, b: u32) -> (u32, u32, u32) {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let l = (max + min) * 0.5;
    let (h, s) = if d < 1e-9 {
        (0.0, 0.0)
    } else {
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let h_raw = if (max - rf).abs() < 1e-12 {
            (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
        } else if (max - gf).abs() < 1e-12 {
            (bf - rf) / d + 2.0
        } else {
            (rf - gf) / d + 4.0
        };
        (h_raw * 60.0, s)
    };
    let h_deg = (h.round() as u32) % 360;
    let s_pct = (s * 100.0).round() as u32;
    let l_pct = (l * 100.0).round() as u32;
    (h_deg, s_pct, l_pct)
}

fn srgb_to_linear(channel: u32) -> f64 {
    let v = channel as f64 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn format_oklch_values(r: u32, g: u32, b: u32) -> String {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);
    let l = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
    let m = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
    let s = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb;
    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();
    let ok_l = (0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_).clamp(0.0, 1.0);
    let ok_a = 1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_;
    let ok_b = 0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_;
    let c = ok_a.hypot(ok_b);
    let l_pct = ok_l * 100.0;
    if c < 0.0001 {
        return format!("{l_pct:.1}% 0 0");
    }
    let h = ok_b.atan2(ok_a).to_degrees().rem_euclid(360.0);
    let h_display = if (h - 360.0).abs() < 0.05 { 0.0 } else { h };
    format!("{l_pct:.1}% {c:.3} {h_display:.1}")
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
    /// Draw a soft drop shadow around pinned image windows.
    pub pin_shadow: bool,
    /// Color format shown in the loupe and copied with `C`.
    #[serde(default)]
    pub color_format: ColorFormat,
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
            pin_shadow: true,
            color_format: ColorFormat::Hex,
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
    /// `auto`, `system`, or `rapidocr`.
    pub engine: String,
    /// `auto` or a BCP-47 tag such as `zh-Hans` / `en-US`.
    pub language: String,
    /// Automatically open the editable plain-text window when OCR finds text.
    pub auto_open_text_panel: bool,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            engine: "auto".into(),
            language: "auto".into(),
            auto_open_text_panel: false,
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
        let ocr_engine = self.ocr.engine.trim().to_ascii_lowercase();
        self.ocr.engine = if matches!(ocr_engine.as_str(), "auto" | "system" | "rapidocr") {
            ocr_engine
        } else {
            OcrConfig::default().engine
        };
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

