//! Style enums for individual annotation tools.

use serde::{Deserialize, Serialize};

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

pub(super) fn deserialize_arrow_style<'de, D: serde::Deserializer<'de>>(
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

    pub const fn toggle(self) -> Self {
        match self {
            Self::Curve => Self::Polyline,
            Self::Polyline => Self::Curve,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|path| path.as_str() == value.trim().to_ascii_lowercase())
    }
}

pub(super) fn deserialize_arrow_path<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ArrowPath, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(ArrowPath::parse(&value).unwrap_or_default())
}

/// Visual style for line annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineStyle {
    /// Continuous solid stroke.
    #[default]
    Solid,
    /// Uniform dashed stroke.
    Dashed,
    /// Evenly spaced circular dots.
    Dotted,
    /// Alternating dashes and dots.
    DashDot,
    /// Parallel double stroke.
    Double,
    /// Solid stroke with circular anchors on both ends.
    DotEnds,
    /// Solid stroke with perpendicular dimension bars on both ends.
    BarEnds,
    /// Smooth sinusoidal wave along the line path.
    Wavy,
}

impl LineStyle {
    pub const ALL: [Self; 8] = [
        Self::Solid,
        Self::Dashed,
        Self::Dotted,
        Self::DashDot,
        Self::Double,
        Self::DotEnds,
        Self::BarEnds,
        Self::Wavy,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Dashed => "dashed",
            Self::Dotted => "dotted",
            Self::DashDot => "dashdot",
            Self::Double => "double",
            Self::DotEnds => "dotends",
            Self::BarEnds => "barends",
            Self::Wavy => "wavy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

pub(super) fn deserialize_line_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<LineStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(LineStyle::parse(&value).unwrap_or_default())
}

/// Visual style for rectangle / shape annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RectStyle {
    /// Crisp sharp-cornered rectangle outline.
    #[default]
    Outline,
    /// Rounded rectangle outline.
    Rounded,
    /// Ellipse / circle outline.
    Ellipse,
    /// Dashed rectangle outline.
    Dashed,
    /// Semi-transparent filled rectangle with subtle border.
    FilledRect,
    /// Semi-transparent filled ellipse with subtle border.
    FilledEllipse,
}

impl RectStyle {
    pub const ALL: [Self; 6] = [
        Self::Outline,
        Self::Rounded,
        Self::Ellipse,
        Self::Dashed,
        Self::FilledRect,
        Self::FilledEllipse,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Rounded => "rounded",
            Self::Ellipse => "ellipse",
            Self::Dashed => "dashed",
            Self::FilledRect => "filledrect",
            Self::FilledEllipse => "filledellipse",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

pub(super) fn deserialize_rect_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RectStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(RectStyle::parse(&value).unwrap_or_default())
}

/// Visual style for freehand pen / highlighter annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PenStyle {
    /// Standard opaque freehand pen.
    #[default]
    Normal,
    /// Translucent wide freehand highlighter marker.
    Highlighter,
    /// Translucent wide straight-line highlighter for text lines.
    StraightHighlighter,
}

impl PenStyle {
    pub const ALL: [Self; 3] = [
        Self::Normal,
        Self::Highlighter,
        Self::StraightHighlighter,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Highlighter => "highlighter",
            Self::StraightHighlighter => "straighthighlighter",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

pub(super) fn deserialize_pen_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PenStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(PenStyle::parse(&value).unwrap_or_default())
}

/// Visual & interaction style for mosaic / redaction annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MosaicStyle {
    /// Rectangular pixel-block mosaic.
    #[default]
    PixelRect,
    /// Rectangular Gaussian-like smooth blur.
    BlurRect,
    /// Freehand brush pixel-block mosaic.
    PixelBrush,
    /// Freehand brush smooth blur.
    BlurBrush,
}

impl MosaicStyle {
    pub const ALL: [Self; 4] = [
        Self::PixelRect,
        Self::BlurRect,
        Self::PixelBrush,
        Self::BlurBrush,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PixelRect => "pixelrect",
            Self::BlurRect => "blurrect",
            Self::PixelBrush => "pixelbrush",
            Self::BlurBrush => "blurbrush",
        }
    }

    pub const fn is_brush(self) -> bool {
        matches!(self, Self::PixelBrush | Self::BlurBrush)
    }

    pub const fn is_blur(self) -> bool {
        matches!(self, Self::BlurRect | Self::BlurBrush)
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

pub(super) fn deserialize_mosaic_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<MosaicStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(MosaicStyle::parse(&value).unwrap_or_default())
}

/// Visual style for text annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextStyle {
    /// Clean plain text.
    #[default]
    Plain,
    /// Bold text.
    Bold,
    /// Rounded colored pill background with contrasting text.
    Pill,
    /// Bold text with a crisp contrasting outline.
    Outlined,
}

impl TextStyle {
    pub const ALL: [Self; 4] = [Self::Plain, Self::Bold, Self::Pill, Self::Outlined];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Bold => "bold",
            Self::Pill => "pill",
            Self::Outlined => "outlined",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

pub(super) fn deserialize_text_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<TextStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(TextStyle::parse(&value).unwrap_or_default())
}

/// Font family preset for text annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextFont {
    /// Clean system sans-serif UI font.
    #[default]
    System,
    /// Editorial serif font (Songti / Georgia / SimSun).
    Serif,
    /// Monospace code font (Menlo / Consolas).
    Mono,
    /// Friendly rounded font (Hiragino Maru / Arial Rounded / YouYuan).
    Rounded,
    /// Calligraphic / handwritten font (Kaiti / Bradley Hand).
    Handwriting,
    /// Bold display / poster font (Impact / STHeiti / SimHei).
    Display,
}

impl TextFont {
    pub const ALL: [Self; 6] = [
        Self::System,
        Self::Serif,
        Self::Mono,
        Self::Rounded,
        Self::Handwriting,
        Self::Display,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Serif => "serif",
            Self::Mono => "mono",
            Self::Rounded => "rounded",
            Self::Handwriting => "handwriting",
            Self::Display => "display",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|font| font.as_str() == normalized)
    }
}

pub(super) fn deserialize_text_font<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<TextFont, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(TextFont::parse(&value).unwrap_or_default())
}

/// Visual style for step / sequence badge annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepStyle {
    /// Circular numeric badge (1, 2, 3...).
    #[default]
    Number,
    /// Circular alphabetic badge (A, B, C...).
    Letter,
    /// Numeric badge with a draggable pointer tail.
    NumberCallout,
    /// Alphabetic badge with a draggable pointer tail.
    LetterCallout,
}

impl StepStyle {
    pub const ALL: [Self; 4] = [
        Self::Number,
        Self::Letter,
        Self::NumberCallout,
        Self::LetterCallout,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Letter => "letter",
            Self::NumberCallout => "numbercallout",
            Self::LetterCallout => "lettercallout",
        }
    }

    pub const fn is_letter(self) -> bool {
        matches!(self, Self::Letter | Self::LetterCallout)
    }

    pub const fn is_callout(self) -> bool {
        matches!(self, Self::NumberCallout | Self::LetterCallout)
    }

    pub fn format_label(self, number: u32) -> String {
        if !self.is_letter() {
            return number.to_string();
        }
        let mut n = number.max(1);
        let mut chars = Vec::new();
        while n > 0 {
            n -= 1;
            chars.push((b'A' + (n % 26) as u8) as char);
            n /= 26;
        }
        chars.reverse();
        chars.into_iter().collect()
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

pub(super) fn deserialize_step_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<StepStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(StepStyle::parse(&value).unwrap_or_default())
}

/// Visual cutout shape for spotlight / focus highlight annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpotlightStyle {
    /// Sharp-cornered rectangle cutout.
    #[default]
    Rect,
    /// Rounded rectangle cutout.
    Rounded,
    /// Ellipse cutout fitted to the bounding box.
    Ellipse,
    /// Perfect circle cutout fitted to the bounding box.
    Circle,
}

impl SpotlightStyle {
    pub const ALL: [Self; 4] = [Self::Rect, Self::Rounded, Self::Ellipse, Self::Circle];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rect => "rect",
            Self::Rounded => "rounded",
            Self::Ellipse => "ellipse",
            Self::Circle => "circle",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['_', '-'], "");
        Self::ALL
            .into_iter()
            .find(|style| style.as_str() == normalized)
    }
}

pub(super) fn deserialize_spotlight_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<SpotlightStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(SpotlightStyle::parse(&value).unwrap_or_default())
}

