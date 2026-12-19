use std::{path::PathBuf, time::Duration};

use snapit_core::{RgbaImage, WatermarkSpec};

/// Container the frames are written to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecordFormat {
    #[default]
    Gif,
    Apng,
    Mp4,
}

impl RecordFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Apng => "png",
            Self::Mp4 => "mp4",
        }
    }

    pub fn config_name(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Apng => "apng",
            Self::Mp4 => "mp4",
        }
    }

    /// Config round-trip for the remembered format: `"gif"`, `"apng"` or `"mp4"`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "gif" => Some(Self::Gif),
            "apng" | "png" => Some(Self::Apng),
            "mp4" => Some(Self::Mp4),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickEffectGroup {
    Basic,
    Dynamic,
    Particles,
    Glow,
}

impl ClickEffectGroup {
    pub const ALL: [Self; 4] = [Self::Basic, Self::Dynamic, Self::Particles, Self::Glow];

    pub fn effects(self) -> &'static [ClickEffect] {
        match self {
            Self::Basic => &[
                ClickEffect::Ring,
                ClickEffect::Dot,
                ClickEffect::Outline,
                ClickEffect::Cross,
                ClickEffect::Diamond,
                ClickEffect::Corners,
            ],
            Self::Dynamic => &[
                ClickEffect::Burst,
                ClickEffect::Ripple,
                ClickEffect::Pulse,
                ClickEffect::Sparkle,
                ClickEffect::Orbit,
                ClickEffect::Radar,
            ],
            Self::Particles => &[
                ClickEffect::Firework,
                ClickEffect::Comet,
                ClickEffect::Confetti,
                ClickEffect::Stardust,
                ClickEffect::Rocket,
            ],
            Self::Glow => &[
                ClickEffect::Bloom,
                ClickEffect::Aurora,
                ClickEffect::Prism,
                ClickEffect::Nebula,
                ClickEffect::Rainbow,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClickEffect {
    #[default]
    Ring,
    Dot,
    Outline,
    Cross,
    Burst,
    Ripple,
    Pulse,
    Sparkle,
    Firework,
    Comet,
    Confetti,
    Bloom,
    Aurora,
    Prism,
    Diamond,
    Corners,
    Orbit,
    Radar,
    Stardust,
    Rocket,
    Nebula,
    Rainbow,
}

impl ClickEffect {
    pub const ALL: [Self; 22] = [
        Self::Ring,
        Self::Dot,
        Self::Outline,
        Self::Cross,
        Self::Diamond,
        Self::Corners,
        Self::Burst,
        Self::Ripple,
        Self::Pulse,
        Self::Sparkle,
        Self::Orbit,
        Self::Radar,
        Self::Firework,
        Self::Comet,
        Self::Confetti,
        Self::Stardust,
        Self::Rocket,
        Self::Bloom,
        Self::Aurora,
        Self::Prism,
        Self::Nebula,
        Self::Rainbow,
    ];

    pub fn group(self) -> ClickEffectGroup {
        match self {
            Self::Ring
            | Self::Dot
            | Self::Outline
            | Self::Cross
            | Self::Diamond
            | Self::Corners => ClickEffectGroup::Basic,
            Self::Burst
            | Self::Ripple
            | Self::Pulse
            | Self::Sparkle
            | Self::Orbit
            | Self::Radar => ClickEffectGroup::Dynamic,
            Self::Firework | Self::Comet | Self::Confetti | Self::Stardust | Self::Rocket => {
                ClickEffectGroup::Particles
            }
            Self::Bloom | Self::Aurora | Self::Prism | Self::Nebula | Self::Rainbow => {
                ClickEffectGroup::Glow
            }
        }
    }

    pub fn config_name(self) -> &'static str {
        match self {
            Self::Ring => "ring",
            Self::Dot => "dot",
            Self::Outline => "outline",
            Self::Cross => "cross",
            Self::Burst => "burst",
            Self::Ripple => "ripple",
            Self::Pulse => "pulse",
            Self::Sparkle => "sparkle",
            Self::Firework => "firework",
            Self::Comet => "comet",
            Self::Confetti => "confetti",
            Self::Bloom => "bloom",
            Self::Aurora => "aurora",
            Self::Prism => "prism",
            Self::Diamond => "diamond",
            Self::Corners => "corners",
            Self::Orbit => "orbit",
            Self::Radar => "radar",
            Self::Stardust => "stardust",
            Self::Rocket => "rocket",
            Self::Nebula => "nebula",
            Self::Rainbow => "rainbow",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|effect| effect.config_name() == value.trim().to_ascii_lowercase())
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RecordOptions {
    pub fps: u32,
    pub max_duration: Duration,
    /// GIF quantization quality, 1-100.
    pub quality: u8,
    /// Downscale frames to at most this width. `None` preserves physical pixels.
    pub max_width: Option<u32>,
    pub format: RecordFormat,
    /// Include the pointer. ScreenCaptureKit supplies it on macOS; Windows
    /// composites the current system cursor into DXGI frames.
    pub captures_cursor: bool,
    /// Draw a click effect when a mouse button is pressed.
    pub click_effects: bool,
    pub click_effect: ClickEffect,
    /// Capture and encode extended-range frames. MP4 only, and best-effort: a
    /// display without HDR support keeps recording 8-bit SDR as before.
    pub hdr: bool,
    /// MP4 target bitrate in Kbps. None or zero uses the automatic formula.
    pub mp4_bitrate_kbps: Option<u32>,
    /// Frozen for the whole recording and rasterized after the first frame's
    /// physical dimensions are known.
    pub watermark: WatermarkSpec,
}

impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            fps: 12,
            max_duration: Duration::ZERO,
            quality: 90,
            max_width: None,
            format: RecordFormat::default(),
            captures_cursor: true,
            click_effects: true,
            click_effect: ClickEffect::default(),
            hdr: false,
            mp4_bitrate_kbps: None,
            watermark: WatermarkSpec::default(),
        }
    }
}

impl RecordOptions {
    pub fn with_fps(mut self, fps: u32) -> Self {
        self.fps = fps.clamp(1, 30);
        self
    }

    /// A zero duration means "record until stopped".
    pub fn with_max_duration(mut self, max_duration: Duration) -> Self {
        self.max_duration = max_duration;
        self
    }

    pub fn with_quality(mut self, quality: u8) -> Self {
        self.quality = quality.clamp(1, 100);
        self
    }

    pub fn with_max_width(mut self, max_width: Option<u32>) -> Self {
        self.max_width = max_width;
        self
    }

    pub fn with_format(mut self, format: RecordFormat) -> Self {
        self.format = format;
        self
    }

    pub fn with_cursor(mut self, captures_cursor: bool) -> Self {
        self.captures_cursor = captures_cursor;
        self
    }

    pub fn with_click_effects(mut self, click_effects: bool) -> Self {
        self.click_effects = click_effects;
        self
    }

    pub fn with_click_effect(mut self, click_effect: ClickEffect) -> Self {
        self.click_effect = click_effect;
        self
    }

    pub fn click_effects_enabled(&self) -> bool {
        self.click_effects && self.captures_cursor
    }

    pub fn with_hdr(mut self, hdr: bool) -> Self {
        self.hdr = hdr;
        self
    }

    pub fn with_mp4_bitrate_kbps(mut self, kbps: Option<u32>) -> Self {
        self.mp4_bitrate_kbps = kbps.filter(|value| *value > 0);
        self
    }

    pub fn with_watermark(mut self, watermark: WatermarkSpec) -> Self {
        self.watermark = watermark;
        self
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RecordingSummary {
    pub path: PathBuf,
    pub format: RecordFormat,
    pub frames: usize,
    pub duration: Duration,
    /// The first captured frame, at capture resolution.
    pub first_frame: Option<RgbaImage>,
}

impl RecordingSummary {
    pub fn new(
        path: PathBuf,
        format: RecordFormat,
        frames: usize,
        duration: Duration,
        first_frame: Option<RgbaImage>,
    ) -> Self {
        Self {
            path,
            format,
            frames,
            duration,
            first_frame,
        }
    }
}
