//! Cross-platform live GIF / APNG recording session built on `snapit-codec`.

use std::time::Duration;

use gpui_kit::{Bounds, Pixels};
use snapit_codec::{RecordFormat, encode_apng_bytes, encode_gif_bytes};
use snapit_core::RgbaImage;
use snapit_platform::ExportFormat;

use crate::frame_source::crop_logical_region;

/// Maximum frames kept in browser/in-memory recording mode (30s @ 6 FPS).
const MAX_IN_MEMORY_FRAMES: usize = 180;
/// Maximum output width for web/in-memory GIF/APNG export to keep encoding snappy.
const DEFAULT_MAX_WIDTH: u32 = 960;

/// Live GIF / APNG recording state that runs identically on native and WebAssembly.
pub struct LiveRecordSession {
    pub format: RecordFormat,
    pub region: Bounds<Pixels>,
    pub scale: f32,
    pub paused: bool,
    pub frames: Vec<(RgbaImage, Duration)>,
    pub elapsed: Duration,
    pub max_duration: Duration,
}

impl LiveRecordSession {
    pub fn start(
        format: RecordFormat,
        region: Bounds<Pixels>,
        scale: f32,
        initial_full: &RgbaImage,
    ) -> Option<Self> {
        let first = crop_logical_region(initial_full, region, scale)?;
        let format = match format {
            RecordFormat::Apng => RecordFormat::Apng,
            _ => RecordFormat::Gif,
        };
        Some(Self {
            format,
            region,
            scale,
            paused: false,
            frames: vec![(first, Duration::from_millis(160))],
            elapsed: Duration::ZERO,
            max_duration: Duration::from_secs(30),
        })
    }

    pub fn push_full_frame(&mut self, full_frame: &RgbaImage, dt: Duration) -> bool {
        if self.paused || self.is_at_limit() {
            return false;
        }
        let Some(cropped) = crop_logical_region(full_frame, self.region, self.scale) else {
            return false;
        };
        self.frames.push((cropped, dt));
        self.elapsed = self.elapsed.saturating_add(dt);
        true
    }

    pub fn is_at_limit(&self) -> bool {
        self.frames.len() >= MAX_IN_MEMORY_FRAMES || self.elapsed >= self.max_duration
    }

    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
    }

    pub fn toggle_format(&mut self) {
        self.format = match self.format {
            RecordFormat::Gif => RecordFormat::Apng,
            _ => RecordFormat::Gif,
        };
    }

    pub fn format_label(&self) -> &'static str {
        match self.format {
            RecordFormat::Apng => "APNG",
            _ => "GIF",
        }
    }

    pub fn formatted_elapsed(&self) -> String {
        let secs = self.elapsed.as_secs();
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    /// Encodes all captured frames into GIF89a or APNG bytes using `snapit-recorder`.
    pub fn finish_encode(self) -> Result<(Vec<u8>, ExportFormat, usize), String> {
        let frame_count = self.frames.len();
        if frame_count == 0 {
            return Err("no frames captured".to_owned());
        }
        match self.format {
            RecordFormat::Apng => {
                let bytes = encode_apng_bytes(&self.frames, Some(DEFAULT_MAX_WIDTH))
                    .map_err(|err| format!("APNG encode failed: {err}"))?;
                Ok((bytes, ExportFormat::Apng, frame_count))
            }
            _ => {
                let bytes = encode_gif_bytes(&self.frames, 80, Some(DEFAULT_MAX_WIDTH))
                    .map_err(|err| format!("GIF encode failed: {err}"))?;
                Ok((bytes, ExportFormat::Gif, frame_count))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};
    use image::Rgba;

    #[test]
    fn live_record_session_encodes_gif_and_apng() {
        let region = Bounds::new(point(px(0.0), px(0.0)), size(px(48.0), px(32.0)));
        let f0 = RgbaImage::from_pixel(48, 32, Rgba([220, 40, 40, 255]));
        let f1 = RgbaImage::from_pixel(48, 32, Rgba([40, 180, 220, 255]));

        let mut gif_rec = LiveRecordSession::start(RecordFormat::Gif, region, 1.0, &f0).unwrap();
        assert!(gif_rec.push_full_frame(&f1, Duration::from_millis(160)));
        let (gif_bytes, fmt, count) = gif_rec.finish_encode().unwrap();
        assert_eq!(fmt, ExportFormat::Gif);
        assert_eq!(count, 2);
        assert!(gif_bytes.starts_with(b"GIF89a"));

        let mut apng_rec = LiveRecordSession::start(RecordFormat::Apng, region, 1.0, &f0).unwrap();
        assert!(apng_rec.push_full_frame(&f1, Duration::from_millis(160)));
        let (apng_bytes, fmt, count) = apng_rec.finish_encode().unwrap();
        assert_eq!(fmt, ExportFormat::Apng);
        assert_eq!(count, 2);
        assert!(apng_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
