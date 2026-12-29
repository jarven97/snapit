//! Live scroll-stitch and live GIF/APNG recording session lifecycle methods for [`SnapItOverlayView`].

use std::time::Duration;

use gpui_kit::{Context, Window, point};
use snapit_codec::RecordFormat;
use snapit_platform::ExportFormat;
use snapit_stitch::ScrollDirection;

use crate::record_session::LiveRecordSession;
use crate::scroll_session::LiveScrollSession;

use super::{ActiveSession, LiveVideoSession, SnapItOverlayView};

impl SnapItOverlayView {
    pub(super) fn set_live_capture(&self, enabled: bool) {
        if let Some(cb) = &self.callbacks.on_live_capture_changed {
            cb(enabled);
        }
    }

    pub(super) fn start_scroll_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(region) = self.selection.or_else(|| self.active_rect()) else {
            (self.callbacks.on_toast)("Select a region first".into(), window, cx);
            return;
        };
        // Seed from the clean pre-overlay desktop capture so frame 0 has zero selection chrome.
        let Some(session) = LiveScrollSession::start(region, self.scale, self.screenshot.image())
        else {
            (self.callbacks.on_toast)(
                "Selected region is too small for scroll capture".into(),
                window,
                cx,
            );
            return;
        };
        self.selection = Some(region);
        self.session = ActiveSession::Scroll(Box::new(session));
        self.set_live_capture(true);
        self.spawn_live_ticker(Duration::from_millis(200), cx);
        cx.notify();
    }

    pub(super) fn start_record_mode(
        &mut self,
        format: RecordFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(region) = self.selection.or_else(|| self.active_rect()) else {
            (self.callbacks.on_toast)("Select a region first".into(), window, cx);
            return;
        };
        let initial = (self.grabber)()
            .map(|(img, _)| img)
            .unwrap_or_else(|| self.screenshot.image().clone());
        let Some(session) = LiveRecordSession::start(format, region, self.scale, &initial) else {
            (self.callbacks.on_toast)("Selected region is too small to record".into(), window, cx);
            return;
        };
        self.selection = Some(region);
        let label = session.format_label();
        self.session = ActiveSession::Record(session);
        self.set_live_capture(true);
        self.spawn_live_ticker(Duration::from_millis(160), cx);
        (self.callbacks.on_toast)(
            format!("Recording {label} — interact with the desktop, then click Stop & Export"),
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn start_video_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(region) = self.selection.or_else(|| self.active_rect()) else {
            (self.callbacks.on_toast)("Select a region first".into(), window, cx);
            return;
        };
        let Some(driver) = self.callbacks.video_recorder.clone() else {
            // Fallback when host has no native video recorder driver.
            self.start_record_mode(RecordFormat::Apng, window, cx);
            return;
        };
        match driver.start(region, self.scale) {
            Ok(format_label) => {
                self.selection = Some(region);
                self.session = ActiveSession::Video(LiveVideoSession {
                    region,
                    paused: false,
                    elapsed: Duration::ZERO,
                    max_duration: Duration::from_secs(180),
                    format_label: format_label.clone(),
                });
                self.set_live_capture(true);
                self.spawn_live_ticker(Duration::from_millis(250), cx);
                (self.callbacks.on_toast)(
                    format!("Recording {format_label} video — interact with the desktop, then click Stop to save"),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                (self.callbacks.on_toast)(format!("Video recording unavailable: {err}"), window, cx);
            }
        }
    }

    pub(super) fn toggle_video_pause(&mut self, cx: &mut Context<Self>) {
        if let ActiveSession::Video(video) = &mut self.session {
            let next = !video.paused;
            if let Some(driver) = &self.callbacks.video_recorder
                && driver.set_paused(next).is_ok()
            {
                video.paused = next;
                cx.notify();
            }
        }
    }

    pub(super) fn finish_video_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._tick_task = None;
        self.set_live_capture(false);
        let prev = std::mem::replace(&mut self.session, ActiveSession::Still);
        let ActiveSession::Video(_) = prev else {
            return;
        };
        if let Some(driver) = &self.callbacks.video_recorder {
            let stem = format!("snapit-video-{}", self.stamp);
            let msg = match driver.stop(&stem) {
                Ok(ok) => ok,
                Err(err) => err,
            };
            (self.callbacks.on_toast)(msg, window, cx);
        }
        (self.callbacks.on_close)(window, cx);
    }

    fn spawn_live_ticker(&mut self, interval: Duration, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let keep_going = weak
                    .update(cx, |this, cx| this.tick_active_session(interval, cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn tick_active_session(&mut self, dt: Duration, cx: &mut Context<Self>) -> bool {
        match &mut self.session {
            ActiveSession::Still => false,
            ActiveSession::Scroll(scroll) => {
                if !scroll.paused {
                    let (changed, ui_dirty) = (self.grabber)()
                        .map(|(frame, _)| scroll.feed_full_frame(&frame))
                        .unwrap_or((false, false));
                    let status_changed = scroll.note_tick_outcome(changed);
                    if scroll.auto_scrolling
                        && let Some(auto_scroll) = &self.callbacks.on_auto_scroll
                    {
                        let center = point(
                            scroll.region.origin.x + scroll.region.size.width * 0.5,
                            scroll.region.origin.y + scroll.region.size.height * 0.5,
                        );
                        let delta_y = match scroll.auto_direction {
                            ScrollDirection::Down => 140.0,
                            ScrollDirection::Up => -140.0,
                        };
                        auto_scroll(center, delta_y);
                    }
                    if ui_dirty || status_changed {
                        cx.notify();
                    }
                }
                true
            }
            ActiveSession::Record(rec) => {
                if !rec.paused {
                    if let Some((frame, _)) = (self.grabber)() {
                        rec.push_full_frame(&frame, dt);
                    }
                    cx.notify();
                }
                !rec.is_at_limit()
            }
            ActiveSession::Video(video) => {
                if !video.paused {
                    video.elapsed = video.elapsed.saturating_add(dt);
                    cx.notify();
                }
                video.elapsed < video.max_duration
            }
        }
    }

    pub(super) fn toggle_scroll_auto(&mut self, dir: ScrollDirection, cx: &mut Context<Self>) {
        if self.callbacks.on_auto_scroll.is_none() {
            self.grab_manual_scroll_frame(cx);
            return;
        }
        if let ActiveSession::Scroll(scroll) = &mut self.session {
            scroll.toggle_auto_scroll(dir);
            if scroll.auto_scrolling
                && let Some(auto_scroll) = &self.callbacks.on_auto_scroll
            {
                let center = point(
                    scroll.region.origin.x + scroll.region.size.width * 0.5,
                    scroll.region.origin.y + scroll.region.size.height * 0.5,
                );
                let delta_y = match dir {
                    ScrollDirection::Down => 140.0,
                    ScrollDirection::Up => -140.0,
                };
                auto_scroll(center, delta_y);
            }
            cx.notify();
        }
    }

    pub(super) fn grab_manual_scroll_frame(&mut self, cx: &mut Context<Self>) {
        if let ActiveSession::Scroll(scroll) = &mut self.session
            && let Some((frame, _)) = (self.grabber)()
        {
            scroll.feed_full_frame(&frame);
            cx.notify();
        }
    }

    pub(super) fn reset_scroll_session(&mut self, cx: &mut Context<Self>) {
        if let ActiveSession::Scroll(scroll) = &mut self.session {
            let frame = (self.grabber)()
                .map(|(img, _)| img)
                .unwrap_or_else(|| self.screenshot.image().clone());
            scroll.reset(&frame);
            cx.notify();
        }
    }

    pub(super) fn finish_scroll_export(
        &mut self,
        pin: bool,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._tick_task = None;
        self.set_live_capture(false);
        let prev = std::mem::replace(&mut self.session, ActiveSession::Still);
        let ActiveSession::Scroll(scroll) = prev else {
            return;
        };
        let region = scroll.region;
        let Some(stitched) = scroll.finish() else {
            (self.callbacks.on_toast)("Scroll stitch produced no image".into(), window, cx);
            (self.callbacks.on_close)(window, cx);
            return;
        };
        let (w, h) = stitched.dimensions();
        let scale = self.scale;
        if let Some(on_capture) = &self.callbacks.on_capture {
            on_capture(stitched.clone(), region, scale, window, cx);
        }
        if pin {
            (self.callbacks.on_pin)(stitched, region, scale, window, cx);
            (self.callbacks.on_toast)(
                format!("Pinned {w}×{h} stitched long screenshot"),
                window,
                cx,
            );
            (self.callbacks.on_close)(window, cx);
        } else {
            match snapit_core::encode_png(&stitched) {
                Ok(bytes) => {
                    let res = if copy {
                        self.host.copy_png(&bytes)
                    } else {
                        let filename = format!("snapit-scroll-{}.png", self.stamp);
                        self.host.export_bytes(&filename, ExportFormat::Png, &bytes)
                    };
                    let msg = match res {
                        Ok(ok) => ok,
                        Err(err) => err.to_string(),
                    };
                    (self.callbacks.on_toast)(msg, window, cx);
                }
                Err(err) => {
                    (self.callbacks.on_toast)(format!("PNG encode failed: {err}"), window, cx);
                }
            }
            (self.callbacks.on_close)(window, cx);
        }
    }

    pub(super) fn finish_recording_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._tick_task = None;
        self.set_live_capture(false);
        let prev = std::mem::replace(&mut self.session, ActiveSession::Still);
        let ActiveSession::Record(rec) = prev else {
            return;
        };
        match rec.finish_encode() {
            Ok((bytes, format, frames)) => {
                let ext = format.extension();
                let filename = format!("snapit-recording-{}.{ext}", self.stamp);
                let msg = match self.host.export_bytes(&filename, format, &bytes) {
                    Ok(ok) => format!("{ok} ({frames} frames)"),
                    Err(err) => err.to_string(),
                };
                (self.callbacks.on_toast)(msg, window, cx);
            }
            Err(err) => {
                (self.callbacks.on_toast)(err, window, cx);
            }
        }
        (self.callbacks.on_close)(window, cx);
    }
}
