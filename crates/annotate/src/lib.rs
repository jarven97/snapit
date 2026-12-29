//! Annotation tools on the frozen selection: live GPUI canvas + tiny-skia bake.
//!
//! Coordinates are selection-local logical pixels. `bake` maps them onto the
//! cropped physical bitmap (`scale` = physical px per logical px). Mosaic is a
//! real block average, not a blur.

use std::{ops::Range, sync::Arc};

pub use snapit_store::{
    ArrowPath, ArrowStyle, LineStyle, MosaicStyle, PenStyle, RectStyle, SpotlightStyle, StepStyle,
    TextFont, TextStyle,
};
use snapit_store::AnnotationConfig;

mod arrow;
#[cfg(test)]
use arrow::*;
mod edit;
mod geom;
mod handles;
mod ime;
mod line;
mod loupe;
mod mosaic;
mod mosaic_blur;
pub use mosaic::{MosaicCache, MosaicSource};
mod paint;
mod paint_arrow;
mod raster;
mod raster_text;
mod rect;
mod shape;
mod spotlight;
mod step;
mod text;
#[cfg(test)]
mod tests;

pub use paint::{draft_text_bounds_for_range, paint_layer, paint_layer_zoomed, paint_layer_zoomed_clipped};
pub use line::paint_line_style_preview;
pub use mosaic_blur::paint_mosaic_style_preview;
pub use rect::paint_rect_style_preview;
pub use spotlight::paint_spotlight_style_preview;
pub use step::paint_step_style_preview;
pub use text::{paint_text_font_preview, paint_text_style_preview};
pub use paint::paint_pen_style_preview;
pub use paint_arrow::{paint_arrow_path_preview, paint_arrow_style_preview};
pub use raster::bake;
pub use raster::bake_hdr;
use ime::utf16_range_to_byte;
use geom::{aabb, constrain_angle_45, constrain_square, length};
use handles::MAX_HANDLES;
pub use shape::{EditStart, Handle, Shape, Style, Tool};
pub use raster::{bake_strip, shift_shapes};

/// Wraps an already-BGRA image into a GPUI `RenderImage`.
pub fn render_bgra(bgra: snapit_core::RgbaImage) -> Arc<gpui_kit::RenderImage> {
    Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(bgra)]))
}

/// Converts a straight RGBA bitmap into a GPUI `RenderImage` (BGRA byte order).
pub fn rgba_to_render_image(rgba: &snapit_core::RgbaImage) -> Arc<gpui_kit::RenderImage> {
    let (width, height) = rgba.dimensions();
    let src = rgba.as_raw();
    let mut dst = vec![0u8; src.len()];
    for (s, d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
    let bgra = snapit_core::RgbaImage::from_raw(width, height, dst)
        .expect("BGRA buffer has identical dimensions to RGBA source");
    render_bgra(bgra)
}

/// 可选标注颜色（RGB）。
pub const COLORS: [u32; 6] = [0xEF4444, 0xF59E0B, 0x22C55E, 0x3B82F6, 0xFFFFFF, 0x1F2937];
const WHITE: [u8; 4] = [255, 255, 255, 255];
/// Arrow head length = base + stroke width × per-width. A purely linear rule
/// keeps the head growing at *every* slider step; the old `max(14, width * 2)`
/// left sizes 1–7 identical, which read as "the triangle never changes".
const ARROW_HEAD_BASE: f32 = 6.0;
const ARROW_HEAD_PER_WIDTH: f32 = 1.8;
const MIN_SPAN: f32 = 2.0;
/// Extra hit-test slack so thin strokes are still easy to pick.
const HIT_SLACK: f32 = 6.0;
/// Half-diagonal slack when grabbing a resize handle on a picked annotation.
const HANDLE_HIT: f32 = 7.0;
/// Side of the square handle drawn on a picked annotation.
const HANDLE_SIZE: f32 = 7.0;
/// Movement threshold separating a click (multi-bend arrow) from a drag.
const ARROW_DRAG_THRESHOLD: f32 = 6.0;
/// Dragging a single bend handle within this distance of the chord snaps straight.
const BEND_SNAP_STRAIGHT: f32 = 6.0;
/// Bounded snapshot history; each entry is one pre-edit copy of the shapes.
const HISTORY_LIMIT: usize = 64;

/// 5×7 digit bitmaps (rows; low 5 bits, MSB = left).
const DIGITS: [[u8; 7]; 10] = [
    [
        0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
    ],
    [
        0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
    ],
    [
        0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
    ],
    [
        0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
    ],
    [
        0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
    ],
];

#[derive(Clone, Debug, Default)]
pub struct Layer {
    tool: Tool,
    /// Copy-on-write: the canvas clones the whole layer on every painted frame
    /// and the undo history holds one reference per edit, so both are refcount
    /// bumps here and pay for a copy only when a shape actually changes.
    pub(crate) shapes: Arc<Vec<Shape>>,
    pub(crate) draft: Option<Shape>,
    typing: bool,
    /// Multi-point arrow drawing mode (click start -> click bend(s) -> double-click finish).
    multi_arrow: bool,
    /// Press origin of the current arrow gesture to distinguish click vs drag.
    arrow_press: Option<[f32; 2]>,
    /// Whether the current arrow press moved past the drag threshold.
    arrow_dragged: bool,
    /// IME 预编辑区，draft 文本中的字节范围。
    marked: Option<Range<usize>>,
    /// Remembered defaults for the next annotation of each tool.
    defaults: AnnotationConfig,
    /// A picked shape; color and size edits then apply to it alone.
    pub(crate) selected: Option<usize>,
    /// The text annotation being re-edited. It stays in `shapes` as the
    /// pre-edit copy but is hidden from painting until the draft is committed.
    editing: Option<usize>,
    /// In-flight move/resize of the picked shape.
    shift: Option<ShapeShift>,
    /// Pre-edit copies of `shapes`, newest last, so every geometry and text
    /// edit can be undone instead of only the last new annotation.
    history: Vec<Arc<Vec<Shape>>>,
    /// Undone copies of `shapes`, newest last, cleared on any new edit.
    redo_stack: Vec<Arc<Vec<Shape>>>,
    /// The shape whose style is being edited right now. A palette click or a
    /// slider drag emits one change per pixel, and each of those must not cost
    /// its own undo step: the run shares the snapshot taken by its first edit.
    style_run: Option<usize>,
    /// Optional override set when the user clicks "Reset numbering" for Step badges.
    step_next_override: Option<u32>,
}

/// Absolute drag state: every move rebuilds the shape from `original`, so the
/// result never drifts and clamps cleanly against the captured region.
#[derive(Clone, Debug)]
struct ShapeShift {
    index: usize,
    handle: Option<Handle>,
    origin: [f32; 2],
    original: Shape,
    /// Offset applied by the previous move. A pointer pushed past the region's
    /// edge keeps producing the same clamped offset, which must not repaint.
    applied: [f32; 2],
    moved: bool,
}

impl Layer {
    pub fn new(defaults: AnnotationConfig) -> Self {
        Self {
            defaults,
            ..Self::default()
        }
    }

    pub fn from_shapes(defaults: AnnotationConfig, shapes: Arc<Vec<Shape>>) -> Self {
        Self {
            defaults,
            shapes,
            ..Self::default()
        }
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// The tool whose style the toolbar currently edits: the picked shape's
    /// tool when one is selected, otherwise the active drawing tool.
    pub fn active_tool(&self) -> Tool {
        self.selected
            .and_then(|ix| self.shapes.get(ix))
            .map_or(self.tool, Shape::tool)
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Drop the pick. Clicking a tool button edits that tool's defaults, so
    /// the panel must not keep styling the shape that was picked before.
    pub fn deselect(&mut self) -> bool {
        self.style_run = None;
        self.selected.take().is_some()
    }

    /// Whether an annotation is picked. Picking is independent of the armed
    /// drawing tool: the outline and the grab handles follow the pick alone.
    pub(crate) fn shows_pick(&self) -> bool {
        self.selected.is_some()
    }

    pub fn style(&self) -> Style {
        self.selected
            .and_then(|ix| self.shapes.get(ix))
            .map_or_else(|| self.default_style(self.tool), Shape::style)
    }

    pub fn config(&self) -> &AnnotationConfig {
        &self.defaults
    }

    fn default_style(&self, tool: Tool) -> Style {
        Style::from_config(self.defaults.get(tool.key()))
    }

    pub fn set_tool(&mut self, tool: Tool) {
        if self.tool == tool {
            return;
        }
        self.end_edit();
        self.commit();
        self.selected = None;
        self.tool = tool;
    }

    pub fn is_typing(&self) -> bool {
        self.typing
    }

    pub fn is_drawing_multi_arrow(&self) -> bool {
        self.multi_arrow
    }

    pub fn is_dragging(&self) -> bool {
        !self.typing
            && !self.multi_arrow
            && matches!(
                self.draft,
                Some(
                    Shape::Rect { .. }
                        | Shape::Arrow { .. }
                        | Shape::Line { .. }
                        | Shape::Pen { .. }
                        | Shape::Mosaic { .. }
                        | Shape::Spotlight { .. }
                        | Shape::Loupe { .. }
                )
            )
    }

    pub fn can_undo(&self) -> bool {
        self.draft.is_some() || !self.shapes.is_empty() || !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn committed(&self) -> &[Shape] {
        &self.shapes
    }

    /// Handles a click while in multi-bend arrow mode (click start -> click
    /// bend(s) -> double-click finish). Returns true when consumed.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn click_multi_arrow(&mut self, x: f32, y: f32, double_click: bool) -> bool {
        self.click_multi_arrow_constrained(x, y, double_click, false)
    }

    pub fn click_multi_arrow_constrained(
        &mut self,
        x: f32,
        y: f32,
        double_click: bool,
        constrain: bool,
    ) -> bool {
        if !self.multi_arrow {
            return false;
        }
        let raw = [x, y];
        if double_click {
            if let Some(Shape::Arrow { from, to, bends, .. } | Shape::Line { from, to, bends, .. }) = self.draft.as_mut() {
                // The first click of a double-click already placed a bend at `raw`.
                if bends.last().is_some_and(|last| length(*last, raw) <= 8.0) {
                    bends.pop();
                }
                let last_anchor = bends.last().copied().unwrap_or(*from);
                let p = if constrain { constrain_angle_45(last_anchor, raw) } else { raw };
                if length(last_anchor, p) >= MIN_SPAN {
                    *to = p;
                } else if let Some(prev) = bends.pop() {
                    *to = prev;
                }
            }
            self.multi_arrow = false;
            self.arrow_press = None;
            self.arrow_dragged = false;
            self.commit();
            return true;
        }
        if let Some(Shape::Arrow { from, to, bends, .. } | Shape::Line { from, to, bends, .. }) = self.draft.as_mut() {
            let last_anchor = bends.last().copied().unwrap_or(*from);
            let p = if constrain { constrain_angle_45(last_anchor, raw) } else { raw };
            if length(last_anchor, p) >= MIN_SPAN && bends.len() < MAX_HANDLES.saturating_sub(2) {
                bends.push(p);
            }
            *to = p;
        }
        true
    }

    /// Updates the rubber-band tip while placing a multi-bend arrow.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn pointer_hover(&mut self, x: f32, y: f32) -> bool {
        self.pointer_hover_constrained(x, y, false)
    }

    pub fn pointer_hover_constrained(&mut self, x: f32, y: f32, constrain: bool) -> bool {
        if !self.multi_arrow {
            return false;
        }
        if let Some(Shape::Arrow { from, to, bends, .. } | Shape::Line { from, to, bends, .. }) = self.draft.as_mut() {
            let anchor = bends.last().copied().unwrap_or(*from);
            *to = if constrain { constrain_angle_45(anchor, [x, y]) } else { [x, y] };
            return true;
        }
        false
    }

    pub fn pointer_down(&mut self, x: f32, y: f32) {
        if self.multi_arrow {
            self.click_multi_arrow(x, y, false);
            return;
        }
        self.end_edit();
        self.commit();
        let p = [x, y];
        self.selected = None;
        self.arrow_press = None;
        self.arrow_dragged = false;
        let style = self.default_style(self.tool);
        match self.tool {
            Tool::Rect => {
                self.draft = Some(Shape::Rect {
                    from: p,
                    to: p,
                    rect_style: self.defaults.rect_style,
                    style,
                })
            }
            Tool::Arrow => {
                self.arrow_press = Some(p);
                self.draft = Some(Shape::Arrow {
                    from: p,
                    to: p,
                    bends: Vec::new(),
                    arrow_style: self.defaults.arrow_style,
                    arrow_path: self.defaults.arrow_path,
                    style,
                })
            }
            Tool::Line => {
                self.arrow_press = Some(p);
                self.draft = Some(Shape::Line {
                    from: p,
                    to: p,
                    bends: Vec::new(),
                    line_style: self.defaults.line_style,
                    arrow_path: self.defaults.arrow_path,
                    style,
                })
            }
            Tool::Pen => {
                self.draft = Some(Shape::Pen {
                    points: vec![p],
                    pen_style: self.defaults.pen_style,
                    style,
                })
            }
            Tool::Mosaic => {
                let mosaic_style = self.defaults.mosaic_style;
                let points = if mosaic_style.is_brush() {
                    vec![p]
                } else {
                    Vec::new()
                };
                self.draft = Some(Shape::Mosaic {
                    from: p,
                    to: p,
                    points,
                    mosaic_style,
                    style,
                })
            }
            Tool::Text => {
                self.draft = Some(Shape::Text {
                    at: p,
                    text: String::new(),
                    text_style: self.defaults.text_style,
                    text_font: self.defaults.text_font,
                    style,
                });
                self.typing = true;
                self.marked = None;
            }
            Tool::Step => {
                let number = self.next_step();
                let step_style = self.defaults.step_style;
                let tail = step_style
                    .is_callout()
                    .then(|| step::default_callout_tail(p, style.size));
                self.snapshot();
                Arc::make_mut(&mut self.shapes).push(Shape::Step {
                    at: p,
                    number,
                    step_style,
                    tail,
                    style,
                });
                if self.step_next_override.is_some() {
                    self.step_next_override = Some(number + 1);
                }
                // A stamp is finished the moment it lands: pick it like the
                // drag-drawn shapes so it can be restyled or deleted at once.
                self.selected = Some(self.shapes.len() - 1);
            }
            Tool::Spotlight => {
                self.draft = Some(Shape::Spotlight {
                    from: p,
                    to: p,
                    spotlight_style: self.defaults.spotlight_style,
                    style,
                });
            }
            Tool::Loupe => {
                self.draft = Some(Shape::Loupe {
                    source: p,
                    lens: p,
                    style,
                });
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.pointer_move_constrained(x, y, false);
    }

    pub fn pointer_move_constrained(&mut self, x: f32, y: f32, constrain: bool) {
        if let Some(origin) = self.arrow_press
            && length(origin, [x, y]) >= ARROW_DRAG_THRESHOLD
        {
            self.arrow_dragged = true;
        }
        match self.draft.as_mut() {
            Some(Shape::Rect { from, to, .. }) => {
                *to = if constrain {
                    constrain_square(*from, [x, y])
                } else {
                    [x, y]
                };
            }
            Some(Shape::Spotlight {
                from,
                to,
                spotlight_style,
                ..
            }) => {
                *to = if constrain || *spotlight_style == SpotlightStyle::Circle {
                    constrain_square(*from, [x, y])
                } else {
                    [x, y]
                };
            }
            Some(Shape::Mosaic {
                from,
                to,
                points,
                mosaic_style,
                ..
            }) => {
                if mosaic_style.is_brush() {
                    let p = [x, y];
                    if points.last().is_none_or(|last| length(*last, p) >= 2.0) {
                        points.push(p);
                    }
                    *to = p;
                } else {
                    *to = if constrain {
                        constrain_square(*from, [x, y])
                    } else {
                        [x, y]
                    };
                }
            }
            Some(
                Shape::Arrow { from, to, bends, .. } | Shape::Line { from, to, bends, .. },
            ) => {
                *to = if constrain {
                    let anchor = bends.last().copied().unwrap_or(*from);
                    constrain_angle_45(anchor, [x, y])
                } else {
                    [x, y]
                };
            }
            Some(Shape::Pen { points, pen_style, .. }) => {
                let raw = [x, y];
                if *pen_style == PenStyle::StraightHighlighter {
                    let origin = points.first().copied().unwrap_or(raw);
                    let target = if constrain { constrain_angle_45(origin, raw) } else { raw };
                    if points.len() < 2 {
                        points.push(target);
                    } else {
                        points[1] = target;
                    }
                } else if points.last().is_none_or(|last| length(*last, raw) >= 1.0) {
                    points.push(raw);
                }
            }
            Some(Shape::Loupe { source, lens, .. }) => {
                *lens = if constrain {
                    constrain_angle_45(*source, [x, y])
                } else {
                    [x, y]
                };
            }
            _ => {}
        }
    }

    pub fn pointer_up(&mut self) {
        if self.multi_arrow {
            return;
        }
        if self.arrow_press.take().is_some()
            && matches!(self.draft, Some(Shape::Arrow { .. } | Shape::Line { .. }))
        {
            if self.arrow_dragged {
                self.arrow_dragged = false;
                self.commit();
            } else {
                // A plain click with the Arrow tool enters multi-bend mode.
                self.multi_arrow = true;
            }
            return;
        }
        if !self.typing {
            self.commit();
        }
    }

    pub fn undo(&mut self) {
        self.selected = None;
        self.multi_arrow = false;
        self.arrow_press = None;
        self.arrow_dragged = false;
        if let Some(shift) = self.shift.take()
            && !shift.moved
        {
            self.discard_snapshot();
        }
        if self.draft.take().is_some() {
            self.typing = false;
            self.marked = None;
            // An in-place text edit never mutated `shapes`; its snapshot is
            // still untouched, so drop it instead of leaving a no-op step.
            if self.editing.take().is_some() {
                self.discard_snapshot();
            }
            return;
        }
        let current = Arc::clone(&self.shapes);
        let changed = if let Some(previous) = self.history.pop() {
            self.shapes = previous;
            true
        } else {
            Arc::make_mut(&mut self.shapes).pop().is_some()
        };
        if changed {
            if self.redo_stack.len() >= HISTORY_LIMIT {
                self.redo_stack.remove(0);
            }
            self.redo_stack.push(current);
        }
        self.editing = None;
        // The run's snapshot was just consumed, so the next style edit needs
        // a fresh one or it could never be undone.
        self.style_run = None;
    }

    pub fn redo(&mut self) {
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        self.selected = None;
        self.draft = None;
        self.typing = false;
        self.multi_arrow = false;
        self.arrow_press = None;
        self.arrow_dragged = false;
        self.marked = None;
        self.editing = None;
        self.shift = None;
        self.style_run = None;
        if self.history.len() >= HISTORY_LIMIT {
            self.history.remove(0);
        }
        self.history.push(Arc::clone(&self.shapes));
        self.shapes = next;
    }

    pub fn clear(&mut self) {
        self.shapes = Arc::default();
        self.draft = None;
        self.typing = false;
        self.multi_arrow = false;
        self.arrow_press = None;
        self.arrow_dragged = false;
        self.marked = None;
        self.selected = None;
        self.editing = None;
        self.shift = None;
        self.history.clear();
        self.redo_stack.clear();
        self.style_run = None;
        self.step_next_override = None;
    }

    /// Shift every stroke so annotations stay anchored to the frozen screen
    /// when the selection's top-left corner moves.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        for shape in Arc::make_mut(&mut self.shapes).iter_mut() {
            shape.shift(dx, dy);
        }
        for snapshot in &mut self.history {
            for shape in Arc::make_mut(snapshot).iter_mut() {
                shape.shift(dx, dy);
            }
        }
        for snapshot in &mut self.redo_stack {
            for shape in Arc::make_mut(snapshot).iter_mut() {
                shape.shift(dx, dy);
            }
        }
        if let Some(draft) = self.draft.as_mut() {
            draft.shift(dx, dy);
        }
        if let Some(origin) = self.arrow_press.as_mut() {
            origin[0] += dx;
            origin[1] += dy;
        }
        // Keep an in-flight drag anchored to the same screen pixels.
        if let Some(shift) = self.shift.as_mut() {
            shift.original.shift(dx, dy);
            shift.origin[0] += dx;
            shift.origin[1] += dy;
        }
        // A style run's snapshot was taken before this translation and must not
        // be reused as though it were a new edit step.
        self.style_run = None;
    }

    pub fn commit(&mut self) {
        self.typing = false;
        self.multi_arrow = false;
        self.arrow_press = None;
        self.arrow_dragged = false;
        self.marked = None;
        let Some(shape) = self.draft.take() else {
            return;
        };
        if let Some(ix) = self.editing.take() {
            if ix < self.shapes.len() {
                if shape.is_meaningful() {
                    Arc::make_mut(&mut self.shapes)[ix] = shape;
                    // The shape just edited stays picked, matching a new one.
                    self.selected = Some(ix);
                } else {
                    // Emptying a text annotation removes it.
                    Arc::make_mut(&mut self.shapes).remove(ix);
                    self.selected = None;
                }
            }
            return;
        }
        if shape.is_meaningful() {
            self.snapshot();
            Arc::make_mut(&mut self.shapes).push(shape);
            // The last annotation is picked as soon as it is finished, so its
            // style can be tweaked or it can be deleted right away.
            self.selected = Some(self.shapes.len() - 1);
        }
    }

    pub fn cancel_draft(&mut self) {
        self.draft = None;
        self.typing = false;
        self.multi_arrow = false;
        self.arrow_press = None;
        self.arrow_dragged = false;
        self.marked = None;
        if self.editing.take().is_some() {
            self.discard_snapshot();
            return;
        }
        self.shift = None;
    }

    fn next_step(&self) -> u32 {
        if let Some(next) = self.step_next_override {
            return next;
        }
        self.shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Step { number, .. } => Some(*number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    pub(crate) fn visible(&self) -> impl Iterator<Item = &Shape> {
        self.shapes
            .iter()
            .enumerate()
            .filter(|(ix, _)| Some(*ix) != self.editing)
            .map(|(_, shape)| shape)
            .chain(self.draft.as_ref())
    }

    pub fn needs_source(&self) -> bool {
        self.visible()
            .any(|shape| matches!(shape, Shape::Mosaic { .. } | Shape::Loupe { .. }))
    }
}

