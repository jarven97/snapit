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

pub use super::annotation_styles::*;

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
    Spotlight,
    Loupe,
}

impl AnnotationTool {
    pub const ALL: [Self; 9] = [
        Self::Rect,
        Self::Arrow,
        Self::Line,
        Self::Pen,
        Self::Mosaic,
        Self::Text,
        Self::Step,
        Self::Spotlight,
        Self::Loupe,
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
            Self::Spotlight => "spotlight",
            Self::Loupe => "loupe",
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
            "spotlight" => Some(Self::Spotlight),
            "loupe" => Some(Self::Loupe),
            _ => None,
        }
    }

    pub fn default_style(self) -> AnnotationStyle {
        let size = match self {
            Self::Rect | Self::Arrow | Self::Line | Self::Pen => 4,
            Self::Mosaic => 12,
            Self::Text => 16,
            Self::Step => 12,
            Self::Spotlight => 55,
            Self::Loupe => 56,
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
            Self::Spotlight => (20, 85),
            Self::Loupe => (30, 120),
        }
    }

    /// Mosaic and spotlight operate on image pixels/dimming without a paint color.
    pub fn uses_color(self) -> bool {
        !matches!(self, Self::Mosaic | Self::Spotlight)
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
fn default_spotlight() -> AnnotationStyle {
    AnnotationTool::Spotlight.default_style()
}
fn default_loupe() -> AnnotationStyle {
    AnnotationTool::Loupe.default_style()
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
    #[serde(default, deserialize_with = "deserialize_text_font")]
    pub text_font: TextFont,
    #[serde(default = "default_step")]
    pub step: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_step_style")]
    pub step_style: StepStyle,
    #[serde(default = "default_spotlight")]
    pub spotlight: AnnotationStyle,
    #[serde(default, deserialize_with = "deserialize_spotlight_style")]
    pub spotlight_style: SpotlightStyle,
    #[serde(default = "default_loupe")]
    pub loupe: AnnotationStyle,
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
            AnnotationTool::Spotlight => self.spotlight,
            AnnotationTool::Loupe => self.loupe,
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
            AnnotationTool::Spotlight => &mut self.spotlight,
            AnnotationTool::Loupe => &mut self.loupe,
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
        self.text_font = defaults.text_font;
        self.step = defaults.step;
        self.step_style = defaults.step_style;
        self.spotlight = defaults.spotlight;
        self.spotlight_style = defaults.spotlight_style;
        self.loupe = defaults.loupe;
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
            text_font: TextFont::default(),
            step: style(AnnotationTool::Step),
            step_style: StepStyle::default(),
            spotlight: style(AnnotationTool::Spotlight),
            spotlight_style: SpotlightStyle::default(),
            loupe: style(AnnotationTool::Loupe),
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

