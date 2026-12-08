//! Annotation tool styles, arrow shapes, and toolbar layout configuration.

use serde::{Deserialize, Serialize};

use super::hex_color;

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

fn deserialize_arrow_path<'de, D: serde::Deserializer<'de>>(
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

fn deserialize_line_style<'de, D: serde::Deserializer<'de>>(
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

fn deserialize_rect_style<'de, D: serde::Deserializer<'de>>(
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

fn deserialize_pen_style<'de, D: serde::Deserializer<'de>>(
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

fn deserialize_mosaic_style<'de, D: serde::Deserializer<'de>>(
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

fn deserialize_text_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<TextStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(TextStyle::parse(&value).unwrap_or_default())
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

fn deserialize_step_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<StepStyle, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(StepStyle::parse(&value).unwrap_or_default())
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
    #[serde(default, deserialize_with = "deserialize_rect_style")]
    pub rect_style: RectStyle,
    #[serde(default = "default_arrow")]
    pub arrow: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_arrow_style")]
    pub arrow_style: ArrowStyle,
    #[serde(default, deserialize_with = "deserialize_arrow_path")]
    pub arrow_path: ArrowPath,
    #[serde(default = "default_line")]
    pub line: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_line_style")]
    pub line_style: LineStyle,
    #[serde(default = "default_pen")]
    pub pen: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_pen_style")]
    pub pen_style: PenStyle,
    #[serde(default = "default_mosaic")]
    pub mosaic: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_mosaic_style")]
    pub mosaic_style: MosaicStyle,
    #[serde(default = "default_text")]
    pub text: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_text_style")]
    pub text_style: TextStyle,
    #[serde(default = "default_step")]
    pub step: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_step_style")]
    pub step_style: StepStyle,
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
        self.rect_style = defaults.rect_style;
        self.arrow = defaults.arrow;
        self.arrow_style = defaults.arrow_style;
        self.arrow_path = defaults.arrow_path;
        self.line = defaults.line;
        self.line_style = defaults.line_style;
        self.pen = defaults.pen;
        self.pen_style = defaults.pen_style;
        self.mosaic = defaults.mosaic;
        self.mosaic_style = defaults.mosaic_style;
        self.text = defaults.text;
        self.text_style = defaults.text_style;
        self.step = defaults.step;
        self.step_style = defaults.step_style;
    }
}

impl Default for AnnotationConfig {
    fn default() -> Self {
        let style = |tool| AnnotationTool::default_style(tool);
        Self {
            rect: style(AnnotationTool::Rect),
            rect_style: RectStyle::default(),
            arrow: style(AnnotationTool::Arrow),
            arrow_style: ArrowStyle::default(),
            arrow_path: ArrowPath::default(),
            line: style(AnnotationTool::Line),
            line_style: LineStyle::default(),
            pen: style(AnnotationTool::Pen),
            pen_style: PenStyle::default(),
            mosaic: style(AnnotationTool::Mosaic),
            mosaic_style: MosaicStyle::default(),
            text: style(AnnotationTool::Text),
            text_style: TextStyle::default(),
            step: style(AnnotationTool::Step),
            step_style: StepStyle::default(),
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

