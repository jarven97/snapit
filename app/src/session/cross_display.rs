//! Cross-display virtual desktop coordinate projection and multi-monitor
//! selection helpers shared by `OverlayView` and `session::export`.

use gpui_kit::{Bounds, Pixels, Point, point, px, size};

use super::CaptureSession;
use super::selection::Selection;

impl CaptureSession {
    /// Offset `origin(from_frame_ix) - origin(to_frame_ix)` in logical desktop px.
    pub fn frame_offset(&self, from_frame_ix: usize, to_frame_ix: usize) -> Point<Pixels> {
        if from_frame_ix == to_frame_ix {
            return point(px(0.), px(0.));
        }
        let Some(from) = self.frames.get(from_frame_ix).and_then(Option::as_ref) else {
            return point(px(0.), px(0.));
        };
        let Some(to) = self.frames.get(to_frame_ix).and_then(Option::as_ref) else {
            return point(px(0.), px(0.));
        };
        point(
            from.desktop_bounds().origin.x - to.desktop_bounds().origin.x,
            from.desktop_bounds().origin.y - to.desktop_bounds().origin.y,
        )
    }

    /// Converts a window-local point on `frame_ix` into the active selection's
    /// origin-frame coordinate space.
    pub fn map_point_to_selection_frame(
        &self,
        frame_ix: usize,
        position: Point<Pixels>,
    ) -> Point<Pixels> {
        let Some(selection) = self.selection else {
            return position;
        };
        let delta = self.frame_offset(frame_ix, selection.frame_ix);
        point(position.x + delta.x, position.y + delta.y)
    }

    /// Translates `selection.bounds()` into `frame_ix`'s local coordinate space
    /// if it intersects `frame_ix` (or originates on `frame_ix`).
    pub fn selection_bounds_in_frame(
        &self,
        selection: Selection,
        frame_ix: usize,
    ) -> Option<Bounds<Pixels>> {
        let frame = self.frames.get(frame_ix)?.as_ref()?;
        let delta = self.frame_offset(selection.frame_ix, frame_ix);
        let b = selection.bounds();
        let local = Bounds::new(point(b.origin.x + delta.x, b.origin.y + delta.y), b.size);
        if selection.frame_ix == frame_ix {
            return Some(local);
        }
        let fw = frame.display_bounds().size.width;
        let fh = frame.display_bounds().size.height;
        let intersects = local.origin.x < fw
            && local.origin.y < fh
            && local.origin.x + local.size.width > px(0.)
            && local.origin.y + local.size.height > px(0.);
        intersects.then_some(local)
    }

    /// Bounds of every selection intersecting `frame_ix`, in `frame_ix`-local px.
    pub fn selection_bounds_on_frame(&self, frame_ix: usize) -> Vec<Bounds<Pixels>> {
        self.extra_selections
            .iter()
            .chain(self.selection.iter())
            .filter_map(|selection| self.selection_bounds_in_frame(*selection, frame_ix))
            .collect()
    }

    /// Union of all loaded displays translated into `frame_ix`'s local space.
    pub(super) fn desktop_bounds_in_frame(&self, frame_ix: usize) -> Bounds<Pixels> {
        let Some(base) = self.frames.get(frame_ix).and_then(Option::as_ref) else {
            return Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.)));
        };
        let base_origin = base.desktop_bounds().origin;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for frame in self.frames.iter().flatten() {
            let db = frame.desktop_bounds();
            let left = (db.origin.x - base_origin.x).as_f32();
            let top = (db.origin.y - base_origin.y).as_f32();
            min_x = min_x.min(left);
            min_y = min_y.min(top);
            max_x = max_x.max(left + db.size.width.as_f32());
            max_y = max_y.max(top + db.size.height.as_f32());
        }
        Bounds::new(
            point(px(min_x), px(min_y)),
            size(px((max_x - min_x).max(0.0)), px((max_y - min_y).max(0.0))),
        )
    }

    /// Whether the active single selection spans 2+ displays.
    pub fn is_cross_display_selection(&self) -> bool {
        let Some(selection) = self.selection else {
            return false;
        };
        if !self.extra_selections.is_empty() {
            return false;
        }
        let count = self
            .frames
            .iter()
            .enumerate()
            .filter(|(ix, slot)| {
                slot.as_ref().is_some_and(|frame| {
                    self.selection_bounds_in_frame(selection, *ix)
                        .is_some_and(|local| {
                            let db = frame.display_bounds();
                            local.origin.x < db.size.width
                                && local.origin.y < db.size.height
                                && local.origin.x + local.size.width > px(0.)
                                && local.origin.y + local.size.height > px(0.)
                        })
                })
            })
            .count();
        count > 1
    }

    /// Which single monitor should display the floating toolbar for the active selection.
    pub fn toolbar_frame_ix(&self) -> Option<usize> {
        let selection = self.selection?;
        let base = self.frames.get(selection.frame_ix)?.as_ref()?;
        let b = selection.bounds();
        let right_x = base.desktop_bounds().origin.x + b.origin.x + b.size.width - px(1.);
        let bottom_y = base.desktop_bounds().origin.y + b.origin.y + b.size.height - px(1.);
        let probe = point(right_x, bottom_y);
        self.frames
            .iter()
            .enumerate()
            .find_map(|(ix, slot)| {
                let db = slot.as_ref()?.desktop_bounds();
                db.contains(&probe).then_some(ix)
            })
            .or(Some(selection.frame_ix))
    }
}
