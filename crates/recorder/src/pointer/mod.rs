//! Pointer tracking, cursor compositing, and animated click effects for recordings.

mod blend;
#[cfg(test)]
mod tests;

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use snapit_capture::{HdrImage, MonitorInfo, Region, RgbaImage};
pub use snapit_codec::{ActiveClick, CLICK_DURATION, CLICK_PALETTE};
use snapit_codec::{ClickCanvas, visit_click_effect};

use crate::{ClickEffect, FrameData};

#[cfg(target_os = "windows")]
use self::blend::{blend_cursor, blend_cursor_hdr, windows_cursor_image};
use self::blend::{blend_hdr_pixel, blend_pixel, needs_pointer_redraw, srgb_to_linear};

#[derive(Clone, Copy)]
pub(crate) struct LiveClick {
    x_ratio: f32,
    y_ratio: f32,
    started: Instant,
}

pub(crate) type LiveClicks = Arc<Mutex<Vec<LiveClick>>>;

pub(crate) fn snapshot_live_clicks(live_clicks: &LiveClicks, now: Instant) -> Vec<ActiveClick> {
    let mut clicks = live_clicks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    clicks.retain(|click| now.saturating_duration_since(click.started) < CLICK_DURATION);
    clicks
        .iter()
        .map(|click| ActiveClick {
            x_ratio: click.x_ratio,
            y_ratio: click.y_ratio,
            progress: (now.saturating_duration_since(click.started).as_secs_f64()
                / CLICK_DURATION.as_secs_f64())
            .clamp(0.0, 1.0),
        })
        .collect()
}

const WINDOW_BOUNDS_REFRESH: Duration = Duration::from_millis(33);

pub(crate) struct PointerState {
    monitor: Option<MonitorInfo>,
    region: Region,
    window_id: Option<u64>,
    cached_window_bounds: Option<Region>,
    last_bounds_refresh: Option<Instant>,
    captures_cursor: bool,
    click_effects: bool,
    click_effect: ClickEffect,
    native_cursor: bool,
    buttons: u8,
    sampled_buttons: bool,
    position: Option<(i32, i32)>,
    base: Option<FrameData>,
    pointer_dirty: bool,
    last_click_count: usize,
    cursor_shown: bool,
    #[cfg(target_os = "windows")]
    cursor_dirty: bool,
    clicks: Vec<Click>,
    live_clicks: LiveClicks,
    #[cfg(target_os = "windows")]
    cursor: Option<CursorState>,
}

#[derive(Clone, Copy)]
struct Click {
    position: (i32, i32),
    started: Duration,
}

#[cfg(target_os = "windows")]
struct CursorState {
    handle: isize,
    visible: bool,
    image: Option<RgbaImage>,
    hotspot: (f64, f64),
}

struct PointerSample {
    position: (i32, i32),
    buttons: u8,
    #[cfg(target_os = "windows")]
    cursor_handle: isize,
    #[cfg(target_os = "windows")]
    cursor_visible: bool,
}

struct HdrPixels {
    width: u32,
    height: u32,
    reference_white: f32,
    sdr_white: f32,
    raw: Vec<u8>,
}

fn sdr_pixels_for_composite(image: Arc<RgbaImage>) -> RgbaImage {
    match Arc::try_unwrap(image) {
        Ok(image) => image,
        Err(image) => (*image).clone(),
    }
}

fn hdr_pixels_for_composite(image: Arc<HdrImage>) -> HdrPixels {
    let width = image.width();
    let height = image.height();
    let reference_white = image.reference_white_nits();
    let sdr_white = image.sdr_white_nits();
    let raw = match Arc::try_unwrap(image) {
        Ok(image) => image.into_bytes(),
        Err(image) => image.as_bytes().to_vec(),
    };
    HdrPixels {
        width,
        height,
        reference_white,
        sdr_white,
        raw,
    }
}

fn click_ratio_rect(
    origin_x: f64,
    origin_y: f64,
    width: f64,
    height: f64,
    position: (i32, i32),
) -> (f64, f64) {
    (
        (f64::from(position.0) - origin_x) / width.max(0.001),
        (f64::from(position.1) - origin_y) / height.max(0.001),
    )
}

fn click_center_rect(
    origin_x: f64,
    origin_y: f64,
    width: f64,
    height: f64,
    position: (i32, i32),
    pixel_w: u32,
    pixel_h: u32,
) -> (f64, f64) {
    let (x_ratio, y_ratio) = click_ratio_rect(origin_x, origin_y, width, height, position);
    (x_ratio * f64::from(pixel_w), y_ratio * f64::from(pixel_h))
}

#[cfg_attr(not(test), allow(dead_code))]
fn click_ratio(monitor_x: i32, monitor_y: i32, region: Region, position: (i32, i32)) -> (f64, f64) {
    click_ratio_rect(
        f64::from(monitor_x) + f64::from(region.x),
        f64::from(monitor_y) + f64::from(region.y),
        f64::from(region.width),
        f64::from(region.height),
        position,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn click_center(
    monitor_x: i32,
    monitor_y: i32,
    region: Region,
    position: (i32, i32),
    width: u32,
    height: u32,
) -> (f64, f64) {
    let (x_ratio, y_ratio) = click_ratio(monitor_x, monitor_y, region, position);
    (x_ratio * f64::from(width), y_ratio * f64::from(height))
}

impl PointerState {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        monitor_id: u32,
        region: Region,
        window_id: Option<u64>,
        captures_cursor: bool,
        native_cursor: bool,
        click_effects: bool,
        click_effect: ClickEffect,
        live_clicks: LiveClicks,
    ) -> Self {
        let monitor = snapit_capture::monitors().ok().and_then(|monitors| {
            monitors
                .into_iter()
                .find(|monitor| monitor.id == monitor_id)
        });
        let cached_window_bounds = window_id.and_then(|id| {
            snapit_capture::window_bounds(id).or_else(|| {
                monitor.as_ref().map(|m| {
                    Region::new(
                        m.x as f32 + region.x,
                        m.y as f32 + region.y,
                        region.width,
                        region.height,
                    )
                })
            })
        });
        if monitor.is_none() && cached_window_bounds.is_none() && (captures_cursor || click_effects)
        {
            log::warn!("monitor {monitor_id} geometry unavailable; pointer effects disabled");
        }
        if let Some(monitor) = &monitor {
            log::info!(
                "pointer geometry: monitor {monitor_id} {}x{}+{}+{} (scale {:.2}), region \
                 {:.1},{:.1} {:.1}x{:.1}, window_id={window_id:?}, cursor={captures_cursor} native={native_cursor}, clicks={click_effects} effect={click_effect:?}",
                monitor.width,
                monitor.height,
                monitor.x,
                monitor.y,
                monitor.scale_factor,
                region.x,
                region.y,
                region.width,
                region.height,
            );
        }
        Self {
            monitor,
            region,
            window_id,
            cached_window_bounds,
            last_bounds_refresh: window_id.map(|_| Instant::now()),
            captures_cursor,
            click_effects,
            click_effect,
            native_cursor,
            buttons: 0,
            sampled_buttons: false,
            position: None,
            base: None,
            pointer_dirty: false,
            last_click_count: 0,
            cursor_shown: false,
            #[cfg(target_os = "windows")]
            cursor_dirty: captures_cursor && !native_cursor,
            clicks: Vec::new(),
            live_clicks,
            #[cfg(target_os = "windows")]
            cursor: None,
        }
    }

    fn target_global_rect(&self) -> Option<(f64, f64, f64, f64)> {
        if self.window_id.is_some() {
            let bounds = self.cached_window_bounds?;
            return Some((
                f64::from(bounds.x),
                f64::from(bounds.y),
                f64::from(bounds.width),
                f64::from(bounds.height),
            ));
        }
        let monitor = self.monitor.as_ref()?;
        Some((
            f64::from(monitor.x) + f64::from(self.region.x),
            f64::from(monitor.y) + f64::from(self.region.y),
            f64::from(self.region.width),
            f64::from(self.region.height),
        ))
    }

    fn refresh_window_bounds(&mut self, force: bool) {
        let Some(window_id) = self.window_id else {
            return;
        };
        let now = Instant::now();
        if !force
            && self
                .last_bounds_refresh
                .is_some_and(|last| now.saturating_duration_since(last) < WINDOW_BOUNDS_REFRESH)
        {
            return;
        }
        self.last_bounds_refresh = Some(now);
        if let Some(bounds) = snapit_capture::window_bounds(window_id) {
            self.cached_window_bounds = Some(bounds);
        }
    }

    pub(crate) fn sample(&mut self, at: Duration) {
        let Some(sample) = self.poll() else {
            return;
        };
        let pressed = sample.buttons & !self.buttons;
        if self.window_id.is_some() {
            let need_bounds =
                pressed != 0 || !self.clicks.is_empty() || (self.captures_cursor && !self.native_cursor);
            if need_bounds {
                self.refresh_window_bounds(pressed != 0);
            }
        }
        if self.click_effects && self.captures_cursor && self.sampled_buttons {
            for button in 0..3 {
                if pressed & (1 << button) != 0 {
                    self.clicks.push(Click {
                        position: sample.position,
                        started: at,
                    });
                    if let Some((ox, oy, w, h)) = self.target_global_rect() {
                        let (x_ratio, y_ratio) =
                            click_ratio_rect(ox, oy, w, h, sample.position);
                        let now = Instant::now();
                        let mut live = self
                            .live_clicks
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        live.retain(|click| {
                            now.saturating_duration_since(click.started) < CLICK_DURATION
                        });
                        live.push(LiveClick {
                            x_ratio: x_ratio as f32,
                            y_ratio: y_ratio as f32,
                            started: now,
                        });
                    }
                    let inside = self.target_global_rect().is_some_and(|(ox, oy, w, h)| {
                        let x = f64::from(sample.position.0);
                        let y = f64::from(sample.position.1);
                        x >= ox && y >= oy && x <= ox + w && y <= oy + h
                    });
                    log::info!(
                        "pointer press: button={button} at {:.3} ms, global=({}, {}), inside_region={inside}",
                        at.as_secs_f64() * 1000.0,
                        sample.position.0,
                        sample.position.1
                    );
                }
            }
        }
        self.buttons = sample.buttons;
        self.sampled_buttons = true;
        #[cfg(target_os = "windows")]
        let previous_position = self.position;
        self.position = Some(sample.position);
        self.clicks
            .retain(|click| at.saturating_sub(click.started) < CLICK_DURATION);
        self.pointer_dirty |= !self.clicks.is_empty();
        #[cfg(target_os = "windows")]
        if self.captures_cursor && !self.native_cursor {
            let cursor = self.cursor.get_or_insert(CursorState {
                handle: sample.cursor_handle,
                visible: sample.cursor_visible,
                image: None,
                hotspot: (0.0, 0.0),
            });
            let cursor_changed = cursor.handle != sample.cursor_handle;
            if cursor_changed {
                *cursor = CursorState {
                    handle: sample.cursor_handle,
                    visible: sample.cursor_visible,
                    image: None,
                    hotspot: (0.0, 0.0),
                };
            }
            let visibility_changed = cursor.visible != sample.cursor_visible;
            cursor.visible = sample.cursor_visible;
            self.cursor_dirty |=
                cursor_changed || visibility_changed || previous_position != self.position;
            self.pointer_dirty |= self.cursor_dirty;
        }
    }

    pub(crate) fn sample_paused(&mut self) {
        let Some(sample) = self.poll() else {
            return;
        };
        self.buttons = sample.buttons;
        self.sampled_buttons = true;
        self.clicks.clear();
        if let Ok(mut live) = self.live_clicks.lock() {
            live.clear();
        }
    }

    pub(crate) fn apply(&mut self, frame: FrameData, at: Duration) -> FrameData {
        // DXGI reports desktop changes, not pointer movement. Keep every clean
        // incoming frame (an Arc clone, not a pixel copy) so a timeout can move
        // or animate the software cursor over the latest static desktop. This
        // must happen before either early return below.
        let software_cursor = self.captures_cursor && !self.native_cursor;
        #[cfg(target_os = "windows")]
        let keep_cursor_base = software_cursor;
        #[cfg(not(target_os = "windows"))]
        let keep_cursor_base = false;
        // Retain the latest clean frame (Arc clone, zero pixel copy) whenever a
        // timeout may need to animate click effects or move the software cursor
        // over a static desktop/window.
        let keep_clean_base = keep_cursor_base || self.click_effects;
        if keep_clean_base {
            self.base = Some(frame.clone());
        }
        if self.target_global_rect().is_none() || (!self.click_effects && !software_cursor) {
            return frame;
        }
        #[cfg(target_os = "windows")]
        let position = self.position;
        let active_clicks = self
            .clicks
            .iter()
            .filter(|click| at.saturating_sub(click.started) < CLICK_DURATION)
            .count();
        #[cfg(target_os = "windows")]
        let cursor_changed = software_cursor && self.cursor_dirty;
        #[cfg(not(target_os = "windows"))]
        let cursor_changed = false;
        if !needs_pointer_redraw(
            active_clicks,
            self.last_click_count,
            cursor_changed,
            self.cursor_shown,
        ) {
            return frame;
        }
        if active_clicks > 0 && self.last_click_count == 0 {
            let (width, height) = frame.dimensions();
            let centers = self
                .clicks
                .iter()
                .filter(|click| at.saturating_sub(click.started) < CLICK_DURATION)
                .map(|click| {
                    self.target_global_rect().map(|(ox, oy, w, h)| {
                        click_center_rect(ox, oy, w, h, click.position, width, height)
                    })
                })
                .collect::<Vec<_>>();
            log::info!(
                "drawing {active_clicks} click effect(s) at {:.3} ms in {width}x{height}, centers={centers:?}",
                at.as_secs_f64() * 1000.0
            );
        }

        // Timeout redraws need the unmodified pixels while a click is expanding
        // or while click effects / software-cursor compositing are enabled.
        if !keep_clean_base {
            if active_clicks > 0 {
                self.base = Some(frame.clone());
            } else {
                self.base = None;
            }
        }
        self.last_click_count = active_clicks;
        let image = match frame {
            FrameData::Sdr(image) => {
                let mut image = sdr_pixels_for_composite(image);
                self.draw_clicks(&mut image, at);
                self.cursor_shown = false;
                #[cfg(target_os = "windows")]
                if software_cursor {
                    self.cursor_shown = self.draw_cursor(&mut image, position);
                }
                FrameData::Sdr(Arc::new(image))
            }
            FrameData::Hdr(image) => {
                let HdrPixels {
                    width,
                    height,
                    reference_white,
                    sdr_white,
                    mut raw,
                } = hdr_pixels_for_composite(image);
                let white_scale = sdr_white / reference_white;
                self.draw_clicks_hdr(width, white_scale, &mut raw, at);
                self.cursor_shown = false;
                #[cfg(target_os = "windows")]
                if software_cursor {
                    self.cursor_shown =
                        self.draw_cursor_hdr(width, height, white_scale, &mut raw, position);
                }
                FrameData::Hdr(Arc::new(
                    HdrImage::new(width, height, raw, reference_white).with_sdr_white(sdr_white),
                ))
            }
        };
        #[cfg(target_os = "windows")]
        {
            self.cursor_dirty = false;
        }
        self.pointer_dirty = active_clicks > 0;
        image
    }

    pub(crate) fn apply_timeout(&mut self, at: Duration) -> Option<FrameData> {
        if !self.pointer_dirty || self.target_global_rect().is_none() {
            return None;
        }
        Some(self.apply(self.base.clone()?, at))
    }

    fn draw_clicks(&self, image: &mut RgbaImage, at: Duration) {
        let Some((ox, oy, w, h)) = self.target_global_rect() else {
            return;
        };
        let scale_x = image.width() as f64 / w.max(0.001);
        let scale_y = image.height() as f64 / h.max(0.001);
        let scale = scale_x.max(scale_y).max(1.0);
        for click in &self.clicks {
            let progress = click_progress(click, at);
            let (center_x, center_y) = click_center_rect(
                ox,
                oy,
                w,
                h,
                click.position,
                image.width(),
                image.height(),
            );
            visit_click_effect(
                ClickCanvas {
                    width: image.width(),
                    height: image.height(),
                    center_x,
                    center_y,
                },
                self.click_effect,
                progress,
                scale,
                |x, y, color, opacity| blend_pixel(image.get_pixel_mut(x, y), color, opacity),
            );
        }
    }

    fn draw_clicks_hdr(&self, width: u32, white_scale: f32, raw: &mut [u8], at: Duration) {
        let Some((ox, oy, w, h)) = self.target_global_rect() else {
            return;
        };
        let height = (raw.len() / 6) as u32 / width.max(1);
        let scale_x = width as f64 / w.max(0.001);
        let scale_y = height as f64 / h.max(0.001);
        let scale = scale_x.max(scale_y).max(1.0);
        for click in &self.clicks {
            let progress = click_progress(click, at);
            let (center_x, center_y) =
                click_center_rect(ox, oy, w, h, click.position, width, height);
            visit_click_effect(
                ClickCanvas {
                    width,
                    height,
                    center_x,
                    center_y,
                },
                self.click_effect,
                progress,
                scale,
                |x, y, color, opacity| {
                    let color = color.map(|channel| srgb_to_linear(channel) * white_scale);
                    blend_hdr_pixel(width, raw, x, y, color, opacity);
                },
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn draw_cursor(&mut self, image: &mut RgbaImage, position: Option<(i32, i32)>) -> bool {
        let (Some((ox, oy, w, h)), Some(position), Some(cursor)) =
            (self.target_global_rect(), position, self.cursor.as_mut())
        else {
            return false;
        };
        if !cursor.visible || cursor.handle == 0 {
            return false;
        }
        if cursor.image.is_none()
            && let Some((image, hotspot)) = windows_cursor_image(cursor.handle)
        {
            cursor.image = Some(image);
            cursor.hotspot = hotspot;
        }
        let Some(cursor_image) = cursor.image.as_ref() else {
            return false;
        };
        let scale_x = image.width() as f64 / w.max(0.001);
        let scale_y = image.height() as f64 / h.max(0.001);
        let left = ((position.0 as f64 - ox) * scale_x - cursor.hotspot.0 * scale_x).round() as i64;
        let top = ((position.1 as f64 - oy) * scale_y - cursor.hotspot.1 * scale_y).round() as i64;
        blend_cursor(image, cursor_image, left, top)
    }

    #[cfg(target_os = "windows")]
    fn draw_cursor_hdr(
        &mut self,
        width: u32,
        height: u32,
        white_scale: f32,
        raw: &mut [u8],
        position: Option<(i32, i32)>,
    ) -> bool {
        let (Some((ox, oy, w, h)), Some(position), Some(cursor)) =
            (self.target_global_rect(), position, self.cursor.as_mut())
        else {
            return false;
        };
        if !cursor.visible || cursor.handle == 0 {
            return false;
        }
        if cursor.image.is_none()
            && let Some((image, hotspot)) = windows_cursor_image(cursor.handle)
        {
            cursor.image = Some(image);
            cursor.hotspot = hotspot;
        }
        let Some(cursor_image) = cursor.image.as_ref() else {
            return false;
        };
        let scale_x = width as f64 / w.max(0.001);
        let scale_y = height as f64 / h.max(0.001);
        let left = ((position.0 as f64 - ox) * scale_x - cursor.hotspot.0 * scale_x).round() as i64;
        let top = ((position.1 as f64 - oy) * scale_y - cursor.hotspot.1 * scale_y).round() as i64;
        blend_cursor_hdr(width, height, raw, cursor_image, left, top, white_scale)
    }

    #[cfg(target_os = "macos")]
    fn poll(&self) -> Option<PointerSample> {
        use objc2_app_kit::NSEvent;
        use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGMouseButton};
        let event = CGEvent::new(None)?;
        let position = CGEvent::location(Some(&event));
        let state = CGEventSourceStateID::CombinedSessionState;
        let quartz_buttons = (0..3)
            .filter(|button| CGEventSource::button_state(state, CGMouseButton(*button)))
            .fold(0u8, |bits, button| bits | (1 << button));
        let appkit_buttons = NSEvent::pressedMouseButtons() as u8 & 0b111;
        let buttons = quartz_buttons | appkit_buttons;
        if quartz_buttons != appkit_buttons {
            log::debug!(
                "pointer button sources differ: quartz={quartz_buttons:#05b}, appkit={appkit_buttons:#05b}"
            );
        }
        Some(PointerSample {
            position: (position.x.round() as i32, position.y.round() as i32),
            buttons,
        })
    }

    #[cfg(target_os = "windows")]
    fn poll(&self) -> Option<PointerSample> {
        use windows::Win32::{
            Foundation::POINT,
            UI::{
                Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
                WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, GetCursorInfo},
            },
        };
        // SAFETY: `CURSORINFO` and `POINT` are valid stack out-buffers and
        // `GetAsyncKeyState` is safe to call with standard virtual-key codes.
        unsafe {
            let mut info = CURSORINFO {
                cbSize: std::mem::size_of::<CURSORINFO>() as u32,
                ..Default::default()
            };
            GetCursorInfo(&mut info).ok()?;
            let mut point = POINT::default();
            windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point).ok()?;
            let buttons = [
                VK_LBUTTON.0 as i32,
                VK_RBUTTON.0 as i32,
                VK_MBUTTON.0 as i32,
            ]
            .into_iter()
            .enumerate()
            .filter(|(_, key)| GetAsyncKeyState(*key) < 0)
            .fold(0u8, |bits, (button, _)| bits | (1 << button));
            Some(PointerSample {
                position: (point.x, point.y),
                buttons,
                cursor_handle: info.hCursor.0 as isize,
                cursor_visible: info.flags.0 & CURSOR_SHOWING.0 != 0,
            })
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn poll(&self) -> Option<PointerSample> {
        None
    }
}

fn click_progress(click: &Click, at: Duration) -> f64 {
    (at.saturating_sub(click.started).as_secs_f64() / CLICK_DURATION.as_secs_f64()).clamp(0.0, 1.0)
}

