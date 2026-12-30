//! Window and accessibility element hover snapping and wheel-level cycling.

use std::time::{Duration, Instant};

use gpui_kit::{Bounds, Context, Pixels, Point, Size, point, px, size};
use snapit_capture::{ElementRole, Region, WindowInfo};

use super::{CaptureIntent, CaptureSession, ELEMENT_QUERY_INTERVAL, MIN_ELEMENT_SIZE};

/// One accessibility hit converted to logical px, with its role.
#[derive(Clone, Copy, Debug)]
pub(super) struct HoverElement {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) role: ElementRole,
}

/// Elements thinner than this on either side are skipped below; glyphs, icons
/// and separators would otherwise swallow the pointer.
pub(super) fn is_snappable(bounds: &Bounds<Pixels>) -> bool {
    bounds.size.width.as_f32() >= MIN_ELEMENT_SIZE
        && bounds.size.height.as_f32() >= MIN_ELEMENT_SIZE
}

/// Start the preview on the first real control in the chain instead of a text
/// run or container; the caller can still scroll through every level.
pub(super) fn preferred_level<'a>(mut elements: impl Iterator<Item = &'a HoverElement>) -> usize {
    elements
        .position(|element| element.role == ElementRole::Control)
        .unwrap_or(0)
}

/// The level that keeps showing the rectangle the user scrolled to, if the
/// rebuilt chain still contains it; otherwise the preferred (smallest control)
/// level.
pub(super) fn preserved_level(
    levels: &[Bounds<Pixels>],
    previous: Option<Bounds<Pixels>>,
    preferred: usize,
) -> usize {
    let last = levels.len().saturating_sub(1);
    previous
        .and_then(|bounds| levels.iter().position(|level| bounds_close(level, &bounds)))
        .unwrap_or(preferred)
        .min(last)
}

/// Accessibility frames can drift by a fraction of a pixel between queries for
/// the same element.
pub(super) fn bounds_close(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    let close = |a: f32, b: f32| (a - b).abs() <= 1.0;
    close(a.origin.x.as_f32(), b.origin.x.as_f32())
        && close(a.origin.y.as_f32(), b.origin.y.as_f32())
        && close(a.size.width.as_f32(), b.size.width.as_f32())
        && close(a.size.height.as_f32(), b.size.height.as_f32())
}

pub(super) const HOVER_WHEEL_INTERVAL: Duration = Duration::from_millis(120);

pub(super) fn wheel_step_allowed(
    previous: Option<f32>,
    delta: f32,
    last_step: Option<Instant>,
    now: Instant,
) -> bool {
    let reversed = previous.is_some_and(|previous| previous.signum() != delta.signum());
    reversed
        || last_step.is_none_or(|last_step| now.duration_since(last_step) >= HOVER_WHEEL_INTERVAL)
}

/// Wheel dial: the first tick widens; a reversal toggles the direction and
/// same-direction ticks keep it. Returns the new "outward" state. Tracking the
/// direction as state (rather than re-deriving it from two adjacent deltas) is
/// what lets a continuous scroll keep narrowing after the first reversal.
pub(super) fn wheel_dial(last: Option<f32>, outward: bool, delta: f32) -> bool {
    match last {
        None => true,
        Some(previous) if previous.signum() != delta.signum() => !outward,
        Some(_) => outward,
    }
}

/// Index of the frontmost window containing `position`, in monitor units.
pub(super) fn window_index_at(
    windows: &[WindowInfo],
    units_per_px: f32,
    position: Point<Pixels>,
) -> Option<usize> {
    if units_per_px <= 0.0 {
        return None;
    }
    let ux = position.x.as_f32() * units_per_px;
    let uy = position.y.as_f32() * units_per_px;
    windows.iter().position(|window| {
        let region = window.region;
        ux >= region.x
            && ux < region.x + region.width
            && uy >= region.y
            && uy < region.y + region.height
    })
}

/// Snap region for the window at `index`, with `display` in monitor units. A
/// fullscreen app can split one visual window into several platform windows:
/// Chrome puts the tab strip, toolbar and page content in separate windows, so
/// hitting only the content would never reach the whole browser. When the
/// touching windows of one process cover the display, their union is the
/// window the user sees. Ordinary windows of the same app never reach that
/// coverage, so overlapping or tiled windows stay separate.
pub(super) fn snap_window_region(windows: &[WindowInfo], display: Size<Pixels>, index: usize) -> Region {
    let base = windows[index];
    let mut union = base.region;
    loop {
        let mut grown = false;
        for other in windows {
            let region = other.region;
            if other.pid != base.pid
                || !same_span(base.region, region)
                || region_within(union, region)
                || !regions_touch(union, region)
            {
                continue;
            }
            union = union_region(union, region);
            grown = true;
        }
        if !grown {
            break;
        }
    }
    let full_width = union.x <= 1.0 && union.width >= display.width.as_f32() - 2.0;
    let tall = union.height >= display.height.as_f32() * 0.9;
    if full_width && tall && union != base.region {
        union
    } else {
        base.region
    }
}

/// Split parts of one visual window share the display width (Chrome's
/// fullscreen tab strip, toolbar and content all span it). Windows the user
/// placed side by side start at different x positions, so they are never
/// merged.
fn same_span(a: Region, b: Region) -> bool {
    (a.x - b.x).abs() <= 1.0 && (a.width - b.width).abs() <= 1.0
}

fn regions_touch(a: Region, b: Region) -> bool {
    a.x <= b.x + b.width + 1.0
        && b.x <= a.x + a.width + 1.0
        && a.y <= b.y + b.height + 1.0
        && b.y <= a.y + a.height + 1.0
}

fn region_within(outer: Region, inner: Region) -> bool {
    inner.x >= outer.x - 0.5
        && inner.y >= outer.y - 0.5
        && inner.x + inner.width <= outer.x + outer.width + 0.5
        && inner.y + inner.height <= outer.y + outer.height + 0.5
}

fn union_region(a: Region, b: Region) -> Region {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Region::new(x, y, right - x, bottom - y)
}

/// Convert a global monitor-unit rectangle to viewport-local logical px,
/// clamping it to the visible area.
pub(super) fn region_bounds(
    region: Region,
    origin_x: f32,
    origin_y: f32,
    units_per_px: f32,
    viewport: Size<Pixels>,
) -> Option<Bounds<Pixels>> {
    if units_per_px <= 0.0 {
        return None;
    }
    let x = ((region.x - origin_x) / units_per_px).max(0.0);
    let y = ((region.y - origin_y) / units_per_px).max(0.0);
    let right = ((region.x + region.width - origin_x) / units_per_px).min(viewport.width.as_f32());
    let bottom =
        ((region.y + region.height - origin_y) / units_per_px).min(viewport.height.as_f32());
    (right - x >= 1.0 && bottom - y >= 1.0)
        .then(|| Bounds::new(point(px(x), px(y)), size(px(right - x), px(bottom - y))))
}

/// Hovered element chain: smallest element first, then the whole window, then
/// the whole display. The display is the last wheel step, so scrolling past a
/// window reaches full screen without having to remember a separate key.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Hover {
    pub(super) frame_ix: usize,
    pub(super) window_id: u64,
    /// Bounds of the single OS window behind this hover when the window maps
    /// to one recordable native handle (i.e., not a merged fullscreen split).
    pub(super) single_window_bounds: Option<Bounds<Pixels>>,
    pub(super) levels: Vec<Bounds<Pixels>>,
    pub(super) level: usize,
}

impl Hover {
    pub(super) fn bounds(&self) -> Bounds<Pixels> {
        self.levels[self.level.min(self.levels.len().saturating_sub(1))]
    }
}

pub(super) struct ElementCache {
    frame_ix: usize,
    window_id: u64,
    window: Bounds<Pixels>,
    queried_at: Instant,
    elements: Vec<HoverElement>,
}

/// An accessibility lookup running off the UI thread. Its chain replaces the
/// provisional window highlight when it lands, unless the pointer moved on.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq)]
pub(super) struct PendingHover {
    generation: u64,
    frame_ix: usize,
    window_id: u64,
    window: Bounds<Pixels>,
    single_window_bounds: Option<Bounds<Pixels>>,
}

/// A detached accessibility lookup: everything it needs is owned plain data.
pub(super) struct ElementQuery {
    pub(super) window: WindowInfo,
    /// Monitor origin in global units.
    pub(super) offset: (f32, f32),
    /// Monitor units per logical overlay pixel.
    pub(super) factor: f32,
    /// Display size in monitor units.
    pub(super) display: (f32, f32),
    /// Global point to hit-test.
    pub(super) position: (f32, f32),
}

impl ElementQuery {
    fn run(self) -> Vec<HoverElement> {
        let (offset_x, offset_y) = self.offset;
        let display = size(px(self.display.0), px(self.display.1));
        snapit_capture::elements_at(self.window, self.position.0, self.position.1)
            .into_iter()
            .filter_map(|hit| {
                let bounds = region_bounds(hit.region, offset_x, offset_y, self.factor, display)?;
                Some(HoverElement {
                    bounds,
                    role: hit.role,
                })
            })
            .collect()
    }
}

/// Turn an accessibility chain into hover levels (smallest first, window
/// last) and the level to show without scrolling. `apply_hover` appends the
/// whole display as the outermost wheel level. Borrowed: the cached chain is
/// reused across pointer moves, so it must not be consumed.
fn element_levels(
    elements: &[HoverElement],
    window_bounds: Bounds<Pixels>,
) -> (Vec<Bounds<Pixels>>, usize) {
    let snappable = || {
        elements
            .iter()
            .filter(|element| is_snappable(&element.bounds))
    };
    let preferred = preferred_level(snappable());
    let mut levels: Vec<Bounds<Pixels>> = snappable().map(|element| element.bounds).collect();
    if levels.last() != Some(&window_bounds) {
        levels.push(window_bounds);
    }
    (levels, preferred)
}

/// Append the whole display as the outermost wheel level. A window that
/// already spans the display is not duplicated, so the dial never stalls on
/// two identical rectangles.
pub(super) fn with_fullscreen_level(
    mut levels: Vec<Bounds<Pixels>>,
    display: Size<Pixels>,
) -> Vec<Bounds<Pixels>> {
    let full = Bounds::new(point(px(0.), px(0.)), display);
    if levels.last() != Some(&full) {
        levels.push(full);
    }
    levels
}

impl CaptureSession {
    /// Highlight the element or window under the cursor until a region is
    /// committed. A finished selection owns the pointer: no other target is
    /// previewed, inside or outside it, so resizing and annotation stay calm.
    /// Shift collecting re-enables the preview outside existing regions so
    /// the next one can be added. The window lights up right away;
    /// accessibility chains are cached, throttled and queried off-thread so a
    /// sweep across windows never stalls the UI.
    pub fn set_hover(&mut self, frame_ix: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let over_region = self.selection_at(frame_ix, position).is_some();
        if !self.auto_snap(false) || over_region || self.selection.is_some_and(|s| s.is_dragging())
        {
            self.clear_hover(cx);
            return;
        }
        let target = self
            .frames
            .get(frame_ix)
            .and_then(Option::as_ref)
            .and_then(|frame| {
                let (window, window_bounds) = frame.window_at(position)?;
                let single_window_bounds = frame
                    .single_window_at(position)
                    .map(|(_, bounds)| bounds);
                let query = frame.element_query(window, position);
                Some((window, window_bounds, single_window_bounds, query))
            });
        let Some((window, window_bounds, single_window_bounds, query)) = target else {
            // Over empty desktop there is no window to snap to. Keep a full
            // display preview the wheel already selected instead of dropping
            // it on the first pointer move.
            if !self.hover_is_full_frame(frame_ix) {
                self.clear_hover(cx);
            }
            return;
        };
        let mut provisional = false;
        // Direct recording snaps to whole windows so a single click starts
        // single-window capture rather than targeting an inner UI control.
        let element_snap = self.element_snap && !matches!(self.intent, CaptureIntent::Record(_));
        if element_snap {
            match self.hover_levels(
                frame_ix,
                window,
                window_bounds,
                single_window_bounds,
                query,
                position,
                cx,
            ) {
                Some((levels, preferred)) => {
                    let preserve = !self.hover_provisional;
                    self.apply_hover(
                        frame_ix,
                        window.id,
                        single_window_bounds,
                        levels,
                        preferred,
                        preserve,
                        cx,
                    );
                    self.hover_provisional = false;
                    return;
                }
                None => provisional = true,
            }
        }
        self.apply_hover(
            frame_ix,
            window.id,
            single_window_bounds,
            vec![window_bounds],
            0,
            !provisional,
            cx,
        );
        self.hover_provisional = provisional;
    }

    /// Hover levels for the current pointer, reusing the cached accessibility
    /// chain while the cursor stays inside its smallest element (or the
    /// throttle window has not passed). Returns `None` only when a lookup was
    /// started off-thread and no chain has been cached yet.
    ///
    /// The cache is read, never cloned: this runs on every idle pointer move.
    #[allow(clippy::too_many_arguments)]
    fn hover_levels(
        &mut self,
        frame_ix: usize,
        window: WindowInfo,
        window_bounds: Bounds<Pixels>,
        single_window_bounds: Option<Bounds<Pixels>>,
        query: Option<ElementQuery>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<(Vec<Bounds<Pixels>>, usize)> {
        let now = Instant::now();
        let cached = self
            .element_cache
            .as_ref()
            .filter(|cache| {
                cache.frame_ix == frame_ix
                    && cache.window_id == window.id
                    && cache.window == window_bounds
            })
            .map(|cache| {
                let fresh = cache
                    .elements
                    .first()
                    .is_some_and(|smallest| smallest.bounds.contains(&position))
                    || now.duration_since(cache.queried_at) < ELEMENT_QUERY_INTERVAL;
                (fresh, element_levels(&cache.elements, window_bounds))
            });
        if let Some((true, levels)) = cached {
            return Some(levels);
        }
        if let Some(elements) = self.start_element_query(
            frame_ix,
            window.id,
            window_bounds,
            single_window_bounds,
            query,
            cx,
        ) {
            return Some(element_levels(&elements, window_bounds));
        }
        // The lookup runs off-thread: keep the stale chain on screen meanwhile.
        cached.map(|(_, levels)| levels)
    }

    /// Whether the wheel has dialled all the way out to the whole display.
    fn hover_is_full_frame(&self, frame_ix: usize) -> bool {
        let Some(hover) = self.hover.as_ref() else {
            return false;
        };
        if hover.frame_ix != frame_ix || hover.level + 1 != hover.levels.len() {
            return false;
        }
        self.frames
            .get(frame_ix)
            .and_then(Option::as_ref)
            .is_some_and(|frame| {
                hover.bounds() == Bounds::new(point(px(0.), px(0.)), frame.display_bounds().size)
            })
    }

    pub(super) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            self.pending_hover = None;
        }
        self.hover_provisional = false;
        if self.hover.take().is_some() {
            self.element_cache = None;
            cx.notify();
        }
        self.hover_scroll = None;
        self.hover_wheel_at = None;
        self.hover_outward = true;
    }

    /// Start an accessibility lookup. On macOS the AX round-trip is slow and
    /// runs on the background executor, so only the latest lookup for a window
    /// is kept and older results are discarded; elsewhere the lookup is cheap
    /// and its chain is returned to apply right away.
    #[allow(clippy::too_many_arguments)]
    fn start_element_query(
        &mut self,
        frame_ix: usize,
        window_id: u64,
        window_bounds: Bounds<Pixels>,
        single_window_bounds: Option<Bounds<Pixels>>,
        query: Option<ElementQuery>,
        cx: &mut Context<Self>,
    ) -> Option<Vec<HoverElement>> {
        let query = query?;
        #[cfg(target_os = "macos")]
        {
            if self.pending_hover.is_some_and(|pending| {
                pending.frame_ix == frame_ix && pending.window_id == window_id
            }) {
                return None;
            }
            self.hover_generation += 1;
            let pending = PendingHover {
                generation: self.hover_generation,
                frame_ix,
                window_id,
                window: window_bounds,
                single_window_bounds,
            };
            self.pending_hover = Some(pending);
            cx.spawn(async move |session, cx| {
                let elements = cx
                    .background_executor()
                    .spawn(async move { query.run() })
                    .await;
                session
                    .update(cx, |session, cx| {
                        session.finish_element_query(pending, elements, cx)
                    })
                    .ok();
            })
            .detach();
            None
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (cx, single_window_bounds);
            let elements = query.run();
            self.element_cache = Some(ElementCache {
                frame_ix,
                window_id,
                window: window_bounds,
                queried_at: Instant::now(),
                elements: elements.clone(),
            });
            Some(elements)
        }
    }

    /// Only macOS queries elements off the main thread; everywhere else the
    /// result is already in hand when this would be called.
    #[cfg(target_os = "macos")]
    fn finish_element_query(
        &mut self,
        pending: PendingHover,
        elements: Vec<HoverElement>,
        cx: &mut Context<Self>,
    ) {
        if self.pending_hover != Some(pending) {
            return;
        }
        self.pending_hover = None;
        self.hover_provisional = false;
        // A selection may have been committed while the lookup was running.
        if !self.auto_snap(false) {
            self.clear_hover(cx);
            return;
        }
        let still_here = self.hover.as_ref().is_some_and(|hover| {
            hover.frame_ix == pending.frame_ix && hover.window_id == pending.window_id
        });
        if !self.element_snap || !still_here {
            return;
        }
        self.element_cache = Some(ElementCache {
            frame_ix: pending.frame_ix,
            window_id: pending.window_id,
            window: pending.window,
            queried_at: Instant::now(),
            elements: elements.clone(),
        });
        let (levels, preferred) = element_levels(&elements, pending.window);
        self.apply_hover(
            pending.frame_ix,
            pending.window_id,
            pending.single_window_bounds,
            levels,
            preferred,
            false,
            cx,
        );
    }

    /// Show a hover chain, keeping the level the wheel scrolled to when the
    /// chain still contains that rectangle. `preserve` is off when the previous
    /// highlight was only a provisional window waiting for accessibility.
    #[allow(clippy::too_many_arguments)]
    fn apply_hover(
        &mut self,
        frame_ix: usize,
        window_id: u64,
        single_window_bounds: Option<Bounds<Pixels>>,
        levels: Vec<Bounds<Pixels>>,
        preferred: usize,
        preserve: bool,
        cx: &mut Context<Self>,
    ) {
        // Every chain ends at the whole display, including the provisional
        // window-only one shown while accessibility is still being queried.
        let levels = match self.frames.get(frame_ix).and_then(Option::as_ref) {
            Some(frame) => with_fullscreen_level(levels, frame.display_bounds().size),
            None => levels,
        };
        let same_chain = self.hover.as_ref().is_some_and(|hover| {
            hover.frame_ix == frame_ix && hover.window_id == window_id && hover.levels == levels
        });
        // A new window starts a fresh dial, so the next scroll widens the
        // preview whichever way it turns.
        if !self
            .hover
            .as_ref()
            .is_some_and(|hover| hover.window_id == window_id)
        {
            self.hover_scroll = None;
            self.hover_wheel_at = None;
            self.hover_outward = true;
        }
        let level = if same_chain {
            self.hover
                .as_ref()
                .map_or(0, |hover| hover.level.min(levels.len() - 1))
        } else {
            // The accessibility chain is live, so a slightly moved pointer can
            // return a different chain in the same window. Keep the level the
            // user scrolled to by matching the highlighted rectangle instead
            // of dropping back to the smallest element.
            let previous = preserve.then(|| {
                self.hover
                    .as_ref()
                    .filter(|hover| hover.frame_ix == frame_ix && hover.window_id == window_id)
                    .map(Hover::bounds)
            });
            preserved_level(&levels, previous.flatten(), preferred)
        };
        let next = Hover {
            frame_ix,
            window_id,
            single_window_bounds,
            levels,
            level,
        };
        if self.hover.as_ref() != Some(&next) {
            self.hover = Some(next);
            cx.notify();
        }
    }

    /// Step the hover preview with the wheel. The wheel acts like a dial: the
    /// first scroll in either direction widens the preview to its parent, and
    /// reversing it narrows back toward the smaller element. Same-direction
    /// level changes are paced so trackpad momentum cannot skip the chain;
    /// reversals stay immediate. Returns true when the hover handled the scroll.
    pub fn cycle_hover(&mut self, frame_ix: usize, delta: f32, cx: &mut Context<Self>) -> bool {
        if !self
            .hover
            .as_ref()
            .is_some_and(|hover| hover.frame_ix == frame_ix)
        {
            return false;
        }
        let now = Instant::now();
        if !wheel_step_allowed(self.hover_scroll, delta, self.hover_wheel_at, now) {
            return true;
        }
        self.hover_outward = wheel_dial(self.hover_scroll, self.hover_outward, delta);
        self.hover_scroll = Some(delta);
        self.hover_wheel_at = Some(now);
        let Some(hover) = self.hover.as_mut() else {
            return false;
        };
        let last = hover.levels.len().saturating_sub(1);
        let next = if self.hover_outward {
            (hover.level + 1).min(last)
        } else {
            hover.level.saturating_sub(1)
        };
        if next != hover.level {
            hover.level = next;
            cx.notify();
        }
        true
    }

    pub fn hover_bounds(&self, frame_ix: usize) -> Option<Bounds<Pixels>> {
        self.hover
            .as_ref()
            .filter(|hover| hover.frame_ix == frame_ix)
            .map(Hover::bounds)
    }

    /// True when the active hover preview on `frame_ix` targets a single
    /// recordable OS window (neither a sub-element nor a full-display level).
    pub fn hover_is_single_window(&self, frame_ix: usize) -> bool {
        let Some(hover) = self.hover.as_ref().filter(|h| h.frame_ix == frame_ix) else {
            return false;
        };
        hover
            .single_window_bounds
            .is_some_and(|wb| bounds_close(&hover.bounds(), &wb))
    }

}
