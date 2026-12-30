//! Selection rectangles, resize handles, and Shift multi-selection management.

use gpui_kit::{Bounds, Context, Pixels, Point, Size, point, px, size};
use snapit_capture::WindowInfo;

use super::export::{Composed, compose_at_positions};
use super::frame::SessionFrame;
use super::hover::{Hover, bounds_close};
use super::{CaptureIntent, CaptureSession, MIN_SELECTION};

/// Edges and corners of a committed selection that can be dragged to resize.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeHandle {
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
}

impl ResizeHandle {
    /// Grabbable band around the border, logical px.
    const HIT_BAND: f32 = 8.0;

    /// The handle under a window-local position, if any. Corners win over edges.
    pub fn at(bounds: Bounds<Pixels>, position: Point<Pixels>) -> Option<Self> {
        let left = bounds.origin.x.as_f32();
        let top = bounds.origin.y.as_f32();
        let right = left + bounds.size.width.as_f32();
        let bottom = top + bounds.size.height.as_f32();
        let x = position.x.as_f32();
        let y = position.y.as_f32();
        if x < left - Self::HIT_BAND
            || x > right + Self::HIT_BAND
            || y < top - Self::HIT_BAND
            || y > bottom + Self::HIT_BAND
        {
            return None;
        }
        let near_left = (x - left).abs() <= Self::HIT_BAND;
        let near_right = (x - right).abs() <= Self::HIT_BAND;
        let near_top = (y - top).abs() <= Self::HIT_BAND;
        let near_bottom = (y - bottom).abs() <= Self::HIT_BAND;
        match (near_left, near_right, near_top, near_bottom) {
            (true, _, true, _) => Some(Self::NorthWest),
            (_, true, true, _) => Some(Self::NorthEast),
            (true, _, _, true) => Some(Self::SouthWest),
            (_, true, _, true) => Some(Self::SouthEast),
            (_, _, true, _) => Some(Self::North),
            (_, _, _, true) => Some(Self::South),
            (true, _, _, _) => Some(Self::West),
            (_, true, _, _) => Some(Self::East),
            _ => None,
        }
    }

    fn moves_left(self) -> bool {
        matches!(self, Self::NorthWest | Self::West | Self::SouthWest)
    }

    fn moves_right(self) -> bool {
        matches!(self, Self::NorthEast | Self::East | Self::SouthEast)
    }

    fn moves_top(self) -> bool {
        matches!(self, Self::NorthWest | Self::North | Self::NorthEast)
    }

    fn moves_bottom(self) -> bool {
        matches!(self, Self::SouthWest | Self::South | Self::SouthEast)
    }
}

/// Apply a handle drag to the selection, keeping it inside `limit` and no
/// smaller than `MIN_SELECTION`.
pub(super) fn resized_bounds_in(
    bounds: Bounds<Pixels>,
    handle: ResizeHandle,
    position: Point<Pixels>,
    limit: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let min = px(MIN_SELECTION);
    let mut left = bounds.origin.x;
    let mut top = bounds.origin.y;
    let mut right = bounds.origin.x + bounds.size.width;
    let mut bottom = bounds.origin.y + bounds.size.height;
    let min_x = limit.origin.x;
    let min_y = limit.origin.y;
    let max_x = limit.origin.x + limit.size.width;
    let max_y = limit.origin.y + limit.size.height;
    let x = position.x.max(min_x).min(max_x);
    let y = position.y.max(min_y).min(max_y);
    if handle.moves_left() {
        left = x.min(right - min);
    }
    if handle.moves_right() {
        right = x.max(left + min);
    }
    if handle.moves_top() {
        top = y.min(bottom - min);
    }
    if handle.moves_bottom() {
        bottom = y.max(top + min);
    }
    Bounds::new(point(left, top), size(right - left, bottom - top))
}

/// Apply a handle drag to the selection, keeping it inside `(0, 0)..limit`.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn resized_bounds(
    bounds: Bounds<Pixels>,
    handle: ResizeHandle,
    position: Point<Pixels>,
    limit: Size<Pixels>,
) -> Bounds<Pixels> {
    resized_bounds_in(bounds, handle, position, Bounds::new(point(px(0.), px(0.)), limit))
}

#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub(super) frame_ix: usize,
    pub(super) anchor: Point<Pixels>,
    pub(super) head: Point<Pixels>,
    pub(super) dragging: bool,
    /// Element, window, or full-display bounds committed by a click when the
    /// press did not become a meaningful drag.
    pub(super) click_bounds: Option<Bounds<Pixels>>,
    /// Single OS window targeted if this press resolves as a click on that window.
    pub(super) click_window: Option<WindowInfo>,
    /// Committed single OS window, preserved only when clicked directly without
    /// dragging or resizing.
    pub(super) window: Option<WindowInfo>,
    /// Edge or corner currently being dragged to resize the selection.
    pub(super) resize: Option<ResizeHandle>,
}

pub(super) fn selection_click_bounds(
    hover: Option<Bounds<Pixels>>,
    window: Option<Bounds<Pixels>>,
    display: Bounds<Pixels>,
) -> Bounds<Pixels> {
    hover.or(window).unwrap_or(display)
}

pub(super) fn selection_click_window(
    click_bounds: Bounds<Pixels>,
    single_window: Option<(WindowInfo, Bounds<Pixels>)>,
) -> Option<WindowInfo> {
    let (window, window_bounds) = single_window?;
    (window.id != 0 && bounds_close(&click_bounds, &window_bounds)).then_some(window)
}

impl Selection {
    pub fn frame_ix(&self) -> usize {
        self.frame_ix
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn is_resizing(&self) -> bool {
        self.resize.is_some()
    }

    /// Window-local bounds in logical px.
    pub fn bounds(&self) -> Bounds<Pixels> {
        let origin = point(
            self.anchor.x.min(self.head.x),
            self.anchor.y.min(self.head.y),
        );
        let size = Size::new(
            (self.anchor.x - self.head.x).abs(),
            (self.anchor.y - self.head.y).abs(),
        );
        Bounds::new(origin, size)
    }

    pub(super) fn is_meaningful(&self) -> bool {
        let size = self.bounds().size;
        size.width.as_f32() >= MIN_SELECTION && size.height.as_f32() >= MIN_SELECTION
    }
}

impl CaptureSession {
    pub fn selection(&self) -> Option<Selection> {
        self.selection
    }

    /// The finished (non-dragging) selection, if any.
    pub fn committed_selection(&self) -> Option<Selection> {
        self.selection.filter(|selection| !selection.dragging)
    }

    /// Single recordable OS window committed by clicking a window directly
    /// without dragging, resizing, or Shift multi-selection.
    pub fn selected_window(&self) -> Option<WindowInfo> {
        if self.composed.is_some() || !self.extra_selections.is_empty() {
            return None;
        }
        self.committed_selection()?.window
    }

    /// Whether several committed regions are selected (Shift-drag). Actions
    /// then combine them into one image.
    pub fn multi_selection(&self) -> bool {
        !self.extra_selections.is_empty() && self.committed_selection().is_some()
    }

    pub fn selection_count(&self) -> usize {
        self.extra_selections.len() + usize::from(self.committed_selection().is_some())
    }

    /// Auto window/element snap only helps find a region. Once a selection is
    /// committed, previewing or click-snapping another window would fight the
    /// resize handles, annotations and toolbar. Shift collecting is the one
    /// exception: more regions are being added on purpose.
    pub(super) fn auto_snap(&self, adding: bool) -> bool {
        (self.window_snap || matches!(self.intent, CaptureIntent::Record(_)))
            && (adding || self.collecting || self.selection_count() == 0)
    }

    /// Whether the collected regions were combined into one selection. The
    /// combined selection behaves like a normal one: annotations, copy, save
    /// and pin, but no resizing or GIF recording.
    pub fn is_composed(&self) -> bool {
        self.composed.is_some()
    }

    /// Committed regions in the order they were added; the active one is last.
    pub fn committed_selections(&self) -> Vec<Selection> {
        let mut all = self.extra_selections.clone();
        if let Some(active) = self.committed_selection() {
            all.push(active);
        }
        all
    }

    /// The committed region under `position`. Hover and every painted frame ask
    /// for this, so it walks the collection instead of building one.
    pub fn selection_at(&self, frame_ix: usize, position: Point<Pixels>) -> Option<Selection> {
        let active = self.committed_selection();
        self.extra_selections
            .iter()
            .chain(active.iter())
            .find(|selection| {
                selection.frame_ix == frame_ix && selection.bounds().contains(&position)
            })
            .copied()
    }

    /// Shift multi-select mode: clicking toggles regions instead of replacing
    /// them, and releasing Shift finishes the collection. Annotation work
    /// owns Shift for its own modifiers, so it never enters this mode.
    pub fn collecting(&self) -> bool {
        self.collecting
    }

    /// Shift collection opens whenever the region is still empty. Once the
    /// selection has been drawn on (or an annotation is picked) it is locked,
    /// so Shift neither opens a collection nor appends another region: the
    /// annotations belong to that one region.
    pub fn set_collecting(&mut self, collecting: bool, cx: &mut Context<Self>) {
        if collecting
            && (self.intent != CaptureIntent::Choose
                || self.annotations.is_typing()
                || self.annotations.can_undo()
                || self.annotations.selected().is_some())
        {
            return;
        }
        if self.collecting == collecting {
            return;
        }
        self.collecting = collecting;
        if collecting {
            // Re-open the combined selection's regions so Shift-click can add
            // or remove them again.
            if let Some(composed) = self.composed.take() {
                self.annotations.clear();
                let mut regions = composed.regions;
                self.selection = regions.pop();
                self.extra_selections = regions;
            }
        } else {
            self.clear_hover(cx);
            if self.selection.is_some_and(|selection| selection.dragging) {
                self.end_selection(cx);
            }
            self.compose();
        }
        cx.notify();
    }

    /// Combine the collected regions into one selection in `base_frame_ix`'s
    /// virtual-desktop coordinate space so cross-display Shift multi-selections
    /// can be annotated and exported just like single-display selections.
    fn compose(&mut self) {
        let regions = self.committed_selections();
        let Some(base_frame_ix) = regions.first().map(|region| region.frame_ix) else {
            return;
        };
        if regions.len() < 2 {
            return;
        }
        let target_scale = regions
            .iter()
            .filter_map(|selection| self.frames.get(selection.frame_ix).and_then(Option::as_ref))
            .map(SessionFrame::physical_scale)
            .fold(0.0_f32, f32::max);
        let target_scale = if target_scale > 0.0 { target_scale } else { 1.0 };

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut crops = Vec::with_capacity(regions.len());
        for region in &regions {
            let b = region.bounds();
            let delta = self.frame_offset(region.frame_ix, base_frame_ix);
            let mapped = Bounds::new(point(b.origin.x + delta.x, b.origin.y + delta.y), b.size);
            min_x = min_x.min(mapped.origin.x.as_f32());
            min_y = min_y.min(mapped.origin.y.as_f32());

            let Some(frame) = self.frames.get(region.frame_ix).and_then(Option::as_ref) else {
                return;
            };
            let mut image = if let Some((img, _, _)) = self.crop_cross_display(*region) {
                img
            } else {
                let Some(img) = frame.frame.shot.crop(frame.to_region(b)) else {
                    return;
                };
                img
            };
            let dst_w = (b.size.width.as_f32() * target_scale).round().max(1.0) as u32;
            let dst_h = (b.size.height.as_f32() * target_scale).round().max(1.0) as u32;
            if image.width() != dst_w || image.height() != dst_h {
                image = image::imageops::resize(
                    &image,
                    dst_w,
                    dst_h,
                    image::imageops::FilterType::Lanczos3,
                );
            }
            crops.push((mapped, image));
        }
        let origin = point(px(min_x), px(min_y));
        let (image, composed) = compose_at_positions(crops, target_scale);
        let bounds = Bounds::new(origin, composed.size);
        self.selection = Some(Selection {
            frame_ix: base_frame_ix,
            anchor: bounds.origin,
            head: point(
                bounds.origin.x + bounds.size.width,
                bounds.origin.y + bounds.size.height,
            ),
            dragging: false,
            click_bounds: None,
            click_window: None,
            window: None,
            resize: None,
        });
        self.extra_selections.clear();
        self.annotations.clear();
        self.composed = Some(Composed {
            regions,
            image,
            bounds,
            scale: target_scale,
        });
    }

    /// Remove the committed region under `position`. Shift-clicking a region
    /// while collecting toggles it out of the collection.
    pub fn remove_selection_at(
        &mut self,
        frame_ix: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.committed_selection().is_some_and(|selection| {
            selection.frame_ix == frame_ix && selection.bounds().contains(&position)
        }) {
            // Annotations belong to the active region.
            self.annotations.clear();
            self.selection = self.extra_selections.pop();
        } else if let Some(ix) = self.extra_selections.iter().position(|selection| {
            selection.frame_ix == frame_ix && selection.bounds().contains(&position)
        }) {
            self.extra_selections.remove(ix);
        } else {
            return false;
        }
        self.clear_hover(cx);
        cx.notify();
        true
    }

    /// Make the region under `position` active (so it can be resized and
    /// annotated). Returns whether a committed region was hit.
    pub fn activate_selection_at(
        &mut self,
        frame_ix: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.committed_selection().is_some_and(|selection| {
            self.selection_bounds_in_frame(selection, frame_ix)
                .is_some_and(|b| b.contains(&position))
        }) {
            return true;
        }
        let Some(ix) = self.extra_selections.iter().position(|selection| {
            self.selection_bounds_in_frame(*selection, frame_ix)
                .is_some_and(|b| b.contains(&position))
        }) else {
            return false;
        };
        let clicked = self.extra_selections.remove(ix);
        // Annotations are local to the old active region.
        self.annotations.clear();
        if let Some(active) = self.selection.replace(clicked) {
            self.extra_selections.push(active);
        }
        cx.notify();
        true
    }

    /// Select the whole display. `F` during a capture; replaces any regions.
    pub fn select_full(&mut self, frame_ix: usize, cx: &mut Context<Self>) {
        let Some(frame) = self.frames.get(frame_ix).and_then(Option::as_ref) else {
            return;
        };
        let size = frame.display_bounds().size;
        self.annotations.clear();
        self.extra_selections.clear();
        self.composed = None;
        self.clear_hover(cx);
        self.selection = Some(Selection {
            frame_ix,
            anchor: point(px(0.), px(0.)),
            head: point(size.width, size.height),
            dragging: false,
            click_bounds: None,
            click_window: None,
            window: None,
            resize: None,
        });
        // Whole-display capture is still annotation territory.
        if let Some(command) = self.intent.command() {
            cx.emit(command);
        }
        cx.notify();
    }

    pub fn is_resizing(&self) -> bool {
        self.selection
            .is_some_and(|selection| selection.is_resizing())
    }

    pub fn begin_selection(
        &mut self,
        frame_ix: usize,
        position: Point<Pixels>,
        add: bool,
        cx: &mut Context<Self>,
    ) {
        // Do not snap a click to a window once a selection is finished; the
        // click only clears the selection or starts a new manual drag.
        // `add` reaches here set by the caller: Shift-clicking during a
        // collection keeps the finished regions, a plain press replaces them.
        let auto_snap = self.auto_snap(add);
        self.annotations.clear();
        self.composed = None;
        if add {
            // Shift keeps the finished regions and starts one more.
            if let Some(active) = self.committed_selection() {
                self.extra_selections.push(active);
            }
        } else {
            self.extra_selections.clear();
        }
        // A click commits the hovered element/window, or the whole display
        // when it lands on empty desktop. Meaningful drags ignore this fallback.
        let (click_bounds, click_window) = self
            .frames
            .get(frame_ix)
            .and_then(Option::as_ref)
            .map(|frame| {
                let hover = self
                    .hover
                    .as_ref()
                    .filter(|_| auto_snap)
                    .filter(|hover| {
                        hover.frame_ix == frame_ix && hover.bounds().contains(&position)
                    })
                    .map(Hover::bounds);
                let window = auto_snap
                    .then(|| frame.window_at(position).map(|(_, bounds)| bounds))
                    .flatten();
                let single_window = auto_snap
                    .then(|| frame.single_window_at(position))
                    .flatten();
                let display = Bounds::new(point(px(0.), px(0.)), frame.display_bounds().size);
                let bounds = selection_click_bounds(hover, window, display);
                let click_window = selection_click_window(bounds, single_window);
                (bounds, click_window)
            })
            .map_or((None, None), |(bounds, window)| (Some(bounds), window));
        self.hover = None;
        self.hover_scroll = None;
        self.hover_wheel_at = None;
        self.hover_outward = true;
        self.element_cache = None;
        #[cfg(target_os = "macos")]
        {
            self.pending_hover = None;
        }
        self.hover_provisional = false;
        self.selection = Some(Selection {
            frame_ix,
            anchor: position,
            head: position,
            dragging: true,
            click_bounds,
            click_window,
            window: None,
            resize: None,
        });
        cx.notify();
    }

    pub fn drag_to(&mut self, frame_ix: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(sel_frame_ix) = self.selection.filter(|s| s.dragging).map(|s| s.frame_ix) else {
            return;
        };
        let delta = self.frame_offset(frame_ix, sel_frame_ix);
        if let Some(selection) = self.selection.as_mut() {
            selection.head = point(position.x + delta.x, position.y + delta.y);
            cx.notify();
        }
    }

    pub fn end_selection(&mut self, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        if !selection.dragging {
            return;
        }
        selection.dragging = false;
        if !selection.is_meaningful() {
            match selection.click_bounds {
                Some(bounds) => {
                    selection.anchor = bounds.origin;
                    selection.head = point(
                        bounds.origin.x + bounds.size.width,
                        bounds.origin.y + bounds.size.height,
                    );
                    selection.window = selection.click_window;
                }
                None => self.selection = self.extra_selections.pop(),
            }
        } else {
            selection.window = None;
        }
        // A finished single selection owns the pointer: drop the preview and
        // any accessibility lookup still in flight, otherwise a late result
        // can light up a window over the committed region. A Shift collection
        // stays open, so the next drag adds another region and the hover
        // preview is still what tells the user where that one would land.
        if !self.collecting {
            self.clear_hover(cx);
        }
        if self.selection.is_some()
            && let Some(command) = self.intent.command()
        {
            cx.emit(command);
        }
        cx.notify();
    }

    /// Start dragging one edge or corner of the committed selection.
    pub fn begin_resize(
        &mut self,
        frame_ix: usize,
        handle: ResizeHandle,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.composed.is_some() {
            return false;
        }
        let Some(selection) = self.selection.filter(|selection| {
            !selection.dragging && self.selection_bounds_in_frame(*selection, frame_ix).is_some()
        }) else {
            return false;
        };
        // Finish a text draft so it translates with the rest of the annotations.
        self.annotations.commit();
        let bounds = selection.bounds();
        self.selection = Some(Selection {
            frame_ix: selection.frame_ix,
            anchor: bounds.origin,
            head: point(
                bounds.origin.x + bounds.size.width,
                bounds.origin.y + bounds.size.height,
            ),
            dragging: false,
            click_bounds: None,
            click_window: None,
            window: None,
            resize: Some(handle),
        });
        cx.notify();
        true
    }

    /// Move the dragged edge or corner, clamped to the virtual desktop. Annotations
    /// shift with the top-left corner so they stay on the same screen content.
    pub fn resize_to(
        &mut self,
        frame_ix: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((sel_frame_ix, handle, previous)) = self
            .selection
            .and_then(|s| s.resize.map(|h| (s.frame_ix, h, s.bounds())))
        else {
            return false;
        };
        let delta = self.frame_offset(frame_ix, sel_frame_ix);
        let mapped = point(position.x + delta.x, position.y + delta.y);
        let limit = self.desktop_bounds_in_frame(sel_frame_ix);
        let bounds = resized_bounds_in(previous, handle, mapped, limit);
        if let Some(selection) = self.selection.as_mut() {
            selection.anchor = bounds.origin;
            selection.head = point(
                bounds.origin.x + bounds.size.width,
                bounds.origin.y + bounds.size.height,
            );
        }
        self.annotations.translate(
            (bounds.origin.x - previous.origin.x).as_f32(),
            (bounds.origin.y - previous.origin.y).as_f32(),
        );
        cx.notify();
        true
    }

    pub fn end_resize(&mut self, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        if selection.resize.take().is_some() {
            cx.notify();
        }
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.annotations.clear();
        self.clear_hover(cx);
        self.extra_selections.clear();
        self.composed = None;
        if self.selection.take().is_some() {
            cx.notify();
        }
    }

}
