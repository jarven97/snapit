//! Persistent state: user settings and the capture history index.

mod config;
mod fs;
mod history;
mod paths;
mod toolbar;

pub use config::{
    AnnotationConfig, AnnotationStyle, AnnotationTool, ArrowPath, ArrowStyle, CaptureConfig,
    ColorFormat, Config, ConfigStore, GeneralConfig, HistoryConfig, Hotkeys, ImageFormat,
    ImageWatermarkConfig, LineStyle, MosaicStyle, OcrConfig, PenStyle, RecordingConfig, RectStyle,
    SpotlightStyle, StepStyle, TextFont, TextStyle, TextWatermarkConfig, ThemePreference,
    WatermarkConfig, WatermarkElement, WatermarkKind, WatermarkPlacement, WatermarkPreset,
    WatermarkTarget, WatermarkTemplate,
};
pub use history::{EntryKind, History, HistoryEntry, Limits, NewEntry};
pub use paths::AppDirs;
pub use toolbar::{ToolbarConfig, ToolbarItem, ToolbarSlot};
