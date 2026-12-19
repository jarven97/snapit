//! Cross-platform live scrolling screenshot session built on `snapit_stitch::Stitcher`.

use std::cell::Cell;
use std::sync::Arc;

use gpui_kit::{Bounds, Pixels, RenderImage, ScrollHandle};
use snapit_core::RgbaImage;
use snapit_stitch::{
    FeedOutcome, ScrollDirection, ScrollSnapshot, ScrollStatus, ScrollWarning, StitchConfig,
    Stitcher,
};

use crate::frame_source::crop_logical_region;

/// Live scrolling capture state that works identically on native and WebAssembly.
pub struct LiveScrollSession {
    stitcher: Stitcher,
    pub region: Bounds<Pixels>,
    pub scale: f32,
    pub paused: bool,
    pub preview_visible: bool,
    pub auto_scrolling: bool,
    pub auto_direction: ScrollDirection,
    unchanged_streak: u8,
    pub frames_fed: usize,
    pub stitched_width: u32,
    pub stitched_height: u32,
    pub preview: Option<Arc<RenderImage>>,
    pub preview_revision: u64,
    pub preview_scroll_handle: ScrollHandle,
    pub preview_synced_revision: Cell<u64>,
    pub warning: Option<ScrollWarning>,
    pub status: ScrollStatus,
    pub direction: ScrollDirection,
    pub last_status: String,
}

impl LiveScrollSession {
    /// Starts a new scrolling capture session seeded with an initial frame.
    pub fn start(region: Bounds<Pixels>, scale: f32, initial_full: &RgbaImage) -> Option<Self> {
        let first = crop_logical_region(initial_full, region, scale)?;
        let (w, h) = first.dimensions();
        let mut stitcher = Stitcher::new(StitchConfig::default().with_scale(scale));
        let _ = stitcher.feed(first.clone());
        stitcher.set_preview_range_with_follow(0, h.saturating_mul(6).max(1200), true);
        let _ = stitcher.refresh_preview();
        let preview = stitcher
            .preview_tile()
            .map(|tile| snapit_annotate::rgba_to_render_image(&tile.image))
            .or_else(|| Some(snapit_annotate::rgba_to_render_image(&first)));
        Some(Self {
            stitcher,
            region,
            scale,
            paused: false,
            preview_visible: true,
            auto_scrolling: false,
            auto_direction: ScrollDirection::Down,
            unchanged_streak: 0,
            frames_fed: 1,
            stitched_width: w,
            stitched_height: h,
            preview,
            preview_revision: 1,
            preview_scroll_handle: ScrollHandle::new(),
            preview_synced_revision: Cell::new(0),
            warning: None,
            status: ScrollStatus::Capturing,
            direction: ScrollDirection::Down,
            last_status: "Scroll inside the region, then click Save PNG / Pin".to_owned(),
        })
    }

    /// Resets the stitcher with a fresh seed frame from the current viewport.
    pub fn reset(&mut self, full_frame: &RgbaImage) -> bool {
        let Some(first) = crop_logical_region(full_frame, self.region, self.scale) else {
            return false;
        };
        let (w, h) = first.dimensions();
        let mut stitcher = Stitcher::new(StitchConfig::default().with_scale(self.scale));
        let _ = stitcher.feed(first.clone());
        stitcher.set_preview_range_with_follow(0, h.saturating_mul(6).max(1200), true);
        let _ = stitcher.refresh_preview();
        self.preview = stitcher
            .preview_tile()
            .map(|tile| snapit_annotate::rgba_to_render_image(&tile.image))
            .or_else(|| Some(snapit_annotate::rgba_to_render_image(&first)));
        self.stitcher = stitcher;
        self.paused = false;
        self.auto_scrolling = false;
        self.unchanged_streak = 0;
        self.frames_fed = 1;
        self.stitched_width = w;
        self.stitched_height = h;
        self.preview_revision = self.preview_revision.wrapping_add(1);
        self.preview_synced_revision.set(0);
        self.warning = None;
        self.status = ScrollStatus::Capturing;
        true
    }

    /// Crops `region` from `full_frame` and feeds it into `snapit_stitch::Stitcher`.
    /// Returns `(changed, ui_dirty)` where `changed` means the stitched image grew or
    /// moved and `ui_dirty` means status/warning/preview state changed and needs repaint.
    pub fn feed_full_frame(&mut self, full_frame: &RgbaImage) -> (bool, bool) {
        if self.paused {
            return (false, false);
        }
        let Some(cropped) = crop_logical_region(full_frame, self.region, self.scale) else {
            return (false, false);
        };
        let prev_warning = self.warning;
        let prev_status = self.status;
        let outcome = self.stitcher.feed(cropped);
        self.frames_fed = self.stitcher.frames();
        self.stitched_width = self.stitcher.width();
        self.stitched_height = self.stitcher.total_height();

        let changed = matches!(
            outcome,
            FeedOutcome::Initial | FeedOutcome::Moved { .. } | FeedOutcome::Stitched { .. }
        );
        match outcome {
            FeedOutcome::Stitched { dy, total_height } => {
                self.warning = None;
                self.status = if self.auto_scrolling {
                    ScrollStatus::AutoScrolling
                } else {
                    ScrollStatus::Capturing
                };
                self.direction = if dy < 0 {
                    ScrollDirection::Up
                } else {
                    ScrollDirection::Down
                };
                self.last_status = format!(
                    "Stitched {:+}px ({}×{})",
                    dy, self.stitched_width, total_height
                );
            }
            FeedOutcome::Moved { dy } => {
                self.warning = None;
                self.status = if self.auto_scrolling {
                    ScrollStatus::AutoScrolling
                } else {
                    ScrollStatus::Capturing
                };
                self.direction = if dy < 0 {
                    ScrollDirection::Up
                } else {
                    ScrollDirection::Down
                };
                self.last_status = format!("Tracking scroll ({:+}px)…", dy);
            }
            FeedOutcome::Warning(warn) => {
                self.warning = Some(warn);
                self.last_status = match warn {
                    ScrollWarning::TooFast => "Scroll slower for cleaner overlap".to_owned(),
                    ScrollWarning::LowTexture => "Low visual detail in region".to_owned(),
                };
            }
            FeedOutcome::DimensionsChanged { .. } => {
                self.auto_scrolling = false;
                self.status = ScrollStatus::Failed;
                self.last_status = "Region size changed".to_owned();
            }
            FeedOutcome::Failed(err) => {
                self.auto_scrolling = false;
                self.status = ScrollStatus::Failed;
                self.last_status = err;
            }
            FeedOutcome::Initial | FeedOutcome::Unchanged => {}
        }

        if changed {
            self.refresh_preview();
        }
        let ui_dirty = changed || self.warning != prev_warning || self.status != prev_status;
        (changed, ui_dirty)
    }

    pub fn refresh_preview(&mut self) {
        let _ = self.stitcher.refresh_preview();
        if let Some(tile) = self.stitcher.preview_tile() {
            self.preview = Some(snapit_annotate::rgba_to_render_image(&tile.image));
            self.preview_revision = self.preview_revision.wrapping_add(1);
        }
    }

    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.paused {
            self.auto_scrolling = false;
            self.unchanged_streak = 0;
        }
        self.status = if self.paused {
            ScrollStatus::Paused
        } else {
            ScrollStatus::Capturing
        };
        self.last_status = if self.paused {
            "Paused".to_owned()
        } else {
            "Capturing scroll…".to_owned()
        };
    }

    pub fn toggle_auto_scroll(&mut self, direction: ScrollDirection) {
        if self.auto_scrolling && self.auto_direction == direction {
            self.auto_scrolling = false;
            self.unchanged_streak = 0;
            self.status = if self.paused {
                ScrollStatus::Paused
            } else {
                ScrollStatus::Capturing
            };
            self.last_status = "Auto-scroll stopped".to_owned();
        } else {
            self.paused = false;
            self.auto_scrolling = true;
            self.auto_direction = direction;
            self.direction = direction;
            self.unchanged_streak = 0;
            self.status = ScrollStatus::AutoScrolling;
            self.last_status = match direction {
                ScrollDirection::Down => "Auto-scrolling down…".to_owned(),
                ScrollDirection::Up => "Auto-scrolling up…".to_owned(),
            };
        }
    }

    /// Updates auto-scroll end detection after a tick. Returns `true` if status transitioned.
    pub fn note_tick_outcome(&mut self, changed: bool) -> bool {
        if !self.auto_scrolling {
            return false;
        }
        if changed {
            self.unchanged_streak = 0;
            self.status = ScrollStatus::AutoScrolling;
            false
        } else {
            self.unchanged_streak = self.unchanged_streak.saturating_add(1);
            if self.unchanged_streak >= 5 {
                self.auto_scrolling = false;
                self.unchanged_streak = 0;
                self.status = ScrollStatus::ReachedEnd;
                self.last_status = "Reached scroll end".to_owned();
                true
            } else {
                false
            }
        }
    }

    pub fn toggle_preview(&mut self) {
        self.preview_visible = !self.preview_visible;
    }

    /// Builds a [`ScrollSnapshot`] compatible with the shared desktop/web scroll bar UI.
    pub fn snapshot(&self) -> ScrollSnapshot {
        ScrollSnapshot {
            width: self.stitched_width,
            height: self.stitched_height,
            frame_height: (self.region.size.height.as_f32() * self.scale).round().max(1.0) as u32,
            frames: self.frames_fed,
            started: self.frames_fed > 0,
            auto_scrolling: self.auto_scrolling,
            paused: self.paused,
            status: self.status,
            error: None,
            warning: self.warning,
            direction: self.direction,
            auto_direction: self.auto_direction,
            content_shift: 0,
            preview_revision: self.frames_fed as u64,
            preview: None,
            preview_range: (0, self.stitched_height),
            viewport_origin_y: 0,
            pause_frame: None,
            pause_revision: 0,
        }
    }

    /// Consumes the session and assembles the full stitched RGBA long screenshot.
    pub fn finish(mut self) -> Option<RgbaImage> {
        self.stitcher.assemble().ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};
    use image::Rgba;

    fn patterned_frame(width: u32, height: u32, scroll_y: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let gy = y + scroll_y;
            let band = (gy / 12) as u8;
            let r = band.wrapping_mul(37).wrapping_add((x % 29) as u8);
            let g = band.wrapping_mul(73).wrapping_add(((gy % 12) * 19) as u8);
            let b = ((x / 8) as u8)
                .wrapping_mul(23)
                .wrapping_add(band.wrapping_mul(11));
            Rgba([r, g, b, 255])
        })
    }

    #[test]
    fn live_scroll_session_stitches_overlapping_frames() {
        let region = Bounds::new(point(px(0.0), px(0.0)), size(px(160.0), px(120.0)));
        let f0 = patterned_frame(160, 120, 0);
        let f1 = patterned_frame(160, 120, 40);
        let f2 = patterned_frame(160, 120, 80);

        let mut session = LiveScrollSession::start(region, 1.0, &f0).expect("seed frame");
        let init_preview = session.preview.as_ref().expect("initial preview tile");
        assert!(init_preview.size(0).height.0 >= 100);
        assert!(session.feed_full_frame(&f1).0);
        assert!(session.feed_full_frame(&f2).0);
        let stitched_preview = session.preview.as_ref().expect("updated preview tile");
        assert!(stitched_preview.size(0).height.0 >= 180);
        let snap = session.snapshot();
        assert!(snap.started);
        assert_eq!(snap.width, 160);

        let assembled = session.finish().expect("assembled image");
        assert_eq!(assembled.width(), 160);
        assert!(assembled.height() >= 190);
    }

    #[test]
    fn auto_scroll_toggles_and_stops_at_end_after_unchanged_streak() {
        let region = Bounds::new(point(px(0.0), px(0.0)), size(px(160.0), px(120.0)));
        let f0 = patterned_frame(160, 120, 0);
        let mut session = LiveScrollSession::start(region, 1.0, &f0).expect("seed frame");

        session.toggle_auto_scroll(ScrollDirection::Down);
        assert!(session.auto_scrolling);
        assert_eq!(session.snapshot().status, ScrollStatus::AutoScrolling);

        for _ in 0..4 {
            assert!(!session.note_tick_outcome(false));
            assert!(session.auto_scrolling);
        }
        assert!(session.note_tick_outcome(false));
        assert!(!session.auto_scrolling);
        assert_eq!(session.snapshot().status, ScrollStatus::ReachedEnd);

        session.toggle_auto_scroll(ScrollDirection::Up);
        assert!(session.auto_scrolling);
        assert_eq!(session.snapshot().auto_direction, ScrollDirection::Up);
        session.toggle_auto_scroll(ScrollDirection::Up);
        assert!(!session.auto_scrolling);
    }
}
